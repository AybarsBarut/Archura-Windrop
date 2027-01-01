// SPDX-License-Identifier: GPL-2.0-only
use windrop_core::{appleid::AppleIdentity, runtime::CoreRuntime, settings::Settings};
use windrop_win_platform::ble::{self, QuickShareBleHandle, WakeHandle, WakePolicy};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, RwLock},
};
use tokio::sync::mpsc;

pub enum Signal {
    Wake,
    Peer(Value),
    Nudge,
}
pub struct Radio {
    sender: mpsc::Sender<Signal>,
    pub events: mpsc::Receiver<Signal>,
    wake: Option<WakeHandle>,
    wake_policy: Arc<RwLock<WakePolicy>>,
    quick: Option<QuickShareBleHandle>,
}
impl Radio {
    pub fn new(live: bool) -> Self {
        let (sender, events) = mpsc::channel(128);
        let wake_policy = Arc::new(RwLock::new(WakePolicy::Off));
        let tx = sender.clone();
        let policy = wake_policy.clone();
        let wake = live.then(|| {
            ble::start_apple_wake_watcher_with_filter(
                move |payload| {
                    policy
                        .read()
                        .unwrap_or_else(|e| e.into_inner())
                        .allows_airdrop_ble(payload)
                },
                move || {
                    let _ = tx.try_send(Signal::Wake);
                },
            )
        });
        Self {
            sender,
            events,
            wake,
            wake_policy,
            quick: None,
        }
    }
    pub fn refresh_wake_policy(&self, identity_dir: &Path, s: &Settings) {
        let next = resolve_wake_policy(identity_dir, s);
        *self.wake_policy.write().unwrap_or_else(|e| e.into_inner()) = next;
    }
    pub fn configure(&mut self, core: &CoreRuntime, s: &Settings, on: bool) {
        let data = core.paths().settings.parent().unwrap_or_else(|| Path::new("."));
        self.refresh_wake_policy(&windrop_core::identity::apple_profile(data), s);
        // Quick Share uses its own BLE proxy, not the AirDrop wake listener.
        if !s.quick_share_on || (self.wake.is_none() && !core.lan_only()) {
            if let Some(q) = self.quick.take() {
                q.stop()
            }
            return;
        }
        let tx = self.sender.clone();
        let nudge = tx.clone();
        let q=self.quick.get_or_insert_with(||ble::start_quickshare_ble(move|p|{
 if !p.bt_mac.is_empty()&&!p.name.is_empty(){
 let _=tx.try_send(Signal::Peer(json!({"protocol":"quickshare","id":p.endpoint_id_hex,"name":p.name,"type":p.device_type,"mac":p.bt_mac})));
 }
 },move||{let _=nudge.try_send(Signal::Nudge);},|line|eprintln!("Quick Share: {line}")));
        q.configure(true, &s.device_name, None, None);
        q.set_shared_air(s.mta_v1_on || s.mta_on);
        q.set_discoverable(s.discoverable);
        q.set_looking(on);
        self.proxy(core)
    }
    pub fn yield_ble(&self, on: bool) {
        if let Some(q) = &self.quick {
            q.set_radio_yield(on);
        }
    }
    pub fn look(&self, on: bool) {
        if let Some(q) = &self.quick {
            q.set_looking(on)
        }
    }
    pub fn proxy(&self, core: &CoreRuntime) {
        if let Some(q) = &self.quick {
            let _ = core.protocol(
                "quickshare.proxy",
                &json!({"protocol":"quickshare","port":q.proxy_port,"token":q.proxy_token}),
            );
        }
    }
    pub fn ready(&self, s: &Settings, v: &Value) {
        if let Some(q) = &self.quick {
            let id = v["endpoint_id"].as_str().unwrap_or("");
            if id.len() != 8 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return;
            }
            if let Ok(id) = u32::from_str_radix(id, 16) {
                q.configure(
                    s.quick_share_on,
                    &s.device_name,
                    Some(id.to_be_bytes()),
                    v["port"].as_u64().and_then(|p| p.try_into().ok()),
                );
            }
        }
    }
    pub async fn handle(&self, sig: Signal, core: &CoreRuntime, looking: bool) {
        match sig {
            Signal::Wake => {
                if !self
                    .wake_policy
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .is_enabled()
                {
                    return;
                }
                if let Some(link) = core.service_link() {
                    let status = link.last_state().unwrap_or_default();
                    if status.get("effectiveMode").unwrap_or(&status["mode"]) == "ondemand" {
                        link.wake_from_ble(true).await;
                    }
                }
            }
            Signal::Peer(v) if looking => {
                let _ = core.protocol("quickshare.peer", &v);
            }
            Signal::Nudge => {
                let _ = core.protocol("quickshare.nudge", &json!({"protocol":"quickshare"}));
            }
            _ => {}
        }
    }
}

