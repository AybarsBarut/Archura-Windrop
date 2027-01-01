// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use live::Action;
use serde_json::json;

use input::Edit;
use serde_json::Value;
use windrop_core::l10n::L;

// Retry only the open, within the helper's overall deadline. Never replay a write.
async fn open_category_pipe(path: &str) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::{Foundation::ERROR_PIPE_BUSY, Storage::FileSystem::SECURITY_IDENTIFICATION};

    let mut options = ClientOptions::new();
    options.security_qos_flags(SECURITY_IDENTIFICATION);
    loop {
        match options.open(path) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            result => return result,
        }
    }
}

// One-shot UAC helper. Never accept an adapter ID, network name or command
// line from the service. The random ticket expires with the connection.
pub fn apply_category(args: &[String]) -> bool {
    use windrop_contracts::service_protocol::{commands::WIFI_CATEGORY, CONTROL_PIPE_PATH};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use std::os::windows::io::AsRawHandle;
    let [_, ticket, mode] = args else { return false };
    let Ok(id) = uuid::Uuid::parse_str(ticket) else { return false };
    if !matches!(mode.as_str(), "auto" | "public" | "private")
        || !windrop_win_platform::uac::is_elevated() {
        return false;
    }
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else {
        return false;
    };
    rt.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(6), async {
            let mut client = open_category_pipe(CONTROL_PIPE_PATH).await.ok()?;
            if !windrop_contracts::pipe_trust::is_trusted_pipe_server_handle(client.as_raw_handle()) {
                return None;
            }
            let request = json!({"do":WIFI_CATEGORY,"ticket":id.to_string(),"mode":mode});
            client.write_all(format!("{request}\n").as_bytes()).await.ok()?;
            let mut lines = BufReader::new(client).lines();
            while let Some(line) = lines.next_line().await.ok()? {
                let reply: Value = serde_json::from_str(&line).ok()?;
                if reply["event"] == WIFI_CATEGORY { return Some(reply["ok"] == true); }
            }
            None
        }).await.ok().flatten() == Some(true)
    })
}

// Rough per-character width, matching the truncation estimate used across the UI.
fn char_w(c: char, size: f32) -> f32 {
    if (c as u32) >= 0x2E80 { size } else { 0.55 * size }
}
// Greedy wrap so longer translated sentences are not cut off by txt()'s ellipsis.
fn wrap(cx: &App, text: &str, width: f32, size: f32) -> Vec<String> {
    if thai::needs_wrap(text) {
        return thai::wrap(cx, text.to_owned(), width, size).split('\n').map(str::to_owned).collect();
    }
    let mut out: Vec<String> = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        let mut w = 0.;
        for ch in para.chars() {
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
    }
    let lines: Vec<String> = out.into_iter().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() { vec![String::new()] } else { lines }
}
fn para(x: f32, y: f32, w: f32, lines: Vec<String>, size: f32, color: u32) -> Div {
    from_start(div().absolute(), x)
        .top(px(y))
        .w(px(w))
        .flex()
        .flex_col()
        .children(lines.into_iter().map(|l| label(l, size, color)))
}
// The sign-in page the reference opens when the service reports none of its own
// (ui/src/views/WifiView.ts openPortal, app/client/WifiWindow.xaml.cs PortalUrl).
const PORTAL_FALLBACK: &str = "http://www.msftconnecttest.com/redirect";
#[derive(Clone, Default)]
pub struct Form {
    fields: Option<[Entity<Edit>; 3]>,
    expanded: Option<String>,
    expanded_wapi: Option<bool>,
    hidden: bool,
    auto: bool,
    focus: bool,
    error: String,
    portal_failed: bool,
    portal_copied: bool,
    category_busy: bool,
    category_failed: bool,
}
pub fn example() -> Value {
    json!({"radio":"on","mode":"concurrent","wifi":"connected","ssid":"Office-5G","networks":[
 {"ssid":"Office-5G","dbm":-48,"security":"wpa2-psk","saved":true,"connected":true},
 {"ssid":"Home-WiFi","dbm":-61,"security":"wpa2/3-psk","saved":true},
 {"ssid":"Guest-5G","dbm":-70,"security":"wpa2-psk"},
 {"ssid":"CoffeeShop-Free","dbm":-80,"security":"open"}],
 "known":[{"ssid":"Office-5G","auto":true},{"ssid":"Home-WiFi","auto":false}]})
}
pub fn title(v: &Value) -> &str {
    connected_ssid(v).unwrap_or("Wi-Fi")
}
// Measure the visible label only. The SSID passed to the service must stay intact.
pub fn fit(w: &Window, name: &str, width: f32, size: f32, weight: FontWeight) -> String {
    let mut style = w.text_style();
    style.font_family = ui_face().into();
    style.font_weight = weight;
    let shape = |s: &str| {
        w.text_system().shape_line(
            s.to_owned().into(),
            px(size),
            &[style.to_run(s.len())],
            None,
        )
    };
    let mut text = name.replace(['\r', '\n', '\t'], " ");
    let line = shape(&text);
    if line.width > px(width) {
        let cut = line.index_for_x(px(width) - shape("…").width).unwrap_or(0);
        text.truncate(cut);
        text.push('…');
    }
    text
}
fn connected_ssid(v: &Value) -> Option<&str> {
    let mode = v["effectiveMode"].as_str().or_else(|| v["mode"].as_str());
    if v["wifi"] == "connected"
        && (v["stationRetained"] == true || mode == Some("concurrent") && v["radio"] == "on")
    {
        if let Some(ssid) = v["ssid"].as_str().filter(|s| !s.is_empty()) {
            return Some(ssid);
        }
    }
    None
}
// The sign-in page the service saw on the connected captive network, "" when it
// reports none (`portalUrl` on the state, as the desktop bridge reads it in
// rust/crates/windrop-desktop/src/desktop/radio.rs:167).
fn portal_url(v: &Value) -> String {
    v["portalUrl"].as_str().unwrap_or_default().trim().to_owned()
}
// NVDA reads the focused control, not the visually adjacent SSID. Keep the
// full name first for rapid Tab navigation, even if the visible text is clipped.
fn network_action(ssid: &str, action: &str) -> String {
    let label = L::t(action);
    if ssid.trim().is_empty() {
        format!("{} · {label}", L::t("wifi.ssid"))
    } else {
        format!("{ssid} · {label}")
    }
}

