// SPDX-License-Identifier: GPL-2.0-only
// app/client/FinderWindow.xaml — the "完全像 Finder" window (Settings.FinderLook):
// 620x400, resizable down to 520x320, a 36px macOS title bar with three traffic
// lights on the left and the centred title cluster (add files · clear staged ·
// staged count), over the peer grid RadarView.FinderMode paints as the whole
// body — no history row, no file list, no status bar. Dropping files on the
// window stages them (FinderWindow.xaml.cs Window_PreviewDrop) and closing the
// window drops the staged batch (FinderWindow.xaml.cs: Closed => Files.Clear()).
use super::*;

const HEAD: f32 = 36.;
const DOT_CLOSE: u32 = 0xff5f57;
const DOT_MIN: u32 = 0xfebc2e;
const DOT_ZOOM: u32 = 0x28c840;

/// Window entity of the Finder window. The peer body is drawn by the shared
/// radar view (`Ui::nearby`) through a headless `Ui` clone: gpui offers no way
/// to build a `Context<Ui>` outside the entity, so the clone is only ever
/// reached through `Entity::update`.
pub struct Finder {
    ui: Entity<Ui>,
    parent: Ui,
    live: Option<live::Live>,
    _sync: Subscription,
}

/// The title cluster is centred as one run of controls, so its width has to be
/// the shaped width of the title itself (views.css:1422 caps it at 100% - 180px).
fn measure(w: &Window, text: &str, size: f32, weight: FontWeight) -> f32 {
    let mut style = w.text_style();
    style.font_family = ui_face().into();
    style.font_weight = weight;
    let line = w
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[style.to_run(text.len())], None);
    f32::from(line.width)
}

/// Left edge of the centred title cluster. WPF centres the StackPanel holding
/// the title and its buttons; the traffic lights stop it running into the dots.
fn cluster_left(width: f32, cluster: f32) -> f32 {
    ((width - cluster) / 2.).max(70.)
}

/// Opens the Finder window (FinderWindow.xaml.cs:41 opens it from the settings
/// toggle). The caller owns that toggle; this only needs the calling panel so
/// the new window shares its state channel and can open settings back.
pub fn open(parent: &Ui, cx: &mut App) {
    if let Some(existing) = cx
        .windows()
        .iter()
        .filter_map(|h| h.downcast::<Finder>())
        .next()
    {
        let _ = existing.update(cx, |s, w, cx|{
            if parent.links_ui.open(){
                s.ui.update(cx,|ui,cx|{ui.links_ui=parent.links_ui.clone();cx.notify()});
            }
            w.activate_window()
        });
        return;
    }
    let mut state = parent.clone();
    // Per-window state: the clone gets its own scroll handles, animation scene
    // and popups, exactly like `Ui::open_tab` does for a second panel.
    state.page = Page::Send;
    state.prefs = Default::default();
    state.wlan = Default::default();
    state.scroll = ScrollHandle::new();
    state.peers = ScrollHandle::new();
    state.glide = Default::default();
    state.peer_glide = Default::default();
    state.scene = Default::default();
    state.plugin_peer = None;
    state.gaze = Default::default();
    state.quick_popup = None;
    state.mode = 2;
    let owner = parent.clone();
    let (target, scale, _) = placement::target(620., 400., false);
    let bounds = Bounds::new(
        point(
            px(target.left as f32 / scale),
            px(target.top as f32 / scale),
        ),
        size(
            px(target.width() as f32 / scale),
            px(target.height() as f32 / scale),
        ),
    );
    let title = windrop_core::l10n::L::t("send.title");
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            window_min_size: Some(size(px(520.), px(320.))),
            ..Default::default()
        },
        move |win, cx| {
            placement::place(win, target);
            #[cfg(windows)]
            touch::install(placement::handle(win));
            win.set_window_title(&title);
            let ui = cx.new(|cx| {
                state.watch(cx);
                state
            });
            cx.new(|cx| Finder::new(ui, owner, cx))
        },
    ).detach();
}

pub fn is_open(cx: &App) -> bool {
    cx.windows()
        .iter()
        .filter_map(|h| h.downcast::<Finder>())
        .next()
        .is_some()
}

pub fn close(cx: &mut App) {
    if let Some(h) = cx
        .windows()
        .iter()
        .filter_map(|h| h.downcast::<Finder>())
        .next()
    {
        let _ = h.update(cx, |_, w, _| w.remove_window());
    }
}

impl Finder {
    fn new(ui: Entity<Ui>, parent: Ui, cx: &mut Context<Self>) -> Self {
        let live = ui.read(cx).live.clone();
        let sync = cx.observe(
            &ui,
            |_: &mut Finder, _: Entity<Ui>, cx: &mut Context<Finder>| cx.notify(),
        );
        cx.on_release(|s: &mut Finder, _| {
            if let Some(l) = &s.live {
                l.send(live::Action::Clear)
            }
        })
        .detach();
        Finder {
            ui,
            parent,
            live,
            _sync: sync,
        }
    }
    fn dispatch(&self, a: live::Action) {
        if let Some(l) = &self.live {
            l.send(a)
        }
    }
}

