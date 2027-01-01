// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use live::{Action, Live};
use serde_json::{json, Value};
fn string<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn command(plugin: &str, source: &str, action: &Value, peer: Option<&str>) -> Value {
    json!({"pluginId":plugin,"source":source,"actionId":action["id"],"peerId":peer})
}
pub(super) struct BarTip(pub(super) String);
impl Render for BarTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        // Tooltips are painted after GPUI clears the parent text style.
        div()
            .font_family(ui_face())
            .max_w(px(340.))
            .p(px(8.))
            .rounded_md()
            .border_1()
            .border_color(rgb(EDGE))
            .bg(rgb(CARD))
            .restyle(Part::Popup)
            .text_color(rgb(INK))
            .text_size(px(12.))
            .line_height(px(17.))
            .child(self.0.clone())
    }
}
fn width(label: &str) -> f32 {
    (label
        .chars()
        .map(|c| if c.is_ascii() { 6.4 } else { 12. })
        .sum::<f32>()
        + 20.)
        .clamp(46., 94.)
}
/// Advance of `text` at `size`, near the reference's Segoe UI metrics: about half
/// an em for Latin, a full em for CJK.
pub(super) fn text_width(text: &str, size: f32) -> f32 {
    text.chars()
        .map(|c| if c.is_ascii() { size * 0.56 } else { size })
        .sum()
}
/// The pill every third-party surface carries. The dialog header draws it at
/// Height 19, CornerRadius 4, Padding 7,0, FontSize 10.5 in AccentSubtle/AccentText
/// (`app/client/ModuleDialogWindow.xaml`), and the store cards repeat the shape.
/// Returns the pill and its width so the next absolute control can follow it.
pub(super) fn chip(x: f32, y: f32, text: &str, size: f32, ink: u32, bg: u32) -> (Div, f32) {
    let w = (text_width(text, size) + 14.).ceil();
    let h = size + 8.;
    (
        panel(x, y, w, h, 4., bg).child(txt(7., h / 2., w - 14., text.to_owned(), size, ink)),
        w,
    )
}
fn action_button(x: f32, y: f32, w: f32, label: &str, primary: bool) -> Div {
    panel(x, y, w, 28., 6., if primary { TEAL } else { skin::DIALOG })
        .border_color(rgb(if primary { TEAL } else { EDGE }))
        .child(center(
            w / 2. - 1.,
            13.,
            w - 8.,
            label.to_owned(),
            11.,
            if primary { ON_ACCENT } else { INK },
        ))
}
impl Ui {
    pub(super) fn plugin_bars(
        &self,
        root: Div,
        top: f32,
        height: f32,
        column: f32,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        if self.state.bars.is_empty() {
            return (root, top);
        }
        let full = self.state.bars.len() as f32 * 43.;
        let h = full.min((height - top - 210.).max(43.));
        let mut list = div().relative().w_full().h(px(full)).flex_shrink_0();
        for (i, bar) in self.state.bars.iter().enumerate() {
            let color = match string(bar, "tone") {
                "warn" => 0xbb7500,
                "ok" => GREEN,
                "error" => RED,
                _ => SUB,
            };
            let mut row = at(0., i as f32 * 43., column, 43.)
                .bg(rgb(CARD))
                .border_b_1()
                .border_color(rgb(EDGE))
                .child(radar::disc(19.5, 21., 3.5, color));
            let mut x = column - 16.;
            for (j, a) in items(&bar["actions"]).iter().enumerate().rev() {
                let name = string(a, "label");
                let w = width(name);
                x -= w;
                let b = action_button(x, 7., w, name, a["primary"] == true);
                let args = command(string(bar, "pluginId"), "bar", a, None);
                row = if a["enabled"] == true {
                    row.child(click(b, 82000 + i * 4 + j, cx, move |s, _, _| {
                        s.dispatch(Action::PluginAction(args.clone()))
                    }))
                } else {
                    row.child(b.opacity(0.45))
                };
                x -= 6.;
            }
            let name = string(bar, "pluginName");
            let text = string(bar, "text");
            let tip = if text.is_empty() {
                name.to_owned()
            } else {
                format!("{name} · {text}")
            };
            let mut summary = at(30., 3., (x - 32.).max(0.), 36.)
                .id(("plugin-summary", i))
                .tooltip(move |_, cx| cx.new(|_| BarTip(tip.clone())).into())
                .flex()
                .items_center()
                .overflow_hidden();
            summary = summary.child(
                strong(label(name.to_owned(), 12., INK))
                    .max_w_full()
                    .flex_shrink_0()
                    .truncate(),
            );
            if !text.is_empty() {
                summary = summary.child(label(format!(" · {text}"), 12., SUB).min_w_0().truncate());
            }
            list = list.child(row.child(summary));
        }
        (
            root.child(
                at(0., top, column, h)
                    .id("plugin-bars")
                    .overflow_y_scroll()
                    .child(list),
            ),
            top + h,
        )
    }
    pub(super) fn peer_options(&self, root: Div, w: f32, h: f32, cx: &mut Context<Self>) -> Div {
        let Some((id, peer, x, y)) = &self.plugin_peer else {
            return root;
        };
        let actions = items(&self.state.peer_menu[id.as_str()]);
        let Some(device)=self.state.raw_peers.iter().find(|v|v["id"]==*peer && v["protocol"]==*id) else {
            return root;
        };
        let pinned=device["isDefault"]==true;
        let device_id=peer.clone();
        let height = 76. + if actions.is_empty(){0.}else{9. + actions.len() as f32 * 32.};
        let toggle=at(6.,6.,222.,32.)
            .child(icon(15.,16.,if pinned{"\u{e734}"}else{"\u{e735}"},12.,if pinned{SUB}else{TEAL}))
            .child(txt(32.,16.,187.,windrop_core::l10n::L::t(if pinned{"def.unsetMenu"}else{"def.setMenu"}),12.,INK));
        let mut panel = panel(
            x.min(w - 241.).max(5.),
            y.min(h - height - 6.).max(6.),
            236.,
            height,
            9.,
            CARD,
        )
        .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
        .occlude()
        .child(click(toggle,80999,cx,move|s,_,_|{
            s.plugin_peer=None;
            s.dispatch(Action::Transfer("toggle_default_device",json!({"deviceId":device_id})))
        }));
        let selected=device.clone();
        panel=panel.child(click(at(6.,38.,222.,32.).child(txt(32.,16.,187.,L::t("link.manage"),12.,INK)),80998,cx,move|s,_,cx|{
            s.plugin_peer=None;s.link_from(&selected,cx);
        }));
        if !actions.is_empty(){panel=panel.child(at(9.,74.,218.,1.).bg(rgb(EDGE)));}
        for (i, a) in actions.iter().enumerate() {
            let text = format!(
                "{}{}",
                if a["checked"] == true { "✓  " } else { "" },
                string(a, "label")
            );
            let b =
                at(6., 79. + 32. * i as f32, 222., 32.).child(txt(8., 16., 206., text, 12., INK));
            let args = command(id, "peer", a, Some(peer));
            panel = if a["enabled"] == true {
                panel.child(click(b, 81000 + i, cx, move |s, _, _| {
                    s.plugin_peer = None;
                    s.dispatch(Action::PluginAction(args.clone()))
                }))
            } else {
                panel.child(b.opacity(0.45))
            };
        }
        root.child(div().absolute().size_full().occlude().on_mouse_down(
            MouseButton::Left,
            cx.listener(|s, _, _, cx| {
                s.plugin_peer = None;
                cx.notify()
            }),
        ))
        .child(panel)
    }
}
struct Prompt {
    data: Value,
    input: Entity<input::Edit>,
    live: Live,
    block: bool,
    answered: bool,
    /// False for the first 600 ms: the reference disables the button row while it
    /// opens, so typing or a click meant for another window cannot answer it.
    armed: bool,
    focus: FocusHandle,
}
impl Prompt {
    /// The button Enter stands for: the last one, as in both references
    /// (`main = i == labels.Count - 1`). A module that declared no buttons is shown
    /// a synthetic OK; the host rejects any index when the dialog has none
    /// (`plugins_shared.rs` `answer_plugin_dialog`: "unknown button"), so that OK
    /// leaves as -1, which the module reads as "closed without choosing".
    fn primary(&self) -> i32 {
        items(&self.data["buttons"]).len() as i32 - 1
    }
    fn answer(&mut self, index: i32, win: &mut Window, cx: &App) {
        if self.answered {
            return;
        }
        self.answered = true;
        self.live.send(Action::PluginAnswer(json!({"dialogId":self.data["dialogId"],"buttonIndex":index,"blocked":self.block,"inputValue":self.input.read(cx).text})));
        win.remove_window()
    }
}
impl Render for Prompt {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::LABEL_INDEX.with(|n| n.set(0));
        let v = &self.data;
        let has_input = v["input"].is_object();
        // A module's dialog is third-party by definition: the reference stamps the
        // pill in its header, before the name (`{local:T store.thirdParty}`).
        let (pill, pill_w) = chip(
            16.,
            11.,
            &windrop_core::l10n::L::t("store.thirdParty"),
            10.,
            TEAL,
            TINT,
        );
        let mut d = div()
            .relative()
            .size_full()
            .bg(material::dialog_background(w, cx))
            .font_family(ui_face())
            .id("plugin-prompt").role(Role::Dialog).aria_label(string(v,"title").to_owned())
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                // Escape closes without an answer. Enter is the default button, which
                // the reference only gives dialogs that ask for text
                // (`IsDefault = main && dialog.Input is not null`) and only after the
                // row has armed.
                match e.keystroke.key.as_str() {
                    "tab" if e.keystroke.modifiers.shift => w.focus_prev(cx),
                    "tab" => w.focus_next(cx),
                    "escape" => s.answer(-1, w, cx),
                    "enter" if s.armed && s.data["input"].is_object() && s.input.read(cx).focus.as_ref().is_some_and(|f|f.is_focused(w)) => {
                        let index = s.primary();
                        s.answer(index, w, cx)
                    }
                    _ => {}
                }
            }))
            .child(at(0., 0., 400., 39.).window_control_area(WindowControlArea::Drag))
            .child(pill)
            .child(strong(txt(
                24. + pill_w,
                20.,
                364. - pill_w,
                format!("{}  ·  {}", string(v, "pluginName"), string(v, "version")),
                13.,
                INK,
            )))
            .child(press(
                caption_close(at(400., 0., 40., 39.), 18., 19., 10.),
                1,
                cx,
                |s, w, cx| s.answer(-1, w, cx),
            ).aria_label(L::t("set.cancel")))
            .child(at(0., 39., 440., 1.).bg(rgb(EDGE)))
            .child(strong(txt(
                18.,
                63.,
                400.,
                string(v, "title").to_owned(),
                15.,
                INK,
            )))
            .child(
                at(18., 84., 404., if has_input { 94. } else { 163. })
                    .id("body")
                    .overflow_y_scroll()
                    .child(
                        div()
                            .w_full()
                            .text_size(px(13.))
                            .line_height(px(19.))
                            .text_color(rgb(SUB))
                            .child(gpui::text!(string(v, "message").to_owned())),
                    ),
            );
        if has_input {
            d = d
                .child(txt(
                    18.,
                    196.,
                    404.,
                    string(&v["input"], "label").to_owned(),
                    12.,
                    INK,
                ))
                .child(at(18., 210., 404., 34.).child(self.input.clone()));
        }
        d = d
            .child(accessibility::toggle(click(
                at(18., 254., 404., 30.)
                    .child(pages::toggle(0., 5., self.block,!motion::enabled()))
                    .child(txt(
                        47.,
                        15.,
                        346.,
                        windrop_core::l10n::L::t("plugin.dialogBlock"),
                        12.,
                        SUB,
                    )),
                2,
                cx,
                |s, _, _| s.block = !s.block,
            ), L::t("plugin.dialogBlock"), self.block))
            .child(
                at(0., 294., 440., 56.)
                    .bg(rgb(CARD))
                    .border_t_1()
                    .border_color(rgb(EDGE)),
            );
        let declared = items(&v["buttons"]);
        // A module may declare no buttons; the reference then shows a single OK
        // (`labels = dialog.Buttons.Count > 0 ? dialog.Buttons : [L.T("dialog.confirm")]`).
        let labels = if declared.is_empty() {
            vec![windrop_core::l10n::L::t("dialog.confirm")]
        } else {
            declared
                .iter()
                .map(|b| string(b, "label").to_owned())
                .collect::<Vec<String>>()
        };
        let last = labels.len() - 1;
        let mut x = 422.;
        for (i, name) in labels.iter().enumerate().rev() {
            let w = width(name).max(76.);
            x -= w;
            let b = action_button(x, 308., w, name, i == last);
            let index = if declared.is_empty() { -1 } else { i as i32 };
            if self.armed {
                d = d.child(click(b, 10 + i, cx, move |s, w, cx| s.answer(index, w, cx)));
            } else {
                d = d.child(b.opacity(0.45));
            }
            x -= 8.;
        }
        d
    }
}
pub(super) fn sync_prompt(
    active: &mut Option<String>,
    pending: Option<&Value>,
    live: &Live,
    cx: &mut App,
) {
    let next = pending.map(|v| string(v, "dialogId").to_owned());
    if *active == next {
        return;
    }
    *active = next;
    for old in cx.windows().iter().filter_map(|h| h.downcast::<Prompt>()) {
        let _ = old.update(cx, |s, w, _| {
            s.answered = true;
            w.remove_window()
        });
    }
    let Some(data) = pending.cloned() else { return };
    let cancel = json!({"dialogId":data["dialogId"],"buttonIndex":-1});
    let l = live.clone();
    let (target, scale, _) = placement::target(440., 350., false);
    let bounds = Bounds::new(
        point(
            px(target.left as f32 / scale),
            px(target.top as f32 / scale),
        ),
        size(px(440.), px(350.)),
    );
    let open = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            is_resizable: false,
            is_minimizable: false,
            kind: WindowKind::PopUp,
            ..Default::default()
        },
        move |win, cx| {
            placement::place(win, target);
            placement::install_caption(win,false,false);
            win.set_window_title(string(&data, "pluginName"));
            cx.new(|cx| {
                let focus = cx.focus_handle();
                let input =
                    input::Edit::named(cx, string(&data["input"], "value").to_owned(), false,string(&data["input"],"label").to_owned());
                if data["input"].is_object() {
                    input.update(cx, |v, _| {
                        v.limit = data["input"]["maxLength"].as_u64().map(|v| v as usize)
                    });
                    input.read(cx).focus.as_ref().unwrap().clone().focus(win,cx);
                } else {
                    focus.focus(win,cx)
                }
                cx.spawn(async move |weak, cx| {
                    // The button row arms 600 ms after the dialog opens, so a
                    // keystroke or a click meant for the window underneath never
                    // answers it (`Arm = TimeSpan.FromMilliseconds(600)`).
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(600))
                        .await;
                    let _ = weak.update(cx, |s: &mut Prompt, cx| {
                        s.armed = true;
                        cx.notify()
                    });
                })
                .detach();
                cx.on_release(|s: &mut Prompt, _| {
                    if !s.answered {
                        s.live.send(Action::PluginAnswer(
                            json!({"dialogId":s.data["dialogId"],"buttonIndex":-1}),
                        ))
                    }
                })
                .detach();
                Prompt {
                    data,
                    input,
                    live: l,
                    answered: false,
                    armed: false,
                    block: false,
                    focus,
                }
            })
        },
    );
    let live = live.clone();
    cx.spawn(async move |_| {
        if open.await.is_err() { live.send(Action::PluginAnswer(cancel)); }
    }).detach();
}
