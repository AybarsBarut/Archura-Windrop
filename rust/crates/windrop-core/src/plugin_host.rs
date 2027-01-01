// SPDX-License-Identifier: GPL-2.0-only
//! Out-of-process NPP-User v3 plugin host (`PluginBridgeEngine` & `PluginHost`).
//!
//! Enforces strict peer/request ID namespace isolation (`plugin:<id>:` / `pluginreq:<id>:`),
//! per-event and per-call permission gating, explicit-allowlist `service_state` sanitization
//! (never forwarding Wi-Fi credentials, SSIDs, or scan lists), `dynamic-network` in-place
//! updates, `send_urls`, and `radio_yield` signaling.

use windrop_contracts::plugin_manifest::{capabilities, permissions, PluginManifest};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PEER_PREFIX: &str = "plugin:";
pub const REQUEST_PREFIX: &str = "pluginreq:";

const ALLOWED_EVENTS: &[&str] = &[
    "peer",
    "peer_gone",
    "asked",
    "incoming",
    "stored",
    "lost",
    "send",
];
const PEER_EVENTS: &[&str] = &["peer", "peer_gone"];
const REQUEST_EVENTS: &[&str] = &["asked", "incoming", "stored", "lost"];

pub fn call_required_permission(call_name: &str) -> Option<&'static str> {
    match call_name {
        "notify" => Some(permissions::NOTIFY),
        "open_url" => Some(permissions::OPEN_URL),
        "clipboard" => Some(permissions::CLIPBOARD),
        "read_clipboard" => Some(permissions::CLIPBOARD_READ),
        "show_dialog" => Some(permissions::DIALOG),
        "set_bar" | "set_page" | "race_state" => Some(permissions::UI_BAR),
        "set_menu" => Some(permissions::UI_MENU),
        "ble_scan"
        | "ble_advertise"
        | "bluetooth_info"
        | "gatt_connect"
        | "gatt_read"
        | "gatt_write"
        | "gatt_subscribe"
        | "gatt_serve"
        | "gatt_set"
        | "gatt_close"
        | "rfcomm_connect"
        | "rfcomm_listen"
        | "rfcomm_send"
        | "rfcomm_close" => Some(permissions::BLUETOOTH),
        _ => None,
    }
}

/// Abstract line sink for sending JSON commands to a running plugin worker (process or test double).
pub trait WorkerSink: Send + Sync {
    fn write_line(&self, line: &str) -> bool;
    fn is_alive(&self) -> bool;
    fn stop(&self);
}

