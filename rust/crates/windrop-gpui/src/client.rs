// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_core::l10n::L;
use live::{Action, Snapshot};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
impl Ui {
    pub fn dispatch(&self, a: Action) {
        if let Some(l) = &self.live {
            l.send(a)
        }
    }
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(l) = self.live.clone() else { return };
        if self.page == Wifi {
            l.send(Action::Service(json!({"do":"wifi-scan"})))
        }
        let mut version = self.state.version;
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                if weak.upgrade().is_none() {
                    break;
                }
                if let Some(state) = l.changed(version) {
                    version = state.version;
                    if weak
                        .update(cx, |ui, cx| {
                            if skin::changed(&ui.state, &state) && skin::activate(&state) {
                                cx.refresh_windows();
                            }
                            if ui.page == Wifi {
                                ui.wlan.refresh(&ui.state, &state, cx);
                            }
                            if ui.page==Settings && ui.state.identity_revision!=state.identity_revision{
                                ui.read_existing(cx);
                            }
                            if ui.page==Main && ui.state.race["page"]!=state.race["page"] {
                                ui.race_nav=match state.race["page"].as_str(){
                                    Some("race")=>Some(true),Some("home")=>Some(false),_=>None,
                                };
                            }
                            if ui.page==Settings && ui.tab>=apps::FIRST &&
                                ui.state.apps.page(ui.tab).map(|p|(&p.owner,&p.doc["route"]))!=state.apps.page(ui.tab).map(|p|(&p.owner,&p.doc["route"])){
                                ui.scroll=ScrollHandle::new();
                                ui.glide=Default::default();
                                ui.thumb_drag=None;
                            }
                            ui.apply(state);
                            if let (Some([a, b]), Some([info, agent])) =
                                (&ui.prefs.headers, ui.prefs.initial_headers.take())
                            {
                                a.update(cx, |v, _| v.reset(info));
                                b.update(cx, |v, _| v.reset(agent));
                                ui.edit.init(cx, ui.name.clone());
                            }
                            cx.notify()
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }
        })
        .detach()
    }
    pub fn apply(&mut self, mut state: Snapshot) {
        state.raw_peers=state.devices.clone();
        if self.page!=Settings && !state.links.groups.is_empty(){
            state.devices=linked::cards(&state.links,&state.raw_peers,&state.ignored_links);
        }
        if !self.demo {
            self.still=self.frozen || state.reduced_motion;
            self.theme_still=false;
            if self.still {
                self.glide=Default::default();
                self.peer_glide=Default::default();
            }
        }
        if !self.demo && self.state.update_tag != state.update_tag {
            self.banner = state.update_tag.is_some();
        }
        if self.page == Settings && self.state.version == 0 && state.version != 0 {
            if let Some([a, b]) = &self.prefs.headers {
                self.prefs.initial_headers =
                    Some([state.client_info.clone(), state.user_agent.clone()]);
                let _ = (a, b);
            }
        }
        // Keep an unsaved switch only while its module stays installed.
        if self.page != Settings || self.state.version == 0 || !state.finder_installed
            || !self.state.finder_installed
        {
            self.finder_look = state.finder_look;
        }
        if self.page != Settings || self.state.version == 0 {
            self.name = state.name.clone();
            self.accent = state.accent.clone();
            self.sort = state.sort;
            self.language = state.language.clone();
            self.sort_language = state.sort_language.clone();
            self.hub = state.hub;
            self.tray = state.tray;
            self.contacts = state.contacts;
            self.folder = state.folder.clone();
            self.options = state.options.clone();
        }
        if !Arc::ptr_eq(&self.state.history, &state.history) {
            self.records = state
                .history
                .iter()
                .map(|r| Record {
                    id: r.id.clone(),
                    peer: r.peer.clone(),
                    name: r.name.clone(),
                    detail: format!(
                        "{} · {}{}",
                        if r.is_sent() {
                            L::f("hist.to", &[&r.peer])
                        } else {
                            L::f("hist.from", &[&r.peer])
                        },
                        windrop_core::history::TransferRecord::format_bytes(r.bytes),
                        if r.failed() {
                            format!(" · {}", L::t("main.incomplete"))
                        } else {
                            String::new()
                        }
                    ),
                    sent: r.is_sent(),
                    failed: r.failed(),
                    link: r.is_link(),
                    path: if r.is_link() {
                        r.url.clone()
                    } else {
                        r.primary_path().into()
                    },
                })
                .collect();
        }
        if self.page != Settings {
            self.mode = state.view;
        }
        if self.plugin_peer.as_ref().is_some_and(|(protocol,id,_,_)|
            !state.raw_peers.iter().any(|v|v["id"]==id.as_str() && v["protocol"]==protocol.as_str() && v["stale"]!=true && v["forAsk"]!=true)) {self.plugin_peer=None;}
        motion::sync(&mut self.tracks, &state.devices);
        self.state = state
    }
    pub fn stage_files(&self, files: Vec<String>) {
        self.dispatch(Action::Stage(files))
    }
    pub fn stage_clipboard(&self) {
        if self.live.is_some() {
            self.stage_files(windrop_win_shell::clipboard::extract_clipboard_payload())
        }
    }
    pub fn pick(&self, id: Option<String>) {
        let Some(l) = self.live.clone() else { return };
        std::thread::spawn(move || {
            if let Some(paths) = rfd::FileDialog::new().pick_files() {
                let files = paths
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect::<Vec<_>>();
                if let Some(id) = id {
                    l.send(Action::Transfer(
                        "send_to_devices",
                        json!({"deviceIds":[id],"files":files}),
                    ))
                } else {
                    l.send(Action::Stage(files))
                }
            }
        });
    }
    pub fn paths(drop: &ExternalPaths) -> Vec<String> {
        drop.paths()
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }
    pub fn device(&self, d: Div, i: usize, peer: &Value, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = peer["id"].as_str().unwrap_or("").to_owned();
        let group=peer["group"].as_str().map(str::to_owned);
        let cancel_id=peer["rawId"].as_str().unwrap_or(&id).to_owned();
        let suggested=peer["suggested"]==true;
        let source=peer.clone();
        let drop_source=source.clone();
        let menu_group=group.clone();
        let drop_group=group.clone();
        let target = id.clone();
        let menu_id=id.clone();
        let protocol=peer["protocol"].as_str().unwrap_or_default().to_string();
        let hover_id = id.clone();
        let busy = peer["canCancel"] == true;
        let available = group.is_some() || peer["presence"]!="offline" && peer["forAsk"] != true && peer["stale"] != true && peer["unsupported"] != true;
        let spoken = device_label(peer);
        press(d.when(available && !busy,|d|d.drag_over::<ExternalPaths>(|s,_,_,_|{
            s.shape(Part::Chip, 10.).bg(rgb(TINT)).border_color(rgb(TEAL))
        })), 5000 + i, cx, move |s, _, cx| {
            if busy {
                s.dispatch(Action::Transfer(
                    "arm_or_cancel_transfer",
                    json!({"deviceId":cancel_id}),
                ))
            } else if suggested {s.link_from(&source,cx)} else if let Some(group)=&group {
                s.link_send(group.clone(),None)
            } else if available {
                if s.state.files.is_empty() {
                    s.pick(Some(id.clone()))
                } else {
                    s.dispatch(Action::Transfer(
                        "send_to_devices",
                        json!({"deviceIds":[id]}),
                    ))
                }
            }
        })
        .aria_label(spoken)
        .accessibility_id(format!("peer-{i}"))
        .on_mouse_down(MouseButton::Right,cx.listener(move|s,e:&MouseDownEvent,w,cx|{
            if let Some(group)=&menu_group {
                s.edit_group(group,cx);
                cx.stop_propagation();
                cx.notify()
            } else if available {
                s.plugin_peer=Some((protocol.clone(),menu_id.clone(),logical_x(e.position.x.into(), w.viewport_size().width.into()),e.position.y.into()));
                cx.stop_propagation();
                cx.notify()
            }
        }))
        .on_hover(cx.listener(move |s, on: &bool, _, cx| {
            if let Some(t) = s.tracks.get_mut(&hover_id) {
                t.hover(*on);
                cx.notify();
            }
        }))
        .on_drop(cx.listener(move |s, drop: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            if suggested && !busy {
                s.stage_files(Self::paths(drop));
                s.link_from(&drop_source,cx);
                cx.notify()
            } else if let Some(group)=&drop_group {
                if !busy {s.link_send(group.clone(),Some(Self::paths(drop)));cx.notify();}
            } else if available && !busy {
                s.dispatch(Action::Transfer(
                    "send_to_devices",
                    json!({"deviceIds":[target],"files":Self::paths(drop)}),
                ))
            }
        }))
    }
    pub fn answer(
        &self,
        i: usize,
        id: &str,
        accept: bool,
        x: f32,
        y: f32,
        width: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let req = id.to_string();
        self.offer_button(click(
            button(
                x,
                y,
                width,
                25. * scale,
                if accept { L::t("accept") } else { L::t("decline") },
                accept,
            ),
            6000 + i * 2 + accept as usize,
            cx,
            move |s, _, _| {
                if s.demo {
                    s.fixture(if accept { 1 } else { 2 });
                    return;
                }
                s.dispatch(Action::Transfer(
                    "answer_request",
                    json!({"requestId":req,"accept":accept}),
                ))
            },
        ), id, accept)
    }
    pub fn payload(&self) -> String {
        let Some(first) = self.state.files.first() else {
            return L::t("main.dropHint");
        };
        let name = std::path::Path::new(first)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        if self.state.files.len() == 1 {
            name.into_owned()
        } else {
            let n = self.state.files.len();
            L::f("send.summary", &[&name, &n, &n.saturating_sub(1)])
        }
    }
    pub fn note(&self, root: Div, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        let message = if self.state.error.is_empty() {
            &self.state.link_notice
        } else {
            &self.state.error
        };
        if message.is_empty() {
            return root;
        }
        let y = if self.page == Main && skin::layout().header == skin::HeaderPosition::Bottom {
            (height - 41. - 36.).max(6.)
        } else {
            41.
        };
        root.child(click(
            div().absolute().left(px(12.)).top(px(y)).w(px(width - 24.))
                .bg(rgb(0xffeeee)).shape(Part::Chip, 7.).occlude()
                .child(div().w(px(width - 60.)).m(px(10.)).text_size(px(12.))
                    .line_height(px(16.)).text_color(rgb(RED)).id("notice").role(Role::Alert).aria_label(message.clone()).child(message.clone()))
                .child(icon(width - 40., 17., "\u{e711}", 10., RED)),
            901,
            cx,
            |s, _, _| s.dispatch(Action::Dismiss),
        ).aria_label(format!("{} · {}", L::t("send.close"),message)))
    }
}

pub(super) fn device_label(peer: &Value) -> String {
    let ask = &peer["ask"];
    let mut parts=vec![];
    for v in [&peer["name"], &peer["protocolLabel"], &peer["protocol"], &peer["status"], &ask["wants"]] {
        if let Some(t)=v.as_str().filter(|s| !s.is_empty()) {
            if !parts.iter().any(|p:&String| p.eq_ignore_ascii_case(t)){parts.push(t.to_owned());}
        }
    }
    if let Some(bytes)=ask["totalBytes"].as_u64().filter(|n|*n>0) {parts.push(format!("{bytes} B"));}
    if ask["receiving"]==true && let Some(status)=ask["status"].as_str(){parts.push(status.to_owned());}
    if peer["isDefault"]==true {parts.push(L::t("def.unsetMenu"));}
    if peer["canCancel"]==true {
        parts.push(L::t(if peer["confirmCancel"]==true {"nearby.confirmCancel"}else{"set.cancel"}));
    }
    parts.join(" · ")
}
