// SPDX-License-Identifier: GPL-2.0-only
use super::*;

#[derive(Clone, Default)]
pub(super) struct Keyboard {
    root: Option<FocusHandle>,
    offer: Option<(String, FocusHandle, FocusHandle)>,
    previous: Option<FocusHandle>,
}

pub(super) fn toggle(button: Stateful<Div>, label: String, on: bool) -> Stateful<Div> {
    button
        .role(Role::Switch)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
}

impl Ui {
    pub(super) fn keyboard_root(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        if self.nav.parent.is_some() {
            // A settings/history pane is a child entity, not a second window.
            // Keep the parent's Tab order, Escape handler and focus root.
            return self.body(w, cx).id("workspace-pane").role(Role::Group);
        }
        let root = self
            .keyboard
            .root
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if w.focused(cx).is_none() {
            w.focus(&root, cx);
        }
        // Incoming requests are inline, not modal. Focus Decline, never Accept.
        let next = if matches!(self.page, Main | Send)
            && self.nav.tab.is_none()
            && !self.links_ui.open()
        {
            self.state.devices.iter().find_map(|p| {
                let a = &p["ask"];
                a["id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && a["receiving"] != true)
            })
        } else {
            None
        };
        if next != self.keyboard.offer.as_ref().map(|v| v.0.as_str()) {
            if let Some(id) = next {
                if self.keyboard.offer.is_none() {
                    self.keyboard.previous = w.focused(cx);
                }
                let focus = cx.focus_handle().tab_stop(true);
                w.focus(&focus, cx);
                self.keyboard.offer = Some((id.to_owned(), focus, cx.focus_handle().tab_stop(true)));
            } else if let Some((_, decline, accept)) = self.keyboard.offer.take() {
                if decline.is_focused(w) || accept.is_focused(w) || w.focused(cx).is_none() {
                    w.focus(self.keyboard.previous.as_ref().unwrap_or(&root), cx);
                }
                self.keyboard.previous = None;
            }
        }
        self.body(w, cx)
            .id("windrop-window")
            .role(Role::Application)
            .aria_label("windrop")
            .track_focus(&root)
            .tab_stop(false)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, win, cx| {
                let k = &e.keystroke;
                if k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
                    return;
                }
                match k.key.as_str() {
                    "tab" if k.modifiers.shift => win.focus_prev(cx),
                    "tab" => win.focus_next(cx),
                    "escape" if s.nav.editor.as_ref().is_some_and(|ed| ed.read(cx).language_open.is_some()) => {
                        if let Some(ed) = &s.nav.editor {
                            ed.update(cx, |pane, cx| {
                                pane.language_open = None;
                                pane.thumb_drag = None;
                                cx.notify();
                            });
                        }
                    }
                    "escape" if s.links_ui.open() => s.links_ui.close(),
                    "escape" if s.plugin_peer.is_some() => s.plugin_peer = None,
                    "escape" if s.quick_popup.is_some() => s.quick_popup = None,
                    "escape" if s.nav.tab.is_some() => s.navigate(None, win, cx),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
    }

    pub(super) fn offer_button(
        &self,
        mut button: Stateful<Div>,
        id: &str,
        accept: bool,
    ) -> Stateful<Div> {
        if let Some(peer) = self.state.devices.iter().find(|p| p["ask"]["id"] == id) {
            let action = L::t(if accept { "accept" } else { "decline" });
            button = button.aria_label(format!("{} · {}", action, client::device_label(peer)));
        }
        if let Some((_, decline, allow)) = self.keyboard.offer.as_ref().filter(|v| v.0 == id) {
            button = button.track_focus(if accept { allow } else { decline });
        }
        button
    }
}

// Auxiliary windows have no Ui parent to provide the workspace Tab handler.
pub(super) fn dialog_tab(e: &KeyDownEvent, w: &mut Window, cx: &mut App) {
    let k = &e.keystroke;
    if k.key != "tab" || k.modifiers.alt || k.modifiers.control || k.modifiers.platform {
        return;
    }
    if k.modifiers.shift {
        w.focus_prev(cx);
    } else {
        w.focus_next(cx);
    }
    cx.stop_propagation();
}