fn security(sec: &str) -> String {
    match sec {
        "open" => L::t("wifi.sec.open"),
        "wpa2-psk" => "WPA2".to_owned(),
        "wpa2/3-psk" => "WPA2/WPA3".to_owned(),
        "wpa3-sae" => "WPA3".to_owned(),
        "wapi-psk" => "WAPI-PSK".to_owned(),
        "wapi-cert" => "WAPI-CERT".to_owned(),
        "wapi-unsupported" => "WAPI".to_owned(),
        "owe" => L::t("wifi.sec.owe"),
        "802.1x" => L::t("wifi.sec.enterprise"),
        "wep" => "WEP / WPA".to_owned(),
        _ => sec.to_owned(),
    }
}
fn join(name: &str, password: &str, auto: Option<bool>, hidden: bool) -> Value {
    let mut v = json!({"do":"wifi-connect","hidden":hidden,"ssid":name});
    if !password.is_empty() {
        v["password"] = json!(password)
    }
    if let Some(a) = auto {
        v["auto"] = json!(a)
    }
    v
}
impl Form {
    pub fn init(&mut self, cx: &mut App) {
        self.fields = Some([
            Edit::named(cx, String::new(), true, L::t("wifi.password")),
            Edit::named(cx, String::new(), false, L::t("wifi.ssid")),
            Edit::named(cx, String::new(), true, L::t("wifi.password")),
        ]);
        self.auto = true;
    }
    fn expand(&mut self, name: Option<String>, cx: &mut App) {
        if let Some(f) = &self.fields {
            f[0].update(cx, |v, cx| {
                v.reset(String::new());
                v.spoken = name.as_deref().map_or_else(
                    || L::t("wifi.password"),
                    |ssid| network_action(ssid, "wifi.password"),
                );
                cx.notify()
            });
        }
        self.auto = true;
        self.focus = name.is_some();
        self.expanded = name;
        self.expanded_wapi = None;
    }
    pub fn refresh(&mut self, old: &live::Snapshot, new: &live::Snapshot, cx: &mut App) {
        if old.wifi["wifiCategory"]["ticket"] != new.wifi["wifiCategory"]["ticket"] {
            self.category_failed = false;
            self.category_busy = false;
        }
        if old.wifi["portalUrl"] != new.wifi["portalUrl"] || old.wifi["ssid"] != new.wifi["ssid"] {
            self.portal_failed = false;
            self.portal_copied = false;
        }
        if old.wifi_reply.0 != new.wifi_reply.0 {
            let reply = &new.wifi_reply.1;
            let err = reply["error"].as_str().unwrap_or_default();
            if err == "password needed" {
                self.expand(reply["ssid"].as_str().map(str::to_owned), cx);
                self.error.clear();
            } else {
                self.error = if err == "needs concurrent mode" {
                    L::t("wifi.needConcurrent")
                } else {
                    err.to_owned()
                };
            }
        }
        if new.wifi["wifi"] == "connected"
            && self.expanded.as_deref() == new.wifi["ssid"].as_str()
            && self.expanded.is_some()
        {
            self.expand(None, cx)
        }
        if old.wifi["ssid"] != new.wifi["ssid"] && new.wifi["wifi"] == "connected" {
            self.error.clear();
        }
    }
}
impl Ui {
    fn change_category(&mut self, ticket: String, mode: &'static str, cx: &mut Context<Self>) {
        if self.wlan.category_busy || self.state.wifi["wifiCategory"]["ticket"] != ticket {
            return;
        }
        self.wlan.category_busy = true;
        self.wlan.category_failed = false;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            let key = ticket.clone();
            let ok = cx.background_executor().spawn(async move {
                let Ok(exe) = std::env::current_exe() else { return false };
                let Ok(id) = uuid::Uuid::parse_str(&key) else { return false };
                let args = ["--wifi-category".into(), id.to_string(), mode.into()];
                matches!(windrop_win_platform::uac::run_elevated(&exe, &args, true, true), Ok(Some(0)))
            }).await;
            let _ = weak.update(cx, |ui, cx| {
                if ui.state.wifi["wifiCategory"]["ticket"] == ticket {
                    ui.wlan.category_busy = false;
                    ui.wlan.category_failed = !ok;
                    cx.notify();
                }
            });
        }).detach();
    }

    fn submit_wifi(&mut self, hidden: bool, cx: &mut Context<Self>) {
        let f = self.wlan.fields.as_ref().unwrap();
        let name = if hidden {
            f[1].read(cx).text.trim().to_owned()
        } else {
            self.wlan.expanded.clone().unwrap_or_default()
        };
        if name.is_empty() || name.encode_utf16().count() > 32 {
            self.wlan.error = L::t("wifi.ssidLength");
            cx.notify();
            return;
        }
        let field = &f[if hidden { 2 } else { 0 }];
        let mut cmd = join(
            &name,
            &field.read(cx).text,
            Some(hidden || self.wlan.auto),
            hidden,
        );
        if !hidden {
            if let Some(wapi) = self.wlan.expanded_wapi {
                cmd["wapi"] = json!(wapi);
            }
        }
        field.update(cx, |v, c| {
            v.reset(String::new());
            c.notify()
        });
        if hidden {
            self.wlan.hidden = false
        } else {
            self.wlan.expanded = None
        }
        self.wlan.error.clear();
        self.dispatch(Action::Service(cmd));
        cx.notify()
    }
    pub fn wireless(&mut self, mut d: Div, w: &mut Window, cx: &mut Context<Self>) -> Div {
        let (top_inset, bottom_inset) = self.nav_vertical_insets(cx);
        let top = top_inset + 44.;
        let viewport=(f32::from(w.viewport_size().height) - top_inset - bottom_inset - 52.).max(1.);
        let root=d.child(at(16.,top - 32.,forms::WIDTH-32.,32.).flex().when(rtl(), |d| d.flex_row_reverse()).items_center()
            .child(strong(label("Wi-Fi",20.,INK))));
        let pan = cx.listener(|ui, e: &ScrollEvent, w, cx| {
            #[cfg(windows)]
            if super::touch::pan_delta().is_some() {
                ui.wheel(e, w, cx);
            }
        });
        let pane=|body:Div, bottom:f32| {
            let full=(bottom-40.+12.).max(viewport);
            root.child(at(0.,top,forms::WIDTH,viewport)
                .id("wifi-list")
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .child(div().relative().w_full().h(px(full)).flex_shrink_0()
                    .on_scroll(pan).child(body)))
        };
        d=at(0.,-40.,forms::WIDTH,viewport);
        let wifi = &self.state.wifi;
        if wifi["lanOnly"] == true {
            return pane(d.child(center(276., 120., 470., L::t("lan.network"), 14., INK))
                .child(center(276., 150., 500., L::t("lan.hint"), 12., SUB)), 200.);
        }
        let ssid = wifi["ssid"].as_str().unwrap_or_default();
        let connected = wifi["wifi"] == "connected";
        let retained = wifi["stationRetained"] == true;
        let cannot = wifi["mode"] == "concurrent"
            && wifi["effectiveMode"] == "ondemand"
            && wifi["concurrentFallback"]
                .as_str()
                .unwrap_or_default()
                .is_empty();
        if wifi.is_null() {
            return pane(d.child(center(276., 145., 470., L::t("status.noService"), 14., SUB)),200.);
        }
        let dedicated = wifi["mode"] == "dedicated";
        if !retained && (wifi["mode"] != "concurrent" || cannot) {
            let note = if dedicated {
                L::t("wifi.dedicatedMode")
            } else if cannot {
                L::t("wifi.cardNoConcurrent")
            } else {
                L::t("wifi.needConcurrent")
            };
            let lines = wrap(cx, &note, 360., 12.);
            let h = lines.len() as f32 * 17.;
            let y = if cannot || dedicated { (150. - h / 2.).max(70.) } else { 186. - 10. - h };
            d = d.child(para(96., y, 360., lines, 12., SUB));
            if !cannot && !dedicated {
                d = d.child(click(
                    button(116., 186., 320., 32., L::t("wifi.switchMode"), true),
                    939,
                    cx,
                    |s, _, _| s.dispatch(Action::Service(json!({"do":"mode","mode":"concurrent"}))),
                ))
            }
            return pane(d,240.);
        }
        let fields = self.wlan.fields.clone().unwrap();
        if std::mem::take(&mut self.wlan.focus) {
            w.focus(&fields[0].read(cx).focus.clone().unwrap(),cx)
        }
        let scan = wifi["scanning"] == true;
        let heading = if connected {
            ssid.to_owned()
        } else if !ssid.is_empty() {
            L::f("wifi.connectingTo", &[&ssid])
        } else {
            L::t("wifi.notConnected")
        };
        let sec = wifi["networks"]
            .as_array()
            .and_then(|a| a.iter().find(|n| n["ssid"] == ssid))
            .and_then(|v| v["security"].as_str())
            .unwrap_or_default();
        let detail = if connected {
            if sec.is_empty() {
                L::t("wifi.connected")
            } else {
                format!("{} · {}", L::t("wifi.connected"), security(sec))
            }
        } else if wifi["radio"] == "on" {
            L::t("wifi.pick")
        } else {
            L::t("wifi.radioOff")
        };
        // The sign-in page this network reports, and the address the action opens.
        let portal = portal_url(wifi);
        let target = if portal.is_empty() {
            PORTAL_FALLBACK.to_owned()
        } else {
            portal.clone()
        };
        // Rows of the current-connection card, counted down from the IP line.
        let mut py = 177.;
        if !portal.is_empty() {
            py += 19.;
        }
        let actions = py;
        py += 19.;
        let failed_lines = wrap(cx, &L::t("wifi.portal.openFailed"), 490., 11.);
        if self.wlan.portal_failed {
            py += failed_lines.len() as f32 * 16.;
        }
        let address = py;
        let category = &wifi["wifiCategory"];
        let ticket = category["ticket"].as_str().filter(|_| connected);
        let actual = category["actual"].as_str().unwrap_or("");
        let status = match actual {
            "public" => "wifi.categoryPublic",
            "private" => "wifi.categoryPrivate",
            "managed" => "wifi.categoryManaged",
            "unavailable" => "wifi.categoryUnavailable",
            _ => "wifi.categoryPending",
        };
        let hint = if self.wlan.category_failed {
            L::t("wifi.categoryFailed")
        } else if self.wlan.category_busy {
            L::t("wifi.categoryPending")
        } else {
            let mut text = format!("Windows · {}", L::t(status));
            if matches!(actual, "public" | "private") {
                text.push_str("   ");
                text.push_str(&L::t(if category["canTrust"] == true {
                    "wifi.categoryHint"
                } else {
                    "wifi.categoryRestricted"
                }));
            }
            text
        };
        let lines = wrap(cx, &hint, 490., 11.);
        let extra = if ticket.is_some() { 46. + lines.len() as f32 * 17. } else { 0. };
        let card = if connected { address + 18. + extra - 78. } else { 56. };
        let mut top = if connected { 78. + card + 46. } else { 180. };
        d = d
            .child(strong(txt(16., 64., 200., L::t("wifi.current"), 12., SUB)))
            .child(
                panel(
                    16.,
                    78.,
                    520.,
                    card,
                    8.,
                    if connected && !skin::soft() { 0xdbe7e8 } else { CARD },
                )
                .border_color(if connected && !skin::soft() { rgb(TEAL) } else { skin::hairline() }),
            )
            .child(icon(
                40.,
                107.,
                "\u{e701}",
                18.,
                if connected { TEAL } else { SUB },
            ))
            .child(strong(txt(
                61.,
                101.,
                240.,
                fit(w, &heading, 239., 14., FontWeight::SEMIBOLD),
                14.,
                INK,
            )))
            .child(txt(
                61.,
                118.,
                245.,
                detail,
                12.,
                if connected { GREEN } else { SUB },
            ));
        if connected {
            let (ip, gw) = &self.state.address;
            d = d
                .child(at(31., 135., 490., 1.).bg(rgb(EDGE)))
                .child(txt(31., 153., 165., format!("IP: {ip}"), 11., SUB))
                .child(
                    txt(
                        343.,
                        153.,
                        178.,
                        format!("{}: {gw}", L::t("wifi.gateway")),
                        11.,
                        SUB,
                    )
                    .justify_end(),
                );
            if !portal.is_empty() {
                d = d.child(txt(31., 177., 490., L::t("wifi.portal.hint"), 11., SUB));
            }
            let open = target.clone();
            let copy = target.clone();
            d = d
                .child(click(
                    txt(31., actions, 120., L::t("wifi.openLogin"), 12., TEAL),
                    932,
                    cx,
                    move |s, _, cx| {
                        if connected_ssid(&s.state.wifi).is_none() {
                            return;
                        }
                        if TransferHistory::is_web_url(&open) {
                            s.wlan.portal_failed = false;
                            cx.open_url(&open)
                        } else {
                            // Nothing a browser can take: keep the address on screen.
                            s.wlan.portal_failed = true
                        }
                    },
                ))
                .child(click(
                    txt(
                        160.,
                        actions,
                        90.,
                        if self.wlan.portal_copied {
                            L::t("plugin.copied")
                        } else {
                            L::t("wifi.copyIP")
                        },
                        12.,
                        if self.wlan.portal_copied { GREEN } else { TEAL },
                    ),
                    940,
                    cx,
                    move |s, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        s.wlan.portal_copied = true;
                    },
                ));
            if self.wlan.portal_failed {
                d = d.child(para(
                    31.,
                    actions + 19.,
                    490.,
                    failed_lines,
                    11.,
                    RED,
                ));
            }
            d = d
                .child(panel(31., address - 10., 490., 20., 5., TINT))
                .child(txt(
                    37.,
                    address,
                    478.,
                    fit(w, &target, 477., 11., FontWeight::NORMAL),
                    11.,
                    SUB,
                ));
        }
        if let Some(ticket) = ticket {
            for (i, (mode, key)) in [
                ("auto", "wifi.categoryAuto"),
                ("public", "wifi.categoryPublic"),
                ("private", "wifi.categoryPrivate"),
            ].into_iter().enumerate() {
                let selected = category["mode"] == mode;
                let control = button(31. + 166. * i as f32, address + 21., 158., 28., L::t(key), selected);
                if self.wlan.category_busy || actual == "managed"
                    || (mode == "private" && category["canTrust"] != true)
                {
                    d = d.child(control.opacity(0.55));
                } else if selected {
                    d = d.child(control);
                } else {
                    let ticket = ticket.to_owned();
                    d = d.child(click(control, 945 + i, cx, move |s, w, cx| {
                        let ticket = ticket.clone();
                        if mode == "public" {
                            s.change_category(ticket, mode, cx);
                        } else {
                            confirm::open(cx, w, L::t("wifi.categoryConfirm"), L::t(key),
                                move |s, cx| s.change_category(ticket, mode, cx));
                        }
                    }));
                }
            }
            d = d.child(para(31., address + 60., 490., lines, 11.,
                if self.wlan.category_failed || actual == "unavailable" { RED } else { SUB }));
        }
        if retained {
            return pane(d.child(click(
                button(16., top - 32., 260., 30., L::t("wifi.switchMode"), true),
                939,
                cx,
                |s, _, _| s.dispatch(Action::Service(json!({"do":"mode","mode":"concurrent"}))),
            )),top);
        }
        if !ssid.is_empty() {
            d = d.child(click(
                button(437., 93., 84., 30., L::t("wifi.disconnect"), false),
                934,
                cx,
                |s, _, _| s.dispatch(Action::Service(json!({"do":"wifi-disconnect"}))),
            ).aria_label(network_action(ssid, "wifi.disconnect")))
        }
