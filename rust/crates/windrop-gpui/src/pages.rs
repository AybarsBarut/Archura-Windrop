// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
use super::*;
use windrop_core::{history::TransferRecord, media_and_folders::SendRules};
use windrop_core::l10n::L;

/// Shell display names use DOS/UNC syntax (#687). Keep verbatim paths for IO,
/// history, and namespaces where removing the prefix could change the target.
pub(super) fn shell_display_path(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return path.into();
    };
    let Some(raw) = path.to_str() else {
        return path.into();
    };
    let (candidate, rest) = match prefix.kind() {
        Prefix::VerbatimDisk(_) if raw.as_bytes().get(6) == Some(&b'\\') => {
            (raw[4..].to_owned(), &raw[7..])
        }
        Prefix::VerbatimUNC(server, share) if !server.is_empty() && !share.is_empty() => {
            (format!(r"\\{}", &raw[8..]), &raw[8..])
        }
        _ => return path.into(),
    };
    // Do not force extended-length names through the legacy MAX_PATH limit.
    if candidate.encode_utf16().count() >= 260 {
        return path.into();
    }
    if rest.contains('/') || rest.split('\\').any(|part| {
        let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        part.ends_with(['.', ' '])
            || part.contains(':')
            || matches!(stem.as_str(), "CON" | "AUX" | "PRN" | "NUL" | "CONIN$" | "CONOUT$")
            || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"))
                .is_some_and(|n| matches!(n.as_bytes(), [b'0'..=b'9']) || matches!(n, "¹" | "²" | "³"))
    }) {
        return path.into();
    }
    candidate.into()
}

