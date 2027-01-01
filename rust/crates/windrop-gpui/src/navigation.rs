// SPDX-License-Identifier: GPL-2.0-only
//! One native window. The editor is a separate entity so home, device
//! transfers and uncommitted form fields never overwrite one another.
use super::*;
use windrop_win_shell::chrome::{self, PixelRect};
use std::rc::Rc;

const HOLD_MS: u128 = 400;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HoldPhase { Waiting, Armed, Cancelled }

impl HoldPhase {
    fn advance(self, elapsed_ms: u128, distance: f64) -> Self {
        match self {
            Self::Waiting if distance > 5.0 => Self::Cancelled,
            Self::Waiting if elapsed_ms >= HOLD_MS => Self::Armed,
            _ => self,
        }
    }
}

#[derive(Clone)]
struct RailHold {
    owner: String,
    start: Instant,
    origin: Point<Pixels>,
    phase: HoldPhase,
}

#[derive(Clone)]
struct RailDrag { owner: String, label: String }

impl Render for RailDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        div().bg(rgb(CARD)).text_color(rgb(INK)).rounded_md().shadow_md()
            .px_3().py_1().text_sm().child(self.label.clone())
    }
}

fn rail_file(demo: bool) -> Option<std::path::PathBuf> {
    Some(AppPaths::data_dir().ok()?.join(if demo { "rail-demo-order.json" } else { "plugin-order.json" }))
}

fn rail_key(i: usize, apps: &apps::Registry) -> Option<String> {
    if i == 0 { return None; } // Home stays pinned.
    if i == WIFI + 1 { return Some("builtin:wifi".into()); }
    if let Some((name, _)) = ITEMS.get(i) { return Some(format!("builtin:{name}")); }
    apps.page(i - 1).map(|p| p.owner.clone())
}

fn rail_indices(apps: &apps::Registry, show_mcp: bool, saved: &mut Vec<String>) -> Vec<usize> {
    let mut ids = TABS.into_iter().chain([9]).chain(apps.items().map(|(slot,_)|slot+1))
        .chain([8, WIFI+1]).collect::<Vec<_>>();
    // Migrate a 3.5.9 list of plugin IDs without moving them above built-ins.
    if !saved.iter().any(|key| key.starts_with("builtin:")) {
        let mut old = std::mem::take(saved);
        saved.extend(TABS.into_iter().chain([9]).filter_map(|i|rail_key(i,apps)));
        saved.append(&mut old);
    }
    for i in &ids {
        let Some(k) = rail_key(*i, apps) else { continue };
        if !saved.contains(&k) {
            let at = if *i > HISTORY + 1 {
                saved.iter().position(|id|id=="builtin:set.tab.updates").unwrap_or(saved.len())
            } else { saved.len() };
            saved.insert(at, k);
        }
    }
    ids.retain(|i|show_mcp || *i!=9);
    ids.sort_by_key(|i|rail_key(*i,apps).and_then(|k| saved.iter().position(|s|s==&k)));
    ids.insert(0,0);
    ids
}

// Store owners, not runtime slots. Moving an icon never remounts its page.
fn move_owner(order: &mut Vec<String>, from: &str, to: &str) -> bool {
    let Some(a) = order.iter().position(|o| o == from) else { return false };
    let Some(b) = order.iter().position(|o| o == to) else { return false };
    if a == b { return false; }
    let item = order.remove(a);
    order.insert(b, item);
    true
}

