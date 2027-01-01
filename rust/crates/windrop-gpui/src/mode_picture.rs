// SPDX-License-Identifier: GPL-2.0-only
//! What each networking mode does to the two links of this PC: the internet
//! and nearby phones. Settings draws the links; the quick panel shows icons.
use super::*;
use windrop_core::l10n::L;
use serde_json::Value;

pub const WIDTH: f32 = 224.;
const STRIP: f32 = 30.;
const PHASE: f32 = 16.;
const LINK: f32 = 78.;

/// Display order. Service commands use these names, never the position.
pub const ORDER: [&str; 4] = ["concurrent", "ondemand", "dedicated", "off"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Link {
    Up,
    Waiting,
    Down,
}
struct Phase {
    title: &'static str,
    net: (Link, &'static str),
    air: (Link, &'static str),
}
const ONLINE: (Link, &str) = (Link::Up, "mode.pic.online");
const OFFLINE: (Link, &str) = (Link::Down, "mode.pic.offline");
const READY: (Link, &str) = (Link::Up, "mode.pic.ready");

fn phases(mode: &str) -> Vec<Phase> {
    let one = |net, air| vec![Phase { title: "", net, air }];
    match mode {
        "concurrent" => one(ONLINE, READY),
        "dedicated" => one(OFFLINE, READY),
        "ondemand" => vec![
            Phase {
                title: "mode.pic.idle",
                net: ONLINE,
                air: (Link::Waiting, "mode.pic.standby"),
            },
            Phase {
                title: "mode.pic.sharing",
                net: OFFLINE,
                air: (Link::Up, "mode.pic.sending"),
            },
        ],
        _ => one(ONLINE, (Link::Down, "mode.pic.hidden")),
    }
}

/// Why the simultaneous mode is running on demand instead, if it is.
pub fn fallback(wifi: &Value) -> Option<&'static str> {
    (wifi["mode"] == "concurrent" && wifi["effectiveMode"] == "ondemand").then(|| {
        if wifi["concurrentFallback"].as_str().unwrap_or_default().is_empty() {
            "mode.fallback.card"
        } else {
            "mode.fallback.wifi"
        }
    })
}

/// False for the simultaneous mode when the card in use cannot do it, and
/// false for all AirDrop modes in LAN-share-only installs. An older service
/// does not say, and a PC without a known card keeps every choice.
pub fn selectable(wifi: &Value, mode: &str) -> bool {
    if wifi["lanOnly"] == true {
        return false;
    }
    mode != "concurrent" || wifi["concurrentSupported"] != false
}

pub fn height(mode: &str) -> f32 {
    phases(mode)
        .iter()
        .map(|p| STRIP + if p.title.is_empty() { 0. } else { PHASE })
        .sum()
}

// Colour is never the only cue: a live link is solid, a waiting one is dashed,
// and a missing one is dashed with a cross in the gap.
fn link(x: f32, y: f32, (state, text): (Link, &str)) -> Div {
    let color = match state {
        Link::Up => TEAL,
        Link::Waiting => SUB,
        Link::Down => RED,
    };
    let mut d = at(x, y, LINK, STRIP).child(center(LINK / 2., 7., LINK, L::t(text), 11., color));
    if state == Link::Up {
        return d.child(at(0., 18., LINK, 2.).rounded(px(1.)).bg(rgb(color)));
    }
    let mut left = 0.;
    while left + 6. <= LINK {
        let gap = state == Link::Down && left + 6. > LINK / 2. - 8. && left < LINK / 2. + 8.;
        if !gap {
            d = d.child(at(left, 18., 6., 2.).rounded(px(1.)).bg(rgb(color)));
        }
        left += 9.;
    }
    d.when(state == Link::Down, |d| {
        d.child(icon(LINK / 2., 19., "\u{e711}", 8., color))
    })
}

/// Internet, this PC and a phone, joined by the two links.
pub fn picture(x: f32, y: f32, mode: &str) -> Div {
    let mut d = at(x, y, WIDTH, height(mode));
    let mut top = 0.;
    for phase in phases(mode) {
        if !phase.title.is_empty() {
            d = d.child(txt(2., top + 8., WIDTH, L::t(phase.title), 11., SUB));
            top += PHASE;
        }
        for (center_x, glyph) in [(10., "\u{e774}"), (112., "\u{e7f8}"), (214., "\u{e8ea}")] {
            d = d.child(icon(center_x, top + 19., glyph, 16., INK));
        }
        d = d
            .child(link(22., top, phase.net))
            .child(link(124., top, phase.air));
        top += STRIP;
    }
    d
}

fn slash(x: f32, y: f32) -> Div {
    at(x - 8., y - 8., 16., 16.).child(
        canvas(
            |_, _, _| (),
            |b, _, w, _| {
                let mut path = PathBuilder::stroke(px(1.6));
                path.move_to(b.origin + point(px(2.), px(2.)));
                path.line_to(b.origin + point(px(14.), px(14.)));
                if let Ok(shape) = path.build() {
                    w.paint_path(shape, rgb(RED))
                }
            },
        )
        .size_full(),
    )
}

/// Wi-Fi and AirDrop while idle, 36px wide, for one 32px menu row.
pub fn badges(x: f32, y: f32, mode: &str) -> Div {
    let all = phases(mode);
    let color = |state| if state == Link::Up { TEAL } else { SUB };
    let (net, air) = (all[0].net.0, all[0].air.0);
    at(x, y - 10., 36., 20.)
        .child(icon(8., 10., "\u{e701}", 14., color(net)))
        .child(radar::mark(27., 10., color(air)))
        .when(net == Link::Down, |d| d.child(slash(8., 10.)))
        .when(air == Link::Down, |d| d.child(slash(27., 10.)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn pictures_match_what_each_mode_does() {
        let states = |mode| {
            phases(mode)
                .iter()
                .map(|p| (p.net.0, p.air.0))
                .collect::<Vec<_>>()
        };
        use Link::*;
        assert_eq!(states("concurrent"), [(Up, Up)]);
        assert_eq!(states("ondemand"), [(Up, Waiting), (Down, Up)]);
        assert_eq!(states("dedicated"), [(Down, Up)]);
        assert_eq!(states("off"), [(Up, Down)]);
        assert!(height("ondemand") > 2. * height("off"));
    }

    #[::core::prelude::v1::test]
    fn only_a_card_without_it_blocks_the_simultaneous_mode() {
        assert!(selectable(&json!({}), "concurrent"));
        assert!(selectable(&json!({"concurrentSupported":true}), "concurrent"));
        let wifi = json!({"concurrentSupported":false});
        assert!(!selectable(&wifi, "concurrent"));
        assert!(["ondemand", "dedicated", "off"].iter().all(|m| selectable(&wifi, m)));
        let lan = json!({"lanOnly":true,"mode":"off"});
        assert!(ORDER.iter().all(|m| !selectable(&lan, m)));
    }

    #[::core::prelude::v1::test]
    fn fallback_is_reported_only_while_it_happens() {
        let mut wifi = json!({"mode":"concurrent","effectiveMode":"concurrent"});
        assert_eq!(fallback(&wifi), None);
        wifi["effectiveMode"] = json!("ondemand");
        assert_eq!(fallback(&wifi), Some("mode.fallback.card"));
        wifi["concurrentFallback"] = json!("enterprise");
        assert_eq!(fallback(&wifi), Some("mode.fallback.wifi"));
        wifi["mode"] = json!("ondemand");
        assert_eq!(fallback(&wifi), None);
        assert_eq!(fallback(&json!(null)), None);
    }
}
