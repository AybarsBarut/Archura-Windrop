// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::{
    default_target::{DefaultDevices as List, DefaultTarget as Target},
    l10n::L,
    settings::Settings,
};
use serde_json::{json, Value};

#[derive(Clone, Default)]
pub struct Targets {
    added: Vec<Target>,
    removed: Vec<Target>,
    choice: Option<Target>,
    pub open: bool,
}
fn candidates(devices: &[Value], saved: &[Target]) -> Vec<Target> {
    let mut result = Vec::new();
    for d in devices {
        if d["forAsk"] == true || d["stale"] == true || d["unsupported"] == true {
            continue;
        }
        let name = d["name"].as_str().unwrap_or("").trim();
        let proto = d["protocol"].as_str().unwrap_or("");
        let key = if proto == Target::LOCAL_SEND {
            d["id"].as_str().unwrap_or("")
        } else {
            name
        };
        let t = Target::new(proto, key, name);
        if key.trim().is_empty()
            || Target::parse(Some(&t.serialize())).is_none()
            || saved.iter().any(|v| v.same(&t))
        {
            continue;
        }
        List::add(&mut result, t);
    }
    result
}
impl Targets {
    fn current(&self, raw: &[String]) -> Vec<Target> {
        let mut list = List::load(raw);
        for t in &self.removed {
            List::remove(&mut list, t);
        }
        for t in &self.added {
            List::add(&mut list, t.clone());
        }
        list
    }
    fn change(&mut self, t: Target, add: bool) {
        self.open = false;
        let (a, b) = if add {
            (&mut self.added, &mut self.removed)
        } else {
            (&mut self.removed, &mut self.added)
        };
        List::remove(b, &t);
        List::add(a, t);
    }
    pub fn patch(&self, raw: &[String], patch: &mut Value) {
        let list = self.current(raw);
        if list != List::load(raw) {
            let mut next = List::save(&list);
            next.extend(
                raw.iter()
                    .filter(|s| Target::parse(Some(s)).is_none())
                    .cloned(),
            );
            patch["DefaultDevices"] = json!(next);
        }
    }
}
impl Ui {
    pub(super) fn target_card(&self, cards: Div, y: f32, cx: &mut Context<Self>) -> Div {
        let draft = &self.prefs.general.targets;
        let list = draft.current(&self.state.default_devices);
        let nearby = candidates(&self.state.raw_peers, &list);
        let pick = nearby
            .iter()
            .find(|t| draft.choice.as_ref().is_some_and(|v| v.same(t)))
            .or(nearby.first());
        let on = |i| self.options.get(i) == Some(&true);
        let preview = Settings {
            local_send_on: on(1),
            quick_share_on: on(2),
            huawei_share_on: on(3),
            xiaomi_share_on: on(4),
            mta_on: on(5),
            ..Default::default()
        };
        let hint=thai::wrap(cx,L::t("set.defaultDevicesHint"),488.,12.);
        let detail=forms::height(cx,&hint,488.);
        let pick_y=44.+detail;
        let mut row=pick_y+44.;
        let mut content=div()
            .child(strong(txt(15.,23.,380.,L::t("set.defaultDevices"),13.,INK)))
            .child(forms::note(15.,35.,488.,detail,hint));
        if list.is_empty(){
            let text=thai::wrap(cx,L::t("def.empty"),488.,12.);
            let h=forms::height(cx,&text,488.);
            content=content.child(forms::note(15.,row,488.,h,text));
            row+=h+4.;
        } else {
            let all = list.clone();
            content = content.child(click(
                center(466., 23., 78., L::t("def.clearAll"), 11., SUB),
                89700,
                cx,
                move |s, _, _| {
                    for t in all.clone() {
                        s.prefs.general.targets.change(t, false)
                    }
                },
            ));
        }
        for (i, t) in list.into_iter().enumerate() {
            let reason = List::protocol_blocked_reason(&t, &preview);
            let h = if reason.is_empty() { 36. } else { 56. };
            let mut item = panel(15., row, 490., h, 6., CARD)
                .child(icon(16., h / 2., "\u{e735}", 12., TEAL))
                .child(txt(31., 18., 380., t.label(), 12.5, INK))
                .child(click(
                    center(450., h / 2., 68., L::t("def.remove"), 11., SUB),
                    900_000 + i,
                    cx,
                    move |s, _, _| s.prefs.general.targets.change(t.clone(), false),
                ));
            if !reason.is_empty() {
                item = item.child(txt(31., 37., 380., reason, 11., 0xc87a19));
            }
            content = content.child(item);
            row += h + 6.;
        }
        let select = panel(15.,pick_y,416.,32., skin::button_radius(), skin::DIALOG)
            .child(txt(
                10.,
                14.,
                370.,
                pick.map(Target::label)
                    .unwrap_or_else(|| L::t("def.noNearby")),
                12.,
                INK,
            ))
            .child(icon(398., 14., "\u{e70d}", 9., SUB));
        let add = panel(439.,pick_y,66.,32., skin::button_radius(), skin::DIALOG).child(center(
            33.,
            14.,
            64.,
            L::t("def.add"),
            12.,
            INK,
        ));
        if let Some(pick) = pick.cloned() {
            let selected = pick.clone();
            content = content
                .child(click(select, 89701, cx, |s, _, _| {
                    let d = &mut s.prefs.general.targets;
                    d.open = !d.open;
                }))
                .child(click(add, 89702, cx, move |s, _, _| {
                    s.prefs.general.targets.change(pick.clone(), true)
                }));
            if draft.open {
                let h = nearby.len().min(5) as f32 * 30. + 8.;
                let top = if y + pick_y + f32::from(self.scroll.offset().y) > h {
                    pick_y-4.-h
                } else {
                    pick_y+36.
                };
                let mut menu = panel(15., top, 416., h, 6., CARD)
                    .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
                    .id("nearby-targets")
                    .overflow_y_scroll()
                    .occlude()
                    .on_mouse_down_out(cx.listener(|s, _, _, cx| {
                        s.prefs.general.targets.open = false;
                        cx.notify()
                    }));
                for (i, t) in nearby.into_iter().enumerate() {
                    let chosen = t.same(&selected);
                    let option = at(4., 4. + i as f32 * 30., 406., 30.)
                        .shape(Part::Chip, 5.)
                        .when(chosen, |d| d.bg(rgb(TINT)))
                        .when(!chosen, |d| d.hover(|s| s.bg(rgb(TINT))))
                        .child(txt(7., 15., 390., t.label(), 12., if chosen { TEAL } else { INK }));
                    menu = menu.child(press(option, 910_000 + i, cx, move |s, _, _| {
                        let d = &mut s.prefs.general.targets;
                        d.choice = Some(t.clone());
                        d.open = false;
                    }));
                }
                content = content.child(menu);
            }
        } else {
            content = content.child(select.opacity(0.5)).child(add.opacity(0.5));
        }
        cards
            .h(px(y + row + 26.))
            .child(panel(16., y, 520., row + 10., 8., CARD).child(content))
    }
}
#[cfg(test)]
mod tests {
    use super::{candidates, json, Targets};
    #[test]
    fn draft_merges_external_edits_and_keeps_unknown_protocols() {
        let mut draft = Targets::default();
        let peers = json!([{"protocol":"airdrop","name":" Phone "},{"protocol":"airdrop","name":"Phone"},{"protocol":"localsend","name":"Phone","id":"abc"},{"protocol":"quickshare","name":"tablet","forAsk":true}]);
        let nearby = candidates(peers.as_array().unwrap(), &[]);
        assert_eq!(nearby.len(), 2);
        draft.change(nearby[1].clone(), true);
        let raw = vec!["airdrop\nPhone\nPhone".into(), "custom\nxyz\npc".into()];
        let mut p = json!({});
        draft.patch(&raw, &mut p);
        assert_eq!(
            p["DefaultDevices"],
            json!([raw[0], "localsend\nabc\nPhone", raw[1]])
        );
        draft.change(nearby[1].clone(), false);
        assert_eq!(draft.current(&raw), nearby[..1]);
    }
}