fn rail_button(button: Stateful<Div>, i: usize, apps: &apps::Registry, hold: Option<&RailHold>, cx: &mut Context<Ui>) -> Stateful<Div> {
    let Some(target) = rail_key(i, apps) else { return button };
    let label = if i == WIFI+1 { "Wi-Fi".to_owned() } else if let Some((key,_))=ITEMS.get(i) {
        L::t(key)
    } else { apps.page(i-1).map(|p|p.name.clone()).unwrap_or_default() };
    let drag = RailDrag { owner: target.clone(), label };
    let phase = hold.filter(|h| h.owner == target).map(|h| h.phase);
    let source = target.clone();
    let button = button.on_mouse_down(MouseButton::Left, cx.listener(move |s, e: &MouseDownEvent, _, cx| {
        s.nav.rail_hold = Some(RailHold {
            owner: source.clone(), start: Instant::now(), origin: e.position, phase: HoldPhase::Waiting,
        });
        cx.notify();
    }));
    // Keep the same GPUI element ID and pending press. Register a drag source
    // only after the hold: a quick swipe can never start a drag.
    let button = if phase == Some(HoldPhase::Armed) {
        button.cursor_move().bg(rgb(TINT)).border_2().border_color(rgb(TEAL)).on_drag(drag, |info, _, _, cx| cx.new(|_| info.clone()))
    } else { button };
    button.drag_over::<RailDrag>(|style, _, _, _| style.border_2().border_color(rgb(TEAL)))
        .on_drop(cx.listener(move |s, item: &RailDrag, _, cx| {
            let mounted = |id: &str| id.starts_with("builtin:") || s.state.apps.find(id).is_some();
            if !mounted(&item.owner) || !mounted(&target) { return; }
            let Some(order) = s.nav.plugin_order.as_mut() else { return };
            if !move_owner(order, &item.owner, &target) { return; }
            if !s.frozen && let Some(path) = rail_file(s.demo) {
                let _ = placement::save_panel(&path, &serde_json::json!(order));
            }
            s.nav.hot = None;
            cx.notify();
        }))
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn long_press_does_not_arm_a_swipe() {
    use HoldPhase::*;
    assert_eq!(Waiting.advance(399, 0.), Waiting);
    assert_eq!(Waiting.advance(400, 3.), Armed);
    assert_eq!(Waiting.advance(50, 6.).advance(450, 0.), Cancelled);
    assert_eq!(Armed.advance(501, 80.), Armed);
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn builtin_pages_are_reorderable() {
    let apps = apps::Registry::default();
    let mut saved = Vec::new();
    let initial = rail_indices(&apps,true,&mut saved);
    assert_eq!(&initial[..7], &[0,1,2,3,4,5,7]);
    assert!(move_owner(&mut saved, "builtin:set.tab.plugins", "builtin:set.tab.hardware"));
    assert_eq!(&rail_indices(&apps,false,&mut saved)[..7], &[0,1,2,3,4,7,5]);
    assert!(rail_key(0,&apps).is_none());
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn drag_preserves_identity_and_order() {
    let mut v = vec![String::from("a"), String::from("b"), String::from("c")];
    assert!(move_owner(&mut v, "a", "c"));
    assert_eq!(v, ["b", "c", "a"]);
    assert!(move_owner(&mut v, "a", "b"));
    assert!(!move_owner(&mut v, "b", "b"));
    assert!(!move_owner(&mut v, "gone", "a"));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("order.json");
    placement::save_panel(&path, &serde_json::json!(v)).unwrap();
    let back: Vec<String> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(back, ["a", "b", "c"]);
}

/// Strip slots of the settings pages above the separator.
const TABS: [usize; 6] = [1, 2, 3, 4, 5, 7];
pub const WIFI: usize = 10;
/// Transfer history, opened from the radar. It has no icon of its own in the
/// strip: Home stays highlighted and leads back.
pub const HISTORY: usize = 11;
pub const RAIL: f32 = 48.;
pub const WIDE_RAIL: f32 = 176.;
pub const TOP_RAIL: f32 = 44.;
pub const HOME: f32 = 420. + RAIL;
pub const FULL: f32 = 728.;
const ITEMS: [(&str, &str); 10] = [
    ("nav.home", "\u{e80f}"),
    ("set.tab.general", "\u{e713}"),
    ("set.tab.network", "\u{e774}"),
    ("set.tab.appleid", "\u{e77b}"),
    ("set.tab.mta", "\u{e8ab}"),
    ("set.tab.plugins", "\u{e74c}"),
    // Slot of the removed plugin store. Tab numbers are stored in links and tests.
    ("", ""),
    ("set.tab.hardware", "\u{e7f4}"),
    ("set.tab.updates", "\u{e946}"),
    ("set.tab.mcp", "\u{e945}"),
];
pub fn title(i: usize) -> String {
    ITEMS.get(i+1).map(|v|L::t(v.0)).unwrap_or_default()
}

#[derive(Clone, Default)]
pub struct Nav {
    pub tab: Option<usize>,
    pub hidden: bool,
    pub(super) editor: Option<Entity<Ui>>,
    wireless: Option<Entity<Ui>>,
    pub(super) parent: Option<WeakEntity<Ui>>,
    anchor: Option<PixelRect>,
    last: Option<PixelRect>,
    ticket: Option<Rc<()>>,
    /// Page width without the strip, and the strip width, while only the strip moves.
    strip: Option<(f32, f32)>,
    pub client: Option<f32>,
    pages: Option<Pages>,
    leaving: Option<Entity<Ui>>,
    change: Option<(Instant, f32)>,
    hot: Option<usize>,
    pub bar_h: f32,
    plugin_order: Option<Vec<String>>,
    rail_hold: Option<RailHold>,
}

// Slide two fixed-width pages across the seam. Neither one is ever
// laid out at an intermediate width, even if a transition is reversed.
#[derive(Clone, Copy)]
struct Pages {
    home: f32,
    full: f32,
    right: bool,
}
impl Pages {
    fn progress(self, width: f32) -> f32 {
        ((width - self.home) / (self.full - self.home)).clamp(0., 1.)
    }
    fn positions(self, width: f32, rail: f32, hidden: bool) -> (f32, f32, f32) {
        let t = self.progress(width);
        let home = self.home - if hidden { 0. } else { RAIL };
        let settings = self.full
            - if hidden {
                0.
            } else {
                (self.full - forms::WIDTH).clamp(RAIL, WIDE_RAIL)
            };
        let viewport = width - rail;
        let (x, y) = if self.right {
            let seam = viewport - home * (1. - t);
            (seam, seam - settings)
        } else {
            let seam = viewport - settings * t;
            (seam - home, seam)
        };
        (home, x, y + (settings - forms::WIDTH).max(0.) * 0.5)
    }
}

// Expand away from the closest edge, keeping that edge stationary. Work
// coordinates, including negative monitor origins, are always physical pixels.
fn fit(work: PixelRect, anchor: PixelRect, scale: f32, width: f32) -> PixelRect {
    let pad = placement::tray_gap(scale);
    let w = ((width * scale).round() as i32).min((work.width() - pad * 2).max(1));
    let h = anchor.height().min((work.height() - pad * 2).max(1));
    let preferred = if work.right - anchor.right < anchor.left - work.left {
        anchor.right - w
    } else {
        anchor.left
    };
    let x = preferred.clamp(work.left + pad, (work.right - pad - w).max(work.left + pad));
    let y = anchor
        .top
        .clamp(work.top + pad, (work.bottom - pad - h).max(work.top + pad));
    PixelRect {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
impl Nav {
    pub fn from_settings(&mut self, full: PixelRect, scale: f32, edge: u32, demo: bool) {
        let width = ((placement::panel_size(demo, false, self.hidden).0 * scale).round() as i32)
            .min(full.width());
        let left = if edge == 0 {
            full.left
        } else {
            full.right - width
        };
        self.anchor = Some(PixelRect {
            left,
            right: left + width,
            ..full
        });
        self.last = Some(full);
    }
    // DWM paints acrylic outside a clipped HWND. Animate the real client
    // rectangle and synchronously present each new surface before yielding.
    fn resize(&mut self, w: &Window, wide: bool, demo: bool, still: bool, cx: &mut Context<Ui>) {
        placement::install_main(w, wide, demo, self.hidden);
        let hwnd = placement::handle(w);
        let Some(now) = chrome::client_rect(hwnd) else {
            return;
        };
        if self.last != Some(now) && self.ticket.as_ref().is_none_or(|t| Rc::weak_count(t) == 0) {
            self.anchor = Some(now)
        }
        let anchor = *self.anchor.get_or_insert(now);
        let no_side = self.hidden || skin::layout().rail.is_horizontal();
        let width = placement::panel_size(demo, wide, self.hidden).0;
        // The page stays: only the strip beside it appears or goes away.
        let strip_only = self.tab.is_some() == wide;
        self.strip = strip_only.then(|| {
            if wide {
                let page = placement::panel_size(demo, true, true).0;
                (page, placement::panel_size(demo, true, false).0 - page)
            } else {
                (width - if no_side { 0. } else { RAIL }, RAIL)
            }
        });
        let rect = fit(work_area(now), anchor, w.scale_factor(), width);
        self.last = Some(rect);
        self.leaving = None;
        self.pages = None;
        self.client = None;
        let scale = w.scale_factor();
        if !strip_only && !still && rect != now {
            let resolved = |wide| {
                fit(
                    work_area(now),
                    anchor,
                    scale,
                    placement::panel_size(demo, wide, self.hidden).0,
                )
                .width() as f32
                    / scale
            };
            let (home, full) = (resolved(false), resolved(true));
            if full > home + 1. {
                self.pages = Some(Pages {
                    home,
                    full,
                    // A physical right-edge anchor is the logical start in Arabic.
                    right: (rect.left != now.left && rect.right == now.right) != rtl(),
                });
                if !wide {
                    self.leaving = self.wireless.clone().or_else(|| self.editor.clone());
                }
            }
        }
        let ticket = Rc::new(());
        let cancel = Rc::downgrade(&ticket);
        self.ticket = Some(ticket);
        self.client = Some(now.width() as f32 / scale);
        let timer = cx.background_executor().clone();
        let weak = cx.weak_entity();
        let mut app = cx.to_async();
        cx.foreground_executor()
            .spawn(async move {
                if cancel.upgrade().is_none() {
                    return;
                }
                let backing = now.width().max(rect.width());
                let mut last = now;
                if chrome::client_rect(hwnd) == Some(now) {
                    // Prime the backing surface before exposing new pixels.
                    placement::surface_size(hwnd, backing, now.height());
                    placement::present(hwnd);
                    let start = Instant::now();
                    let duration = if strip_only {
                        0.24
                    } else if wide {
                        0.34
                    } else {
                        0.30
                    };
                    while last != rect {
                        if cancel.upgrade().is_none() {
                            return;
                        }
                        if chrome::client_rect(hwnd) != Some(last) {
                            break;
                        }
                        let t = if still {
                            1.
                        } else {
                            (start.elapsed().as_secs_f32() / duration).min(1.)
                        };
                        let next = interpolate(now, rect, t);
                        if next != last {
                            if weak
                                .update(&mut app, |ui, cx| {
                                    ui.nav.client = Some(next.width() as f32 / scale);
                                    cx.notify()
                                })
                                .is_err()
                            {
                                return;
                            }
                            placement::present(hwnd);
                            if !placement::reveal(hwnd, next) {
                                break;
                            }
                            last = next;
                        }
                        if t >= 1. {
                            break;
                        }
                        timer.timer(std::time::Duration::from_millis(1)).await;
                    }
                }
                if cancel.upgrade().is_none() {
                    return;
                }
                if let Some(actual) = chrome::client_rect(hwnd) {
                    if actual.width() != backing || actual.height() != now.height() {
                        placement::surface_size(hwnd, actual.width(), actual.height());
                    }
                    if weak
                        .update(&mut app, |ui, cx| {
                            ui.nav.client = None;
                            ui.nav.strip = None;
                            ui.nav.pages = None;
                            ui.nav.leaving = None;
                            cx.notify()
                        })
                        .is_ok()
                    {
                        placement::present(hwnd);
                    }
                }
            })
            .detach();
    }
}
fn interpolate(a: PixelRect, b: PixelRect, t: f32) -> PixelRect {
    let k = placement::bezier(t, (0.36, 0., 0.34, 1.));
    let mix = |x: i32, y: i32| x + ((y - x) as f32 * k).round() as i32;
    PixelRect {
        left: mix(a.left, b.left),
        right: mix(a.right, b.right),
        top: mix(a.top, b.top),
        bottom: mix(a.bottom, b.bottom),
    }
}
fn work_area(r: PixelRect) -> PixelRect {
    let mut p = chrome::cursor_position();
    p.x = r.left + r.width() / 2;
    p.y = r.top + r.height() / 2;
    chrome::dock_area_at(p)
}
impl Ui {
    pub(super) fn begin_wireless(&mut self, cx: &mut Context<Self>) {
        let mut pane = self.clone();
        pane.page = Wifi;
        pane.nav = Nav {
            parent: Some(cx.weak_entity()),
            ..Default::default()
        };
        pane.scroll = ScrollHandle::new();
        pane.glide = Default::default();
        pane.thumb_drag = None;
        pane.wlan = Default::default();
        pane.wlan.init(cx);
        self.nav.wireless = Some(cx.new(move |cx| {
            pane.watch(cx);
            pane
        }));
        self.nav.tab = Some(WIFI);
    }
    // Same pane slot as Wi-Fi: a page inside the main window, never a second one.
    pub(super) fn begin_history(&mut self, cx: &mut Context<Self>) {
        let mut pane = self.clone();
        pane.page = History;
        pane.nav = Nav {
            parent: Some(cx.weak_entity()),
            ..Default::default()
        };
        pane.tab = 0;
        pane.scroll = ScrollHandle::new();
        pane.glide = Default::default();
        pane.thumb_drag = None;
        pane.edit.init(cx, String::new());
        self.nav.wireless = Some(cx.new(move |cx| {
            pane.watch(cx);
            pane
        }));
        self.nav.tab = Some(HISTORY);
    }
    pub(super) fn begin_editor(&mut self, i: usize, cx: &mut Context<Self>) {
        preferences::reset_drafts();
        let mut editor = self.clone();
        editor.page = Settings;
        editor.nav = Nav {
            parent: Some(cx.weak_entity()),
            ..Default::default()
        };
        editor.tab = i;
        editor.scroll = ScrollHandle::new();
        editor.glide = Default::default();
        editor.thumb_drag = None;
        editor.prefs = Default::default();
        editor.edit.init(cx, editor.name.clone());
        editor.start = Instant::now();
        self.nav.editor = Some(cx.new(move |cx| {
            editor.profile_init(cx);
            editor.watch(cx);
            editor
        }));
        self.nav.tab = Some(i);
    }
    pub(super) fn preview_saved_geometry(&self, cx: &mut App) {
        if let (Some(parent), Some(font)) = (&self.nav.parent, &self.prefs.general.ui_font) {
            let _ = parent.update(cx, |s, _| s.state.ui_font.clone_from(font));
            if fonts::activate(font) { cx.refresh_windows(); }
        }
        if let (Some(parent), Some(radius)) = (&self.nav.parent, self.prefs.general.radius) {
            let _ = parent.update(cx, |s, _| s.state.card_radius = radius);
        }
    }
    pub(super) fn finish_editor(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(parent) = self.nav.parent.clone() else {
            return;
        };
        w.defer(cx, move |w, cx| {
            let _ = parent.update(cx, |s, cx| {
                s.navigate(None, w, cx);
                s.nav.editor = None;
                cx.notify();
            });
        });
    }
    pub(super) fn flush_editor(&self, cx: &mut App) {
        if let Some(ed) = &self.nav.editor {
            ed.update(cx, |s, cx| s.flush_fields(cx))
        }
    }
    pub(super) fn navigate(&mut self, to: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        if self.nav.tab == to {
            return;
        }
        let old = self.nav.tab;
        if old.is_none() != to.is_none() {
            self.nav.resize(w, to.is_some(), self.demo, self.still, cx)
        }
        self.nav.change = (old.is_some() && to.is_some())
            .then(|| (Instant::now(), if to > old { 1. } else { -1. }));
        self.quick_popup = None;
        self.plugin_peer = None;
        self.thumb_drag = None;
        w.blur(cx);
        if matches!(old, Some(WIFI | HISTORY)) {
            self.nav.wireless = None;
        }
        if to == Some(WIFI) {
            self.flush_editor(cx);
            self.begin_wireless(cx);
        } else if to == Some(HISTORY) {
            self.flush_editor(cx);
            self.begin_history(cx);
        } else if let Some(i) = to {
            if let Some(editor) = &self.nav.editor {
                editor.update(cx, |s, cx| {
                    s.select_tab(i, cx);
                    cx.notify()
                });
            } else {
                self.begin_editor(i, cx)
            }
        } else if let Some(editor) = &self.nav.editor {
            editor.update(cx, |s, cx| {
                s.flush_fields(cx);
                s.prefs.general.recording = false;
                s.prefs.general.dragging_radius = None;
                s.language_open = None;
                s.thumb_drag = None;
            })
        }
        self.nav.tab = to;
        cx.notify()
    }
    pub(super) fn nav_vertical_insets(&self, cx: &App) -> (f32, f32) {
        let layout = skin::layout();
        if !layout.rail.is_horizontal() {
            return layout.vertical_insets(0.);
        }
        let bar_h = if self.page == Main {
            self.nav.bar_h
        } else {
            self.nav
                .parent
                .as_ref()
                .and_then(|p| p.upgrade())
                .map(|p| p.read(cx).nav.bar_h)
                .unwrap_or(TOP_RAIL)
        };
        layout.vertical_insets(bar_h)
    }
    pub(super) fn appearance_button(&self, root: Div, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let header_y = skin::layout().header_y(height);
        // A finger aiming at close must not land here; a mouse needs no gap.
        let right = width - if skin::mac() { 6. } else { 42. + touch::close_gap() };
        let (glyph, key, next) = match self.state.color_mode.as_str() {
            "dark" => ("\u{e708}", "nav.dark", "light"),
            "light" => ("\u{e706}", "nav.light", "system"),
            _ => ("\u{e7f4}", "set.accent.system", "dark"),
        };
        // Keep hover feedback inside this title bar. No deferred tooltip
        // entity can outlive the palette or panel it was hovering over.
        let room = right - 32. - if skin::mac() { 336. } else { 280. };
        let mode = L::t(key);
        let control = at(right - 32., header_y + 5., 32., 30.)
            .group("appearance")
            .when(room > 40., |d| {
                d.child(txt(-room, 15., room - 6., mode, 11., SUB)
                    .justify_end().opacity(0.)
                    .group_hover("appearance", |s| s.opacity(1.)))
            })
            .shape(Part::Chip, 7.)
            .hover(|v| v.bg(rgb(TINT)))
            .child(icon(16., 15., glyph, 14., SUB));
        root.child(
            press(control, 94030, cx, move |s, _, cx| {
                s.quick_popup = None;
                s.plugin_peer = None;
                s.state.color_mode = next.into();
                skin::activate(&s.state);
                if s.live.is_some() {
                    s.dispatch(live::Action::Settings(
                        serde_json::json!({"ColorMode":next}),
                    ));
                }
                cx.refresh_windows();
            }).aria_label(format!("{} · {}",L::t("nav.appearance"),L::t(key))),
        )
    }
    pub(super) fn workspace(
        &mut self,
        mut root: Div,
        width: f32,
        height: f32,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        if self.nav.tab.is_some_and(|i|i>=apps::FIRST&&self.state.apps.page(i).is_none()){self.race_nav=Some(false);}
        if let Some(show)=self.race_nav.take(){
            let me=cx.weak_entity();
            w.defer(cx,move|win,cx|{
                let _=me.update(cx,|s,cx|s.navigate(if show{s.state.apps.find(live::race::WORKER)}else{None},win,cx));
            });
        }
        let layout = skin::layout();
        let header_y = layout.header_y(height);
        let horizontal = layout.rail.is_horizontal();
        let right_rail = layout.rail == skin::RailPosition::Right;
        let wide = self.nav.tab.is_some();
        let menu = at(if skin::mac() { 64. } else { 10. }, header_y + 5., 32., 30.)
            .shape(Part::Chip, 7.)
            .hover(|d| d.bg(rgb(TINT)))
            .child(icon(16., 15., "\u{e700}", 14., SUB));
        root = root.child(press(menu, 94031, cx, |s, w, cx| {
            s.nav.hidden = !s.nav.hidden;
            s.nav.hot = None;
            s.quick_popup = None;
            placement::set_hidden(s.demo, s.nav.hidden);
            if !skin::layout().rail.is_horizontal() {
                s.nav.resize(w, s.nav.tab.is_some(), s.demo, s.still, cx);
            }
        }).aria_label(L::t("set.title")).aria_expanded(!self.nav.hidden));
        let mut visible = motion::glide_to(
            w,
            cx,
            "rail-visibility",
            if self.nav.hidden { 0. } else { 1. },
            self.still,
            0.23,
        );
        // The actual native width is the clock for a rail-only reveal.
        // Growing the window and the rail by exactly the same amount keeps
        // the radar, staged files and history from stretching or rewrapping.
        let mut moving_strip = None;
        if !horizontal
            && let Some((base, strip)) = self.nav.strip
            && self
                .nav
                .ticket
                .as_ref()
                .is_some_and(|ticket| Rc::weak_count(ticket) > 0)
        {
            visible = ((width - base) / strip.max(1.)).clamp(0., 1.);
            moving_strip = Some(strip);
        }
        let show_mcp = self.demo || mcp::installed();
        let demo = self.demo;
        // The press and release of a fast click can both arrive before the
        // next paint. Always listen for release, including outside the rail.
        // Capture before a child consumes mouse-up. GPUI owns the drag payload.
        let release = |s: &mut Ui, e: &MouseUpEvent, _: &mut Window, cx: &mut Context<Ui>| {
            if e.button == MouseButton::Left && s.nav.rail_hold.take().is_some() {
                cx.notify();
            }
        };
        root = root.capture_any_mouse_up(cx.listener(release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(release));
        if let Some(hold) = &mut self.nav.rail_hold {
            if !w.is_window_active() || (!hold.owner.starts_with("builtin:") && self.state.apps.find(&hold.owner).is_none()) {
                self.nav.rail_hold = None;
            } else if hold.phase == HoldPhase::Waiting {
                hold.phase = hold.phase.advance(hold.start.elapsed().as_millis(),
                    (w.mouse_position() - hold.origin).magnitude());
                if hold.phase == HoldPhase::Waiting { w.request_animation_frame(); }
            }
        }
        let frozen = self.frozen;
        let order = self.nav.plugin_order.get_or_insert_with(|| {
            if frozen { return Vec::new(); }
            rail_file(demo).and_then(|p| std::fs::read(p).ok())
                .and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
        });
        let order = rail_indices(&self.state.apps, show_mcp, order);
        let app_tabs: Vec<_> = self.state.apps.items().map(|(i,p)|(i+1,p.name.clone(),p.glyph())).collect();
        let current = self.nav.tab.map_or(0, |i| i + 1);
        let mut offset = 0.;
        if let Some((start, dir)) = self.nav.change {
            let t = (start.elapsed().as_secs_f32() / 0.24).min(1.);
            if t < 1. && !self.still {
                let eased = placement::bezier(t, (0.16, 1., 0.3, 1.));
                offset = dir * 10. * (1. - eased);
                w.request_animation_frame()
            } else {
                self.nav.change = None
            }
        }
        let expansion = self
            .nav
            .pages
            .map_or(if wide { 1. } else { 0. }, |p| p.progress(width));
        let dark = skin::style().dark;
        let mut wash = rgb(PANEL);
        wash.a = if dark { 0.36 } else { 0.46 };
        let radius = skin::card_radius(15.);
        let scale = w.scale_factor();
        let snap = |v: f32| (v * scale).round() / scale;
        let mut ink = rgb(SUB);
        ink.a = if dark { 0.24 } else { 0.27 };
        ink.a *= visible;
        let mut clear = ink;
        clear.a = 0.;
        let mut hint = None;
        let (ws_x, ws_w, rail_for_pages, hide_for_pages) = if horizontal {
            let bar_h = snap(TOP_RAIL * visible);
            self.nav.bar_h = bar_h;
            let bar_y = layout.horizontal_bar_y(height, bar_h);
            let (top_inset, bottom_inset) = layout.vertical_insets(bar_h);
            let mut positions: Vec<(usize, f32)> = Vec::with_capacity(order.len());
            let mut seps = Vec::new();
            let mut cx_pos = 10.;
            for (rank, &i) in order.iter().enumerate() {
                if rank == 1 || rank == 5 || rank + 2 == order.len() {
                    seps.push(cx_pos + 2.);
                    cx_pos += 7.;
                }
                positions.push((i, cx_pos));
                cx_pos += 38.;
            }
            let total_w = (cx_pos + 6.).max(width);
            let active_target = positions
                .iter()
                .find(|(i, _)| *i == current)
                .map_or(10., |(_, x)| *x);
            let ax = motion::glide_to(w, cx, "rail-active-x", active_target, self.still, 0.22);
            let trailing = motion::glide_to(w, cx, "rail-tail-x", active_target, self.still, 0.28);
            let length = (trailing - ax).clamp(-12., 12.);
            let mut bar = div()
                .child(at(ax, 6., 34., 32.).shape(Part::Chip, 9.).bg(rgb(TINT)))
                .child(
                    at(
                        ax + 9. + length.min(0.),
                        35.,
                        16. + length.abs(),
                        3.,
                    )
                    .shape(Part::Progress, parts::ROUND)
                    .bg(rgb(TEAL)),
                );
            for sx in seps {
                bar = bar.child(at(sx, 12., 1., 20.).bg(rgb(EDGE)));
            }
            for (i, item_x) in positions {
                let (label, glyph) = if let Some((_, name, glyph)) = app_tabs.iter().find(|t| t.0 == i) {
                    (name.clone(), *glyph)
                } else if i == WIFI + 1 {
                    (wireless::title(&self.state.wifi).to_owned(), "\u{e701}")
                } else {
                    (L::t(ITEMS[i].0), ITEMS[i].1)
                };
                let sel = i == current;
                let hot = self.nav.hot == Some(i);
                let t = motion::slide(
                    w,
                    cx,
                    ("nav-icon", i),
                    if hot && !sel { 1. } else { 0. },
                    self.still,
                );
                let lift = if self.still { 0. } else { t };
                let mut row = at(item_x, 6., 34., 32.).shape(Part::Chip, 9.).overflow_hidden();
                let covered = (1. - (ax - item_x).abs() / 34.).clamp(0., 1.);
                let hover_a = 0.68 * t * (1. - covered);
                if hover_a > 0.005 {
                    row = row.child(
                        at(0., 0., 34., 32.)
                            .shape(Part::Chip, 9.)
                            .bg(rgb(PANEL))
                            .opacity(hover_a),
                    )
                }
                row = row.child(icon(
                    17.,
                    16. - 1.5 * lift,
                    glyph,
                    15.5 + lift * 1.5,
                    if sel || hot { TEAL } else { SUB },
                ));
                if i == WIFI + 1 && !self.state.wifi["ssid"].as_str().unwrap_or("").is_empty() {
                    row = row.child(radar::disc(24., 22., 3., GREEN))
                }
                if hot && visible >= 0.99 && self.nav.pages.is_none() && t > 0.85 {
                    let size = (pages::measure_text(cx, &label, 12., FontWeight::NORMAL) + 20.)
                        .clamp(44., (width - 16.).clamp(44., 300.));
                    let hx = (item_x + 17. - size * 0.5).clamp(6., (width - size - 6.).max(6.));
                    let hy = if layout.rail == skin::RailPosition::Top {
                        bar_y + bar_h + 5.
                    } else {
                        (bar_y - 33.).max(6.)
                    };
                    hint = Some(
                        panel(hx, hy, size, 28., 7., CARD)
                            .child(txt(9., 14., size - 18., label.clone(), 12., INK))
                            .opacity(((t - 0.85) / 0.15).min(1.)),
                    );
                }
                let suppress_click = self.nav.rail_hold.as_ref().is_some_and(|h|
                    h.phase != HoldPhase::Waiting && rail_key(i, &self.state.apps).as_ref() == Some(&h.owner));
                let button = row
                    .id(("navigation", i))
                    .role(Role::Tab).aria_label(label).aria_selected(sel)
                    .accessibility_id(format!("navigation-{i}"))
                    .on_key_down(cx.listener(|_, e: &KeyDownEvent, w, cx| {
                        let mods = &e.keystroke.modifiers;
                        if mods.alt || mods.control || mods.platform || mods.shift { return; }
                        match e.keystroke.key.as_str() {
                            "up" | "left" => w.focus_prev(cx),
                            "down" | "right" => w.focus_next(cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .focusable().tab_stop(true)
                    .focus_visible(|s| s.border_2().border_color(rgb(TEAL)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if suppress_click { return; }
                        s.navigate(i.checked_sub(1), w, cx);
                        cx.notify()
                    }))
                    .on_hover(cx.listener(move |s, on: &bool, _, cx| {
                        if *on && s.nav.hot != Some(i) {
                            s.nav.hot = Some(i);
                        } else if !*on && s.nav.hot == Some(i) {
                            s.nav.hot = None;
                        } else {
                            return;
                        }
                        cx.notify()
                    }));
                bar = bar.child(rail_button(button, i, &self.state.apps, self.nav.rail_hold.as_ref(), cx));
            }
            let plane_h = (height - top_inset - bottom_inset - 56. * expansion).max(1.);
            let plane = at(0., top_inset, width, plane_h).bg(wash);
            if visible > 0. {
                let offset_y = if layout.rail == skin::RailPosition::Top {
                    bar_h - TOP_RAIL
                } else {
                    0.
                };
                root = root.child(plane.opacity(visible)).child(
                    at(0., bar_y, width, bar_h.max(1.))
                        .opacity(visible)
                        .id("app-rail")
                        .overflow_x_scroll()
                        .child(
                            div()
                                .relative()
                                .w(px(total_w))
                                .h(px(TOP_RAIL))
                                .flex_shrink_0()
                                .child(at(0., offset_y, total_w, TOP_RAIL).child(bar)),
                        ),
                );
                let seam_y = if layout.rail == skin::RailPosition::Top {
                    snap(bar_y + bar_h)
                } else {
                    snap(bar_y)
                };
                let mid = snap(width / 2.);
                for (start, end, from, to) in [(0., mid, clear, ink), (mid, width, ink, clear)] {
                    if end > start {
                        root = root.child(at(start, seam_y, end - start, 1. / scale).bg(
                            linear_gradient(
                                90.,
                                linear_color_stop(from, 0.),
                                linear_color_stop(to, 1.),
                            ),
                        ));
                    }
                }
            }
            (0., width.max(1.), 0., true)
        } else {
            self.nav.bar_h = 0.;
            let rail = if let Some(pages) = self.nav.pages {
                let end = (pages.full - forms::WIDTH).clamp(RAIL, 176.);
                RAIL + (end - RAIL) * pages.progress(width)
            } else if wide {
                moving_strip.unwrap_or((width - forms::WIDTH).clamp(RAIL, WIDE_RAIL))
            } else {
                48.
            };
            let item_w = (rail - 12.).max(36.);
            let reveal = motion::glide_to(
                w,
                cx,
                "rail-labels",
                if wide { 1. } else { 0. },
                self.still,
                0.19,
            );
            let text = ((rail - 80.) / 96.).clamp(0., 1.)
                * if self.nav.pages.is_some() { 1. } else { reveal };
            let (rail_y, rail_span_h) = layout.side_rail_band(height);
            let rows = 9. + (show_mcp as u8 as f32) + app_tabs.len() as f32;
            let rail_height = (rail_span_h + 40.).max(88. + 19. * rows);
            let step = ((rail_span_h - 48.) / rows).clamp(19., 43.);
            let h = (step - 4.).clamp(18., 38.);
            let gap = ((rail_span_h - 8. - rows * step) / 3.).clamp(0., 12.);
            let rank_y = |rank: usize| {
                if rank + 2 >= order.len() {
                    rail_height - 10. - (order.len() - rank) as f32 * step
                } else {
                    50. + step * rank as f32 + if rank >= 5 { 2. * gap } else if rank > 0 { gap } else { 0. }
                }
            };
            let pos = |i: usize| rank_y(order.iter().position(|id|*id==i).unwrap_or(0));
            let y = motion::glide_to(w, cx, "rail-active", pos(current), self.still, 0.22);
            // Keep hit targets fixed while the active marker travels.
            let trailing = motion::glide_to(w, cx, "rail-tail", pos(current), self.still, 0.28);
            let length = (trailing - y).clamp(-12., 12.);
            let pill_x = if right_rail { 4. } else { 8. };
            let accent_x = if right_rail {
                pill_x + item_w - 3.
            } else {
                pill_x
            };
            let mut bar = div()
                .child(at(pill_x, y, item_w, h).shape(Part::Chip, 9.).bg(rgb(TINT)))
                .child(
                    at(
                        accent_x,
                        y + h / 2. - 8. + length.min(0.),
                        3.,
                        16. + length.abs(),
                    )
                    .shape(Part::Progress, parts::ROUND)
                    .bg(rgb(TEAL)),
                );
            if gap >= 6. {
                for i in [1, 5, order.len()-2] {
                    bar = bar.child(
                        at(16., rank_y(i) - gap / 2. - 3., (rail - 32.).max(24.), 1.).bg(rgb(EDGE)),
                    )
                }
            }
            for &i in &order {
                let (label, glyph) =
                    if let Some((_, name, icon)) = app_tabs.iter().find(|t| t.0 == i) {
                        (name.clone(), *icon)
                    } else if i == WIFI + 1 {
                        (wireless::title(&self.state.wifi).to_owned(), "\u{e701}")
                    } else {
                        (L::t(ITEMS[i].0), ITEMS[i].1)
                    };
                let sel = i == current;
                let hot = self.nav.hot == Some(i);
                let t = motion::slide(
                    w,
                    cx,
                    ("nav-icon", i),
                    if hot && !sel { 1. } else { 0. },
                    self.still,
                );
                let lift = if self.still { 0. } else { t };
                let mut row = at(pill_x, pos(i), item_w, h).shape(Part::Chip, 9.).overflow_hidden();
                // Crossfade the hover fill out smoothly as the sliding active pill arrives
                // instead of dropping it on the click frame before the pill gets here.
                let covered = (1. - (y - pos(i)).abs() / h.max(1.)).clamp(0., 1.);
                let hover_a = 0.68 * t * (1. - covered);
                if hover_a > 0.005 {
                    row = row.child(
                        at(0., 0., item_w, h)
                            .shape(Part::Chip, 9.)
                            .bg(rgb(PANEL))
                            .opacity(hover_a),
                    )
                }
                row = row.child(icon(
                    18.,
                    h / 2. - 1.7 * lift,
                    glyph,
                    15.5 + lift * 1.5,
                    if sel || hot { TEAL } else { SUB },
                ));
                if i == WIFI + 1 && !self.state.wifi["ssid"].as_str().unwrap_or("").is_empty() {
                    row = row.child(radar::disc(25., h / 2. + 6., 3., GREEN))
                }
                if text > 0. {
                    let sz = if pages::measure_text(cx, &label, 13., FontWeight::SEMIBOLD) > 110. {
                        12.
                    } else {
                        13.
                    };
                    row = row.child(
                        txt(42., h / 2., rail - 65., label.clone(), sz, INK)
                            .when(sel, strong)
                            .opacity(text),
                    );
                }
                // Paint the hint in this frame, like the appearance control. No
                // deferred tooltip entity or callback can outlive a collapsed rail.
                if hot && text < 0.1 && visible >= 0.99 && self.nav.pages.is_none() && t > 0.85 {
                    let size = (pages::measure_text(cx, &label, 12., FontWeight::NORMAL) + 20.)
                        .clamp(44., (width - rail - 16.).clamp(44., 300.));
                    let hx = if right_rail {
                        (width - rail - 5. - size).max(6.)
                    } else {
                        rail + 5.
                    };
                    let hy = rail_y + (pos(i) - 40.) + (h - 28.) / 2.;
                    hint = Some(
                        panel(hx, hy, size, 28., 7., CARD)
                            .child(txt(9., 14., size - 18., label.clone(), 12., INK))
                            .opacity(((t - 0.85) / 0.15).min(1.)),
                    );
                }
                let suppress_click = self.nav.rail_hold.as_ref().is_some_and(|h|
                    h.phase != HoldPhase::Waiting && rail_key(i, &self.state.apps).as_ref() == Some(&h.owner));
                let button = row
                    .id(("navigation", i))
                    .role(Role::Tab).aria_label(label).aria_selected(sel)
                    .accessibility_id(format!("navigation-{i}"))
                    .on_key_down(cx.listener(|_, e: &KeyDownEvent, w, cx| {
                        let mods = &e.keystroke.modifiers;
                        if mods.alt || mods.control || mods.platform || mods.shift { return; }
                        match e.keystroke.key.as_str() {
                            "up" | "left" => w.focus_prev(cx),
                            "down" | "right" => w.focus_next(cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .focusable().tab_stop(true)
                    .focus_visible(|s| s.border_2().border_color(rgb(TEAL)))
                    .cursor_pointer()
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if suppress_click { return; }
                        s.navigate(i.checked_sub(1), w, cx);
                        cx.notify()
                    }))
                    .on_hover(cx.listener(move |s, on: &bool, _, cx| {
                        if *on && s.nav.hot != Some(i) {
                            s.nav.hot = Some(i);
                        } else if !*on && s.nav.hot == Some(i) {
                            s.nav.hot = None;
                        } else {
                            return;
                        }
                        cx.notify()
                    }));
                bar = bar.child(rail_button(button, i, &self.state.apps, self.nav.rail_hold.as_ref(), cx));
            }
            // No enclosing frame: fade the rail seam out before the title and footer.
            let bottom = rail_y + rail_span_h - 56. * expansion;
            let raw = rail;
            let rail = snap(raw * visible);
            let inset = rail + 4. * visible * expansion;
            let span = (width - inset).max(1.);
            let plane_h = (bottom - rail_y).max(1.);
            let (plane_x, seam_x, rail_x) = if right_rail {
                (-radius - 2., width - inset, width - rail)
            } else {
                (inset, inset, rail - raw)
            };
            let plane = at(plane_x, rail_y, span + radius + 2., plane_h)
                .bg(wash)
                .shape(Part::Plate, radius);
            if visible > 0. {
                root = root.child(plane.opacity(visible)).child(
                    at(rail_x, rail_y, raw + 4., rail_span_h)
                        .opacity(visible)
                        .id("app-rail")
                        .overflow_y_scroll()
                        .child(
                            div()
                                .relative()
                                .w_full()
                                .h(px(rail_height - 40.))
                                .flex_shrink_0()
                                .child(at(0., -40., raw + 4., rail_height).child(bar)),
                        ),
                );
            }
            // Two mirrored gradients meet on a physical pixel boundary at any DPI.
            let mid = snap(rail_y + plane_h / 2.);
            for (start, end, from, to) in [(rail_y, mid, clear, ink), (mid, bottom, ink, clear)] {
                if visible > 0. && end > start {
                    root = root.child(at(snap(seam_x), start, 1. / scale, end - start).bg(
                        linear_gradient(
                            180.,
                            linear_color_stop(from, 0.),
                            linear_color_stop(to, 1.),
                        ),
                    ));
                }
            }
            let ws_x = if right_rail { 0. } else { rail };
            (ws_x, (width - rail).max(1.), rail, self.nav.hidden)
        };
        if let Some(pages) = self.nav.pages
            && let Some(pane) = self
                .nav
                .leaving
                .clone()
                .or_else(|| self.nav.wireless.clone())
                .or_else(|| self.nav.editor.clone())
        {
            let (home, hx, sx) = pages.positions(width, rail_for_pages, hide_for_pages);
            let body = self.main_view(
                at(snap(hx), 0., home.max(420.), height),
                home.max(420.),
                height,
                w,
                cx,
            );
            let (top_inset, bottom_inset) = self.nav_vertical_insets(cx);
            return root.child(
                at(ws_x, 0., ws_w, height)
                    .overflow_hidden()
                    .child(body)
                    .child(at(snap(sx), 0., forms::WIDTH, height).child(pane))
                    .child(at(0., top_inset, ws_w, (height - top_inset - bottom_inset).max(1.)).occlude()),
            );
        }
        let column = if wide {
            forms::WIDTH
        } else {
            ws_w.max(420.)
        };
        let margin = ((ws_w - column) / 2.).max(0.);
        let view = at(margin, offset, column, height).flex_shrink_0();
        let content = if let Some(wifi) = self.nav.wireless.as_ref() {
            view.child(wifi.clone())
        } else if let Some(ed) = self.nav.editor.as_ref().filter(|_| wide) {
            view.child(ed.clone())
        } else {
            self.main_view(view, column, height, w, cx)
        };
        root.child(
            at(ws_x, 0., ws_w, height)
                .id("workspace")
                .overflow_x_scroll()
                .child(content),
        )
        .children(hint)
    }
}

#[cfg(test)]
mod tests {
    use super::fit;
    use windrop_win_shell::chrome::PixelRect;
    #[test]
    fn pages_keep_native_widths_and_share_one_seam() {
        for right in [true, false] {
            let pages = super::Pages {
                home: 468.,
                full: 728.,
                right,
            };
            for i in 0..=260 {
                let width = 468. + i as f32;
                let rail = 48. + 128. * pages.progress(width);
                let (home, x, y) = pages.positions(width, rail, false);
                assert_eq!(home, 420.);
                let (a, b, c) = if right {
                    (y, y + 552. - x, x + home)
                } else {
                    (x, x + home - y, y + 552.)
                };
                assert!(a <= 0.001 && b.abs() < 0.001 && c >= width - rail - 0.001);
            }
        }
    }
    #[test]
    fn anchored_motion_is_continuous_and_reversible() {
        let a = PixelRect {
            left: 1320,
            top: 130,
            right: 1905,
            bottom: 1005,
        };
        let b = PixelRect { left: 995, ..a };
        for (from, to) in [(a, b), (b, a)] {
            let mut prev = from;
            for i in 1..=60 {
                let next = super::interpolate(from, to, i as f32 / 60.);
                assert_eq!(next.right, a.right);
                assert_eq!(next.height(), a.height());
                assert!((next.left - prev.left).abs() < 20);
                assert!((next.left - prev.left) * (to.left - from.left) >= 0);
                prev = next;
            }
            assert_eq!(prev, to);
        }
    }
    #[test]
    fn expand_away_from_both_monitor_edges() {
        for scale in [1., 1.25, 1.5, 2.] {
            let work = PixelRect {
                left: -1920,
                top: -1080,
                right: 0,
                bottom: 0,
            };
            let pad = super::placement::tray_gap(scale);
            for right in [false, true] {
                let mut a = PixelRect {
                    left: work.left + pad,
                    top: -800,
                    right: work.left + pad + 420,
                    bottom: -100,
                };
                if right {
                    a.left = -pad - 420;
                    a.right = -pad;
                }
                for width in [420., 468., 728., 468., 420.] {
                    a = fit(work, a, scale, width);
                    assert_eq!(a.width(), (width * scale).round() as i32);
                    assert_eq!(
                        if right {
                            work.right - a.right
                        } else {
                            a.left - work.left
                        },
                        pad
                    );
                }
            }
        }
    }
    #[test]
    fn expand_inward_clamp_and_restore() {
        for scale in [1., 1.25, 1.5, 2.] {
            for x in [-1920, 0, 1920] {
                let work = PixelRect {
                    left: x,
                    top: -80,
                    right: x + 1600,
                    bottom: 920,
                };
                for left in [x + 18, x + 600, x + 1050] {
                    let a = PixelRect {
                        left,
                        top: 40,
                        right: left + (super::HOME * scale).round() as i32,
                        bottom: 900,
                    };
                    let home = fit(work, a, scale, super::HOME);
                    for width in [super::HOME, super::FULL, super::HOME] {
                        let b = fit(work, home, scale, width);
                        assert!(
                            b.left >= work.left
                                && b.right <= work.right
                                && b.top >= work.top
                                && b.bottom <= work.bottom
                        );
                        assert!(b.left <= home.left);
                        if home.left - work.left < work.right - home.right
                            && home.left + b.width()
                                <= work.right - super::placement::tray_gap(scale)
                        {
                            assert_eq!(b.left, home.left);
                        }
                        if home.right == work.right - super::placement::tray_gap(scale) {
                            assert_eq!(b.right, home.right);
                        }
                    }
                    assert_eq!(fit(work, home, scale, super::HOME), home);
                }
            }
        }
    }
}
