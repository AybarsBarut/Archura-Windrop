// SPDX-License-Identifier: GPL-2.0-only
//! Themed replacement for native confirmation dialogs, modelled on
//! `app/client/ConfirmWindow.xaml`: a compact borderless card centred over the
//! window that asked, with a title row, wrapped question text and a Cancel plus
//! primary action button. Enter confirms, Escape cancels.
use super::*;
use windrop_core::l10n::L;
use windrop_win_shell::chrome;

const WIDTH: f32 = 380.;
const HEADER: f32 = 40.;
const FOOTER: f32 = 53.;
const PAD_X: f32 = 20.;
const BODY_TOP: f32 = HEADER + 16.;
const BODY_W: f32 = WIDTH - PAD_X * 2.;
const BODY_GAP: f32 = 17.;
const MIN_H: f32 = 180.;
const MAX_H: f32 = 480.;

type OnOk = Box<dyn FnOnce(&mut App)>;

struct Confirm {
    standalone: bool,
    text: String,
    primary: String,
    on_ok: Option<OnOk>,
    focus: FocusHandle,
    done: bool,
}

fn text_w(w: &Window, text: &str, size: f32, weight: FontWeight) -> f32 {
    let mut style = w.text_style();
    style.font_family = ui_face().into();
    style.font_weight = weight;
    let line = w
        .text_system()
        .shape_line(text.to_owned().into(), px(size), &[style.to_run(text.len())], None);
    f32::from(line.width)
}

fn height_for(app: &App, text: &str) -> f32 {
    let msg = module_fields::wrapped_height(app, text, BODY_W, 13.).max(18.);
    (BODY_TOP + msg + BODY_GAP + FOOTER)
        .clamp(MIN_H, MAX_H)
        .ceil()
}

/// Open the themed confirm window over the window that `owner` belongs to.
/// `on_ok` runs on the parent `Ui` after the confirm window has been removed;
/// cancelling (Cancel, Escape, close button) simply drops the callback.
pub fn open(
    cx: &mut Context<Ui>,
    owner: &Window,
    text: impl Into<String>,
    primary_label: impl Into<String>,
    on_ok: impl FnOnce(&mut Ui, &mut Context<Ui>) + 'static,
) {
    let parent = cx.weak_entity();
    show(
        cx,
        Some((placement::handle(owner), owner.bounds())),
        text.into(),
        primary_label.into(),
        Box::new(move |cx| {
            let _ = parent.update(cx, on_ok);
        }),
    );
}

/// The same question asked from the tray, where no window of ours is open:
/// centred on the screen with the pointer. Asking again replaces the first one.
pub fn ask(
    cx: &mut App,
    text: impl Into<String>,
    primary_label: impl Into<String>,
    on_ok: impl FnOnce(&mut App) + 'static,
) {
    let asked = cx.windows().iter().filter_map(|h| h.downcast::<Confirm>())
        .filter(|h| h.read(cx).is_ok_and(|c| c.standalone)).collect::<Vec<_>>();
    for old in asked {
        let _ = old.update(cx, |c, w, _| c.cancel(w));
    }
    show(cx, None, text.into(), primary_label.into(), Box::new(on_ok));
    cx.activate(true);
}

fn show(
    cx: &mut App,
    owner: Option<(isize, Bounds<Pixels>)>,
    text: String,
    primary: String,
    on_ok: OnOk,
) {
    let text = thai::wrap(cx, text, BODY_W, 13.);
    let height = height_for(cx, &text) as i32;
    let handle = owner.map_or(0, |(handle, _)| handle);
    let sz = size(px(WIDTH), px(height as f32));
    let screen = placement::target(WIDTH, height as f32, false).0;
    let pos = match owner {
        Some((_, bounds)) => Bounds::new(bounds.center() - point(sz.width / 2., sz.height / 2.), sz),
        None => Bounds::centered(None, sz, cx),
    };
    chrome::set_owner_enabled(handle, false);
    let result = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(pos)),
            titlebar: None,
            is_resizable: false,
            is_minimizable: false,
            kind: WindowKind::PopUp,
            ..Default::default()
        },
        move |win, cx| {
            if handle == 0 {
                placement::place(win, screen);
            } else if let Some(rect) = chrome::owned_dialog_rect(handle, WIDTH as i32, height) {
                placement::place(win, rect);
            }
            placement::install_caption(win, false, false);
            win.set_window_title("Windrop");
            cx.new(move |cx| {
                let focus = cx.focus_handle();
                focus.focus(win,cx);
                cx.on_release(move |_: &mut Confirm, _| {
                    if handle != 0 {
                        chrome::set_owner_enabled(handle, true);
                    }
                })
                .detach();
                Confirm {
                    standalone: handle == 0,
                    text,
                    primary,
                    on_ok: Some(on_ok),
                    focus,
                    done: false,
                }
            })
        },
    );
    cx.spawn(async move |_| {
        if result.await.is_err() { chrome::set_owner_enabled(handle, true); }
    }).detach();
}