/// Sanitizes a raw `WinDropService` state snapshot using an explicit allowlist so Wi-Fi
/// passwords, SSIDs, known networks, and scan results are never leaked to third-party plugins.
pub fn sanitize_service_state(state: &Value) -> Value {
    let mut out = Map::new();
    out.insert("do".into(), Value::String("service_state".into()));
    let Some(obj) = state.as_object() else {
        return Value::Object(out);
    };
    for key in ["radio", "mode", "effectiveMode", "wifi", "stationTapId", "card"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            out.insert(key.into(), Value::String(s.into()));
        }
    }
    for key in ["modeChanging", "deaf", "keepBleBeaconDuringTransfer"] {
        if let Some(b) = obj.get(key).and_then(Value::as_bool) {
            out.insert(key.into(), Value::Bool(b));
        }
    }
    if let Some(ch) = obj.get("channel").and_then(Value::as_i64) {
        out.insert("channel".into(), Value::from(ch));
    }
    Value::Object(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IncomingDecision {
    /// Forward sanitized/prefixed event to host UI/event bus.
    ForwardEvent(Value),
    /// Dispatch an authorized RPC call (`name`, `args`, `seq`).
    AuthorizedCall {
        name: String,
        args: Map<String, Value>,
        seq: i64,
    },
    /// Send an immediate error reply back to the worker.
    ReplyError { seq: i64, error: String },
    /// Drop silently (unknown or unauthorized event).
    Drop,
}

#[derive(Default)]
struct WorkerState {
    sink: Option<Arc<dyn WorkerSink>>,
    // Only the latest change since the host read its config matters at startup.
    pending_locale: Option<String>,
}

pub struct PluginBridgeEngine {
    pub manifest: PluginManifest,
    pub directory: PathBuf,
    peer_prefix: String,
    request_prefix: String,
    denied: Mutex<HashSet<String>>,
    worker: Mutex<WorkerState>,
    network: Mutex<(String, u8)>,
    radio_yield: Mutex<bool>,
    last_service_state: Mutex<Option<Value>>,
    last_notify: Mutex<Option<Instant>>,
    last_clip_read: Mutex<Option<Instant>>,
}

impl PluginBridgeEngine {
    pub fn new(manifest: PluginManifest, directory: impl Into<PathBuf>) -> Self {
        let peer_prefix = format!("{PEER_PREFIX}{}:", manifest.id);
        let request_prefix = format!("{REQUEST_PREFIX}{}:", manifest.id);
        Self {
            manifest,
            directory: directory.into(),
            peer_prefix,
            request_prefix,
            denied: Mutex::new(HashSet::new()),
            worker: Mutex::default(),
            network: Mutex::new((String::new(), 0)),
            radio_yield: Mutex::new(false),
            last_service_state: Mutex::new(None),
            last_notify: Mutex::new(None),
            last_clip_read: Mutex::new(None),
        }
    }

    pub fn protocol_name(&self) -> String {
        format!("plugin:{}", self.manifest.id)
    }

    pub fn is_peer(&self, id: &str) -> bool {
        id.starts_with(&self.peer_prefix)
    }

    pub fn is_request(&self, id: &str) -> bool {
        id.starts_with(&self.request_prefix)
    }

    pub fn set_permission_denied(&self, perm: &str, denied: bool) {
        let mut set = self.denied.lock().unwrap();
        if denied {
            set.insert(perm.to_string());
        } else {
            set.remove(perm);
        }
    }

    pub fn allows(&self, perm: &str) -> bool {
        self.manifest.has_permission(perm) && !self.denied.lock().unwrap().contains(perm)
    }

    pub fn runs_without_lan(&self) -> bool {
        self.allows(permissions::BLUETOOTH)
            || (self.manifest.api >= 3 && self.manifest.kind == "integration")
            || (self.manifest.api >= 3 && self.allows(permissions::SERVICE_STATE))
    }

    pub fn supports_dynamic_network(&self) -> bool {
        self.manifest.api >= 3
            && (self.manifest.has_capability(capabilities::DYNAMIC_NETWORK)
                || self.allows(permissions::NETWORK_EVENTS))
    }

    pub fn sends_urls(&self) -> bool {
        self.manifest.api >= 3 && self.allows(permissions::SEND_URLS)
    }

    pub fn attach_worker(&self, sink: Arc<dyn WorkerSink>, address: &str, prefix: u8) {
        *self.network.lock().unwrap() = (address.to_string(), prefix);
        {
            // Serialize replay with live updates so an older locale cannot arrive last.
            let mut worker = self.worker.lock().unwrap();
            if let Some(locale) = worker.pending_locale.take() {
                self.send_locale(sink.as_ref(), &locale);
            }
            worker.sink = Some(sink);
        }
        if (self.allows(permissions::BLUETOOTH) || (self.manifest.api >= 3 && self.manifest.has_capability(capabilities::RADIO_YIELD)))
            && *self.radio_yield.lock().unwrap()
        {
            self.post_command(&json!({"do": "radio_yield", "on": true}));
        }
        if self.manifest.api >= 3 && self.allows(permissions::SERVICE_STATE) {
            if let Some(st) = self.last_service_state.lock().unwrap().clone() {
                self.post_command(&st);
            }
        }
    }

    pub fn detach_worker(&self) {
        if let Some(w) = self.worker.lock().unwrap().sink.take() {
            let _ = w.write_line(r#"{"do":"quit"}"#);
            w.stop();
        }
    }

    /// Updates the active LAN address. Returns `true` if handled in-place via NPP-User v3
    /// `{"do":"network",...}`, or `false` if the caller must restart the worker.
    pub fn update_network(&self, address: &str, prefix: u8) -> bool {
        let mut net = self.network.lock().unwrap();
        if net.0 == address && net.1 == prefix {
            return true;
        }
        if !self.supports_dynamic_network() {
            return false;
        }
        *net = (address.to_string(), prefix);
        drop(net);
        self.post_command(&json!({"do": "network", "address": address, "prefix": prefix}))
    }

    pub fn set_radio_yield(&self, on: bool) {
        *self.radio_yield.lock().unwrap() = on;
        if self.allows(permissions::BLUETOOTH) || (self.manifest.api >= 3 && self.manifest.has_capability(capabilities::RADIO_YIELD)) {
            self.post_command(&json!({"do": "radio_yield", "on": on}));
        }
    }

    pub fn has_ui(&self) -> bool {
        self.manifest.api >= 3
            && (self.allows(permissions::UI_BAR) || self.allows(permissions::UI_MENU))
    }

    pub fn notify_locale(&self, locale: &str) {
        let mut worker = self.worker.lock().unwrap();
        if let Some(sink) = &worker.sink {
            self.send_locale(sink.as_ref(), locale);
        } else {
            worker.pending_locale = Some(locale.to_owned());
        }
    }

    fn send_locale(&self, sink: &dyn WorkerSink, locale: &str) {
        if self.has_ui() && sink.is_alive() {
            sink.write_line(&json!({"do": "locale", "locale": locale}).to_string());
        }
    }

    pub fn notify_service_state(&self, raw_state: &Value) {
        if self.manifest.api < 3 || !self.allows(permissions::SERVICE_STATE) {
            return;
        }
        let sanitized = sanitize_service_state(raw_state);
        *self.last_service_state.lock().unwrap() = Some(sanitized.clone());
        self.post_command(&sanitized);
    }

    pub fn send_urls(&self, id: &str, peer: &str, urls: &[String]) -> bool {
        if !self.sends_urls() {
            return false;
        }
        self.post_command(&json!({
            "do": "send_urls",
            "id": id,
            "peer": peer,
            "urls": urls,
        }))
    }

    pub fn send_files(&self, id: &str, peer: &str, files: &[String]) -> bool {
        if !self.allows(permissions::SEND_FILES) { return false; }
        self.post_command(&json!({
            "do": "send",
            "id": id,
            "peer": peer,
            "files": files,
        }))
    }

    pub fn unwrap_outgoing(&self, cmd: &Value) -> Value {
        let mut copy = cmd.clone();
        if let Some(obj) = copy.as_object_mut() {
            for key in ["id", "peer"] {
                if let Some(s) = obj.get(key).and_then(Value::as_str).map(str::to_string) {
                    let unwrapped = s
                        .strip_prefix(&self.peer_prefix)
                        .or_else(|| s.strip_prefix(&self.request_prefix))
                        .unwrap_or(&s);
                    obj.insert(key.into(), Value::String(unwrapped.to_string()));
                }
            }
        }
        copy
    }

    pub fn post_command(&self, cmd: &Value) -> bool {
        let guard = self.worker.lock().unwrap();
        let Some(w) = guard.sink.as_ref() else {
            return false;
        };
        if !w.is_alive() {
            return false;
        }
        let payload = self.unwrap_outgoing(cmd);
        w.write_line(&payload.to_string())
    }

    /// Filters, validates, and isolates an incoming JSON message emitted by the plugin worker.
    pub fn process_incoming(&self, msg: &Value, now: Instant) -> IncomingDecision {
        let Some(obj) = msg.as_object() else {
            return IncomingDecision::Drop;
        };

        if let Some(call) = obj.get("call").and_then(Value::as_str) {
            let seq = obj.get("seq").and_then(Value::as_i64).unwrap_or(0);
            let Some(perm) = call_required_permission(call) else {
                return IncomingDecision::ReplyError {
                    seq,
                    error: "unknown call".into(),
                };
            };
            if self.manifest.api < 2 || !self.allows(perm) {
                return IncomingDecision::ReplyError {
                    seq,
                    error: format!("permission: {perm}"),
                };
            }
            if call == "notify" {
                let mut last = self.last_notify.lock().unwrap();
                if last.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(3)) {
                    return IncomingDecision::ReplyError {
                        seq,
                        error: "too often".into(),
                    };
                }
                *last = Some(now);
            } else if call == "read_clipboard" {
                let mut last = self.last_clip_read.lock().unwrap();
                if last.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(1)) {
                    return IncomingDecision::ReplyError {
                        seq,
                        error: "too often".into(),
                    };
                }
                *last = Some(now);
            }
            let mut args = obj.clone();
            args.remove("call");
            args.remove("seq");
            return IncomingDecision::AuthorizedCall {
                name: call.to_string(),
                args,
                seq,
            };
        }

        let Some(ev) = obj.get("event").and_then(Value::as_str) else {
            return IncomingDecision::Drop;
        };
        if !ALLOWED_EVENTS.contains(&ev) {
            return IncomingDecision::Drop;
        }
        if (PEER_EVENTS.contains(&ev) || ev == "send")
            && !self.allows(permissions::SEND_FILES)
            && !self.allows(permissions::SEND_URLS)
        {
            return IncomingDecision::Drop;
        }
        if REQUEST_EVENTS.contains(&ev) && !self.allows(permissions::RECEIVE_FILES)
        {
            return IncomingDecision::Drop;
        }

        let id = obj.get("id").and_then(Value::as_str).unwrap_or("");
        if id.is_empty() || id.len() > 200 {
            return IncomingDecision::Drop;
        }

        let mut copy = obj.clone();
        if ev == "peer" {
            // Metadata is advisory. Keep legacy snapshots unchanged and never
            // discard an otherwise valid peer because an optional field is bad.
            if !matches!(
                copy.get("presence").and_then(Value::as_str),
                Some("online" | "offline" | "unknown")
            ) {
                copy.remove("presence");
            }
            if let Some(Value::String(mut scope)) = copy.remove("stableScope") {
                if scope.len() == 64 && scope.bytes().all(|b| b.is_ascii_hexdigit()) {
                    scope.make_ascii_lowercase();
                    copy.insert("stableScope".into(), Value::String(scope));
                }
            }
        }
        if PEER_EVENTS.contains(&ev) {
            copy.insert("id".into(), Value::String(format!("{}{id}", self.peer_prefix)));
        } else if REQUEST_EVENTS.contains(&ev) {
            copy.insert(
                "id".into(),
                Value::String(format!("{}{id}", self.request_prefix)),
            );
        }
        copy.insert("protocol".into(), Value::String(self.protocol_name()));
        copy.remove("address");
        copy.remove("folder");
        IncomingDecision::ForwardEvent(Value::Object(copy))
    }
}

