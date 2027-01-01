// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::l10n::L;
use windrop_win_shell::hotkey::{DEFAULT_HOTKEY, format_display, try_parse_combo};
use serde_json::{Value, json};

#[derive(Default, Clone)]
pub struct General {
    pub targets: targets::Targets,
    pub focus: Option<FocusHandle>,
    startup: Option<bool>,
    quit_on_home_close: Option<bool>,
    hotkey: Option<bool>,
    keys: Option<String>,
    pub recording: bool,
    // None: untouched; Some(None): restore the theme's own geometry.
    pub radius: Option<Option<u8>>,
    pub dragging_radius: Option<f32>,
    pub ui_font: Option<String>,
    pub font_search: Option<Entity<input::Edit>>,
    pub font_scroll: UniformListScrollHandle,
    pub scanning_fonts: bool,
    font_query: String,
    pub font_rows: std::rc::Rc<Vec<(String, String)>>,
}

fn combo(key: &str, m: Modifiers) -> Option<String> {
    let mut parts = Vec::new();
    for (flag, label) in [
        (m.control, "Ctrl"),
        (m.alt, "Alt"),
        (m.shift, "Shift"),
        (m.platform, "Win"),
    ] {
        if flag {
            parts.push(label)
        }
    }
    if parts.is_empty() {
        return None;
    }
    let k = match key {
        "escape" => return None,
        "." => "OemPeriod".into(),
        "," => "OemComma".into(),
        "-" => "OemMinus".into(),
        "=" | "+" => "OemPlus".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => format!("D{key}"),
        _ => {
            let mut text = key.to_string();
            text.get_mut(..1)?.make_ascii_uppercase();
            text
        }
    };
    parts.push(&k);
    let combo = parts.join("+");
    try_parse_combo(&combo).map(|_| combo)
}
impl General {
    pub fn patch(&self, s: &live::Snapshot, p: &mut Value) {
        self.targets.patch(&s.default_devices, p);
        if let Some(name) = &self.ui_font && name != &s.ui_font {
            p["UiFont"] = json!(name);
        }
        if let Some(v) = self.startup.filter(|v| *v != s.startup) {
            p["StartWithWindows"] = json!(v);
        }
        if let Some(v) = self.quit_on_home_close.filter(|v| *v != s.quit_on_home_close) {
            p["QuitOnHomeClose"] = json!(v);
        }
        if let Some(v) = self.hotkey.filter(|v| *v != s.global_hotkey) {
            p["Hotkey"] = json!(v);
        }
        if let Some(v) = self.keys.as_ref().filter(|v| *v != &s.hotkey_keys) {
            p["HotkeyKeys"] = json!(v);
        }
    }
}