impl Render for Finder {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        let size = w.viewport_size();
        let width = f32::from(size.width);
        let height = f32::from(size.height);
        let staged = self.ui.read(cx).state.files.len();
        let count = staged.to_string();
        let title = windrop_core::l10n::L::t("send.title");
        let middle = HEAD / 2.;
        let title_w = measure(w, &title, 13., FontWeight::SEMIBOLD);
        let badge_w = if staged > 0 {
            measure(w, &count, 9., FontWeight::SEMIBOLD).max(6.) + 8.
        } else {
            0.
        };
        let cluster = title_w
            + 4.
            + 20.
            + if staged > 0 {
                2. + 16. + 4. + badge_w
            } else {
                0.
            };
        let left = cluster_left(width, cluster);
        let add = left + title_w + 4.;
        let clear = add + 20. + 2.;
        let badge = clear + 16. + 4.;

        let mut root = div()
            .on_key_down(accessibility::dialog_tab)
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(material::background(w, cx))
            .font_family(ui_face())
            .on_drop(cx.listener(|s: &mut Finder, e: &ExternalPaths, _, cx| {
                let files = Ui::paths(e);
                if !files.is_empty() {
                    s.ui.update(cx, |ui, _| ui.stage_files(files));
                }
            }));
        // gpui answers WindowControlArea::Drag from the first control hitbox
        // under the pointer, so the drag handles are split around the traffic
        // lights and the interactive title cluster instead of spanning the bar.
        if left > 68. {
            root = root.child(
                at(64., 0., left - 66., HEAD).window_control_area(WindowControlArea::Drag),
            );
        }
        if width > left + cluster + 12. {
            root = root.child(
                at(left + cluster + 4., 0., width - left - cluster - 4., HEAD)
                    .window_control_area(WindowControlArea::Drag),
            );
        }
        root = root.child(at(0., HEAD, width, 1.).bg(rgb(EDGE)));
        for (i, (color, glyph)) in [
            (DOT_CLOSE, "\u{2715}"),
            (DOT_MIN, "\u{2212}"),
            (DOT_ZOOM, "+"),
        ]
        .into_iter()
        .enumerate()
        {
            let dot = at(12. + i as f32 * 18., middle - 6., 12., 12.)
                .rounded_full()
                .bg(rgb(color));
            root = root.child(click(
                dot.child(
                    center(6., 6., 12., glyph, 9., 0x272727)
                        .opacity(0.)
                        .hover(|s| s.opacity(1.)),
                ),
                96000 + i,
                cx,
                move |s, w, _cx| match i {
                    0 => {
                        s.dispatch(live::Action::Clear);
                        w.remove_window()
                    }
                    1 => w.minimize_window(),
                    _ => w.zoom_window(),
                },
            ));
        }
        root = root
            .child(strong(txt(left, middle, title_w + 2., title, 13., INK)))
            .child(click(
                at(add, middle - 10., 20., 20.)
                    .shape(Part::Chip, 4.)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(10., 10., "\u{e70d}", 9., SUB)),
                96010,
                cx,
                |s, _, cx| s.ui.update(cx, |ui, _| ui.pick(None)),
            ).aria_label(L::t("main.addShort")));
        if staged > 0 {
            root = root
                .child(click(
                    at(clear, middle - 8., 16., 16.)
                        .shape(Part::Chip, 4.)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(8., 8., "\u{e8bb}", 8., SUB)),
                    96011,
                    cx,
                    |s, _, _| s.dispatch(live::Action::Clear),
                ).aria_label(L::t("main.clear")))
                .child(at(badge, middle - 7., badge_w, 14.).rounded_full().bg(rgb(TEAL)))
                .child(strong(center(
                    badge + badge_w / 2.,
                    middle,
                    badge_w,
                    count,
                    9.,
                    ON_ACCENT,
                )));
        }
        // RadarView.xaml.cs:119-136 FinderMode: the body is always the device
        // grid (GridChoice.IsChecked = true), never the radar. `apply` resets
        // `mode` to the saved panel view, so it is forced before every draw and
        // the panel's own Settings.DeviceView stays untouched.
        let body_h = (height - HEAD - 1.).max(0.);
        let grid = self.ui.update(cx, |ui, ui_cx| {
            ui.mode = 2;
            let grid=ui.nearby(at(0., 0., width, body_h), width, body_h, 0., w, ui_cx);
            let grid=ui.peer_options(grid,width,body_h,ui_cx);
            ui.links_overlay(grid,width,body_h,ui_cx)
        });
        root.child(
            at(0., HEAD + 1., width, body_h)
                .bg(material::surface(PANEL))
                .overflow_hidden()
                .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(rgb(TINT)))
                .child(grid),
        )
        .child(click(
            at(width - 30., height - 26., 20., 20.).child(icon(10., 10., "\u{e713}", 14., SUB)),
            96012,
            cx,
            // FinderWindow.xaml.cs Settings_Click => ShowSettings("general");
            // tab 0 of the settings page is 常规.
            |s, _, cx| {
                s.parent.open(Settings, cx);
            },
        ))
    }
}