#[derive(Default)]
pub struct PluginHost {
    pub engines: Vec<Arc<PluginBridgeEngine>>,
    pub broken: Vec<(String, String)>,
}

impl PluginHost {
    pub fn load(root: &Path) -> Self {
        let mut host = Self::default();
        let Ok(entries) = std::fs::read_dir(root) else {
            return host;
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();

        let mut seen = HashSet::new();
        for dir in dirs {
            let folder = dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            if folder.starts_with('.') {
                continue;
            }
            let manifest_path = dir.join("plugin.json");
            let text = match std::fs::read_to_string(&manifest_path) {
                Ok(t) => t,
                Err(e) => {
                    host.broken.push((folder, e.to_string()));
                    continue;
                }
            };
            match PluginManifest::parse(&text, false) {
                Ok(manifest) => {
                    if !manifest.id.eq_ignore_ascii_case(&folder) {
                        host.broken
                            .push((folder, "folder name does not match plugin id".into()));
                        continue;
                    }
                    if seen.insert(manifest.id.clone()) {
                        host.engines
                            .push(Arc::new(PluginBridgeEngine::new(manifest, dir)));
                    }
                }
                Err(e) => host.broken.push((folder, e.to_string())),
            }
        }
        host
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MemWorker {
        lines: Mutex<Vec<String>>,
        alive: Mutex<bool>,
    }

    impl MemWorker {
        fn new() -> Self {
            Self {
                lines: Mutex::new(Vec::new()),
                alive: Mutex::new(true),
            }
        }
        fn lines(&self) -> Vec<String> {
            self.lines.lock().unwrap().clone()
        }
    }

    impl WorkerSink for MemWorker {
        fn write_line(&self, line: &str) -> bool {
            self.lines.lock().unwrap().push(line.to_string());
            true
        }
        fn is_alive(&self) -> bool {
            *self.alive.lock().unwrap()
        }
        fn stop(&self) {
            *self.alive.lock().unwrap() = false;
        }
    }

    fn test_engine() -> PluginBridgeEngine {
        let json = r#"{
          "api": 3,
          "id": "org.example.v3",
          "name": "V3 Bridge",
          "version": "1.0.0",
          "kind": "integration",
          "category": "integration",
          "entry": { "type": "exe", "program": "bridge.exe" },
          "permissions": ["send-files", "send-urls", "service-state", "network-events", "notify"],
          "capabilities": ["send-urls", "dynamic-network", "radio-yield"]
        }"#;
        let manifest = PluginManifest::parse(json, false).unwrap();
        PluginBridgeEngine::new(manifest, PathBuf::from("."))
    }

    #[test]
    fn locale_changes_during_startup_reach_the_worker_in_order() {
        let mut engine = test_engine();
        engine.manifest.permissions.push(permissions::UI_BAR.into());
        // The host already sent config, but the worker has not signalled ready.
        engine.notify_locale("fr");
        engine.notify_locale("en");
        let worker = Arc::new(MemWorker::new());
        engine.attach_worker(worker.clone(), "", 0);
        engine.notify_locale("zh-Hant");
        let messages: Vec<Value> = worker
            .lines()
            .iter()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            messages,
            vec![
                json!({"do":"locale","locale":"en"}),
                json!({"do":"locale","locale":"zh-Hant"}),
            ]
        );
    }

