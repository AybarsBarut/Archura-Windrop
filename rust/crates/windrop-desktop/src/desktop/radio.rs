use super::*;
use windrop_core::{appleid::AppleIdentity, settings::Settings};
use windrop_win_platform::{
    ble::{self, QuickShareBleHandle, WakeHandle, WakePolicy},
    uac,
};
use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
};
use tokio::sync::watch;

pub(super) struct Radio {
    quick: Mutex<Option<QuickShareBleHandle>>,
    wake: Mutex<Option<WakeHandle>>,
    wake_policy: Arc<RwLock<WakePolicy>>,
    cards: watch::Sender<Value>,
    wifi_error: Mutex<String>,
}
impl Default for Radio {
    fn default() -> Self {
        Self {
            quick: Mutex::default(),
            wake: Mutex::default(),
            wake_policy: Arc::new(RwLock::new(WakePolicy::Off)),
            cards: watch::channel(Value::Null).0,
            wifi_error: Mutex::default(),
        }
    }
}
#[cfg(test)]
#[test]
fn startup_and_settings_reload_use_only_the_tpm_profile() {
    use windrop_core::{identity::{APPLE_TPM_KEY, APPLE_TPM_PROFILE}, persistence::AppPaths};
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let identity = root.path().join(APPLE_TPM_PROFILE).join("identity");
    fs::create_dir_all(&identity).unwrap();
    for name in ["certificate.der", APPLE_TPM_KEY, "validation_record.cms"] {
        fs::write(identity.join(name), b"fixture").unwrap();
    }
    let core = CoreRuntime::new(AppPaths::new(root.path(), root.path()), vec![]);
    let radio = Radio::default();
    let mut settings = Settings {
        apple_id_on: true, discoverable: true, receive: "contacts".into(), ..Default::default()
    };
    for (prefix, hash) in [("a1b2", [0xa1, 0xb2]), ("c3d4", [0xc3, 0xd4])] {
        fs::write(identity.join("contact_hashes.txt"), format!("{prefix}{}\n", "0".repeat(60))).unwrap();
        radio.refresh_wake_policy(&core, &settings);
        assert_eq!(*radio.wake_policy.read().unwrap(), WakePolicy::Contacts([hash].into()));
        settings.language = "ja".into();
    }
    assert!(!root.path().join("appleid").exists());
}

