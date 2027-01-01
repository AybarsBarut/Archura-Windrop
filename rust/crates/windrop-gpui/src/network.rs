// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::{l10n::L, trusted_senders};
use serde_json::{Value, json};

const MODES: [&str; 4] = mode_picture::ORDER;
const ACCEPT: [&str; 3] = ["off", "contacts", "everyone"];
const IDLE: [u64; 4] = [15, 30, 60, 90];

#[derive(Clone, Default)]
pub struct Preferences {
    mode: Option<usize>,
    keep: Option<bool>,
    quick: Option<bool>,
    idle: Option<usize>,
    accept: Option<usize>,
    media_mode: Option<usize>,
    heic: Option<bool>,
    added: Vec<String>,
    removed: Vec<String>,
    pub picking: bool,
}
impl Preferences {
    fn devices(&self, s: &live::Snapshot) -> Vec<String> {
        let mut list = s
            .trusted
            .iter()
            .filter(|v| !self.removed.iter().any(|r| trusted_senders::covers(r, v)))
            .cloned()
            .collect::<Vec<_>>();
        for v in &self.added {
            if !list.contains(v) {
                list.push(v.clone())
            }
        }
        list
    }
    pub fn collect(&self, s: &live::Snapshot, patch: &mut Value, out: &mut Vec<Value>) {
        let frame = &s.wifi;
        if frame["lanOnly"] != true {
            if let Some(i) = self.mode {
                if frame["mode"] != MODES[i] {
                    out.push(json!({"do":"mode","mode":MODES[i]}))
                }
            }
            if let Some(v) = self.keep {
                if v != (frame["keepWindowsMac"] != false) {
                    out.push(json!({"do":"keep-windows-mac","on":v}))
                }
            }
            if let Some(v) = self.quick {
                if v != (frame["quickReleaseOnDemand"] == true) {
                    out.push(json!({"do":"quick-release-ondemand","on":v}))
                }
            }
            if let Some(i) = self.idle {
                if frame["idleSeconds"].as_u64().unwrap_or(90) != IDLE[i] {
                    out.push(json!({"do":"idle-seconds","seconds":IDLE[i]}))
                }
            }
        }
        if let Some(i) = self.accept {
            if s.auto_accept != ACCEPT[i] {
                patch["AutoAcceptMode"] = json!(ACCEPT[i]);
                patch["Ask"] = json!(i != 2)
            }
        }
        if let Some(v) = self.media_mode {
            if v != s.media_mode {
                patch["MediaFormat"] = json!(["compatible", "original", "split"][v])
            }
        }
        if let Some(v) = self.heic {
            if v != s.heic {
                patch["AutoConvertHeic"] = json!(v)
            }
        }
        let list = self.devices(s);
        if list != s.trusted {
            patch["AlwaysAccept"] = json!(list)
        }
    }
}
fn segment(
    x: f32,
    y: f32,
    widths: &[f32],
    items: &[String],
    chosen: usize,
    group: usize,
    cx: &mut Context<Ui>,
) -> Div {
    let mut bar = panel(x, y, widths.iter().sum::<f32>() + 6., 30., 8., skin::DIALOG);
    let mut left = 2.;
    for (i, (title, size)) in items.iter().zip(widths).enumerate() {
        let selected = chosen == i;
        let row = at(left, 2., *size, 24.)
            .shape(Part::Chip, 6.)
            .when(selected, |v| {
                v.bg(rgb(TINT)).font_weight(FontWeight::SEMIBOLD)
            })
            .child(center(
                *size / 2.,
                12.,
                *size,
                title.clone(),
                12.,
                if selected { TEAL } else { SUB },
            ));
        bar = bar.child(click(row, 83000 + group * 10 + i, cx, move |s, _, _| {
            let n = &mut s.prefs.network;
            match group {
                0 => n.idle = Some(i),
                1 => n.accept = Some(i),
                _ => n.media_mode = Some(i),
            }
        }));
        left += size;
    }
    bar
}
impl Ui {
    pub fn network_page(&self, cx: &mut Context<Self>) -> Div {
        let n = &self.prefs.network;
        let state = &self.state;
        let frame = &state.wifi;
        let selected = n.mode.unwrap_or_else(|| {
            MODES
                .iter()
                .position(|k| frame["mode"] == *k)
                .unwrap_or_default()
        });
        let mut top = 16.;
        let mut d = div().relative().w_full();
        let mut modes = forms::Group::new().title(L::t("set.network"));
        if frame["lanOnly"] == true {
            modes.row(cx, L::t("lan.noAir"), L::t("lan.hint"), 0., false);
        } else {
        for (i, mode) in MODES.into_iter().enumerate() {
            let key = format!("mode.{mode}");
            let on = i == selected;
            let mut hint = L::t(&format!("{key}.hint"));
            // The mode in use stays readable; it says what runs instead.
            let enabled = on || mode_picture::selectable(frame, mode);
            if !enabled {
                hint = L::t("mode.concurrent.unsupported");
            } else if mode == "concurrent" && mode_picture::selectable(frame, mode) {
                hint = format!("{} · {hint}", L::t("mode.recommended"));
            }
            let more = match mode {
                _ if !on => String::new(),
                "concurrent" => L::t(mode_picture::fallback(frame).unwrap_or("mode.concurrent.more")),
                "ondemand" => L::t("mode.ondemand.more"),
                _ => String::new(),
            };
            modes.picture_choice(
                L::t(&key),
                hint,
                more,
                on,
                enabled,
                mode,
                83100 + i,
                cx,
                move |s, _, _| s.prefs.network.mode = Some(i),
            );
        }
        modes.height += 4.;
        let keep = n.keep.unwrap_or(frame["keepWindowsMac"] != false);
        let quick = n.quick.unwrap_or(frame["quickReleaseOnDemand"] == true);
        let idle = n.idle.unwrap_or_else(|| {
            IDLE.iter()
                .position(|v| *v >= frame["idleSeconds"].as_u64().unwrap_or(90))
                .unwrap_or(3)
        });
        match MODES[selected] {
            "concurrent" => {
                let y = modes.row(
                    cx,
                    L::t("set.keepMac"),
                    L::t("set.keepMac.short"),
                    40.,
                    true,
                );
                modes.child(accessibility::toggle(click(
                    pages::toggle(482., y - 10., keep, self.still),
                    83110,
                    cx,
                    move |s, _, _| s.prefs.network.keep = Some(!keep),
                ), L::t("set.keepMac"), keep));
            }
            "ondemand" => {
                let y = modes.row(
                    cx,
                    L::t("set.quickRelease"),
                    L::t("set.quickRelease.short"),
                    40.,
                    true,
                );
                modes.child(accessibility::toggle(click(
                    pages::toggle(482., y - 10., quick, self.still),
                    83111,
                    cx,
                    move |s, _, _| s.prefs.network.quick = Some(!quick),
                ), L::t("set.quickRelease"), quick));
                let y = modes.row(
                    cx,
                    L::t("set.idleTimeout"),
                    L::t("set.idleTimeout.short"),
                    150.,
                    true,
                );
                modes.child(segment(
                    370.,
                    y - 15.,
                    &[36.; 4],
                    &IDLE.map(|n| format!("{n}s")),
                    idle,
                    0,
                    cx,
                ));
            }
            _ => {}
        }
        }
        d = modes.place(d, &mut top);
        let accept = n.accept.unwrap_or_else(|| {
            ACCEPT
                .iter()
                .position(|v| state.auto_accept == *v)
                .unwrap_or(0)
        });
        let media_mode = n.media_mode.unwrap_or(state.media_mode);
        let heic = n.heic.unwrap_or(state.heic);
        let mut receive = forms::Group::new();
        let mut media = forms::Group::new().title(L::t("set.mediaTitle"));
        for (group, parent, key, values, chosen) in [
            (
                1,
                &mut receive,
                "set.autoAccept",
                ACCEPT
                    .map(|v| L::t(&format!("set.autoAccept.{v}")))
                    .to_vec(),
                accept,
            ),
            (
                2,
                &mut media,
                "set.mediaFormat",
                vec![L::t("set.media.compatible"), L::t("set.media.original"), L::t("set.media.split")],
                media_mode,
            ),
        ] {
            let widths: Vec<_> = values
                .iter()
                .map(|v| {
                    forms::grid(pages::measure_text(cx, v, 12., FontWeight::SEMIBOLD) + 24.)
                        .clamp(56., 144.)
                })
                .collect();
            let w = widths.iter().sum::<f32>() + 6.;
            let y = parent.height;
            let label = L::t(key);
            let stack = pages::measure_text(cx, &label, 13., FontWeight::SEMIBOLD) + w > 472.;
            let offset = if stack { 40. } else { 0. };
            let hint = thai::wrap(cx, L::t(&format!("{key}Hint")), 488., 12.);
            let lines = forms::height(cx, &hint, 488.);
            parent.append(
                offset + 60. + lines,
                div()
                    .child(strong(txt(
                        32.,
                        26.,
                        if stack { 488. } else { 476. - w },
                        label,
                        13.,
                        INK,
                    )))
                    .child(forms::note(32., 44. + offset, 488., lines, hint)),
            );
            parent.child(segment(
                if stack { 32. } else { 520. - w },
                y + 11. + offset,
                &widths,
                &values,
                chosen,
                group,
                cx,
            ));
        }
        for (key, index) in [
            ("set.autoHeic", 0),
            ("set.autoCopyText", 12),
            ("set.preserveTimestamps", 11),
        ] {
            let mid = media.row(cx, L::t(key), L::t(&format!("{key}Hint")), 40., false);
            if index == 0 {
                media.child(accessibility::toggle(click(
                    pages::toggle(482., mid - 10., heic, self.still),
                    83112,
                    cx,
                    move |s, _, _| s.prefs.network.heic = Some(!heic),
                ), L::t("set.autoHeic"), heic));
            } else {
                media.child(self.switch(index, mid - 10., cx));
            }
        }
        d = receive.place(d, &mut top);
        let trusted_top = top;
        let list = n.devices(state);
        let trusted_bottom = trusted_top + 64. + list.len().max(1) as f32 * 36.;
        top = trusted_bottom + forms::GAP;
        d = media.place(d, &mut top);
        let bottom = top;
        d = d
            .h(px(bottom + 16.))
            .child(panel(
                16.,
                trusted_top,
                520.,
                trusted_bottom - trusted_top,
                8.,
                CARD,
            ))
            .child(strong(txt(
                31.,
                trusted_top + 28.,
                385.,
                L::f("set.trustedCount", &[&list.len()]),
                13.,
                INK,
            )))
            .child(click(
                button(
                    464.,
                    trusted_top + 14.,
                    57.,
                    28.,
                    L::t("set.trustedAdd"),
                    false,
                ),
                83200,
                cx,
                |s, _, _| s.prefs.network.picking = true,
            ));
        if list.is_empty() {
            d = d.child(txt(
                31.,
                trusted_top + 68.,
                480.,
                L::t("set.trustedNone"),
                12.,
                SUB,
            ))
        }
        for (i, device) in list.iter().enumerate() {
            let key = device.clone();
            let y = trusted_top + 52. + i as f32 * 36.;
            d = d
                .child(txt(
                    31.,
                    y + 14.,
                    410.,
                    trusted_senders::label(device),
                    13.,
                    INK,
                ))
                .child(click(
                    button(464., y, 57., 28., L::t("set.remove"), false),
                    83300 + i,
                    cx,
                    move |s, _, _| {
                        let n = &mut s.prefs.network;
                        n.added.retain(|v| v != &key);
                        if !n.removed.contains(&key) {
                            n.removed.push(key.clone())
                        }
                    },
                ));
        }
        if n.picking {
            let recent = state
                .recent
                .iter()
                .filter(|v| trusted_senders::has_account(v) && !list.contains(v))
                .take(8)
                .collect::<Vec<_>>();
            let h = recent.len().max(1) as f32 * 32. + 8.;
            let menu_y = if trusted_top + f32::from(self.scroll.offset().y) > h {
                trusted_top + 10. - h
            } else {
                trusted_top + 46.
            };
            let mut popup = panel(231., menu_y, 290., h, 8., CARD)
                .restyle(Part::Popup).shadow(motion::popup_shadow(1.))
                .occlude();
            if recent.is_empty() {
                popup = popup.child(txt(12., 19., 268., L::t("set.trustedAddNone"), 12., SUB))
            }
            for (i, device) in recent.into_iter().enumerate() {
                let key = device.clone();
                popup = popup.child(press(
                    at(5., 4. + i as f32 * 32., 278., 32.)
                        .shape(Part::Chip, 5.)
                        .hover(|s| s.bg(rgb(TINT)))
                        .child(txt(
                            7.,
                            16.,
                            262.,
                            trusted_senders::label(device),
                            13.,
                            INK,
                        )),
                    83500 + i,
                    cx,
                    move |s, _, _| {
                        let n = &mut s.prefs.network;
                        n.removed.retain(|v| v != &key);
                        n.added.push(key.clone());
                        n.picking = false;
                    },
                ));
            }
            d = d
                .child(at(0., 0., 550., bottom + 16.).occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|s, _, _, cx| {
                        s.prefs.network.picking = false;
                        cx.notify()
                    }),
                ))
                .child(popup)
        }
        d
    }
}
#[cfg(test)]
mod tests {
    use super::{MODES, Preferences, json};
    #[test]
    fn split_media_roundtrip() {
        let mut s = crate::live::Snapshot::default();
        let mut prefs = Preferences::default();
        prefs.media_mode = Some(2);
        let mut patch = json!({});
        prefs.collect(&s, &mut patch, &mut vec![]);
        assert_eq!(patch["MediaFormat"], "split");
        s.media_mode = 2;
        patch = json!({});
        prefs.collect(&s, &mut patch, &mut vec![]);
        assert_eq!(patch, json!({}));
    }

