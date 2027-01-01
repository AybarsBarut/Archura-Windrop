// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use serde_json::json;
use windrop_core::l10n::L;

fn char_w(c: char, size: f32) -> f32 {
    if (c as u32) >= 0x2E80 { size } else { 0.55 * size }
}
// Greedy wrap for translated hint sentences inside the popup's fixed width.
fn wrap(cx: &App, text: &str, width: f32, size: f32) -> Vec<String> {
    if thai::needs_wrap(text) {
        return thai::wrap(cx, text.to_owned(), width, size).split('\n').map(str::to_owned).collect();
    }
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut w = 0.;
    for ch in text.chars() {
        let cw = char_w(ch, size);
        if w + cw > width && !line.is_empty() {
            if ch.is_whitespace() {
                out.push(line.clone());
                line.clear();
                w = 0.;
                continue;
            }
            if let Some(idx) = line.rfind(' ') {
                if idx > 0 && line[..idx].chars().count() > 10 {
                    let tail = line[idx + 1..].to_owned();
                    out.push(line[..idx].to_owned());
                    line = tail;
                    w = line.chars().map(|c| char_w(c, size)).sum();
                } else {
                    out.push(line.clone());
                    line.clear();
                    w = 0.;
                }
            } else {
                out.push(line.clone());
                line.clear();
                w = 0.;
            }
        }
        line.push(ch);
        w += cw;
    }
    out.push(line);
    let lines: Vec<String> = out.into_iter().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() { vec![String::new()] } else { lines }
}
fn change(mode: usize) -> serde_json::Value {
    match mode {
        0 => json!({"Discoverable":false}),
        1 => json!({"Discoverable":true,"Receive":"contacts"}),
        _ => json!({"Discoverable":true,"Receive":"everyone"}),
    }
}
impl Ui {
    /// Who may send to this PC: the first section of the quick menu.
    /// Returns the menu and the height after the section.
    pub(super) fn receive_section(&self, mut menu: Div, cx: &mut Context<Self>) -> (Div, f32) {
        let enabled = self.options.get(10) == Some(&true);
        let signed = self.state.apple_present;
        let mode = if self.options.first() == Some(&false) {
            0
        } else if enabled && signed && self.contacts {
            1
        } else {
            2
        };
        let hint = if !enabled {
            L::t("recv.enableHint")
        } else if !signed {
            L::t("recv.needIdentity")
        } else {
            String::new()
        };
        let mut y = 34.;
        menu = menu.child(strong(txt(12., 20., 224., L::t("recv.title"), 12., INK)));
        let titles = [
            L::t("recv.off"),
            L::t("aid.contacts"),
            L::t("recv.everyone"),
        ];
        for (i, title) in titles.into_iter().enumerate() {
            if i == 1 && !enabled {
                continue;
            }
            let on = i == mode;
            let mut row = at(12., y, 238., 32.)
                .shape(Part::Chip, 6.)
                .when(!on, |d| d.hover(|s| s.bg(rgb(TINT))))
                .child(
                    at(8., 10., 12., 12.)
                        .rounded_full()
                        .border(px(1.5))
                        .border_color(rgb(if on { TEAL } else { SUB })),
                )
                .child(txt(28., 16., 200., title, 13., if on { TEAL } else { INK }));
            if on {
                row = row.child(radar::disc(14., 16., 3., TEAL))
            }
            menu = menu.child(press(row, 71010 + i, cx, move |s, w, cx| {
                if i == 1 && !s.state.apple_present {
                    s.navigate(Some(2),w,cx);
                    return;
                }
                if s.demo {
                    s.options[0] = i != 0;
                    if i != 0 {
                        s.contacts = i == 1;
                    }
                } else {
                    s.dispatch(live::Action::Settings(change(i)))
                }
            }));
            y += 32.;
        }
        if !hint.is_empty() {
            let lines = wrap(cx, &hint, 238., 11.);
            let h = lines.len() as f32 * 16.;
            menu = menu.child(
                at(12., y + 6., 238., h)
                    .flex()
                    .flex_col()
                    .children(lines.into_iter().map(|l| {
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(rgb(SUB))
                            .whitespace_nowrap()
                            .child(l)
                    })),
            );
            y += h + 6.;
        }
        (menu, y + 8.)
    }
}
#[cfg(test)]
mod tests {
    use super::{change, json};
    #[test]
    fn off_preserves_last_policy() {
        assert_eq!(change(0), json!({"Discoverable":false}));
        assert_eq!(change(1)["Receive"], "contacts");
        assert_eq!(change(2)["Receive"], "everyone");
    }
}