impl Confirm {
    fn accept(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        self.done = true;
        let Some(on_ok) = self.on_ok.take() else {
            w.remove_window();
            return;
        };
        w.remove_window();
        on_ok(cx);
    }

    fn cancel(&mut self, w: &mut Window) {
        if self.done {
            return;
        }
        self.done = true;
        self.on_ok = None;
        w.remove_window();
    }
}

impl Render for Confirm {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        let h = f32::from(w.viewport_size().height);
        let pill = L::t("dialog.ask");
        let pill_w = (text_w(w, &pill, 10.5, FontWeight::SEMIBOLD) + 14.).ceil();
        let cancel = L::t("set.cancel");
        let cancel_w = (text_w(w, &cancel, 12., FontWeight::NORMAL) + 30.)
            .ceil()
            .max(80.);
        let ok_w = (text_w(w, &self.primary, 12., FontWeight::SEMIBOLD) + 30.)
            .ceil()
            .max(80.);
        let btn_h = 32.;
        let btn_y = h - FOOTER + 1. + (FOOTER - 1. - btn_h) / 2.;
        let ok_x = WIDTH - 16. - ok_w;
        let cancel_x = ok_x - 8. - cancel_w;
        let body_h = (h - BODY_TOP - BODY_GAP - FOOTER).max(0.);
        let title_x = PAD_X + pill_w + 8.;
        let title_w = (WIDTH - 40. - title_x - 8.).max(0.);
        let primary = self.primary.clone();
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(material::dialog_background(w, cx))
            .font_family(ui_face())
            .id("confirmation").role(Role::AlertDialog).aria_label(self.text.clone())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(
                |s, e: &KeyDownEvent, w, cx| match e.keystroke.key.as_str() {
                    "tab" if e.keystroke.modifiers.shift => w.focus_prev(cx),
                    "tab" => w.focus_next(cx),
                    "enter" if s.focus.is_focused(w) => s.accept(w, cx),
                    "escape" => s.cancel(w),
                    _ => {}
                },
            ))
            .child(at(0., 0., WIDTH - 40., HEADER).window_control_area(WindowControlArea::Drag))
            .child(
                at(PAD_X, (HEADER - 19.) / 2., pill_w, 19.)
                    .rounded(px(4.))
                    .bg(rgb(TINT))
                    .border_1()
                    .border_color(rgb(EDGE))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(strong(label(pill, 10.5, TEAL))),
            )
            .child(strong(txt(
                title_x,
                HEADER / 2.,
                title_w,
                "Windrop",
                13.,
                INK,
            )))
            .child(press(
                caption_close(at(WIDTH - 40., 0., 40., HEADER), 18., HEADER / 2., 10.),
                1,
                cx,
                |s, w, _| s.cancel(w),
            ).aria_label(L::t("set.cancel")))
            .child(at(0., HEADER, WIDTH, 1.).bg(rgb(EDGE)))
            .child(
                at(PAD_X, BODY_TOP, BODY_W, body_h)
                    .id("confirm-body")
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(rgb(INK))
                            .when(rtl(), |d| d.text_right())
                            .child(display_line(self.text.clone().into())),
                    ),
            )
            .child(at(0., h - FOOTER + 1., WIDTH, FOOTER - 1.).bg(rgb(PANEL)))
            .child(at(0., h - FOOTER, WIDTH, 1.).bg(rgb(EDGE)))
            .child(click(
                button(cancel_x, btn_y, cancel_w, btn_h, cancel, false),
                2,
                cx,
                |s, w, _| s.cancel(w),
            ))
            .child(click(
                button(ok_x, btn_y, ok_w, btn_h, primary, true),
                3,
                cx,
                |s, w, cx| s.accept(w, cx),
            ))
    }
}