    #[test]
    fn delivered_locale_is_not_replayed_on_restart() {
        let mut engine = test_engine();
        engine.manifest.permissions.push(permissions::UI_BAR.into());
        engine.notify_locale("en");
        engine.attach_worker(Arc::new(MemWorker::new()), "", 0);
        engine.detach_worker();
        let restarted = Arc::new(MemWorker::new());
        engine.attach_worker(restarted.clone(), "", 0);
        assert!(restarted.lines().is_empty());
    }

    #[test]
    fn pending_locale_respects_permissions_at_attach() {
        let mut engine = test_engine();
        engine.manifest.permissions.push(permissions::UI_MENU.into());
        engine.notify_locale("fr");
        engine.set_permission_denied(permissions::UI_MENU, true);
        let worker = Arc::new(MemWorker::new());
        engine.attach_worker(worker.clone(), "", 0);
        assert!(worker.lines().is_empty());
    }

    #[test]
    fn locale_updates_only_reach_v3_ui_plugins() {
        let mut engine = test_engine();
        let worker = Arc::new(MemWorker::new());
        engine.attach_worker(worker.clone(), "", 0);
        engine.notify_locale("fr");
        engine.manifest.permissions.push(permissions::UI_BAR.into());
        engine.notify_locale("en");
        engine.set_permission_denied(permissions::UI_BAR, true);
        engine.notify_locale("zh");
        engine.manifest.permissions.push(permissions::UI_MENU.into());
        engine.notify_locale("zh-Hant");
        engine.manifest.api = 2;
        engine.notify_locale("ja");
        let messages: Vec<Value> = worker.lines().iter()
            .map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(messages, vec![
            json!({"do":"locale","locale":"en"}),
            json!({"do":"locale","locale":"zh-Hant"}),
        ]);
    }