#[cfg(all(test, windows))]
#[::core::prelude::v1::test]
fn history_shell_paths_preserve_special_names_and_convert_drive_and_unc() {
    use std::path::Path;
    for (source, expected) in [
        (r"\\?\D:\Users\demo\Downloads\windrop\a.jpg", r"D:\Users\demo\Downloads\windrop\a.jpg"),
        (r"\\?\UNC\server\share\dir\a.jpg", r"\\server\share\dir\a.jpg"),
        (r"\\?\C:\相册\实况 照片.MOV", r"C:\相册\实况 照片.MOV"),
        (r"\\?\D:\", r"D:\"),
    ] {
        assert_eq!(shell_display_path(Path::new(source)).as_os_str(), expected);
    }
    // A non-BMP character contributes two UTF-16 units. Drive root is 3.
    let below = format!(r"C:\{}\{}", "x".repeat(125), "📷".repeat(65));
    assert_eq!(below.encode_utf16().count(), 259);
    let extended = format!(r"\\?\{below}");
    assert_eq!(shell_display_path(Path::new(&extended)), Path::new(&below));
    let long = format!("{extended}z");
    assert_eq!(shell_display_path(Path::new(&long)), Path::new(&long));
    for same in [
        r"C:\dir\a.jpg", r"\\server\share\a.jpg", r"\\.\PhysicalDrive0",
        r"\\?\Volume{abc}\file", r"\\?\C:\dir\name.", r"\\?\D:\foo\..\x",
        r"\\?\D:\AUX.jpg", r"\\?\D:\dir \x", r"\\?\D:\COM1.txt",
    ] {
        assert_eq!(shell_display_path(Path::new(same)).as_os_str(), same);
    }
}

/// Fallback advance for a character that cannot be measured directly: CJK
/// glyphs are a full em, other glyphs roughly 0.55 em (spaces 0.3 em).
fn fallback_char_width(ch: char, size: f32) -> f32 {
    if ch == ' ' {
        size * 0.3
    } else if (ch as u32) >= 0x2E80 {
        size
    } else {
        size * 0.55
    }
}

/// Width of one line of UI text at `size`, measured at render time from the
/// app text system's real glyph advances in the resolved UI font. CJK text is
/// shaped through DirectWrite's system fallback, which `TextSystem::advance`
/// does not expose per character, so those codepoints use an em-width
/// estimate instead.
pub(super) fn measure_text(cx: &App, text: &str, size: f32, weight: FontWeight) -> f32 {
    measure_input(cx, text, size * fonts::arabic_scale(text), weight)
}

/// Same, for text typed into a field: fields draw every script at one size so
/// the caret stays in place, so small Arabic faces are not enlarged there.
pub(super) fn measure_input(cx: &App, text: &str, size: f32, weight: FontWeight) -> f32 {
    let size = size * parts::text_scale();
    let ts = cx.text_system();
    let mut font = font(ui_face());
    font.weight = weight;
    let font_id = ts.resolve_font(&font);
    text.chars()
        .map(|ch| {
            if (ch as u32) >= 0x2E80 {
                fallback_char_width(ch, size)
            } else {
                match ts.advance(font_id, px(size), ch) {
                    Ok(advance) if f32::from(advance.width) > 0. => f32::from(advance.width),
                    _ => fallback_char_width(ch, size),
                }
            }
        })
        .sum()
}

/// `Ui::field` takes a `&'static str` hint. Cache the localized hint per
/// (key, locale) so render loops do not leak a new string every frame.
pub(super) fn field_hint(key: &'static str) -> &'static str {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<(&'static str, &'static str), &'static str>>> =
        OnceLock::new();
    let locale = L::code();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(&text) = cache.get(&(key, locale)) {
        return text;
    }
    let text: &'static str = Box::leak(L::t(key).into_boxed_str());
    cache.insert((key, locale), text);
    text
}

// Geometry tokens for the history list. The list is a fixed-stride stack of
// absolutely positioned rows inside a scrolling viewport; these values are the
// single source of truth for both rendering and the pure range math below.
#[cfg(test)]
const HISTORY_VIEWPORT_HEIGHT: f32 = 476.;
pub(crate) const HISTORY_ROW_STRIDE: f32 = 64.;
pub(crate) const HISTORY_ROW_TOP: f32 = 12.;
pub(crate) const HISTORY_ROW_WIDTH: f32 = forms::WIDTH - 32.;
/// Top padding (12) plus bottom padding (8) around the last row.
pub(crate) const HISTORY_CONTENT_PAD: f32 = 20.;
pub(crate) const HISTORY_OVERSCAN: usize = 2;
pub(crate) const HISTORY_SCROLLBAR_X: f32 = 546.;
pub(crate) const HISTORY_SCROLLBAR_W: f32 = 5.;
pub(crate) const HISTORY_THUMB_MIN: f32 = 28.;

/// Absolute y of history row `index` relative to the scroll content.
pub(crate) fn history_row_y(index: usize) -> f32 {
    HISTORY_ROW_TOP + HISTORY_ROW_STRIDE * index as f32
}

/// Full scrollable content height for `count` rows. Kept identical to the
/// pre-virtualization formula (`20 + 64 * n`, still 20 for an empty list) so
/// scroll clamping, the scrollbar thumb and wheel behavior do not change.
pub(crate) fn history_content_height(count: usize) -> f32 {
    HISTORY_CONTENT_PAD + HISTORY_ROW_STRIDE * count as f32
}

/// Half-open range of history rows to build for a viewport scrolled down by
/// `scroll_offset` pixels. Negative offsets are treated as 0 and offsets past
/// the end of the scrollable range clamp to the maximum offset (the bottom of
/// the list); non-finite offsets are handled the same way.
///
/// The visible stride cells are `[floor(top / stride), ceil((top + H) / stride))`,
/// widened by `HISTORY_OVERSCAN` rows on each side and clamped to `count`.
/// An empty list yields `(0, 0)`; any non-empty list yields a non-empty range
/// with `start <= end <= count`. The renderer uses this exact function, so the
/// tests exercise the arithmetic used on screen.
pub(crate) fn history_range(scroll_offset: f32, count: usize, view: f32) -> (usize, usize) {
    if count == 0 {
        return (0, 0);
    }
    let max_offset = (history_content_height(count) - view).max(0.);
    let top = if scroll_offset.is_finite() {
        scroll_offset.clamp(0., max_offset)
    } else if scroll_offset > 0. {
        // +inf: past the end, so the bottom window.
        max_offset
    } else {
        // -inf, NaN: top of the list.
        0.
    };
    let first = (top / HISTORY_ROW_STRIDE).floor() as usize;
    let last = ((top + view) / HISTORY_ROW_STRIDE).ceil() as usize;
    let start = first.saturating_sub(HISTORY_OVERSCAN).min(count);
    let end = last
        .saturating_add(HISTORY_OVERSCAN)
        .min(count)
        .max(start);
    (start, end)
}

#[cfg(test)]
fn history_visible_range(scroll_offset: f32, count: usize) -> (usize, usize) {
    history_range(scroll_offset, count, HISTORY_VIEWPORT_HEIGHT)
}

fn existing_items(record: &TransferRecord) -> Vec<String> {
    if record.is_link() && SendRules::is_sendable_url(&record.url) {
        return vec![record.url.clone()];
    }
    record
        .paths
        .iter()
        .filter(|p| std::path::Path::new(p).exists())
        .cloned()
        .collect()
}

fn history_actions(sent: bool, failed: bool, has_payload: bool) -> (bool, bool) {
    (!failed && has_payload, sent && has_payload)
}

/// Native display name for a locale code (same labels as the WPF LanguageBox).
fn language_name(code: &str) -> &str {
    match code {
        "zh" => "简体中文",
        "en" => "English",
        "tr" => "Türkçe",
        "zh-Hant" => "繁體中文",
        "fr" => "Français",
        "es" => "Español",
        "ko" => "한국어",
        "ja" => "日本語",
        "ru" => "Русский",
        "uk" => "Українська",
        "th" => "ไทย",
        "ar" => "العربية",
        other => other,
    }
}

/// `auto` plus every locale exposed by `windrop_core::l10n`.
fn locale_choices() -> Vec<(String, String)> {
    use windrop_core::l10n::{L, SUPPORTED_LOCALES};
    let mut v = vec![("auto".to_string(), L::t("lang.auto"))];
    for &(code, _) in SUPPORTED_LOCALES {
        v.push((code.to_string(), language_name(code).to_string()));
    }
    v
}

pub(super) fn language_label(code: &str) -> String {
    let choices = locale_choices();
    choices
        .iter()
        .find(|(c, _)| c == code)
        .map(|(_, n)| n.clone())
        .unwrap_or_else(|| choices[0].1.clone())
}

#[derive(Clone, Copy)]
pub(super) struct ThumbDrag {
    origin: f32,
    travel: f32,
}
impl ThumbDrag {
    fn offset(self, y: f32, max: f32) -> f32 {
        ((y - self.origin) / self.travel.max(1.)).clamp(0., 1.) * max
    }
}

impl Ui {
    pub(super) fn scrollbar(&self, x: f32, width: f32, top: f32, height: f32, thumb: f32,
                 cx: &mut Context<Self>) -> Div {
        self.scrollbar_for(x, width, top, height, thumb, None, cx)
    }

    fn scrollbar_for(&self, x: f32, width: f32, top: f32, height: f32, thumb: f32,
                     font_list: Option<(ScrollHandle, f32)>, cx: &mut Context<Self>) -> Div {
        let fonts = font_list.is_some();
        let (handle, max) = font_list.unwrap_or_else(|| (self.scroll.clone(), f32::from(self.scroll.max_offset().y)));
        if max <= 0. || height <= thumb { return div().absolute(); }
        let travel = height - thumb;
        let offset = (-f32::from(handle.offset().y) / max).clamp(0., 1.) * travel;
        let color = if self.thumb_drag.is_some() { SUB } else { 0xd1d1d1 };
        let wheel_handle = handle.clone();
        // Widen the hit area inward without covering the adjacent buttons.
        at(x - 7., top, width + 9., height)
            .occlude()
            .cursor_pointer()
            .child(at(7., offset + 2., width - 1., thumb - 4.).shape(Part::Progress, parts::ROUND).bg(rgb(color)))
            .on_scroll(cx.listener(move |ui, e: &ScrollEvent, w, cx| {
                if !fonts { return ui.wheel(e, w, cx); }
                let delta = match e.delta {
                    ScrollDelta::Pixels(p) => f32::from(p.y),
                    ScrollDelta::Lines(p) => p.y * 32.,
                };
                let next = (f32::from(wheel_handle.offset().y) + delta).clamp(-max, 0.);
                wheel_handle.set_offset(point(px(0.), px(next)));
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                let y = f32::from(e.position.y);
                let within = y - top - offset;
                let grab = if within >= 0. && within <= thumb { within } else { thumb / 2. };
                let drag = ThumbDrag { origin: top + grab, travel };
                ui.glide = Default::default();
                #[cfg(windows)]
                touch::claim_drag();
                ui.thumb_drag = Some((drag, handle.clone()));
                handle.set_offset(point(px(0.), px(-drag.offset(y, max))));
                cx.stop_propagation();
                cx.notify();
            }))
    }

    // Keep tracking when the cursor strays horizontally from the narrow thumb.
    pub(super) fn track_thumb(&self, root: Div, cx: &mut Context<Self>) -> Div {
        let Some((drag, handle)) = self.thumb_drag.clone() else { return root };
        let release = |ui: &mut Ui, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Ui>| {
            ui.thumb_drag = None;
            cx.stop_propagation();
            cx.notify();
        };
        root.child(div().absolute().inset_0().occlude()
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                if e.dragging() {
                    let max = f32::from(handle.max_offset().y);
                    handle.set_offset(point(px(0.), px(-drag.offset(f32::from(e.position.y), max))));
                } else {
                    ui.thumb_drag = None;
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release)))
    }

    fn history_payload(&self, id: &str) -> Option<&TransferRecord> {
        self.state.history.iter().find(|item| item.id == id)
    }
    fn missing_history_item(&mut self) {
        self.state.error = windrop_core::l10n::L::t("clip.missing");
    }
}

impl Ui {
    pub(super) fn row(
        &self,
        r: &Record,
        i: usize,
        y: f32,
        width: f32,
        full: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let h = if full {
            56.
        } else {
            44.
        };
        let c = if r.failed { RED } else { TEAL };
        let glyph = if r.failed {
            "\u{e946}"
        } else if r.link {
            "\u{e71b}"
        } else if r.sent {
            "\u{e724}"
        } else {
            "\u{e896}"
        };
        let has_payload = self
            .history_payload(&r.id)
            .map_or(self.demo || !r.path.is_empty(), |v| {
                v.is_link() || !v.paths.is_empty()
            });
        let (can_open, can_resend) = history_actions(r.sent, r.failed, has_payload);
        // The action strip is right-aligned; the text column stops short of its
        // leftmost control instead of running underneath it. Button widths
        // follow the localized label, keeping the legacy widths as minimums.
        let open_label = if r.link { L::t("hist.openLink") } else { L::t("main.open") };
        let open_min: f32 = if r.link { 66. } else { 44. };
        let open_w = open_min.max(measure_text(cx, &open_label, 12., FontWeight::NORMAL) + 12.);
        let resend_label = L::t("hist.resend");
        let resend_w = 44f32.max(measure_text(cx, &resend_label, 12., FontWeight::NORMAL) + 12.);
        let open_x = width
            - if full { 41. } else { 12. }
            - if r.sent && full { resend_w + 4. } else { 0. }
            - open_w;
        let strip_x = if can_open {
            open_x - 26.
        } else if full && can_resend {
            width - 41. - resend_w
        } else {
            width - 46.
        };
        let text_w = strip_x - 47.;
        let mut row = panel(16., y, width, h, 8., CARD).child(icon(
            if full { 19. } else { 17. },
            h / 2. - 1.,
            glyph,
            14.,
            c,
        ));
        if full {
            let id = r.id.clone();
            row = row
                .child(strong(txt(39., 19., text_w, r.name.clone(), 13., INK)))
                .child(numeric(txt(
                    39.,
                    38.,
                    text_w,
                    r.detail.clone(),
                    12.,
                    if r.failed { RED } else { SUB },
                )))
                .child(click(
                    at(width - 46., 8., 44., 40.)
                        .child(icon(22., 20., "\u{e711}", 8., SUB)),
                    3000 + i,
                    cx,
                    move |s, _, _| {
                        if s.demo {
                            s.records.retain(|r| r.id != id)
                        } else {
                            s.dispatch(live::Action::Delete(Some(id.clone())))
                        }
                    },
                ).aria_label(format!("{} · {} · {}", L::t("set.remove"), r.name, r.peer)))
        } else {
            row = row.child(
                at(34., 0., (strip_x-40.).max(0.), h-2.)
                    .flex()
                    .when(rtl(), |d| d.flex_row_reverse())
                    .items_center()
                    .overflow_hidden()
                    .child(label(r.peer.clone(), 12., INK).font_weight(FontWeight::MEDIUM).max_w(px(108.)).truncate().flex_none())
                    .child(label(" · ", 12., SUB).flex_none())
                    .child(label(r.name.clone(), 12., SUB).min_w_0().truncate())
                    .when(r.failed, |s| {
                        s.child(label(" · ", 12., SUB))
                            .child(label(L::t("main.incomplete"), 12., RED))
                    })
                    .when(self.demo && !r.failed, |s| {
                        s.child(label(" · ", 12., SUB)).child(label("14:37", 12., SUB))
                    }),
            )
        }
        if can_open {
            let x = open_x;
            let copy_id = r.id.clone();
            let open_id = r.id.clone();
            row = row
                .child(click(
                    icon(x - 17., h / 2. - 1., "\u{e8c8}", 12., SUB),
                    1000 + i,
                    cx,
                    move |s, _, _| {
                        let Some(item) = s.history_payload(&copy_id) else {
                            s.missing_history_item();
                            return;
                        };
                        let paths = item
                            .paths
                            .iter()
                            .map(std::path::PathBuf::from)
                            .collect::<Vec<_>>();
                        let result = windrop_win_shell::clipboard::set_clipboard_dual(
                            &paths,
                            item.is_link().then_some(item.url.as_str()),
                            item.is_received(),
                        );
                        if !result.ok {
                            s.state.error = result.error;
                        }
                    },
                ).aria_label(format!("{} · {} · {}", L::t(if r.link { "hist.copyLink" } else { "hist.copy" }), r.name, r.peer)))
                .child(click(
                    button(
                        x,
                        h / 2. - 14.,
                        open_w,
                        if full { 28. } else { 26. },
                        open_label.clone(),
                        false,
                    ),
                    2000 + i,
                    cx,
                    move |s, _, cx| {
                        let Some(item) = s.history_payload(&open_id) else {
                            s.missing_history_item();
                            return;
                        };
                        if item.is_link() && TransferHistory::is_web_url(&item.url) {
                            cx.open_url(&item.url);
                        } else if let Some(path) = item
                            .paths
                            .iter()
                            .map(std::path::Path::new)
                            .find(|p| p.exists())
                        {
                            let reveal = shell_display_path(path);
                            if path.is_dir() {
                                let _ =
                                    std::process::Command::new("explorer.exe").arg(reveal).spawn();
                            } else {
                                cx.reveal_path(&reveal);
                            }
                        } else {
                            s.missing_history_item();
                        }
                    },
                ).aria_label(format!("{} · {} · {}", open_label.clone(), r.name, r.peer)));
        }
        if full && can_resend {
            let id = r.id.clone();
            row = row.child(click(
                button(width - 41. - resend_w, 13., resend_w, 28., resend_label, false),
                4000 + i,
                cx,
                move |s, _, cx| {
                    let files = s
                        .history_payload(&id)
                        .map(existing_items)
                        .unwrap_or_default();
                    if files.is_empty() {
                        s.missing_history_item();
                        return;
                    }
                    s.dispatch(live::Action::Clear);
                    s.stage_files(files);
                    s.open(Send, cx)
                },
            ));
        }
        row
    }
    pub(super) fn history(&self, mut d: Div, win:&mut Window, cx: &mut Context<Self>) -> Div {
        let labels=[L::t("hist.all"),L::t("hist.received"),L::t("hist.sent")];
        let widths=labels.each_ref().map(|t|forms::grid(measure_text(cx,t,12.,FontWeight::SEMIBOLD)+16.).clamp(48.,88.));
        let total=widths.iter().sum::<f32>()+8.;
        let target=20.+widths[..self.tab].iter().sum::<f32>();
        let x=motion::slide(win,cx,"history-x",target,self.still);
        let width=motion::slide(win,cx,"history-width",widths[self.tab],self.still);
        // The window can be resized, so the list takes whatever height is left.
        let height = f32::from(win.viewport_size().height);
        let (top_inset, bottom_inset) = self.nav_vertical_insets(cx);
        let bar = top_inset + 52.;
        let list_top = bar + 42.;
        let footer = height - bottom_inset - 44.;
        let view = (footer - list_top).max(1.);
        d = d
            .child(click(
                at(10., top_inset + 13., 30., 30.)
                    .shape(Part::Chip, 7.)
                    .hover(|s| s.bg(rgb(TINT)))
                    .child(icon(15., 15., "\u{e72b}", 12., SUB)),
                29,
                cx,
                |s, w, cx| {
                    if let Some(parent) = s.nav.parent.clone() {
                        w.defer(cx, move |w, cx| {
                            let _ = parent.update(cx, |ui, cx| ui.navigate(None, w, cx));
                        });
                    }
                },
            ))
            .child(at(48., top_inset + 12., 460., 32.).flex().when(rtl(), |d| d.flex_row_reverse()).items_center()
                .child(strong(label(L::t("hist.heading"), 20., INK))));
        d=d.child(track(16.,bar,total,32.))
            .child(raised(at(x,bar+4.,width,24.)))
            .child(self.field(28.+total,bar,forms::WIDTH-44.-total,32.,field_hint("hist.search"),cx));
        let mut filter_x=20.;
        for (i,t) in labels.into_iter().enumerate(){
            let w=widths[i];
            d = d.child(click(
                at(filter_x, bar + 4., w, 24.)
                    .shape(Part::Chip, 6.)
                    .when(self.tab == i, |s| {
                        s.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(center(
                        w / 2.,
                        12.,
                        w,
                        t,
                        12.,
                        if i == self.tab { skin::PICKED } else { SUB },
                    )),
                30 + i,
                cx,
                move |s, _, _| s.tab = i,
            ));
            filter_x += w;
        }
        let query = self.edit.text.trim().to_lowercase();
        let rows = self
            .records
            .iter()
            .filter(|r| {
                query.is_empty()
                    || [&r.name, &r.peer, &r.path]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query))
            })
            .filter(|r| self.tab == 0 || r.sent == (self.tab == 2))
            .collect::<Vec<_>>();
        let mut list = div()
            .relative()
            .w_full()
            .h(px(history_content_height(rows.len())));
        // Virtualize: only rows intersecting the viewport (plus
        // overscan) are built. Each row keeps its absolute index and y, and
        // the container keeps the full content height, so click ids, action
        // targets, scroll clamping and the scrollbar stay unchanged.
        let scroll_offset = (-f32::from(self.scroll.offset().y)).max(0.);
        let (first, last) = history_range(scroll_offset, rows.len(), view);
        for i in first..last {
            list = list.child(self.row(
                rows[i],
                i,
                history_row_y(i),
                HISTORY_ROW_WIDTH,
                true,
                cx,
            ))
        }
        let overflow = f32::from(self.scroll.max_offset().y);
        let thumb = (view * view / (view + overflow)).max(HISTORY_THUMB_MIN);
        d.child(
            at(0., list_top, forms::WIDTH, view)
                .id("records")
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .when(rows.is_empty(), |s| {
                    // HistoryWindow.xaml:53 EmptyText Margin="0,48,0,0";
                    // windows.css .nd-history-empty margin-top:48px.
                    s.child(center(forms::WIDTH / 2., 58., 480., L::t("hist.empty"), 12., SUB))
                })
                .child(list.on_scroll(cx.listener(Self::wheel))),
        )
        .child(self.scrollbar(HISTORY_SCROLLBAR_X, HISTORY_SCROLLBAR_W,
            list_top, view, thumb, cx))
        .child(at(16., footer, HISTORY_ROW_WIDTH, 1.).bg(rgb(EDGE)))
        .child(txt(
            16.,
            footer + 22.,
            400.,
            L::f("hist.count", &[&rows.len()]),
            12.,
            SUB,
        ))
        .when(!self.records.is_empty(), |d| {
            let clear_label = L::t("hist.clear");
            let clear_w = 65f32.max(measure_text(cx, &clear_label, 12., FontWeight::NORMAL) + 4.);
            d.child(click(
                txt(forms::WIDTH - 16. - clear_w, footer + 22., clear_w, clear_label, 12., SUB),
                902,
                cx,
                |_s, w, cx| {
                    confirm::open(
                        cx,
                        w,
                        L::t("hist.clearAsk"),
                        L::t("hist.clear"),
                        |s, _cx| {
                            if s.demo {
                                s.records.clear()
                            } else {
                                s.dispatch(live::Action::Delete(None))
                            }
                        },
                    )
                },
            ))
        })
    }
    pub(super) fn select_tab(&mut self,i:usize,cx:&mut Context<Self>){
        self.flush_fields(cx);
        self.prefs.general.dragging_radius=None;
        self.prefs.shop.fields.open=None;
        self.prefs.hardware.open=None;
        self.prefs.network.picking=false;
        self.prefs.general.targets.open=false;
        self.prefs.general.recording=false;
        self.language_open=None;
        super::preferences::with_update_source(self, |d| d.open = false);
        if i==6 {self.fetch_cards()}
        if self.tab==8 || i==8 {self.prefs.message.clear();}
        self.tab=i;
        self.scroll=ScrollHandle::new();
        self.glide=Default::default();
        self.thumb_drag=None;
        self.start=Instant::now();
    }
    pub(super) fn settings(&self, mut d: Div, win:&mut Window, cx: &mut Context<Self>) -> Div {
        let size=win.viewport_size();
        let height=f32::from(size.height);
        let (top_inset, bottom_inset) = self.nav_vertical_insets(cx);
        let left=0.;
        let top=top_inset + 44.;
        let footer=height - bottom_inset - 56.;
        let viewport=(footer-top).max(1.);
        d=d.child(at(left+16.,top-32.,508.,32.).flex().when(rtl(), |d| d.flex_row_reverse()).items_center()
            .child(strong(label(self.state.apps.page(self.tab).map(|p|p.name.clone()).unwrap_or_else(||navigation::title(self.tab)),20.,INK))));
        if !self.state.themes.is_empty() {
            d = d.on_drop(cx.listener(|s, drop: &ExternalPaths, _, cx| {
                let paths = Self::paths(drop);
                if paths.len() == 1 {
                    let name = paths[0].to_ascii_lowercase();
                    if name.ends_with(".windroptheme") || name.ends_with(".windroptheme.json") {
                        cx.stop_propagation();
                        s.perform("theme_file", serde_json::json!({"path":paths[0]}), cx);
                    }
                }
            }));
        }
        let (cards,anchors)=if self.tab==0 {self.general_page(cx)}else{(self.section(win, cx),[0.;3])};
        let root=d;
        let mut d=at(left,0.,forms::WIDTH,height);
        let pending = self.tab == 4 && self.pending_modules().is_some();
        let cancel_label = if pending { L::t("store.discard") } else { L::t("set.cancel") };
        let save_label = if pending { L::t("store.apply") } else { L::t("set.save") };
        let save_w = 80f32.max(measure_text(cx, &save_label, 12., FontWeight::SEMIBOLD) + 14.);
        let cancel_w = 80f32.max(measure_text(cx, &cancel_label, 12., FontWeight::NORMAL) + 14.);
        let save_x = 536. - save_w;
        let cancel_x = save_x - 8. - cancel_w;
        let footer_msg_w = (cancel_x - 24.).max(120.);
        let overflow=f32::from(self.scroll.max_offset().y);
        let thumb=(viewport*viewport/(viewport+overflow)).max(28.);
        d = d.child(
            at(0., top, forms::WIDTH, viewport)
                .id("cards")
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .child(cards.on_scroll(cx.listener(Self::wheel))),
        )
        .child(self.scrollbar(546., 5., top, viewport, thumb, cx));
        if self.tab == 8 || self.tab >= apps::FIRST {
            if self.tab >= apps::FIRST {
                d=self.app_footer(d,footer,cx);
            }else{
                let message=if self.prefs.message.is_empty(){ L::t("mcp.immediate") }else{ self.prefs.message.clone() };
                d=d.child(txt(16.,footer+28.,402.,message,12.,SUB));
            }
            return root.child(d
                .child(click(button(446.,footer+12.,90.,32.,L::t("mcp.done"),true),91207,cx,|s,w,cx|{
                    if let Some(parent)=s.nav.parent.clone(){
                        w.defer(cx,move|w,cx|{let _=parent.update(cx,|ui,cx|ui.navigate(None,w,cx));});
                    }
                })));
        }
        d=d
        .child(txt(16., footer+28., footer_msg_w, self.prefs.message.clone(), 12., SUB))
        .child(click(
            button(cancel_x, footer+12., cancel_w, 32., cancel_label, false),
            40,
            cx,
            |s, w, cx| {
                if s.tab == 4 && s.pending_modules().is_some() {
                    if !s.prefs.busy {
                        s.prefs.shop.pending = None;
                        s.prefs.message.clear();
                    }
                    return;
                }
                s.flush_fields(cx);
                s.finish_editor(w,cx)
            },
        ))
        .child(click(
            button(save_x, footer+12., save_w, 32., save_label, true),
            41,
            cx,
            |s, w, cx| {
                if s.tab == 4 && s.pending_modules().is_some() {
                    s.apply_modules(w, cx);
                    return;
                }
                if s.demo || s.live.is_some() && !s.options.is_empty() {
                    s.flush_fields(cx);
                    s.save(w, cx);
                }
            },
        ));
        if self.tab == 0 {
            if let Some(which) = self.language_open {
                d = self.language_overlay(d, which, anchors[which as usize]+top, height, cx);
            }
        }
        root.child(d)
    }

    /// 语言下拉面板：挂在设置窗口根节点上，避免被滚动视口裁剪，
    /// 同时保证它画在页脚和其它卡片之上。
    fn language_overlay(&self, d: Div, which: u8, anchor:f32, height:f32, cx: &mut Context<Self>) -> Div {
        let font_menu = which == 2;
        let locales = if font_menu { Vec::new() } else { locale_choices() };
        let width = if font_menu { 304. } else { 160. };
        let (top_inset, bottom_inset) = self.nav_vertical_insets(cx);
        let scroll = f32::from(self.scroll.offset().y);
        let trigger_top = anchor+scroll;
        let max_y = height - bottom_inset - 4.;
        let min_y = top_inset + 4.;
        let available = (max_y - min_y - 48.).max(80.);
        let below=trigger_top+36.;
        let h = if font_menu {
            let space = (max_y - below).max(trigger_top - 4. - min_y).min(available);
            let slots = ((space - 52.) / 32.).floor().clamp(1., 9.);
            52. + 32. * slots
        } else { (8.+locales.len() as f32*28.).min(available) };
        let y=if below+h<=max_y {below}else{(trigger_top-h-4.).max(min_y)};
        let current = match which {
            0 => &self.language,
            1 => &self.sort_language,
            _ => self.prefs.general.ui_font.as_ref().unwrap_or(&self.state.ui_font),
        };
        let scrim = at(0., 0., forms::WIDTH, height).occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(|s, _, _, cx| {
                s.language_open = None;
                cx.notify()
            }),
        );
        if font_menu {
            let Some(search) = self.prefs.general.font_search.clone() else { return d };
            // Keep the filtered rows stable while scrolling. The virtual list
            // only builds the visible labels and sample faces.
            let choices = self.prefs.general.font_rows.clone();
            let selected = choices.iter().position(|(c, _)| c == current);
            let has_query = !search.read(cx).text.is_empty();
            let x = 520. - width;
            let mut menu = panel(x, y, width, h, 7., CARD)
                .restyle(Part::Popup).shadow(motion::popup_shadow(1.)).occlude()
                .child(at(0., 0., width - if has_query { 36. } else { 2. }, 40.).child(search.clone()))
                .child(at(12., 40., width - 26., 1.).bg(rgb(EDGE)));
            if has_query {
                menu = menu.child(press(
                    at(width - 34., 6., 28., 28.).shape(Part::Chip, 5.)
                        .hover(|s| s.bg(rgb(BG))).child(icon(14., 14., "\u{e711}", 10., SUB)),
                    94519, cx, move |_, win, cx| {
                        search.update(cx, |edit, cx| {
                            edit.reset(String::new());
                            if let Some(focus) = &edit.focus { win.focus(focus, cx); }
                            cx.notify();
                        });
                    }).aria_label(L::t("main.clear")));
            }
            let viewport = h - 52.;
            let extent = choices.len() as f32 * 32.;
            let scroll = self.prefs.general.font_scroll.0.borrow().base_handle.clone();
            if choices.is_empty() {
                let message = if self.prefs.general.scanning_fonts { "…".to_string() } else { L::t("set.noFonts") };
                menu = menu.child(center(width / 2., 46. + viewport / 2., width - 24., message, 13., SUB));
            } else {
                let list = uniform_list("settings-fonts", choices.len(), cx.processor(
                    move |_, range: std::ops::Range<usize>, _, cx| {
                        range.map(|i| {
                            let (code, name) = &choices[i];
                            let sel = selected == Some(i);
                            let color = if sel { TEAL } else { INK };
                            let row = div().relative().w_full().h(px(32.)).shape(Part::Chip, 7.);
                            let mut row = if sel {
                                row.bg(rgb(TINT)).child(icon(14., 16., "\u{e73e}", 11., TEAL))
                            } else { row.hover(|s| s.bg(rgb(BG))) };
                            let label_w = if code.is_empty() { width - 56. } else { width - 104. };
                            row = row.child(txt(28., 16., label_w, name.clone(), 12., color));
                            if !code.is_empty() {
                                row = row.child(at(width - 72., 1., 44., 30.).flex()
                                    .justify_center().items_center().overflow_hidden()
                                    .child(label("Aa", 15., if sel { TEAL } else { SUB }).font_family(code.clone())));
                            }
                            let family = code.clone();
                            press(row, 1_900_000 + i, cx, move |s, _, _| {
                                s.prefs.general.ui_font = Some(family.clone());
                                s.language_open = None;
                            }).aria_label(name.clone())
                        }).collect::<Vec<_>>()
                    }
                )).track_scroll(&self.prefs.general.font_scroll).size_full();
                menu = menu.child(at(6., 46., width - 22., viewport).child(list));
            }
            let thumb = (viewport * viewport / extent.max(viewport)).max(26.);
            let bar = self.scrollbar_for(x + width - 9., 5., y + 47., viewport, thumb,
                Some((scroll, extent - viewport)), cx);
            return d.child(scrim).child(menu).child(bar);
        }
        let choices = locales;
        let selected = choices.iter().position(|(c, _)| c == current).unwrap_or(0);
        let mut menu = panel(520. - width, y, width, h, 6., CARD)
            .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
            .occlude()
            .id(("settings-menu", which as usize))
            .overflow_y_scroll();
        for (i, (code, name)) in choices.into_iter().enumerate() {
            let sel = i == selected;
            let mut row = at(4., 4. + i as f32 * 28., width - 8., 28.).shape(Part::Chip, 5.);
            if sel {
                row = row.bg(rgb(TINT));
            } else {
                row = row.hover(|s| s.bg(rgb(TINT)));
            }
            let id = 94600 + which as usize * 100 + i;
            let entry = press(row, id, cx, move |s, _, _| {
                if which == 0 {
                    s.language = code.clone();
                } else {
                    s.sort_language = code.clone();
                }
                s.language_open = None;
            });
            let text = txt(8., 14., width - 24., name, 12., if sel { TEAL } else { INK });
            let text = if sel { strong(text) } else { text };
            menu = menu.child(entry.child(text));
        }
        d.child(scrim).child(menu)
    }
}