impl Ui {
    fn language_button(&self, y: f32, which: u8, cx: &mut Context<Self>) -> Stateful<Div> {
        let code = if which == 0 {
            &self.language
        } else {
            &self.sort_language
        };
        click(
            panel(
                360.,
                y,
                160.,
                32.,
                6.,
                if self.language_open == Some(which) {
                    TINT
                } else {
                    skin::DIALOG
                },
            )
            .child(txt(12., 16., 120., pages::language_label(code), 12., INK))
            .child(icon(144., 16., "\u{e70d}", 9., SUB)),
            960 + which as usize,
            cx,
            move |s, _, _| s.language_open = Some(which),
        )
    }
    fn update_radius(&mut self, x: f32, origin: f32, cx: &mut Context<Self>) {
        let value = (logical_x(x - origin, 160.) / 8.).round().clamp(0., 20.) as u8;
        self.prefs.general.radius = Some(Some(value));
        cx.notify();
    }
    pub(super) fn radius_capture(&self, root: Div, cx: &mut Context<Self>) -> Div {
        let Some(origin) = self.prefs.general.dragging_radius else {
            return root;
        };
        let release = |s: &mut Ui, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Ui>| {
            s.prefs.general.dragging_radius = None;
            cx.stop_propagation();
            cx.notify();
        };
        root.child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_move(cx.listener(move |s, e: &MouseMoveEvent, _, cx| {
                    if e.dragging() {
                        s.update_radius(e.position.x.into(), origin, cx)
                    } else {
                        s.prefs.general.dragging_radius = None;
                        cx.notify()
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(release))
                .on_mouse_up_out(MouseButton::Left, cx.listener(release)),
        )
    }
    pub(super) fn general_page(&self, cx: &mut Context<Self>) -> (Div, [f32; 3]) {
        use forms::{END, GAP, Group};
        let mut root = div().relative().w_full();
        let mut top = 16.;
        if windrop_win_platform::uac::is_elevated() {
            let note = thai::wrap(cx, L::t("set.adminDrag"), 456., 12.);
            let admin = forms::height(cx, &note, 456.).max(18.) + 24.;
            root = root
                .child(forms::surface(top, admin))
                .child(icon(40., top + 20., "\u{e7ba}", 16., 0xd08010))
                .child(forms::note(
                    60.,
                    top + 12.,
                    456.,
                    admin - 20.,
                    note,
                ));
            top += admin + GAP;
        }
        let mut name = Group::new();
        let note = thai::wrap(cx, L::t("set.nameHint"), 488., 12.);
        let h = forms::height(cx, &note, 488.);
        name.append(
            88. + h,
            div()
                .child(strong(txt(32., 24., 488., L::t("set.name"), 13., INK)))
                .child(forms::note(32., 36., 488., h, note))
                .child(self.field(32., 44. + h, 488., 32., pages::field_hint("set.name"), cx)),
        );
        root = name.place(root, &mut top);
        root = self.connection_card(cx).place(root, &mut top);

        let mut files = Group::new();
        let change = L::t("main.change");
        let w =
            forms::grid(pages::measure_text(cx, &change, 12., FontWeight::NORMAL) + 24.).max(80.);
        let open=L::t("main.openFolder");
        let open_w=forms::grid(pages::measure_text(cx,&open,12.,FontWeight::NORMAL)+24.).max(80.);
        let open_x=END-w-8.-open_w;
        files.append(
            68.,
            div()
                .child(strong(txt(
                    32.,
                    24.,
                    open_x - 44.,
                    L::t("set.folder"),
                    13.,
                    INK,
                )))
                .child(txt(32., 45., open_x-44., self.folder.clone(), 12., SUB)
                    .id("receive-path").tooltip({
                        let path=self.folder.clone();
                        move |_,cx|cx.new(|_|plugin_views::BarTip(path.clone())).into()
                    }))
                .child(click(button(open_x,18.,open_w,32.,open,false),93950,cx,|s,_,cx|{
                    if !s.demo && std::path::Path::new(&s.folder).is_dir() {
                        cx.open_with_system(s.folder.as_ref())
                    }
                }))
                .child(click(
                    button(END - w, 18., w, 32., change, false),
                    931,
                    cx,
                    |s, w, cx| {
                        let dialog = rfd::AsyncFileDialog::new().set_directory(&s.folder);
                        pick_path(w, cx, dialog, true, |s, path, _| {
                            s.folder = path.to_string_lossy().into_owned()
                        });
                    },
                )),
        );
        let y = files.row(cx, L::t("set.sortReceivedFiles"), String::new(), 40., false);
        files.child(accessibility::toggle(click(
            pages::toggle(482., y - 10., self.sort, self.still),
            50,
            cx,
            |s, _, _| {
                s.sort = !s.sort;
                s.language_open = None;
            },
        ), L::t("set.sortReceivedFiles"), self.sort));
        let mut sort_anchor = 0.;
        if self.sort {
            let cy = files.row(
                cx,
                L::t("set.sortFolderLanguage"),
                String::new(),
                160.,
                true,
            );
            files.child(self.language_button(cy - 16., 1, cx));
            sort_anchor = top + cy - 16.;
        }
        root = files.place(root, &mut top);

        let mut look = Group::new();
        let cy = look.row(cx, L::t("set.language"), String::new(), 160., false);
        let lang_anchor = top + cy - 16.;
        look.child(self.language_button(cy - 16., 0, cx));
        let cy = look.row(cx, L::t("set.uiFont"), String::new(), 264., false);
        let font_anchor = top + cy - 16.;
        let saved = self.prefs.general.ui_font.as_deref().unwrap_or(&self.state.ui_font);
        look.child(click(
            panel(256., cy - 16., 264., 32., 6.,
                if self.language_open == Some(2) { TINT } else { skin::DIALOG })
                .child(txt(12., 16., 226., fonts::label(saved), 12., INK))
                .child(icon(248., 16., "\u{e70d}", 9., SUB)),
            94518, cx, |s, win, cx| {
                let search = input::Edit::named(cx, String::new(), false, L::t("set.searchFonts"));
                search.update(cx, |e, cx| {
                    e.hint = Some(pages::field_hint("set.searchFonts"));
                    e.search_header = true;
                    if let Some(focus) = &e.focus { win.focus(focus, cx); }
                    e.limit = Some(128);
                });
                cx.observe(&search, |s, field, cx| {
                    let prefs = &mut s.prefs.general;
                    if prefs.font_search.as_ref() != Some(&field) || prefs.scanning_fonts { return; }
                    // Focus and caret changes also notify. Keep the user's
                    // scroll position unless the filter actually changed.
                    let query = field.read(cx).text.trim().to_lowercase();
                    if prefs.font_query == query { return; }
                    prefs.font_rows = std::rc::Rc::new(fonts::choices(&query));
                    prefs.font_query = query;
                    prefs.font_scroll.0.borrow().base_handle.set_offset(point(px(0.), px(0.)));
                    cx.notify();
                }).detach();
                let prefs = &mut s.prefs.general;
                prefs.font_scroll = UniformListScrollHandle::default();
                prefs.font_search = Some(search.clone());
                prefs.font_rows = Default::default();
                prefs.scanning_fonts = true;
                s.language_open = Some(2);
                let scan = cx.background_executor().spawn(async { fonts::scan() });
                cx.spawn(async move |weak, cx| {
                    let catalog = scan.await;
                    let _ = weak.update(cx, |s, cx| {
                        let prefs = &mut s.prefs.general;
                        if s.language_open != Some(2) || prefs.font_search.as_ref() != Some(&search) {
                            return;
                        }
                        fonts::refresh(catalog);
                        prefs.scanning_fonts = false;
                        if fonts::activate(&s.state.ui_font) { cx.refresh_windows(); }
                        let current = prefs.ui_font.as_ref().unwrap_or(&s.state.ui_font);
                        prefs.font_query = search.read(cx).text.trim().to_lowercase();
                        prefs.font_rows = std::rc::Rc::new(fonts::choices(&prefs.font_query));
                        if prefs.font_query.is_empty()
                            && let Some(i) = prefs.font_rows.iter().position(|(name,_)| name == current)
                        {
                            prefs.font_scroll.scroll_to_item(i, ScrollStrategy::Center);
                        }
                        cx.notify();
                    });
                }).detach();
            },
        ));
        if !self.state.themes.is_empty() {
            let (control, h) = self.theme_controls(cx);
            look.append(h, control);
        }
        let cy = look.row(cx, L::t("set.cardRadius"), String::new(), 314., false);
        let radius = self.prefs.general.radius.unwrap_or(self.state.card_radius);
        let value = radius.map(f32::from).unwrap_or_else(skin::default_radius);
        let length = value.min(20.) * 8.;
        let start = std::rc::Rc::new(std::cell::Cell::new(0f32));
        let origin = start.clone();
        look.child(
            at(200., cy - 16., 180., 32.)
                .cursor_pointer()
                .child(
                    canvas(
                        move |b, _, _| start.set(f32::from(b.origin.x) + 10.),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .size_full(),
                )
                .child(at(10., 14., 160., 4.).shape(Part::Progress, parts::ROUND).bg(rgb(EDGE)))
                .child(at(10., 14., length, 4.).shape(Part::Progress, parts::ROUND).bg(rgb(TEAL)))
                .child(
                    radar::disc(10. + length, 16., 9., CARD)
                        .border_1()
                        .border_color(rgb(EDGE))
                        .when(skin::soft(), |d| d.bg(gpui::white()).shadow(lift())),
                )
                .when(!skin::soft(), |d| d.child(radar::disc(10. + length, 16., 5., TEAL)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |s, e: &MouseDownEvent, _, cx| {
                        #[cfg(windows)]
                        touch::claim_drag();
                        s.prefs.general.dragging_radius = Some(origin.get());
                        s.update_radius(e.position.x.into(), origin.get(), cx);
                        cx.stop_propagation()
                    }),
                ),
        );
        look.child(numeric(center(
            402.,
            cy,
            52.,
            format!("{value:.0} px"),
            12.,
            SUB,
        )));
        look.child(click(
            button(430., cy - 15., 90., 30., L::t("set.resetRadius"), false),
            94517,
            cx,
            |s, _, _| s.prefs.general.radius = Some(None),
        ));
        for (group, keys, chosen, title, hint) in [
            (
                0,
                &[
                    "set.hubIcon.auto",
                    "set.hubIcon.desktop",
                    "set.hubIcon.laptop",
                ][..],
                self.hub,
                "set.hubIcon",
                String::new(),
            ),
            (
                1,
                &["set.trayIcon.colour", "set.trayIcon.mono"][..],
                self.tray,
                "set.trayIcon",
                L::t("set.trayIconHint"),
            ),
        ] {
            let values: Vec<_> = keys.iter().map(|key| L::t(key)).collect();
            let widths: Vec<_> = values
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let inset = if group == 0 && i > 0 { 36. } else { 20. };
                    forms::grid(pages::measure_text(cx, t, 12., FontWeight::SEMIBOLD) + inset)
                        .clamp(56., 112.)
                })
                .collect();
            let width = widths.iter().sum::<f32>() + 8.;
            let mid = look.row(cx, L::t(title), hint, width, false);
            let mut start = END - width + 4.;
            look.child(track(END - width, mid - 16., width, 32.));
            for (i, (value, width)) in values.into_iter().zip(widths).enumerate() {
                let active = i == chosen;
                let c = if active { skin::PICKED } else { SUB };
                let item = at(start, mid - 12., width, 24.)
                    .shape(Part::Chip, 5.)
                    .when(active, |d| strong(raised(d)))
                    .child(if group == 0 && i > 0 {
                        div()
                            .child(icon(
                                15.,
                                12.,
                                if i == 1 { "\u{e7f4}" } else { "\u{e7f8}" },
                                13.,
                                c,
                            ))
                            .child(txt(26., 12., width - 28., value, 12., c))
                    } else {
                        center(width / 2., 12., width, value, 12., c)
                    });
                look.child(click(item, 80 + group * 3 + i, cx, move |s, _, _| {
                    if group == 0 { s.hub = i } else { s.tray = i }
                }));
                start += width;
            }
        }
        root = look.place(root, &mut top);

        root = self.launch_controls(root, &mut top, cx);

        let show_float = self.demo || self.state.available.contains(&"dragfloat");
        if show_float {
            let mut float = Group::new();
            let mid = float.row(
                cx,
                L::t("set.dragFloat"),
                L::t("set.dragFloatHint"),
                40.,
                false,
            );
            float.child(self.switch(13, mid - 10., cx));
            if self.options.get(13) == Some(&true) {
                let edge = self.float_choice.unwrap_or(&self.state.float_dock);
                let mid = float.row(
                    cx,
                    L::t("set.dragFloatDock"),
                    L::t("set.dragFloatDockHint"),
                    232.,
                    true,
                );
                float.child(track(288., mid - 16., 232., 32.));
                for (i, side) in ["right", "left", "top", "bottom"].into_iter().enumerate() {
                    let active = edge == side || (edge.is_empty() && i == 0);
                    float.child(click(
                        at(292. + i as f32 * 56., mid - 12., 56., 24.)
                            .shape(Part::Chip, 5.)
                            .when(active, |s| strong(raised(s)))
                            .child(center(
                                28.,
                                12.,
                                56.,
                                L::t(&format!("set.dragFloatDock.{side}")),
                                12.,
                                if active { skin::PICKED } else { SUB },
                            )),
                        86500 + i,
                        cx,
                        move |s, _, _| s.float_choice = Some(side),
                    ));
                }
            }
            root = float.place(root, &mut top);
        }
        if self.state.finder_installed {
            let mut finder = Group::new();
            let mid = finder.row(
                cx,
                L::t("set.finderLook"),
                L::t("set.finderLookHint"),
                40.,
                false,
            );
            finder.child(accessibility::toggle(click(
                pages::toggle(482., mid - 10., self.finder_look, self.still),
                87,
                cx,
                |s, _, _| s.finder_look = !s.finder_look,
            ), L::t("set.finderLook"), self.finder_look));
            root = finder.place(root, &mut top);
        }
        (self.target_card(root, top, cx), [lang_anchor, sort_anchor, font_anchor])
    }
    fn launch_controls(&self, root: Div, top: &mut f32, cx: &mut Context<Self>) -> Div {
        let g = &self.prefs.general;
        let startup = g.startup.unwrap_or(self.state.startup);
        let hotkey = g.hotkey.unwrap_or(self.state.global_hotkey);
        let raw = g.keys.as_ref().unwrap_or(&self.state.hotkey_keys);
        let current = if try_parse_combo(raw).is_some() {
            raw.as_str()
        } else {
            DEFAULT_HOTKEY
        };
        let display = if g.recording {
            L::t("set.hotkeyPress")
        } else {
            format_display(current)
        };
        let hint = if g.recording {
            L::t("set.hotkeyRecordTip")
        } else {
            L::t("set.hotkeyHint")
        };
        let custom = current != DEFAULT_HOTKEY;
        let mut group = forms::Group::new();
        let y = group.row(cx, L::t("set.startup"), String::new(), 40., false);
        group.child(accessibility::toggle(click(
            pages::toggle(482., y - 10., startup, self.still),
            89600,
            cx,
            move |s, _, _| s.prefs.general.startup = Some(!startup),
        ), L::t("set.startup"), startup));
        let quit = g.quit_on_home_close.unwrap_or(self.state.quit_on_home_close);
        let label = L::t("set.quitOnHomeClose");
        let y = group.row(cx, label.clone(), L::t("set.quitOnHomeCloseHint"), 40., false);
        group.child(accessibility::toggle(click(
            pages::toggle(482., y - 10., quit, self.still),
            89605,
            cx,
            move |s, _, _| s.prefs.general.quit_on_home_close = Some(!quit),
        ), label, quit));
        let y = group.row(cx, L::t("set.hotkey"), hint, 40., false);
        group.child(accessibility::toggle(click(
            pages::toggle(482., y - 10., hotkey, self.still),
            89601,
            cx,
            move |s, w, cx| {
                s.prefs.general.hotkey = Some(!hotkey);
                if hotkey {
                    s.prefs.general.recording = false;
                    w.blur(cx);
                }
            },
        ), L::t("set.hotkey"), hotkey));
        if let Some(focus) = g.focus.as_ref().filter(|_| hotkey) {
            let y = group.height;
            group.height += 44.;
            let handle = focus.clone();
            let edit_handle = handle.clone();
            let recorder = panel(56., y, 192., 28., skin::button_radius(), skin::DIALOG)
                .when(g.recording, |d| d.border_color(rgb(TEAL)))
                .child(center(96., 14., 186., display, 12., INK))
                .track_focus(focus)
                .on_mouse_down_out(cx.listener(|s, _, w, cx| {
                    if s.prefs.general.recording {
                        s.prefs.general.recording = false;
                        w.blur(cx);
                        cx.notify();
                    }
                }))
                .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                    let g = &mut s.prefs.general;
                    if !g.recording {
                        return;
                    }
                    cx.stop_propagation();
                    w.prevent_default();
                    if e.keystroke.key == "escape" {
                        // Esc cancels and keeps the previous draft value: only an
                        // accepted chord writes `keys`.
                        g.recording = false;
                        w.blur(cx);
                        cx.notify();
                        return;
                    }
                    let Some(v) = combo(&e.keystroke.key, e.keystroke.modifiers) else {
                        return;
                    };
                    g.keys = Some(v);
                    g.recording = false;
                    w.blur(cx);
                    cx.notify();
                }));
            group.child(click(recorder, 89603, cx, move |s, w, cx| {
                s.prefs.general.recording = true;
                w.focus(&handle,cx);
            }));
            group.child(click(
                panel(256., y, 64., 28., skin::button_radius(), skin::DIALOG)
                    .when(g.recording, |d| d.border_color(rgb(TEAL)))
                    .child(center(
                        32.,
                        14.,
                        56.,
                        L::t(if g.recording { "set.hotkeyActive" } else { "set.hotkeyChange" }),
                        11.,
                        INK,
                    )),
                89604,
                cx,
                move |s, w, cx| {
                    s.prefs.general.recording = true;
                    w.focus(&edit_handle,cx);
                },
            ));
            if custom {
                group.child(click(
                    panel(328., y, 92., 28., skin::button_radius(), skin::DIALOG).child(center(
                        46.,
                        14.,
                        92.,
                        L::t("set.hotkeyReset"),
                        11.,
                        SUB,
                    )),
                    89602,
                    cx,
                    |s, w, cx| {
                        let g = &mut s.prefs.general;
                        g.recording = false;
                        g.keys = Some(DEFAULT_HOTKEY.into());
                        w.blur(cx)
                    },
                ));
            }
        }
        let y = group.row(
            cx,
            L::t("set.showSpeed"),
            L::t("set.showSpeedHint"),
            40.,
            false,
        );
        group.child(self.switch(6, y - 10., cx));
        group.place(root, top)
    }
}

#[cfg(test)]
mod tests {
    use super::{General, Modifiers, combo, json, live};
    #[test]
    fn shortcuts_and_settings_patch() {
        let mut m = Modifiers::default();
        assert!(combo("k", m).is_none());
        m.control = true;
        m.alt = true;
        assert_eq!(combo("k", m).as_deref(), Some("Ctrl+Alt+K"));
        assert_eq!(combo("7", m).as_deref(), Some("Ctrl+Alt+D7"));
        assert_eq!(combo("f8", m).as_deref(), Some("Ctrl+Alt+F8"));
        assert!(combo("escape", m).is_none());
        assert!(combo("shift", m).is_none());
        let state = live::Snapshot {
            hotkey_keys: "Ctrl+Shift+Y".into(),
            ..Default::default()
        };
        let mut g = General::default();
        let mut patch = json!({});
        g.patch(&state, &mut patch);
        assert_eq!(patch, json!({}));
        g.hotkey = Some(true);
        g.startup = Some(true);
        g.quit_on_home_close = Some(true);
        g.patch(&state, &mut patch);
        assert_eq!(patch, json!({"Hotkey":true,"StartWithWindows":true,"QuitOnHomeClose":true}));
    }
}