    #[test]
    fn peer_metadata_is_optional() {
        let engine = test_engine();
        let forward = |msg: Value| match engine.process_incoming(&msg, Instant::now()) {
            IncomingDecision::ForwardEvent(v) => v,
            other => panic!("expected peer, got {other:?}"),
        };
        let peer = json!({"event":"peer", "id":"p1", "name":"Phone"});
        let legacy = forward(peer.clone());
        assert!(legacy.get("presence").is_none());
        assert!(legacy.get("stableScope").is_none());
        let mut update = peer.clone();
        update["stableScope"] = json!("A".repeat(64));
        for presence in ["online", "offline", "unknown"] {
            update["presence"] = json!(presence);
            let v = forward(update.clone());
            assert_eq!(v["id"], "plugin:org.example.v3:p1");
            assert_eq!(v["presence"], presence);
            assert_eq!(v["stableScope"], "a".repeat(64));
        }
        for invalid in [json!("short"), json!("z".repeat(64)), json!(false)] {
            update["stableScope"] = invalid.clone();
            update["presence"] = invalid;
            assert_eq!(forward(update.clone()), legacy);
        }
    }

    #[test]
    fn npp_user_v3_isolation_sanitization_and_dynamic_network() {
        let engine = test_engine();
        assert!(engine.runs_without_lan());
        assert!(engine.supports_dynamic_network());
        assert!(engine.sends_urls());

        let worker = Arc::new(MemWorker::new());
        engine.attach_worker(worker.clone(), "192.168.1.5", 24);

        // Dynamic network push without restart
        assert!(engine.update_network("10.0.0.7", 16));
        assert!(worker
            .lines()
            .iter()
            .any(|l| l.contains(r#""do":"network""#) && l.contains(r#""address":"10.0.0.7""#)));

        // Sanitized service_state strips SSIDs & known networks while forwarding board coex flag
        engine.notify_service_state(&json!({
            "radio": "on",
            "mode": "concurrent",
            "channel": 149,
            "wifi": "connected",
            "stationTapId": "{TAP}",
            "keepBleBeaconDuringTransfer": true,
            "ssid": "TopSecretWiFi",
            "known": ["HomeNet"],
            "networks": [{"ssid": "CorpNet"}]
        }));
        let st_line = worker
            .lines()
            .into_iter()
            .find(|l| l.contains(r#""do":"service_state""#))
            .unwrap();
        assert!(st_line.contains(r#""stationTapId":"{TAP}""#));
        assert!(st_line.contains(r#""keepBleBeaconDuringTransfer":true"#));
        assert!(!st_line.contains("TopSecretWiFi"));
        assert!(!st_line.contains("HomeNet"));
        assert!(!st_line.contains("CorpNet"));

        // send_urls unwraps peer id prefix
        assert!(engine.send_urls("u1", "plugin:org.example.v3:peer1", &["https://example.org".into()]));
        assert!(worker
            .lines()
            .iter()
            .any(|l| l.contains(r#""do":"send_urls""#) && l.contains(r#""peer":"peer1""#)));

        // radio_yield push
        engine.set_radio_yield(true);
        assert!(worker
            .lines()
            .iter()
            .any(|l| l.contains(r#""do":"radio_yield""#) && l.contains(r#""on":true"#)));

        // Incoming peer is prefixed & address stripped; unauthorized receive event dropped
        let t0 = Instant::now();
        match engine.process_incoming(
            &json!({"event":"peer","id":"p1","name":"Phone","address":"fe80::1"}),
            t0,
        ) {
            IncomingDecision::ForwardEvent(v) => {
                assert_eq!(v["id"], "plugin:org.example.v3:p1");
                assert_eq!(v["protocol"], "plugin:org.example.v3");
                assert!(v.get("address").is_none());
            }
            other => panic!("expected ForwardEvent, got {other:?}"),
        }
        assert_eq!(
            engine.process_incoming(&json!({"event":"asked","id":"r1"}), t0),
            IncomingDecision::Drop
        );

        // Notify rate-limit
        assert!(matches!(
            engine.process_incoming(&json!({"call":"notify","seq":1,"title":"hi"}), t0),
            IncomingDecision::AuthorizedCall { .. }
        ));
        assert_eq!(
            engine.process_incoming(&json!({"call":"notify","seq":2,"title":"hi"}), t0),
            IncomingDecision::ReplyError {
                seq: 2,
                error: "too often".into()
            }
        );
    }
}