fn localize_wifi_error(raw: &str) -> String {
    let Some(reason) = raw.strip_prefix("unsupported-network:") else {
        return raw.to_owned();
    };
    let fix = |key: &str| format!("{}{}", L::t(key), L::t("wifi.unsupported.fix"));
    match reason.trim() {
        "gcmp-256" => L::t("wifi.unsupported.gcmp256"),
        "tkip-group" => fix("wifi.unsupported.tkipGroup"),
        "no-ccmp" => fix("wifi.unsupported.noCcmp"),
        "tkip" => fix("wifi.unsupported.tkip"),
        "wep-or-wpa" | "wep" => fix("wifi.unsupported.wep"),
        "enterprise" | "802.1x" => L::t("wifi.unsupported.enterprise"),
        "wapi" => L::t("wifi.unsupported.wapi"),
        "24ghz-only" | "2.4ghz-only" | "2.4ghz" => L::t("wifi.unsupported.24ghzOnly"),
        _ => raw.to_owned(),
    }
}
        let err = if self.wlan.error.is_empty() {
            localize_wifi_error(wifi["wifiError"].as_str().unwrap_or_default())
        } else {
            localize_wifi_error(&self.wlan.error)
        };
        if !err.is_empty() {
            let err_lines = wrap(cx, &err, 520., 12.);
            let h = err_lines.len() as f32 * 17.;
            d = d.child(para(16., top - 32., 520., err_lines, 12., RED));
            top += h + 6.;
        }
        d = d
            .child(strong(txt(
                16.,
                top - 18.,
                200.,
                if scan {
                    format!("{} · {}", L::t("wifi.nearby"), L::t("wifi.scanning"))
                } else {
                    L::t("wifi.nearby")
                },
                12.,
                SUB,
            )))
            .child(click(
                button(388., top - 32., 80., 28., L::t("wifi.hiddenShort"), false),
                935,
                cx,
                |s, _, cx| {
                    s.wlan.hidden = !s.wlan.hidden;
                    if !s.wlan.hidden {
                        if let Some(fields) = &s.wlan.fields {
                            fields[2].update(cx, |v, _| v.reset(String::new()))
                        }
                    }
                },
            ))
            .child(if !scan && wifi["radio"] == "on" {
                div().child(click(
                    button(476., top - 32., 60., 28., L::t("wifi.refresh"), false),
                    933,
                    cx,
                    |s, _, _| s.dispatch(Action::Service(json!({"do":"wifi-scan"}))),
                ))
            } else {
                button(476., top - 32., 60., 28., L::t("wifi.refresh"), false).opacity(0.5)
            });
        let mut rows = Vec::new();
        let mut y = 0.;
        if self.wlan.hidden {
            rows.push(
                panel(16., 0., 520., 113., 8., CARD)
                    .child(txt(
                        12.,
                        16.,
                        350.,
                        format!("{} / {}", L::t("wifi.ssid"), L::t("wifi.password")),
                        12.,
                        SUB,
                    ))
                    .child(at(12., 29., 494., 32.).child(fields[1].clone()))
                    .child(
                        at(12., 68., 424., 32.)
                            .child(fields[2].clone())
                            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                                if e.keystroke.key == "enter" {
                                    s.submit_wifi(true, cx)
                                }
                            })),
                    )
                    .child(click(
                        button(446., 68., 60., 32., L::t("wifi.connect"), true),
                        936,
                        cx,
                        |s, _, cx| s.submit_wifi(true, cx),
                    ).aria_label(L::t("wifi.hidden"))),
            );
            y += 125.;
        }
        if wifi["networks"].as_array().is_none_or(Vec::is_empty) && !scan {
            rows.push(
                panel(16., y, 520., 92., 8., CARD)
                    .child(center(260., 25., 470., L::t("wifi.empty"), 12., SUB))
                    .child(click(
                        button(212., 46., 96., 30., L::t("wifi.rescan"), false),
                        937,
                        cx,
                        |s, _, _| s.dispatch(Action::Service(json!({"do":"wifi-scan"}))),
                    )),
            );
            y += 104.;
        }
        // One grouped surface per list; framed themes keep a card per row.
        let (slot, first) = (rows.len(), y);
        for (i, n) in wifi["networks"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
        {
            let name = n["ssid"].as_str().unwrap_or_default().to_owned();
            let sec = n["security"].as_str().unwrap_or("open");
            let dbm = n["dbm"].as_i64().unwrap_or(-90);
            let bars = match dbm {
                -55.. => "\u{e701}",
                -67.. => "\u{e874}",
                -78.. => "\u{e873}",
                _ => "\u{e872}",
            };

            let wapi = sec == "wapi-psk";
            let cert = sec == "wapi-cert";
            let enterprise = sec == "802.1x";
            let needs_profile = match sec {
                "wep" => Some("unsupported-network:wep"),
                "wapi-unsupported" => Some("unsupported-network:wapi"),
                _ => None,
            };
            let expanded = !cert && !enterprise && needs_profile.is_none() && self.wlan.expanded.as_ref() == Some(&name)
                && self.wlan.expanded_wapi.is_none_or(|p| p == wapi)
                && n["connected"] != true;
            let open = matches!(sec, "open" | "owe");
            let saved = n["saved"] == true;
            let mut summary = if name.trim().is_empty() {
                L::t("wifi.hidden")
            } else {
                name.clone()
            };
            if n["connected"] == true {
                summary.push_str(&format!(" · {}", L::t("wifi.connected")));
            } else if saved {
                summary.push_str(&format!(" · {}", L::t("wifi.savedTag")));
            }
            summary.push_str(&format!(" · {}", security(sec)));
            let mut row = list_row(
                y,
                if expanded { 136. } else { 58. },
                n["connected"] == true,
                y > first,
            )
            .child(icon(20., 28., bars, 15., SUB))
            .child(
                at(37., 9., 400., 22.)
                    .id(("wifi-network", i))
                    .role(Role::Group)
                    .aria_label(format!("{summary} · {dbm} dBm"))
                    .flex()
                    .when(rtl(), |d| d.flex_row_reverse())
                    .items_center()
                    .gap(px(5.))
                    .child(
                        label(name.clone(), 13., INK)
                            .max_w(px(322.))
                            .overflow_hidden()
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .when(!open, |v| {
                        v.child(label("\u{e72e}", 10., SUB).font_family(icon_face()))
                    })
                    .when(saved, |v| {
                        v.child(
                            label(L::t("wifi.savedTag"), 10., TEAL)
                                .bg(rgb(CARD))
                                .shape(Part::Chip, 7.)
                                .px(px(6.)),
                        )
                    }),
            )
            .child(txt(
                37.,
                37.,
                255.,
                if rtl() {
                    format!("{}\u{200f} · \u{202a}{dbm} dBm\u{202c}", security(sec))
                } else {
                    format!("{} · {dbm} dBm", security(sec))
                },
                11.,
                SUB,
            ));
            if n["connected"] == true {
                row = row.child(strong(txt(460., 29., 49., L::t("wifi.connected"), 12., TEAL)))
            } else {
                // Keep UIA Invoke: aria_expanded would replace it with ExpandCollapse.
                let target = name.clone();
                row = row.child(click(
                    button(454., 13., 54., 30., L::t("wifi.connect"), false),
                    10000 + i,
                    cx,
                    move |s, _, cx| {
                        s.wlan.error.clear();
                        if let Some(message) = needs_profile {
                            s.wlan.error = message.to_owned();
                            cx.notify();
                        } else if saved || open || enterprise || cert {
                            let mut cmd = join(&target, "", None, false);
                            cmd["wapi"] = json!(wapi);
                            cmd["wapiCert"] = json!(cert);
                            cmd["enterprise"] = json!(enterprise);
                            s.dispatch(Action::Service(cmd))
                        } else {
                            let next =
                                (!expanded).then(|| target.clone());
                            s.wlan.expand(next, cx);
                            s.wlan.expanded_wapi = Some(wapi);
                        }
                    },
                ).aria_label(network_action(&summary, "wifi.connect")));
                if expanded {
                    row = row
                        .child(
                            at(12., 59., 434., 32.)
                                .child(fields[0].clone())
                                .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| {
                                    if e.keystroke.key == "enter" {
                                        s.submit_wifi(false, cx)
                                    }
                                })),
                        )
                        .child(click(
                            button(454., 59., 52., 32., L::t("wifi.connect"), true),
                            16000 + i,
                            cx,
                            |s, _, cx| s.submit_wifi(false, cx),
                        ).aria_label(network_action(&name, "wifi.connect")))
                        .child(accessibility::toggle(click(
                            pages::toggle(12., 99., self.wlan.auto,self.still),
                            18000 + i,
                            cx,
                            |s, _, _| s.wlan.auto = !s.wlan.auto,
                        ), network_action(&name, "wifi.autoConnect"), self.wlan.auto))
                        .child(txt(57., 109., 150., L::t("wifi.autoConnect"), 12., SUB));
                }
            }
            rows.push(row);
            y += if expanded { 136. } else { 58. } + row_gap();
        }
        if skin::soft() && y > first {
            rows.insert(slot, forms::surface(first, y - first));
            y += 12.;
        }
        if let Some(known) = wifi["known"].as_array() {
            rows.push(strong(txt(
                16.,
                y + 25.,
                320.,
                L::f("wifi.savedCount", &[&known.len()]),
                12.,
                SUB,
            )));
            y += 37.;
            let (slot, first) = (rows.len(), y);
            for (i, n) in known.iter().enumerate() {
                let name = n["ssid"].as_str().unwrap_or_default().to_owned();
                let auto = n["auto"] != false;
                let target = name.clone();
                let connect = name.clone();
                let current = connected && ssid == name;
                let forget_label = network_action(&name, "wifi.forget");
                rows.push(
                    list_row(y, 44., connected && name == ssid, y > first)
                    .child(strong(txt(
                        12.,
                        22.,
                        226.,
                        fit(w, &name, 225., 12., FontWeight::SEMIBOLD),
                        12.,
                        INK,
                    )))
                    .child(txt(242., 22., 127., L::t("wifi.autoConnect"), 11., SUB))
                    .child(accessibility::toggle(click(
                        pages::toggle(373., 11., auto,self.still),
                        12000 + i,
                        cx,
                        move |s, _, _| {
                            s.dispatch(Action::Service(
                                json!({"do":"wifi-auto","ssid":target,"on":!auto}),
                            ))
                        },
                    ), network_action(&name, "wifi.autoConnect"), auto))
                    .child(if current {
                        strong(txt(423., 22., 56., L::t("wifi.connected"), 11., TEAL))
                    } else {
                        div().child(click(
                            button(425., 9., 53., 25., L::t("wifi.connect"), false),
                            20000 + i,
                            cx,
                            move |s, _, _| {
                                s.dispatch(Action::Service(join(&connect, "", None, true)))
                            },
                        ).aria_label(network_action(&name, "wifi.connect")))
                    })
                    .child(click(
                        txt(480., 22., 37., L::t("wifi.forget"), 11., RED),
                        14000 + i,
                        cx,
                        move |_s, w, cx| {
                            let action = Action::Service(json!({"do":"wifi-forget","ssid":name}));
                            confirm::open(
                                cx,
                                w,
                                L::f("wifi.forgetName", &[&name]),
                                L::t("wifi.forget"),
                                move |s, _| s.dispatch(action),
                            )
                        },
                    ).aria_label(forget_label)),
                );
                y += 44. + row_gap();
            }
            if skin::soft() && y > first {
                rows.insert(slot, forms::surface(first, y - first));
                y += 12.;
            }
        }
        pane(d.child(at(0.,top,forms::WIDTH,y).children(rows)),top+y)
    }
}