// Render under the caller's stable control id. Each switch can reverse
// direction in place without keeping a timer alive after the thumb settles.
#[derive(IntoElement)]
struct Thumb { on:bool, still:bool }
impl RenderOnce for Thumb {
    fn render(self,w:&mut Window,cx:&mut App)->impl IntoElement{
        let t=motion::slide(w,cx,"switch-position",if self.on{1.}else{0.},self.still);
        // The switch keeps its travel time; only the knob is larger.
        if skin::soft() && parts::get(Part::Thumb).is_none() {
            return at(1.+18.*t,1.,16.,16.).rounded_full().bg(gpui::white()).shadow(lift());
        }
        at(3.+17.*t,3.,12.,12.).shape(Part::Thumb,parts::ROUND)
            .bg(rgb(if self.on{ON_ACCENT}else{SUB}))
    }
}
pub(super) fn toggle(x:f32,y:f32,on:bool,still:bool)->Div{
    let edge=if skin::soft() {skin::OFF} else {EDGE};
    slab(x,y,38.,20.,if on{TEAL}else{skin::OFF})
        .border_color(rgb(if on{TEAL}else{edge}))
        .shape(Part::Toggle,10.)
        .child(Thumb{on,still})
}

#[cfg(test)]
mod history_tests {
    use super::{
        HISTORY_OVERSCAN, HISTORY_ROW_STRIDE, HISTORY_ROW_TOP, HISTORY_VIEWPORT_HEIGHT,
        TransferRecord, existing_items, history_actions, history_content_height, history_row_y,
        history_visible_range,
    };

