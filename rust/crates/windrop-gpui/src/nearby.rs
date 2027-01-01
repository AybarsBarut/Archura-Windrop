// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use radar::{arc, disc, node, pointer};
fn default_badge(x:f32,y:f32)->Div{
    disc(x,y,8.,TEAL).border(px(1.5)).border_color(rgb(BG)).child(icon(6.5,6.5,"\u{e735}",8.,ON_ACCENT))
}
pub(super) fn field<'a>(v: &'a serde_json::Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub(super) fn peer_status(peer: &serde_json::Value) -> std::borrow::Cow<'_, str> {
    let ask=&peer["ask"];
    if peer["confirmCancel"]==true { std::borrow::Cow::Owned(L::t("nearby.confirmCancel")) }
    else if !field(ask,"id").is_empty() {
        std::borrow::Cow::Borrowed(field(ask,if ask["receiving"]==true {"status"}else{"wants"}))
    }else{
        let status=field(peer,"status");
        std::borrow::Cow::Borrowed(if status.is_empty(){field(peer,"protocolLabel")}else{status})
    }
}

// Place side offers outside the central computer's 80px exclusion zone.
fn offer_span(w:f32, h:f32, x:f32, top:f32, height:f32, wide:bool) -> (f32,f32) {
    let mid = w * 0.5;
    let hub = super::radar::hub_y(h);
    let near_hub = top < hub + 54. && top + height > hub - 40.;
    let width = if wide { 224. } else { 140. };
    if !near_hub || mid < 180. {
        return ((x - width * 0.5).clamp(4., (w - width - 4.).max(4.)),width);
    }
    let width = width.min(mid - 47.);
    let left = if x >= mid - 6. {
        (x - width*0.5).max(mid + 40.).min(w - width - 7.)
    } else {
        (x - width*0.5).min(mid - 40. - width).max(7.)
    };
    (left,width)
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn radar_request_clears_hub_and_panel_edges() {
    for x in [56.,108.,189.,275.,328.] {
        for wide in [false,true] {
            let (left,width) = offer_span(386.,376.,x,151.,94.,wide);
            assert!(left >= 7. && left + width <= 379.);
            assert!(left >= 233. || left + width <= 153.);
        }
    }
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn grid_cards_fit_width_across_columns_and_densities() {
    use skin::{Density, GridColumns, Layout};
    for density in [Density::Compact, Density::Comfortable, Density::Spacious] {
        for spec in [
            GridColumns::Fixed(1),
            GridColumns::Fixed(2),
            GridColumns::Fixed(3),
            GridColumns::Fixed(4),
            GridColumns::Auto,
        ] {
            let layout = Layout {
                grid_columns: spec,
                density,
                ..Layout::default()
            };
            let (card_h, gap) = layout.grid_metrics();
            for w in [396., 480., 640.] {
                let cols = layout.resolve_grid_columns(w);
                assert!((1..=4).contains(&cols));
                let card_w = (w - gap * (cols - 1) as f32) / cols as f32;
                assert!(card_w >= 100., "card too narrow: w={w} cols={cols} card_w={card_w}");
                let right = (cols - 1) as f32 * (card_w + gap) + card_w;
                assert!((right - w).abs() < 0.01);
                assert!(card_h >= 128.);
            }
        }
    }
}

pub(super) fn transferring(p: &serde_json::Value) -> bool {
    let ask = &p["ask"];
    let incoming = !field(ask, "id").is_empty();
    (incoming && ask["receiving"] == true)
        || (p["busy"] == true && (incoming || p["state"] != "sent"))
}

impl Ui {
    pub fn nearby(
        &self,
        mut d: Div,
        w: f32,
        h: f32,
        r: f32,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let peers = &self.state.devices;
        let n = peers.len();
        if n == 0 {
            let (title, hint) = if self.live.is_none() && !self.demo {
                (L::t("demo.readOnly"), String::new())
            } else if self.state.version == 0 {
                (windrop_core::l10n::L::t("status.starting"), String::new())
            } else if self.state.online {
                (
                    windrop_core::l10n::L::t("radar.looking"),
                    windrop_core::l10n::L::t("radar.lookingHint"),
                )
            } else if self.state.options.iter().take(6).all(|x| !*x)
                && self.state.options.get(preferences::MTA_V1_OPTION) != Some(&true)
            {
                (
                    windrop_core::l10n::L::t("airdrop.off"),
                    L::t("radar.offProtocolHint"),
                )
            } else {
                (
                    L::t("radar.waitingService"),
                    L::t("radar.waitingServiceHint"),
                )
            };
            return d
                .child(strong(center(w / 2., h - 42., w, title, 13., INK)))
                .child(center(w / 2., h - 23., w, hint, 12., SUB));
        }
        let layout = skin::layout();
        let cols = layout.resolve_grid_columns(w);
        let (grid_h, grid_gap) = layout.grid_metrics();
        let grid_stride = grid_h + grid_gap;
        let (list_h, list_gap) = layout.list_metrics();
        let list_stride = list_h + list_gap;
        let radar = self.mode == 0 && n <= 8;
        let grid = self.mode == 2;
        let mut list = div().relative().w(px(w)).h(px(if grid {
            (n.div_ceil(cols) as f32 * grid_stride - grid_gap).max(0.)
        } else {
            (n as f32 * list_stride - list_gap).max(0.)
        }));
        let mut bubbles = vec![];
        for (i, p) in peers.iter().enumerate() {
            let id = field(p, "id");
            let ask = &p["ask"];
            let rid = field(ask, "id");
            let incoming = !rid.is_empty();
            let waiting = incoming && ask["receiving"] != true;
            let name = field(p, "name").to_owned();
            let glyph = match field(p, "deviceKind") {
                "laptop" => "\u{e7f8}",
                "desktop" => "\u{e7f4}",
                "tablet" => "\u{e70a}",
                "camera" => "\u{e722}",
                _ => "\u{e8ea}",
            };
            let receiving = incoming && !waiting;
            let done = !incoming && p["state"] == "sent";
            let busy = p["busy"] == true;
            let unsupported = p["unsupported"] == true;
            let color = if done {
                GREEN
            } else if p["state"] == "failed" {
                skin::FAILED
            } else if p["state"] == "declined" {
                skin::DECLINED
            } else if waiting || p["state"] == "asking" {
                skin::ASKING
            } else if busy || incoming {
                skin::SENDING
            } else {
                SUB
            };
            let track = self.tracks.get(id);
            let animated = !self.still;
            let hover=track.map_or(0.,|p|p.highlight(!animated));
            let age = track.map_or(1., |t| t.born.elapsed().as_secs_f32());
            let offer = track.map_or(1., |t| t.offer.elapsed().as_secs_f32());
            let enter = if animated {
                motion::ease(age / 0.2)
            } else {
                1.
            };
            let fade = if animated {
                motion::ease(offer / 0.2)
            } else {
                1.
            };
            let progress = track.map_or(0., |t| t.value(receiving, !animated));
            let status=peer_status(p).into_owned();
            if animated
                && ((radar
                    && (waiting && offer < 2.4
                        || age < 0.2))
                    || track.is_some_and(motion::Peer::moving))
            {
                win.request_animation_frame()
            }
            if radar {
                let (dx, dy) = track.map_or_else(|| node(i, n, r), |t| t.position(r, self.still));
                let (caption_dx,label_width)=super::radar::caption_box(dx,dy,w,n,r);
                let caption_x=56.+caption_dx-dx;
                let status=super::radar::radar_status(p,label_width,cx);
                let (x, y) = (w / 2. + dx, super::radar::hub_y(h) + dy);
                let t = if done && animated {
                    track.map_or(1., |p| p.completed.elapsed().as_secs_f32())
                } else {
                    1.
                };
                let scale = (0.9 + 0.1 * enter)
                    * track.map_or(1., |p| p.grow(!animated))
                    * motion::peer_pop(t);
                let mut item = at(x - 56., y - 29., 112., 93.).opacity(
                    if (p["stale"] == true || unsupported) && !incoming && !busy {
                        if unsupported { 0.72 } else { 0.45 }
                    } else if animated {
                        (age / 0.2).min(1.)
                    } else {
                        1.
                    },
                );
                if hover>0. && !waiting {
                    item=item.child(parts::halo(Part::Avatar,56.,29.,31.*scale,TINT).opacity(hover));
                }
                if waiting {
                    item = item.child(parts::halo(
                        Part::Avatar,
                        56.,
                        29.,
                        32.5 * if animated && offer<2.4 { motion::breathe(offer) } else { 0.94 },
                        0xe0eceb,
                    ))
                }
                item = item.child(
                    parts::badge(
                        Part::Avatar, 56., 29., 25. * scale, 0xffffff,
                        if p["state"] == "declined" { 2. } else { 1. },
                        0xd1d1d1,
                        if p["state"] == "declined" {
                            Some(0x707070)
                        } else {
                            // A themed outline turns green itself; the round one below cannot fit it.
                            (done && parts::get(Part::Avatar).is_some()).then_some(GREEN)
                        },
                    ),
                );
                item = item.children(parts::frame_art(56., 29., 31. * scale));
                if done {
                    let r = 25. * scale;
                    item = item.when(parts::get(Part::Avatar).is_none(), |item| item.child(
                        at(56. - r, 29. - r, 2. * r, 2. * r)
                            .rounded_full()
                            .border(px(2.))
                            .border_color(rgb(GREEN))
                            .opacity(0.4 + 0.6 * (t / 0.16).min(1.)),
                    ));
                    if t < 0.24 {
                        item = item.child(arc(56., 29., 22.5 * scale, 1.).opacity(1. - t / 0.24));
                    }
                    item = item.child(super::radar::check(scale, t));
                    if (0.08..0.78).contains(&t) {
                        item = item.child(super::radar::wave(56., 29., r, t - 0.08));
                    }
                }
                item = item
                    .child(icon(56., 29., glyph, 19. * scale, if unsupported { SUB } else { INK }).opacity(if done {
                        1. - (t / 0.12).min(1.)
                    } else {
                        1.
                    }))
                    .child(center(caption_x, 67., label_width.min(124.), name, 12.5, INK).font_weight(FontWeight::MEDIUM));
                if !waiting {
                    item = item.child(numeric(center(caption_x, 85., label_width, status, 11.5, color)))
                }
                if transferring(p) {
                    item = item.child(super::radar::ring(
                        56.,
                        29.,
                        22.5 * scale,
                        progress,
                        if animated { age } else { 0. },
                    ).id(("progress", i)).role(Role::ProgressIndicator)
                        .aria_label(client::device_label(p)).aria_min_numeric_value(0.)
                        .aria_max_numeric_value(100.).aria_numeric_value((progress*100.).round() as f64));
                }
                if p["isDefault"]==true {item=item.child(default_badge(56.+19.*scale,29.-19.*scale));}
                d = d.child(self.device(item, i, p, cx));
                if waiting {
                    let k = 0.93 + 0.07 * fade;
                    let alpha = if animated { (offer / 0.2).min(1.) } else { 1. };
                    let text = field(ask, "wants");
                    let wide = text.chars().count() > 11;
                    let bh = if !wide { 70. } else if n == 4 { 76. } else { 94. };
                    let below = y < bh + if self.page == Main { 55. } else { 35. };
                    let top = if below { y + 55. } else { y - 36. - bh };
                    let (left, bw) = offer_span(w, h, x, top, bh, wide);
                    // With a single sender, point sideways at the avatar instead
                    // of letting the tail float over an empty part of the orbit.
                    let bw = if n == 1 { bw.min((w - x - 46.).max(116.)) } else { bw };
                    let side = n == 1 && x + 39. + bw <= w - 5.;
                    let left = if side { x + 39. } else { left + bw * (1. - k) * 0.5 };
                    let top = if side {
                        // End above the sender's name, including long names.
                        (y + 24. - bh * k).max(8.)
                    } else if below { top } else { top + bh * (1. - k) };
                    let (bw, bh) = (bw * k, bh * k);
                    let tip = x.clamp(left + 15., left + bw - 15.);
                    let (surface, content) = motion::popup_alphas(alpha);
                    let mut bg = rgb(BG);
                    bg.a *= surface;
                    let mut frame = rgb(0x45958f);
                    frame.a *= surface;
                    let bubble = at(left, top, bw, bh)
                        .bg(bg)
                        .border_1()
                        .border_color(frame)
                        .shape(Part::Popup, 10. * k)
                        .shadow(motion::popup_shadow(alpha))
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .opacity(content)
                                .child(
                                    at(
                                        6. * k,
                                        if wide && n == 4 { 3. * k } else if wide { 8. * k } else { 12. * k },
                                        bw - 12. * k,
                                        bh - 42. * k,
                                    )
                                    .overflow_hidden()
                                    .text_center()
                                    .text_color(rgb(INK))
                                    .text_size(px(12. * k))
                                    .line_height(px(17. * k))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(text.to_string()),
                                )
                                .child(self.answer(
                                    i,
                                    rid,
                                    true,
                                    8. * k,
                                    bh - 38. * k,
                                    bw / 2. - 12. * k,
                                    k,
                                    cx,
                                ))
                                .child(self.answer(
                                    i,
                                    rid,
                                    false,
                                    bw / 2. + 2. * k,
                                    bh - 38. * k,
                                    bw / 2. - 12. * k,
                                    k,
                                    cx,
                                )),
                        );
                    bubbles.push(bubble);
                    let arrow = if side {
                        pointer(left, y.clamp(top + 15., top + bh - 15.), false, true)
                    } else {
                        pointer(tip, top + if below { 0. } else { bh }, !below, false)
                    };
                    bubbles.push(arrow.opacity(alpha));
                }
            } else {
                let (x, y, width, height) = if grid {
                    let card_w = (w - grid_gap * (cols - 1) as f32) / cols as f32;
                    (
                        (i % cols) as f32 * (card_w + grid_gap),
                        (i / cols) as f32 * grid_stride,
                        card_w,
                        grid_h,
                    )
                } else {
                    (0., i as f32 * list_stride, w, list_h)
                };
                let mut row = panel(x, y + 4.*(1.-enter), width, height, 8., if waiting { TINT } else { CARD })
                    .border_color(if waiting { rgb(TEAL) } else { skin::hairline() })
                    .restyle(Part::Card)
                    .opacity(if unsupported && !incoming && !busy { 0.75 * enter } else { enter });
                if hover>0. && !waiting && !unsupported {
                    row=row.child(at(0.,0.,width-2.,height-2.).shape(Part::Chip, 7.).bg(rgb(TINT)).opacity(hover*0.6));
                }
                let a = if grid { width / 2. } else { 30. };
                let avatar_y = if grid {
                    if height < 136. { 24. } else { 29. }
                } else {
                    height * 0.5 - 1.
                };
                row = row
                    .child(parts::halo(Part::Avatar, a, avatar_y, 18.*(0.9+0.1*enter), if unsupported { BG } else { TINT }))
                    .child(icon(a, avatar_y, glyph, 15.*(0.9+0.1*enter), if unsupported { SUB } else { TEAL }));
                if grid {
                    let name_y = avatar_y + if height < 136. { 30. } else { 33. };
                    let status_y = name_y + if height < 136. { 17. } else { 20. };
                    if p["isDefault"]==true {row=row.child(default_badge(a+13.,avatar_y - 13.));}
                    row = row
                        .child(strong(center(a, name_y, width - 8., name, 13., INK)))
                        .child(numeric(center(a, status_y, width - 8., status, 12., color)))
                } else {
                    let pinned=p["isDefault"]==true;
                    let title_y = (height * 0.5 - 22.).max(4.);
                    let status_y = height * 0.5 + 9.;
                    let mut title=at(60.,title_y,width-if waiting {212.} else {184.},22.).flex().items_center().gap(px(5.)).overflow_hidden();
                    if pinned {title=title.child(div().font_family(icon_face()).child(label("\u{e735}",11.,TEAL)));}
                    title=title.child(label(name,13.,INK).font_weight(FontWeight::SEMIBOLD).truncate());
                    if pinned {title=title.child(div().flex_none().px(px(5.)).shape(Part::Chip, 4.).bg(rgb(TINT)).child(label(windrop_core::l10n::L::t("def.badge"),10.,TEAL)));}
                    row = row
                        .child(title)
                        .child(numeric(txt(
                            60.,
                            status_y,
                            width - 184.,
                            if status.is_empty() {
                                field(p, "protocolLabel").into()
                            } else {
                                status
                            },
                            12.,
                            color,
                        )))
                }
                let by = if grid { height - 42. } else { height * 0.5 - 14. };
                if waiting {
                    if grid {
                        let gap = 6.;
                        let aw = ((width - 14. - gap) * 0.5).clamp(38., 64.);
                        let dw = ((width - 14. - gap) * 0.5).clamp(38., 64.);
                        let ax = (width - aw - gap - dw) * 0.5;
                        row = row
                            .child(self.answer(i, rid, true, ax, by, aw, 1., cx))
                            .child(self.answer(i, rid, false, ax + aw + gap, by, dw, 1., cx))
                    } else {
                        let action_x = width - 146.;
                        row = row
                            .child(self.answer(i, rid, true, action_x, by, 64., 1., cx))
                            .child(self.answer(i, rid, false, action_x + 70., by, 64., 1., cx))
                    }
                } else if receiving || busy {
                    let bar_w = if grid { (width - 20.).clamp(60., 96.) } else { 96. };
                    row = row.child(
                        at(if grid { a - bar_w * 0.5 } else { width - 110. }, by + 10., bar_w, 6.)
                            .bg(rgb(EDGE))
                            .shape(Part::Progress, parts::ROUND)
                            .id(("progress", i)).role(Role::ProgressIndicator).aria_label(client::device_label(p))
                            .aria_min_numeric_value(0.).aria_max_numeric_value(100.)
                            .aria_numeric_value((progress*100.).round() as f64)
                            .child(at(0., 0., bar_w * progress, 6.).shape(Part::Progress, parts::ROUND).bg(rgb(TEAL))),
                    )
                } else if done {
                    row = row.child(icon(if grid { a } else { width - 36. },
                        by + 12., "\u{e73e}", 15., GREEN))
                } else if !incoming && !unsupported {
                    let send_w = if grid { (width - 16.).clamp(48., 64.) } else { 64. };
                    row = row.child(button(
                        if grid { a - send_w * 0.5 } else { width - 75. }, by, send_w, 26.,
                        windrop_core::l10n::L::t("dev.send"), false,
                    ))
                }
                if waiting || incoming {
                    list = list.child(row)
                } else {
                    list = list.child(self.device(row, i, p, cx))
                }
            }
        }
        if !radar {
            let room = parts::card_trim();
            return d.child(
                at(-room, -room, w + 2. * room, h + 2. * room)
                    .id("peers")
                    .track_scroll(&self.peers)
                    .overflow_y_scroll()
                    .child(div().p(px(room)).child(list.on_scroll(cx.listener(Self::wheel_peer)))),
            );
        }
        d.children(bubbles)
    }
}