fn row_gap() -> f32 { if skin::soft() { 0. } else { 12. } }
/// A network in a list: part of the group behind it, or its own framed card.
fn list_row(y: f32, h: f32, current: bool, rule: bool) -> Div {
    if !skin::soft() {
        return panel(16., y, 520., h, 6., if current { TINT } else { CARD });
    }
    at(16., y, 520., h).when(rule, |d| d.child(at(16., 0., 488., 1.).bg(rgb(EDGE)).opacity(0.72)))
}

#[cfg(test)]
mod tests {
    use super::{example, join, json, security, title};

    #[tokio::test]
    async fn category_pipe_retries_busy_but_not_missing() {
        use tokio::net::windows::named_pipe::{ClientOptions, ServerOptions};
        use tokio::time::{timeout, Duration};
        let name = format!(r"\\.\pipe\windrop-rust-test-{}", uuid::Uuid::new_v4());
        assert!(timeout(Duration::from_secs(1), super::open_category_pipe(&name)).await.unwrap().is_err());
        let first = ServerOptions::new().create(&name).unwrap();
        let _busy = ClientOptions::new().open(&name).unwrap();
        first.connect().await.unwrap();
        let opening = super::open_category_pipe(&name);
        tokio::pin!(opening);
        assert!(timeout(Duration::from_millis(20), &mut opening).await.is_err());
        let _second = ServerOptions::new().create(&name).unwrap();
        timeout(Duration::from_secs(2), opening).await.unwrap().unwrap();
    }