pub(crate) fn resolve_wake_policy(identity_dir: &Path, s: &Settings) -> WakePolicy {
    if !s.discoverable || s.receive == "off" {
        return WakePolicy::Off;
    }
    match AppleIdentity::receiving(identity_dir, s.apple_id_on, s.discoverable, &s.receive) {
        "off" => WakePolicy::Off,
        "contacts" => WakePolicy::Contacts(AppleIdentity::ble_contact_short_hashes(identity_dir)),
        _ => WakePolicy::Everyone,
    }
}

impl Drop for Radio {
    fn drop(&mut self) {
        if let Some(q) = self.quick.take() {
            q.stop()
        }
        if let Some(mut w) = self.wake.take() {
            w.stop()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn startup_and_settings_reload_use_only_the_tpm_profile() {
        use windrop_core::{identity::{APPLE_TPM_KEY, APPLE_TPM_PROFILE}, persistence::AppPaths};
        let root = tempfile::tempdir().unwrap();
        let identity = root.path().join(APPLE_TPM_PROFILE).join("identity");
        fs::create_dir_all(&identity).unwrap();
        for name in ["certificate.der", APPLE_TPM_KEY, "validation_record.cms"] {
            fs::write(identity.join(name), b"fixture").unwrap();
        }
        let core = CoreRuntime::new(AppPaths::new(root.path(), root.path()), vec![]);
        let mut radio = Radio::new(false);
        let mut settings = Settings {
            apple_id_on: true, discoverable: true, receive: "contacts".into(), ..Default::default()
        };
        for (prefix, hash) in [("a1b2", [0xa1, 0xb2]), ("c3d4", [0xc3, 0xd4])] {
            fs::write(identity.join("contact_hashes.txt"), format!("{prefix}{}\n", "0".repeat(60))).unwrap();
            radio.configure(&core, &settings, false);
            assert_eq!(*radio.wake_policy.read().unwrap(), WakePolicy::Contacts([hash].into()));
            settings.language = "ja".into();
        }
        assert!(!root.path().join("appleid").exists());
    }

    #[test]
    fn wake_policy_respects_discoverable_off_and_contacts_hashes() {
        let dir = tempfile::tempdir().unwrap();
        let identity = dir.path().join("appleid");
        let inner = AppleIdentity::dir(&identity);
        fs::create_dir_all(&inner).unwrap();
        fs::write(inner.join("certificate.der"), b"cert").unwrap();
        fs::write(inner.join("key.pk8.der"), b"key").unwrap();
        let own_hex = "a1b2".to_string() + &"0".repeat(60);
        let contact_hex = "c3d4".to_string() + &"f".repeat(60);
        fs::write(
            inner.join("validation_record.cms"),
            format!("<plist><key>ValidatedEmailHashes</key><array><string>{own_hex}</string></array></plist>"),
        )
        .unwrap();
        fs::write(inner.join("contact_hashes.txt"), format!("{contact_hex}\n")).unwrap();

        let mut s = Settings::default();
        s.discoverable = false;
        assert_eq!(resolve_wake_policy(&identity, &s), WakePolicy::Off);

        s.discoverable = true;
        s.receive = "off".into();
        assert_eq!(resolve_wake_policy(&identity, &s), WakePolicy::Off);

        s.receive = "everyone".into();
        assert_eq!(resolve_wake_policy(&identity, &s), WakePolicy::Everyone);

        s.receive = "contacts".into();
        s.apple_id_on = true;
        let WakePolicy::Contacts(set) = resolve_wake_policy(&identity, &s) else {
            panic!("expected Contacts wake policy");
        };
        assert!(set.contains(&[0xa1, 0xb2]));
        assert!(set.contains(&[0xc3, 0xd4]));
        assert!(!set.contains(&[0xde, 0xad]));
    }
}