impl Radio {
    fn refresh_wake_policy(&self, core: &CoreRuntime, s: &Settings) {
        let data = core.paths().settings.parent().unwrap_or_else(|| std::path::Path::new("."));
        let identity_dir = windrop_core::identity::apple_profile(data);
        let next = if !s.discoverable || s.receive == "off" {
            WakePolicy::Off
        } else {
            match AppleIdentity::receiving(&identity_dir, s.apple_id_on, s.discoverable, &s.receive)
            {
                "off" => WakePolicy::Off,
                "contacts" => {
                    WakePolicy::Contacts(AppleIdentity::ble_contact_short_hashes(&identity_dir))
                }
                _ => WakePolicy::Everyone,
            }
        };
        *self.wake_policy.write().unwrap_or_else(|e| e.into_inner()) = next;
    }
    pub fn start(&self, app: &AppHandle, d: &Desktop, s: &Settings) {
        if d.core.lan_only() {
            self.configure(app, d, s);
            return;
        }
        self.refresh_wake_policy(&d.core, s);
        let h = app.clone();
        let policy = self.wake_policy.clone();
        let policy_cb = self.wake_policy.clone();
        *self.wake.lock().unwrap() = Some(ble::start_apple_wake_watcher_with_filter(
            move |payload| {
                policy
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .allows_airdrop_ble(payload)
            },
            move || {
                if !policy_cb
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_enabled()
                {
                    return;
                }
                let app = h.clone();
                tauri::async_runtime::spawn(async move {
                    let d = app.state::<Desktop>();
                    if let Some(link) = d.core.service_link() {
                        let state = link.last_state().unwrap_or_default();
                        if state.get("effectiveMode").unwrap_or(&state["mode"]) == "ondemand" {
                            link.wake_from_ble(true).await;
                        }
                    }
                });
            },
        ));
        self.configure(app, d, s);
        if let Some(link) = d.core.service_link() {
            let mut rx = link.subscribe_state();
            let h = app.clone();
            tauri::async_runtime::spawn(async move {
                while rx.changed().await.is_ok() {
                    let d = h.state::<Desktop>();
                    if let Some(w) = h.get_webview_window("wifi") {
                        let _ = w.emit("nd://wifi", d.wifi());
                    }
                }
            });
        }
    }
    pub fn stop(&self) {
        if let Some(q) = self.quick.lock().unwrap().take() {
            q.stop();
        }
        if let Some(mut wake) = self.wake.lock().unwrap().take() {
            wake.stop();
        }
    }
    pub fn configure(&self, app: &AppHandle, d: &Desktop, s: &Settings) {
        self.refresh_wake_policy(&d.core, s);
        let looking = d.transfers.lock().unwrap().is_looking();
        let mut slot = self.quick.lock().unwrap();
        if !s.quick_share_on {
            if let Some(q) = slot.take() {
                q.stop();
            }
            return;
        }
        let q=slot.get_or_insert_with(||{
            let h=app.clone();
            let n=h.clone();
            ble::start_quickshare_ble(move|p|{
                if p.name.is_empty()||p.bt_mac.is_empty(){return}
                let d=h.state::<Desktop>();
                if d.transfers.lock().unwrap().is_looking(){
                    let _=d.core.protocol("quickshare.peer",&json!({"protocol":"quickshare","id":p.endpoint_id_hex,"name":p.name,"type":p.device_type,"mac":p.bt_mac}));
                }
            },move||{let _=n.state::<Desktop>().core.protocol("quickshare.nudge",&json!({"protocol":"quickshare"}));},|line|eprintln!("Quick Share: {line}"))
        });
        q.configure(true, &s.device_name, None, None);
        q.set_shared_air(s.mta_v1_on || s.mta_on);
        q.set_discoverable(s.discoverable);
        q.set_looking(looking);
        let _ = d.core.protocol(
            "quickshare.proxy",
            &json!({"protocol":"quickshare","port":q.proxy_port,"token":q.proxy_token}),
        );
    }
    pub fn look(&self, on: bool) {
        if let Some(q) = self.quick.lock().unwrap().as_ref() {
            q.set_looking(on);
        }
    }
    pub fn on_event(&self, core: &CoreRuntime, frame: &Value) {
        let v = &frame["data"];
        match frame["event"].as_str() {
            Some("service.cards") => {
                self.cards.send_replace(v.clone());
            }
            Some("service.wifi-connect") => {
                *self.wifi_error.lock().unwrap() = v["error"].as_str().unwrap_or_default().into()
            }
            Some("protocol.started" | "protocol.event") if frame["protocol"] == "quickshare" => {
                if let Some(q) = self.quick.lock().unwrap().as_ref() {
                    if frame["event"] == "protocol.started" {
                        let _=core.protocol("quickshare.proxy",&json!({"protocol":"quickshare","port":q.proxy_port,"token":q.proxy_token}));
                    } else if v["event"] == "bt_ready" {
                        let hex = v["endpoint_id"].as_str().unwrap_or_default();
                        if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                            return;
                        }
                        let endpoint = u32::from_str_radix(hex, 16).unwrap().to_be_bytes();
                        let port = v["port"].as_u64().and_then(|n| u16::try_from(n).ok());
                        if let Ok(s) = core.settings() {
                            q.configure(s.quick_share_on, &s.device_name, Some(endpoint), port);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
impl Desktop {
    pub(super) fn wifi(&self) -> Value {
        let raw = self
            .core
            .service_link()
            .and_then(|s| s.last_state())
            .unwrap_or_default();
        let state = raw["wifi"].as_str().unwrap_or("off");
        let ssid = raw["ssid"].as_str().unwrap_or_default();
        let station = if state == "connected" {
            windrop_core::networking::LanAddress::station(raw["stationTapId"].as_str())
        } else {
            None
        };
        let error = self.radio.wifi_error.lock().unwrap().clone();
        let error = if error.is_empty() {
            raw["wifiError"].as_str().unwrap_or_default()
        } else {
            &error
        };
        let networks=raw["networks"].as_array().into_iter().flatten().map(|n|{
            let sec=n["security"].as_str().unwrap_or_default();
            let signal=((n["dbm"].as_i64().unwrap_or(-90).clamp(-100,-50)+100)*2) as u32;
            json!({"ssid":n["ssid"].as_str().unwrap_or_default(),"security":sec,"secure":!matches!(sec,"open"|"owe"),
                "signal":signal,"dbm":n["dbm"],"bssid":n["bssid"],"known":n["saved"]==true,"connected":n["connected"]==true,"channel":n["channel"],"band":n["band"]})
        }).collect::<Vec<_>>();
        let known = raw["known"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| {
                json!({"ssid":v["ssid"].as_str().unwrap_or_default(),
            "auto":v["auto"]!=false,"secure":v["security"]!="open"})
            })
            .collect::<Vec<_>>();
        json!({"state":state,
            "ip":station.as_ref().map(|s|s.ipv4.to_string()).unwrap_or_default(),
            "gateway":station.as_ref().and_then(|s|s.gateway).map(|v|v.to_string()).unwrap_or_default(),
            "cardCannot":raw["concurrentFallback"]==true,
            "connected":if state=="connected"{ssid}else{""},"scanning":raw["scanning"]==true,
          "connect":{"ssid":ssid,"phase":if error.is_empty(){state}else{"failed"},"error":error},
          "networks":networks,"known":known,"portalUrl":raw["portalUrl"].as_str().unwrap_or_default()})
    }
    pub(super) async fn fetch_cards(&self) {
        if let Some(link) = self.core.service_link().filter(|s| s.is_connected()) {
            let mut rx = self.radio.cards.subscribe();
            if link.cards().await {
                let _ = tokio::time::timeout(Duration::from_millis(1200), rx.changed()).await;
            }
        }
    }
    pub(super) fn hardware(&self) -> (Vec<Value>, Vec<Value>) {
        let v = self.radio.cards.borrow();
        let raw = self
            .core
            .service_link()
            .and_then(|s| s.last_state())
            .unwrap_or_default();
        let cards=v["candidates"].as_array().into_iter().flatten().map(|c|json!({"id":c["hw"],"name":c["name"].as_str().unwrap_or_default(),
            "vendorId":c["vendor"].as_str().unwrap_or_default(),"deviceId":c["hw"],"driver":c["driver"].as_str().unwrap_or_default(),
            "backend":c["backend"].as_str().unwrap_or_default(),"supported":c["recognized"]==true,"selected":c["hw"]==raw["manualCard"],
            "concurrent":c["concurrent"]==true,"status":raw["radio"].as_str().unwrap_or_default()})).collect();
        let models=v["models"].as_array().into_iter().flatten().map(|m|json!({"id":m["key"],"name":m["name"],"backend":m["vendor"],"concurrent":m["concurrent"]==true})).collect();
        (cards, models)
    }
    pub(super) async fn radio_action(&self, cmd: &str, a: &Value) -> Reply {
        match cmd {
            "select_manual_card" => {
                let link = self.core.service_link().ok_or("service disconnected")?;
                if !link
                    .card_manual(
                        a["id"].as_str().ok_or("missing hardware ID")?,
                        a["model"].as_str().unwrap_or_default(),
                    )
                    .await
                {
                    return Err("service disconnected".into());
                }
            }
            "get_cards" => {
                self.fetch_cards().await;
                return Ok(json!(self.hardware().0));
            }
            "mta_bluetooth_diagnostics" => {
                let report = ble::scan_mta_diagnostics().await;
                let lines = report
                    .text
                    .lines()
                    .map(|line| {
                        let (k, v) = line.split_once(':').unwrap_or(("", line));
                        json!({"label":k,"value":v,"ok":null})
                    })
                    .collect::<Vec<_>>();
                return Ok(
                    json!({"ok":report.adapter_available,"summary":report.text.lines().next().unwrap_or_default(),"lines":lines,"report":report.text}),
                );
            }
            "save_mta_diagnostics" | "run_diagnostic_report" => {
                let report = if cmd == "run_diagnostic_report" {
                    format!(
                        "Windrop {}\n{}\n{}",
                        windrop_core::APP_VERSION,
                        self.core.status(),
                        ble::scan_mta_diagnostics().await.text
                    )
                } else {
                    a["report"]
                        .as_str()
                        .or_else(|| a["report"]["report"].as_str())
                        .ok_or("missing report")?
                        .to_string()
                };
                if let Some(file) = rfd::AsyncFileDialog::new()
                    .set_file_name("windrop-diagnostics.txt")
                    .save_file()
                    .await
                {
                    tokio::fs::write(file.path(), report).await.map_err(err)?;
                    return Ok(json!(file.path()));
                }
            }
            "start_windows_service" => {
                let sc = PathBuf::from(
                    std::env::var_os("SystemRoot").ok_or("Windows directory missing")?,
                )
                .join("System32/sc.exe");
                let code = tauri::async_runtime::spawn_blocking(move || {
                    uac::run_elevated(&sc, &["start".into(), "WinDropService".into()], true, true)
                })
                .await
                .map_err(err)?
                .map_err(err)?;
                if !matches!(code, Some(0 | 1056)) {
                    return Err(format!("service start failed: {code:?}"));
                }
            }
            _ => return Err("unknown radio action".into()),
        }
        Ok(Value::Null)
    }
}