    #[test]
    fn network_controls_keep_full_ssid_and_localized_action() {
        let ssid = "圖書館 · East 5 GHz {0} 📶";
        for key in ["wifi.connect", "wifi.password", "wifi.autoConnect", "wifi.forget", "wifi.disconnect"] {
            assert!(super::network_action(ssid, key).starts_with(&format!("{ssid} · ")));
        }
    }

    #[test]
    fn title_follows_connection() {
        let mut v = example();
        assert_eq!(title(&v), "Office-5G");
        v["ssid"] = json!("新网络");
        assert_eq!(title(&v), "新网络");
        v["wifi"] = json!("joining");
        assert_eq!(title(&v), "Wi-Fi");
        v["wifi"] = json!("connected");
        v["effectiveMode"] = json!("ondemand");
        assert_eq!(title(&v), "Wi-Fi");
        v["stationRetained"] = json!(true);
        assert_eq!(title(&v), "新网络");
        v["radio"] = json!("off");
        v["stationRetained"] = json!(false);
        assert_eq!(title(&v), "Wi-Fi");
    }
    #[test]
    fn wapi_label() {
        assert_eq!(security("wapi-psk"), "WAPI-PSK");
        assert_eq!(security("wapi-cert"), "WAPI-CERT");
        assert_eq!(security("wapi-unsupported"), "WAPI");
        assert!(super::security("802.1x").contains("802.1X"));
        assert_eq!(super::security("wep"), "WEP / WPA");
    }

    #[test]
    fn join_command() {
        assert_eq!(
            join("a", "", None, false),
            json!({"do":"wifi-connect","ssid":"a","hidden":false})
        );
        assert_eq!(
            join("b", "pw", Some(false), false),
            json!({"do":"wifi-connect","ssid":"b","password":"pw","auto":false,"hidden":false})
        );
        assert_eq!(
            join("c", "", Some(true), true),
            json!({"do":"wifi-connect","ssid":"c","hidden":true,"auto":true})
        );
    }
}