    #[test]
    fn saves_explicit_edits_only() {
        let mut s = crate::live::Snapshot::default();
        s.wifi = json!({"mode":"off","idleSeconds":180,"keepWindowsMac":true});
        s.trusted = vec!["Original|Mac".into(), "AddedElsewhere|Phone".into()];
        let mut n = Preferences::default();
        let mut patch = json!({});
        let mut cmds = vec![];
        n.collect(&s, &mut patch, &mut cmds);
        assert!(cmds.is_empty());
        assert_eq!(patch, json!({}));
        n.mode = MODES.iter().position(|m| *m == "ondemand");
        n.idle = Some(2);
        n.keep = Some(false);
        n.quick = Some(true);
        n.accept = Some(1);
        n.removed.push("Original|Mac".into());
        n.added.push("Recent|Phone".into());
        n.collect(&s, &mut patch, &mut cmds);
        assert_eq!(cmds,json!([{"do":"mode","mode":"ondemand"},{"do":"keep-windows-mac","on":false},{"do":"quick-release-ondemand","on":true},{"do":"idle-seconds","seconds":60}]).as_array().unwrap().clone());
        n.mode = MODES.iter().position(|m| *m == "dedicated");
        let mut dedicated_cmds = vec![];
        let mut dedicated_patch = json!({});
        n.collect(&s, &mut dedicated_patch, &mut dedicated_cmds);
        assert_eq!(dedicated_cmds[0], json!({"do":"mode","mode":"dedicated"}));
        assert_eq!(
            patch,
            json!({"AutoAcceptMode":"contacts","Ask":true,"AlwaysAccept":["AddedElsewhere|Phone","Recent|Phone"]})
        );
    }

    #[test]
    fn lan_only_skips_airdrop_radio_commands_and_keeps_settings_patch() {
        let mut s = crate::live::Snapshot::default();
        s.wifi = json!({"lanOnly":true,"radio":"lan_only","mode":"off","effectiveMode":"off"});
        s.auto_accept = "off".into();
        let mut n = Preferences::default();
        n.mode = MODES.iter().position(|m| *m == "concurrent");
        n.keep = Some(false);
        n.quick = Some(true);
        n.idle = Some(1);
        n.accept = Some(1);
        let mut patch = json!({});
        let mut cmds = vec![];
        n.collect(&s, &mut patch, &mut cmds);
        assert!(cmds.is_empty());
        assert_eq!(patch, json!({"AutoAcceptMode":"contacts","Ask":true}));
    }
}