    #[::core::prelude::v1::test]
    fn failed_sent_record_can_retry_but_not_copy() {
        assert_eq!(history_actions(true, true, true), (false, true));
        assert_eq!(history_actions(false, true, true), (false, false));
        assert_eq!(history_actions(true, false, false), (false, false));
        assert_eq!(history_actions(false, false, true), (true, false));
    }

    #[::core::prelude::v1::test]
    fn retry_preserves_order_and_directories_after_missing_first_path() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("a.txt");
        std::fs::write(&a, b"test").unwrap();
        let mut record = TransferRecord::default();
        record.paths = vec![
            root.path().join("gone").display().to_string(),
            a.display().to_string(),
            root.path().display().to_string(),
        ];
        assert_eq!(existing_items(&record), record.paths[1..]);
        record.url = "https://example.org/".to_owned();
        assert_eq!(existing_items(&record), vec![record.url.clone()]);
    }

    // Approximate number of rows visible in one 476 px page (476 / 64 = 7.4375).
    const ONE_PAGE_ROWS: usize = 8;

    #[::core::prelude::v1::test]
    fn visible_range_at_top_of_long_list() {
        // 8 intersecting rows plus 2 overscan rows on the leading edge.
        assert_eq!(
            history_visible_range(0., 100),
            (0, ONE_PAGE_ROWS + HISTORY_OVERSCAN)
        );
        // Any sub-pixel offset still starts at row 0.
        assert_eq!(
            history_visible_range(0.5, 100),
            (0, ONE_PAGE_ROWS + HISTORY_OVERSCAN)
        );
        // Just before the first row boundary the ninth row starts intersecting
        // the viewport, so it (plus overscan) is included.
        assert_eq!(
            history_visible_range(HISTORY_ROW_STRIDE - 0.5, 100),
            (0, ONE_PAGE_ROWS + HISTORY_OVERSCAN + 1)
        );
    }

    #[::core::prelude::v1::test]
    fn visible_range_mid_scroll_adds_overscan_on_both_edges() {
        // Ten whole rows scrolled past the top: first visible = 10, last = 18.
        let offset = HISTORY_ROW_STRIDE * 10.;
        assert_eq!(history_visible_range(offset, 100), (8, 20));
        // Exact stride boundary: rows 10 through 17 intersect [640, 1116).
        assert_eq!(history_visible_range(640., 100), (8, 20));
        // Just before a boundary still keeps the previous row in range.
        assert_eq!(history_visible_range(639., 100), (7, 20));
    }

    #[::core::prelude::v1::test]
    fn visible_range_bottom_clamps_to_count() {
        let count = 50usize;
        let content_h = history_content_height(count);
        // Max scroll offset for this list (476 px viewport).
        let max_offset = content_h - HISTORY_VIEWPORT_HEIGHT;
        let (start, end) = history_visible_range(max_offset, count);
        assert_eq!(end, count);
        assert!(start < end);
        // The final row is inside the built range.
        assert!(start <= count - 1);
        // The thumb formula needs a positive overflow for this list.
        assert!(max_offset > 0.);
        // At the very bottom the leading overscan is still applied.
        assert_eq!((start, end), (40, 50));
    }

    #[::core::prelude::v1::test]
    fn visible_range_beyond_end_clamps_to_bottom_window() {
        let max_offset = history_content_height(50) - HISTORY_VIEWPORT_HEIGHT;
        let bottom = history_visible_range(max_offset, 50);
        assert_eq!(bottom, (40, 50));
        for offset in [
            max_offset + 1.,
            max_offset + HISTORY_VIEWPORT_HEIGHT,
            history_content_height(50),
            1_000_000.,
            f32::MAX,
            f32::INFINITY,
        ] {
            assert_eq!(history_visible_range(offset, 50), bottom, "offset={offset}");
        }
    }

    #[::core::prelude::v1::test]
    fn visible_range_empty_list_is_always_empty() {
        for offset in [0., 1., 640., 100_000., -50., f32::INFINITY, f32::NAN] {
            assert_eq!(history_visible_range(offset, 0), (0, 0));
        }
    }

    #[::core::prelude::v1::test]
    fn visible_range_count_smaller_than_one_page_includes_everything() {
        for count in 1..ONE_PAGE_ROWS {
            assert_eq!(history_visible_range(0., count), (0, count));
            // Scrolled slightly: no row can leave the overscan window.
            assert_eq!(history_visible_range(100., count), (0, count));
        }
        // Exactly one page of rows.
        assert_eq!(history_visible_range(0., ONE_PAGE_ROWS), (0, ONE_PAGE_ROWS));
        // A short list has no scrollable offset: any offset shows every row.
        assert_eq!(history_visible_range(10_000., 5), (0, 5));
        assert_eq!(history_visible_range(f32::INFINITY, 5), (0, 5));
    }

    #[::core::prelude::v1::test]
    fn visible_range_negative_offset_is_treated_as_top() {
        assert_eq!(history_visible_range(-1., 100), (0, 10));
        assert_eq!(history_visible_range(-100_000., 100), (0, 10));
        assert_eq!(history_visible_range(-0.0, 100), (0, 10));
        // NaN is treated as the top, never as a huge index.
        assert_eq!(history_visible_range(f32::NAN, 100), (0, 10));
    }

    #[::core::prelude::v1::test]
    fn visible_range_indexes_are_contiguous_unique_and_cover_visible_rows() {
        let count = 100usize;
        let max_offset = (history_content_height(count) - HISTORY_VIEWPORT_HEIGHT).max(0.);
        let mut offset = 0.;
        while offset <= max_offset + HISTORY_ROW_STRIDE {
            let (start, end) = history_visible_range(offset, count);
            // Contiguous and non-overlapping sequence when enumerated.
            let indexes: Vec<usize> = (start..end).collect();
            assert!(indexes.windows(2).all(|w| w[1] == w[0] + 1));
            // Every row intersecting the viewport must be present.
            if offset <= max_offset {
                let vis_first = (offset / HISTORY_ROW_STRIDE).floor() as usize;
                let vis_last = ((offset + HISTORY_VIEWPORT_HEIGHT) / HISTORY_ROW_STRIDE)
                    .ceil() as usize;
                let vis_last = vis_last.min(count);
                assert!(start <= vis_first, "offset={offset} start={start} vis={vis_first}");
                assert!(end >= vis_last, "offset={offset} end={end} vis={vis_last}");
                // And at most `overscan` extra rows are built on each side.
                assert!(start >= vis_first.saturating_sub(HISTORY_OVERSCAN));
                assert!(end <= vis_last.saturating_add(HISTORY_OVERSCAN).min(count));
            }
            offset += 7.;
        }
    }

    #[::core::prelude::v1::test]
    fn visible_range_is_monotonic_and_always_clamped() {
        for count in [0usize, 1, 2, 7, 8, 9, 10, 11, 50, 1000] {
            let mut prev = (0usize, 0usize);
            let mut offset = -128.;
            while offset < 200_000. {
                let (start, end) = history_visible_range(offset, count);
                assert!(start <= end, "count={count} offset={offset} -> ({start}, {end})");
                assert!(end <= count, "count={count} offset={offset} -> ({start}, {end})");
                if count > 0 {
                    // A non-empty list always builds at least one row, and the
                    // bottom window always reaches the final row.
                    assert!(start < end, "count={count} offset={offset} -> ({start}, {end})");
                    let max_offset = (history_content_height(count) - HISTORY_VIEWPORT_HEIGHT).max(0.);
                    if offset >= max_offset {
                        assert_eq!(end, count);
                    }
                }
                assert!(start >= prev.0 && end >= prev.1);
                offset += 13.;
                prev = (start, end);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn row_y_uses_top_padding_and_stride() {
        assert_eq!(history_row_y(0), HISTORY_ROW_TOP);
        assert_eq!(history_row_y(1), HISTORY_ROW_TOP + HISTORY_ROW_STRIDE);
        assert_eq!(history_row_y(10), 652.);
        for i in 0..100usize {
            // Each row sits exactly one stride below its predecessor.
            assert_eq!(history_row_y(i + 1) - history_row_y(i), HISTORY_ROW_STRIDE);
        }
        // Rows never move when virtualization is introduced: absolute y.
        assert_eq!(history_row_y(0), 12.);
        assert_eq!(history_row_y(7), 460.);
        // The last row (56 px tall) must end inside the content height.
        for count in 1..80usize {
            let last_bottom = history_row_y(count - 1) + 56.;
            assert!(last_bottom <= history_content_height(count));
        }
    }

    #[::core::prelude::v1::test]
    fn content_height_matches_legacy_formula() {
        assert_eq!(history_content_height(0), 20.);
        assert_eq!(history_content_height(1), 84.);
        assert_eq!(history_content_height(7), 468.);
        assert_eq!(history_content_height(8), 532.);
        assert_eq!(history_content_height(10), 660.);
        assert_eq!(history_content_height(100), 6420.);
        // Overflow for one page of rows: the final row is still reachable.
        assert_eq!(
            history_content_height(ONE_PAGE_ROWS) - HISTORY_VIEWPORT_HEIGHT,
            56.
        );
    }
}

#[cfg(test)]
mod thumb_tests {
    use super::ThumbDrag;
    #[::core::prelude::v1::test]
    fn dragging_scroll_thumb_respects_grab_point_and_clamps_to_track() {
        let drag = ThumbDrag { origin: 105., travel: 300. };
        assert_eq!(drag.offset(0., 900.), 0.);
        assert_eq!(drag.offset(105., 900.), 0.);
        assert_eq!(drag.offset(255., 900.), 450.);
        assert_eq!(drag.offset(600., 900.), 900.);
    }
}
