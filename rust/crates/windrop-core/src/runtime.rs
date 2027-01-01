// SPDX-License-Identifier: GPL-2.0-only
//! One per-user runtime per daemon. RPC framing and process I/O stay outside.
use crate::{
    history::{TransferHistory, TransferRecord},
    modules::{EnabledModules, load_enabled_modules},
    persistence::{AppPaths, SettingsRepository},
    plugin_host::{sanitize_service_state, PluginHost},
    protocols::{ProtocolHost, ProtocolSpec},
    service_link::ServiceLink,
    settings::Settings,
    transport::{Launch, Tasks},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io,
    path::Path,
    sync::{Arc, Mutex},
};
use tokio::{
    sync::{broadcast, watch},
    task::JoinHandle,
};

struct Hosts {
    modules: EnabledModules,
    changing: Vec<String>,
    protocols: ProtocolHost,
    gates: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
    plugins: PluginHost,
    applied: Option<Settings>,
    service_state: Option<Value>,
}

impl Hosts {
    fn apply(&mut self, settings: Settings) {
        if self.applied.as_ref() != Some(&settings) {
            if self.applied.as_ref().is_some_and(|old| old.language != settings.language) {
                let locale = crate::l10n::L::resolve(&settings.language);
                for plugin in &self.plugins.engines {
                    plugin.notify_locale(locale);
                }
            }
            self.protocols.apply(&settings);
            self.applied = Some(settings);
        }
    }

    fn service_changed(&mut self, state: Option<Value>) {
        self.protocols
            .notify_service_state(state.clone().unwrap_or_default());
        for plugin in &self.plugins.engines {
            plugin.notify_service_state(state.as_ref().unwrap_or(&Value::Null));
        }
        self.service_state = state;
    }

    fn detach_plugins(&self) {
        for engine in &self.plugins.engines {
            engine.detach_worker();
        }
    }
}

pub struct CoreRuntime {
    paths: AppPaths,
    lan_only: bool,
    settings: SettingsRepository,
    hosts: Arc<Mutex<Hosts>>,
    events: broadcast::Sender<Value>,
    tasks: Tasks,
    service: Option<ServiceLink>,
    listener: Option<JoinHandle<()>>,
    event_listener: Option<JoinHandle<()>>,
}

/// Keep a target stopped across UAC and rescan even after cancellation or
/// a partially successful batch. Never replace unrelated live bridges.
pub struct PluginChange<'a> {
    runtime: &'a CoreRuntime,
    restart: Vec<String>,
}

impl Drop for PluginChange<'_> {
    fn drop(&mut self) {
        let rt = self.runtime;
        let mut next = PluginHost::load(&rt.paths.plugins);
        let mut h = rt.hosts.lock().unwrap();
        let names = std::mem::take(&mut h.changing);
        for plugin in &mut next.engines {
            let name = plugin.protocol_name();
            if names.iter().any(|p| p.eq_ignore_ascii_case(&name)) {
                if let Some(state) = &h.service_state {
                    plugin.notify_service_state(state);
                }
            } else if let Some(live) = h.plugins.engines.iter().find(|p| p.protocol_name() == name) {
                *plugin = live.clone();
            }
        }
        self.restart.retain(|name| next.engines.iter().any(|p| p.protocol_name() == *name));
        h.plugins = next;
        drop(h);
        for name in &self.restart {
            if let Err(reason) = rt.protocol("protocol.start", &json!({"protocol": name})) {
                let _ = rt.events.send(json!({"event":"protocol.failed","protocol":name,"data":{"reason":reason}}));
            }
        }
        let _ = rt.events.send(json!({"event":"plugins.changed","data":{}}));
    }
}

impl CoreRuntime {
    /// Production startup runs inside Tokio. Offline initialization needs no service.
    pub fn open() -> io::Result<Self> {
        Self::open_desktop(false)
    }

    /// Starts an in-process `CoreRuntime` for desktop or headless use.
    /// When `announce` is `true`, `ServiceLink` sends `{"do":"client-open"}` on connect.
    pub fn open_desktop(announce: bool) -> io::Result<Self> {
        let mut runtime = Self::new(AppPaths::discover()?, Vec::new());
        if runtime.lan_only {
            // Windows owns the adapter; never send client-open or wake to an old service.
            return Ok(runtime);
        }
        let service = if announce {
            ServiceLink::connect_default()
        } else {
            ServiceLink::observe_default()
        };
        runtime.listen(service.subscribe_state());
        runtime.listen_service_events(service.subscribe_events());
        runtime.service = Some(service);
        Ok(runtime)
    }

    pub fn lan_only(&self) -> bool {
        self.lan_only
    }

    pub fn service_link(&self) -> Option<&ServiceLink> {
        self.service.as_ref()
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn new(paths: AppPaths, specs: Vec<ProtocolSpec>) -> Self {
        let settings = SettingsRepository(paths.settings.clone());
        let mut hosts = Hosts {
            modules: load_enabled_modules(&paths.plugins.with_file_name("modules.json")),
            changing: Vec::new(),
            protocols: ProtocolHost::new(specs),
            gates: HashMap::new(),
            plugins: PluginHost::load(&paths.plugins),
            applied: None,
            service_state: None,
        };
        // Keep diagnostics available on corrupt settings, without starting engines on defaults.
        if let Ok(mut initial) = settings.load() {
            hosts.modules.apply_to_settings(&mut initial);
            hosts.apply(initial);
        }
        Self {
            lan_only: paths.plugins.with_file_name("lan-share-only").is_file(),
            paths,
            settings,
            hosts: Arc::new(Mutex::new(hosts)),
            // Room for bursts of worker log lines: a lagging client has to resync.
            events: broadcast::channel(4096).0,
            tasks: Tasks::default(),
            service: None,
            listener: None,
            event_listener: None,
        }
    }

    fn listen_service_events(&mut self, mut rx: broadcast::Receiver<Value>) {
        let events = self.events.clone();
        self.event_listener = Some(tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(frame) => {
                        let ev_name = frame
                            .get("event")
                            .and_then(Value::as_str)
                            .unwrap_or("event");
                        let _ = events.send(json!({
                            "event": format!("service.{ev_name}"),
                            "data": frame,
                        }));
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn listen(&mut self, mut states: watch::Receiver<Option<Value>>) {
        let hosts = self.hosts.clone();
        let events = self.events.clone();
        self.listener = Some(tokio::spawn(async move {
            loop {
                {
                    let state = states
                        .borrow_and_update()
                        .as_ref()
                        .map(sanitize_service_state);
                    let mut hosts = hosts.lock().unwrap();
                    if hosts.service_state != state {
                        hosts.service_changed(state);
                        let _ = events
                            .send(json!({"event":"service.changed","data":hosts.service_state}));
                    }
                }
                if states.changed().await.is_err() {
                    break;
                }
            }
        }));
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    pub fn status(&self) -> Value {
        let hosts = self.hosts.lock().unwrap();
        let mut names = hosts.protocols.live_names();
        names.retain(|name| hosts.protocols.get(name).is_some_and(|e| e.online()));
        names.sort_unstable();
        json!({
            "settingsLoaded":hosts.applied.is_some(),
            "protocols":names,
            "plugins":hosts.plugins.engines.len(),
            "brokenPlugins":hosts.plugins.broken.len(),
            "lanOnly":self.lan_only,
            "serviceConnected":self.service.as_ref().is_some_and(ServiceLink::is_connected),
            "serviceState":hosts.service_state,
        })
    }

    pub fn protocol_evidence(&self, names: &[&str], settings: &Settings) -> Value {
        self.hosts.lock().unwrap().protocols.evidence(names, settings)
    }

    pub fn module_enabled(&self, id: &str) -> bool {
        self.hosts.lock().unwrap().modules.has(id)
    }

    pub fn settings(&self) -> io::Result<Settings> {
        let mut hosts = self.hosts.lock().unwrap();
        let mut settings = self.settings.load()?;
        hosts.modules.apply_to_settings(&mut settings);
        hosts.apply(settings.clone());
        Ok(settings)
    }

    pub fn update_settings(&self, patch: &Value) -> io::Result<()> {
        self.update_checked(patch, None)
    }

    pub fn update_linked_devices(&self, expected: &Value, next: &Value) -> io::Result<()> {
        self.update_checked(&json!({"LinkedDevices":next}), Some(expected))
    }

    fn update_checked(&self, patch: &Value, expected_links: Option<&Value>) -> io::Result<()> {
        if patch.get("AppleIdPlusOn").and_then(Value::as_bool) == Some(false)
            && self.paths.settings.parent().is_some_and(|base| {
                crate::identity::is_tpm_profile(&crate::identity::apple_profile(base))
            })
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, crate::l10n::L::t("aid.tpmPlusLocked")));
        }
        let mut hosts = self.hosts.lock().unwrap();
        let mut saved = self.settings.update_checked(patch, expected_links)?;
        hosts.modules.apply_to_settings(&mut saved);
        hosts.apply(saved);
        let _ = self
            .events
            .send(json!({"event":"settings.changed","data":{}}));
        Ok(())
    }

    pub fn protocol(&self, method: &str, params: &Value) -> Result<Value, String> {
        let name = params["protocol"].as_str().ok_or("protocol required")?;
        let mut hosts = self.hosts.lock().unwrap();
        if method == "protocol.stop" {
            hosts.protocols.remove(name);
            return Ok(json!({"stopping":true}));
        }
        if method == "protocol.start" {
            if self.lan_only && name == "airdrop" {
                return Err("AirDrop unavailable on this adapter".into());
            }
            if hosts.changing.iter().any(|p| p.eq_ignore_ascii_case(name)) {
                return Err("plugin maintenance in progress".into());
            }
            tokio::runtime::Handle::try_current().map_err(|_| "async runtime required")?;
            let mut settings = self.settings.load().map_err(|e| e.to_string())?;
            let plugin = hosts
                .plugins
                .engines
                .iter()
                .find(|p| p.protocol_name() == name)
                .cloned();
            if plugin.is_none()
                && !matches!(
                    name,
                    "airdrop"
                        | "localsend"
                        | "quickshare"
                        | "huaweishare"
                        | "mta"
                        | "mtav1"
                        | "xiaomi"
                        | "xiaomi-lyra"
                )
            {
                return Err("unknown protocol".into());
            }
            let launch = Launch {
                name: name.into(),
                app: self
                    .paths
                    .plugins
                    .parent()
                    .ok_or("missing application path")?
                    .into(),
                plugin,
                events: self.events.clone(),
                tasks: self.tasks.clone(),
                gate: hosts.gates.entry(name.into()).or_default().clone(),
            };
            // Explicitly requested from the QR dialog before settings are saved.
            // This copy is scoped to the live worker and never persisted.
            if name == "xiaomi" && params["qrPreview"] == true {
                settings.xiaomi_share_on = true;
            }
            // The QR dialog may override the switch, never an absent module.
            hosts.modules.apply_to_settings(&mut settings);
            if !launch.enabled(&settings) {
                return Err("protocol disabled".into());
            }
            if !launch.program().is_file() {
                return Err("protocol executable unavailable".into());
            }
            if name == "airdrop"
                && crate::airdrop_engine::ensure_service_id(&mut settings.service_id)
            {
                settings = self
                    .settings
                    .update_and_load(&json!({"ServiceId":settings.service_id}))
                    .map_err(|e| e.to_string())?;
                hosts.modules.apply_to_settings(&mut settings);
                let _ = self
                    .events
                    .send(json!({"event":"settings.changed","data":{}}));
            }
            if let Some(folder) = params["folder"].as_str().filter(|s| !s.is_empty()) {
                settings.save_folder = folder.into();
            }
            if !hosts.protocols.contains(name) {
                hosts.protocols.add(launch.spec())?;
            }
            hosts.protocols.apply(&settings);
            hosts.applied = Some(settings);
            return Ok(json!({"requested":true}));
        }
        let engine = hosts.protocols.get(name).ok_or("protocol is not active")?;
        if method == "protocol.buffers" && windrop_transfer::tuning::PROTOCOLS.contains(&name) {
            let mut cmd=json!({"do":"buffers","request":params["request"]});
            if let Some(values)=params.get("values"){
                if !windrop_transfer::tuning::valid(name,values){return Err("invalid buffer values".into());}
                cmd["values"]=values.clone();
            }
            engine.submit(&cmd)?;
            return Ok(json!({"queued":true}));
        }
        if method == "quickshare.proxy" && name == "quickshare" {
            let port = params["port"]
                .as_u64()
                .filter(|p| (1..=65535).contains(p))
                .ok_or("invalid proxy port")?;
            let token = params["token"]
                .as_str()
                .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or("invalid proxy token")?;
            engine.submit(
                &json!({"do":"config","values":{"btProxyPort":port,"btProxyToken":token}}),
            )?;
            return Ok(json!({"queued":true}));
        }
        if method == "quickshare.nudge" && name == "quickshare" {
            engine.submit(&json!({"do":"nudge"}))?;
            return Ok(json!({"queued":true}));
        }
        if method == "protocol.yield" {
            engine.set_radio_yield(params["on"].as_bool().ok_or("on required")?);
            return Ok(json!({"requested":true}));
        }
        if method == "protocol.look" {
            engine.look(params["on"].as_bool().ok_or("on required")?);
            return Ok(json!({"requested":true}));
        }
        let id = params["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or("id required")?;
        let cmd = match method {
            "quickshare.peer" if name == "quickshare" => json!({"do":"ble_peer","id":id,
                "name":params["name"],"type":params["type"],"mac":params["mac"]}),
            "plugin.reply" => {
                json!({"do":"reply","id":id,"ok":params["ok"].as_bool().ok_or("ok required")?,
                "error":params["error"].as_str(),"text":params["text"].as_str(),"button":params["button"].as_i64()})
            }
            "plugin.action" => {
                let source = params["source"]
                    .as_str()
                    .filter(|s| matches!(*s, "bar" | "tray" | "peer"))
                    .ok_or("source required")?;
                let mut action = json!({"do":"ui_action","source":source,"id":id});
                if let Some(peer) = params["peer"].as_str().filter(|p| !p.is_empty()) {
                    action["peer"] = json!(peer);
                }
                action
            }
            "transfer.answer" => {
                json!({"do":"answer","id":id,"accept":params["accept"].as_bool().ok_or("accept required")?})
            }
            "transfer.cancel" => json!({"do":"cancel","id":id}),
            "transfer.send" => {
                let peer = params["peer"]
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .ok_or("peer required")?;
                let urls = params.get("urls").is_some();
                if urls && params.get("files").is_some() {
                    return Err("choose files or urls".into());
                }
                let key = if urls { "urls" } else { "files" };
                let items = params[key]
                    .as_array()
                    .filter(|a| !a.is_empty())
                    .ok_or("empty payload")?;
                if !items.iter().all(|v| {
                    v.as_str().is_some_and(|s| {
                        if urls {
                            TransferHistory::is_web_url(s)
                        } else {
                            Path::new(s).is_absolute() && Path::new(s).is_file()
                        }
                    })
                }) {
                    return Err("invalid payload".into());
                }
                if urls && !hosts.protocols.supports_urls(name) {
                    return Err("URL sending unsupported".into());
                }
                let op = if urls && name != "airdrop" {
                    "send_urls"
                } else {
                    "send"
                };
                {
                    let mut command = json!({"do":op,"peer":peer,"id":id,(key):items});
                    if name == "airdrop" && !urls {
                        if let Some(icon) = params["icon"].as_str().filter(|s| s.len() <= 131072) {
                            command["icon"] = json!(icon);
                        }
                    }
                    command
                }
            }
            _ => return Err("unknown transfer operation".into()),
        };
        engine.submit(&cmd)?;
        Ok(json!({"queued":true}))
    }

    pub fn desktop_settings(&self) -> io::Result<Value> {
        Ok(Value::Object(self.settings.document()?))
    }

    pub fn save_desktop(&self, params: &Value) -> io::Result<()> {
        let mut hosts = self.hosts.lock().unwrap();
        let mut settings = self.settings.save_desktop(&params["settings"])?;
        if let Some(folder) = params["folder"].as_str() {
            settings.save_folder = folder.into();
        }
        hosts.modules.apply_to_settings(&mut settings);
        hosts.apply(settings);
        let _ = self
            .events
            .send(json!({"event":"settings.changed","data":{}}));
        Ok(())
    }

    pub fn save_history(&self, items: &[TransferRecord]) -> io::Result<()> {
        TransferHistory::save(&self.paths.history, items)
    }

    /// Prevent settings/reconciliation from relaunching the host before the
    /// installer has finished renaming the plugin directory.
    pub async fn begin_plugin_change(&self, ids: &[String]) -> Result<PluginChange<'_>, String> {
        let names: Vec<_> = ids.iter().map(|id| format!("plugin:{id}")).collect();
        let guard = {
            let mut h = self.hosts.lock().unwrap();
            if names.is_empty() || !h.changing.is_empty() {
                return Err("missing plugin or another plugin operation is running".into());
            }
            h.changing = names.clone();
            let mut restart = Vec::new();
            for name in &names {
                if h.protocols.contains(name) {
                    h.protocols.remove(name);
                    restart.push(name.clone());
                }
            }
            PluginChange { runtime: self, restart }
        };
        for name in &names {
            tokio::time::timeout(std::time::Duration::from_secs(12), self.wait_stopped(name))
                .await.map_err(|_| format!("timed out stopping {name}"))?;
        }
        Ok(guard)
    }

    pub async fn wait_stopped(&self, name: &str) {
        let gate = self.hosts.lock().unwrap().gates.get(name).cloned();
        if let Some(gate) = gate {
            drop(gate.lock().await);
        }
    }

    /// Dispatch only to the page owner and re-check the live grant at click time.
    pub fn page_command(&self, protocol: &str, msg: &Value) -> bool {
        let Some(id) = protocol.strip_prefix("plugin:") else {return false};
        msg["do"] == "ui_action" && msg["source"] == "page" &&
        self.hosts.lock().unwrap().plugins.engines.iter().any(|p| {
            p.manifest.id == id && p.manifest.api == 3
                && p.allows(windrop_contracts::plugin_manifest::permissions::UI_BAR)
                && p.post_command(msg)
        })
    }

    /// Dedicated UI channel; no general-purpose RPC or file access.
    pub fn race_command(&self, msg: &Value) -> bool {
        use windrop_contracts::plugin_manifest::permissions;
        self.hosts.lock().unwrap().plugins.engines.iter().any(|p| {
            p.manifest.id == "io.github.zheznanohana.race"
                && p.manifest.api == 3 && p.manifest.kind == "integration"
                && p.allows(permissions::UI_BAR)
                && (!matches!(msg["op"].as_str(),Some("login"|"poll"|"submit"|"share"|"withdraw"|"remove"|"arm")) || p.allows(permissions::INTERNET))
                && p.post_command(msg)
        })
    }

    pub fn history(&self) -> Vec<TransferRecord> {
        TransferHistory::load(&self.paths.history)
    }

    pub fn plugins(&self, dir: Option<&Path>) -> Value {
        // A diagnostic scan must never replace the running plugin host.
        if let Some(dir) = dir {
            return catalog(&PluginHost::load(dir));
        }
        catalog(&self.hosts.lock().unwrap().plugins)
    }

    pub fn reload_plugins(&self) -> Value {
        let next = PluginHost::load(&self.paths.plugins);
        let mut hosts = self.hosts.lock().unwrap();
        let modules = load_enabled_modules(&self.paths.plugins.with_file_name("modules.json"));
        if hosts.modules != modules {
            hosts.modules = modules;
            // Stop removed workers before notifying either frontend. Reapply
            // the current snapshot, not raw preferences that could start others.
            if let Some(mut current) = hosts.applied.clone() {
                hosts.modules.apply_to_settings(&mut current);
                hosts.apply(current);
            }
        }
        let active: Vec<_> = hosts
            .plugins
            .engines
            .iter()
            .map(|p| p.protocol_name())
            .filter(|name| hosts.protocols.contains(name))
            .collect();
        for name in &active {
            hosts.protocols.remove(name);
        }
        hosts.detach_plugins();
        if let Some(state) = &hosts.service_state {
            for engine in &next.engines {
                engine.notify_service_state(state);
            }
        }
        hosts.plugins = next;
        let _ = self
            .events
            .send(json!({"event":"plugins.changed","data":{}}));
        let result = catalog(&hosts.plugins);
        drop(hosts);
        for name in active {
            if let Err(reason) = self.protocol("protocol.start", &json!({"protocol":name})) {
                let _ = self.events.send(
                    json!({"event":"protocol.failed","protocol":name,"data":{"reason":reason}}),
                );
            }
        }
        result
    }

    /// Consume the runtime so no commands can race shutdown.
    pub async fn shutdown(mut self) {
        if let Some(listener) = self.listener.take() {
            listener.abort();
            let _ = listener.await;
        }
        if let Some(ev_listener) = self.event_listener.take() {
            ev_listener.abort();
            let _ = ev_listener.await;
        }
        self.hosts.lock().unwrap().protocols.shutdown();
        let tasks = std::mem::take(&mut *self.tasks.lock().unwrap());
        for task in tasks {
            let _ = task.await;
        }
        if let Some(mut service) = self.service.take() {
            service.shutdown().await;
        }
    }
}

impl Drop for CoreRuntime {
    fn drop(&mut self) {
        if let Some(listener) = &self.listener {
            listener.abort();
        }
        if let Some(ev_listener) = &self.event_listener {
            ev_listener.abort();
        }
        let mut hosts = self.hosts.lock().unwrap_or_else(|e| e.into_inner());
        hosts.protocols.shutdown();
        hosts.detach_plugins();
    }
}

fn catalog(host: &PluginHost) -> Value {
    let items: Vec<Value> = host.engines.iter().map(|engine| {
        let manifest = &engine.manifest;
        let name = windrop_contracts::plugin_manifest::PluginManifest::pick_text(
            &manifest.name, crate::l10n::L::code()
        ).unwrap_or_default();
        json!({"id":manifest.id,"name":name,"version":manifest.version,"api":manifest.api,"kind":manifest.kind})
    }).collect();
    json!({"plugins":items,"broken":host.broken})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocols::{Readiness, ShareProtocol};
    use std::fs;
    use tokio::time::{timeout, Duration};

    #[derive(Default)]
    struct Probe(Mutex<Vec<String>>);
    impl ShareProtocol for Probe {
        fn apply(&self, s: &Settings) {
            self.0.lock().unwrap().push(s.language.clone());
        }
        fn stop(&self) {
            self.0.lock().unwrap().push("stop".into());
        }
        fn look(&self, _: bool) {}
        fn cancel(&self, _: &str) {}
        fn answer(&self, _: &str, _: bool) {}
        fn send_files(&self, _: &str, _: &str, _: &[String]) {}
        fn notify_service_state(&self, state: &Value) {
            self.0.lock().unwrap().push(state.to_string());
        }
    }

    fn spec(probe: Arc<Probe>) -> ProtocolSpec {
        ProtocolSpec {
            name: "probe".into(),
            enabled: Box::new(|s| s.local_send_on),
            owns_peer: Box::new(|_| false),
            owns_request: Box::new(|_| false),
            detect: Box::new(Readiness::yes),
            create: Box::new(move || probe.clone()),
            sends_urls: false,
            untrusted_names: false,
            resident: false,
        }
    }


    #[tokio::test]
    async fn windows_network_mode_blocks_only_airdrop_and_preserves_settings() {
        use crate::modules::save_enabled_modules;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let marker = dir.join("lan-share-only");
        fs::write(&marker, b"").unwrap();
        save_enabled_modules(&dir.join("modules.json"), &["radar", "localsend", "quickshare"]).unwrap();
        let paths = AppPaths::new(dir, dir);
        fs::write(&paths.settings, r#"{"Discoverable":true,"LocalSendOn":true,"QuickShareOn":true}"#).unwrap();
        let rt = CoreRuntime::new(paths, vec![]);
        assert!(rt.lan_only());
        assert_eq!(rt.status()["lanOnly"], true);
        assert!(rt.service_link().is_none());
        let err = rt.protocol("protocol.start", &json!({"protocol":"airdrop"})).unwrap_err();
        assert!(err.contains("AirDrop unavailable"));
        let s = rt.settings().unwrap();
        assert!(s.discoverable && s.local_send_on && s.quick_share_on);
        let err = rt.protocol("protocol.start", &json!({"protocol":"localsend"})).unwrap_err();
        assert_eq!(err, "protocol executable unavailable");
        fs::remove_file(marker).unwrap();
        let upgraded = CoreRuntime::new(AppPaths::new(dir, dir), vec![]);
        assert!(!upgraded.lan_only());
        assert!(upgraded.settings().unwrap().discoverable);
    }

    #[tokio::test]
    async fn managed_modules_gate_start_reload_and_qr_preview() {
        use crate::modules::save_enabled_modules;
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        let module_file = tmp.path().join("modules.json");
        save_enabled_modules(&module_file, &["grid"]).unwrap();
        let flags = json!({
            "LocalSendOn":true, "QuickShareOn":true, "HuaweiShareOn":true, "XiaomiShareOn":true,
            "MtaOn":true, "RelayOn":true, "FinderLook":true, "DragFloatWindow":true,
            "AppleIdPlusOn":true, "Accent":"teal", "DeviceView":"list", "Discoverable":true,
        });
        fs::write(&paths.settings, flags.to_string()).unwrap();
        let probe = Arc::new(Probe::default());
        let rt = CoreRuntime::new(paths, vec![spec(probe)]);
        assert_eq!(rt.status()["protocols"], json!([]), "uninstalled LocalSend started");
        let check = || {
            let s = rt.settings().unwrap();
            assert!(s.discoverable);
            assert!(!s.local_send_on && !s.quick_share_on && !s.huawei_share_on && !s.xiaomi_share_on);
            assert!(!s.mta_on && !s.relay_on && !s.finder_look && !s.drag_float_window);
            assert!(!s.apple_id_plus_on && s.accent.is_empty());
            assert_eq!(s.device_view, "grid");
        };
        check();
        rt.update_settings(&flags).unwrap();
        check();
        for name in ["localsend", "quickshare", "huaweishare", "mta", "xiaomi", "xiaomi-lyra"] {
            let args = json!({"protocol": name, "qrPreview": true});
            assert_eq!(rt.protocol("protocol.start", &args).unwrap_err(), "protocol disabled", "{name}");
        }
        save_enabled_modules(&module_file, &["localsend", "list", "xiaomi"]).unwrap();
        rt.reload_plugins();
        rt.update_settings(&json!({"LocalSendOn":true})).unwrap();
        assert_eq!(rt.status()["protocols"], json!(["probe"]));
        assert_eq!(rt.settings().unwrap().device_view, "list");
        assert_eq!(rt.protocol("protocol.start", &json!({"protocol":"xiaomi","qrPreview":true})).unwrap_err(),
            "protocol executable unavailable");
        save_enabled_modules(&module_file, &["grid"]).unwrap();
        rt.reload_plugins();
        assert_eq!(rt.status()["protocols"], json!([]));
        check();
        rt.shutdown().await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn locked_plugin_cancel_then_remove() {
        use crate::{plugin_installer::PluginInstaller, platform_hooks::NoopPluginPlatformHooks};
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        let id = "io.github.zheznanohana.taildrop";
        let dir = paths.plugins.join(id);
        fs::create_dir_all(&dir).unwrap();
        if let Some(src) = std::env::var_os("WINDROP_TEST_TAILDROP_COPY") {
            for file in ["plugin.json", "windrop-taildrop.exe"] {
                fs::copy(Path::new(&src).join(file), dir.join(file)).unwrap();
            }
        } else {
            fs::write(dir.join("plugin.json"), json!({
                "api":3,"id":id,"name":"Lock fixture","version":"1.0.0",
                "kind":"integration","category":"integration","permissions":[],
                "entry":{"type":"exe","program":"bridge.exe"},"capabilities":["dynamic-network"]
            }).to_string()).unwrap();
        }
        // A stand-in host holds a directory handle without FILE_SHARE_DELETE
        // until the real supervisor asks it to quit. No privileged operations.
        let fixture = tmp.path().join("lock_host.rs");
        fs::write(&fixture, r##"
            use std::os::windows::fs::OpenOptionsExt;
            fn main() {
                let dir = std::path::Path::new("plugins").join(std::env::args().nth(1).unwrap());
                let _lock = std::fs::OpenOptions::new().read(true).share_mode(3)
                    .custom_flags(0x02000000).open(dir).unwrap();
                println!("{{\"ready\":true,\"denied\":[]}}");
                for line in std::io::stdin().lines() {
                    if line.unwrap().contains("quit") { break; }
                }
            }
        "##).unwrap();
        assert!(std::process::Command::new("rustc").current_dir(tmp.path())
            .arg(&fixture).arg("-o").arg("windrop-plugin-host.exe").status().unwrap().success());
        let rt = CoreRuntime::new(paths, vec![]);
        let mut events = rt.subscribe();
        let params = json!({"protocol":format!("plugin:{id}")});
        rt.protocol("protocol.start", &params).unwrap();
        for cancelled in [true, false] {
            timeout(Duration::from_secs(10), async {
                loop {
                    let e = events.recv().await.unwrap();
                    if e["event"] == "protocol.started" { break; }
                    assert_ne!(e["event"], "protocol.failed", "{e}");
                }
            }).await.unwrap();
            let before = PluginInstaller::move_aside(&rt.paths.plugins, id, 0).unwrap_err();
            eprintln!("before stop: {before}");
            let guard = rt.begin_plugin_change(&[id.into()]).await.unwrap();
            if !cancelled {
                PluginInstaller::remove(id, &rt.paths.plugins, &NoopPluginPlatformHooks).unwrap();
            }
            drop(guard);
            assert_eq!(dir.exists(), cancelled);
        }
        assert!(rt.plugins(None)["plugins"].as_array().unwrap().is_empty());
        assert_eq!(rt.status()["protocols"], json!([]));
        rt.shutdown().await;
    }

    #[tokio::test]
    async fn plugin_removal_waits_for_exit_and_blocks_relaunch_only_for_target() {
        use crate::{plugin_installer::PluginInstaller, platform_hooks::NoopPluginPlatformHooks};
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        fs::write(&paths.settings, r#"{"LocalSendOn":true}"#).unwrap();
        let id = "org.example.running";
        let dir = paths.plugins.join(id);
        fs::create_dir_all(&dir).unwrap();
        let probe = Arc::new(Probe::default());
        let other = Arc::new(Probe::default());
        let mut target = spec(probe.clone());
        target.name = format!("plugin:{id}");
        let name = target.name.clone();
        let rt = CoreRuntime::new(paths, vec![target, spec(other.clone())]);
        let gate = Arc::new(tokio::sync::Mutex::new(()));
        rt.hosts.lock().unwrap().gates.insert(name.clone(), gate.clone());
        let held = gate.lock().await;
        let ids = [id.to_string()];
        let mut change = Box::pin(rt.begin_plugin_change(&ids));
        assert!(timeout(Duration::from_millis(30), &mut change).await.is_err());
        assert_eq!(probe.0.lock().unwrap().last().unwrap(), "stop");
        assert!(rt.protocol("protocol.start", &json!({"protocol":name})).unwrap_err().contains("maintenance"));
        assert!(rt.begin_plugin_change(&ids).await.is_err());
        drop(held);
        let guard = change.await.unwrap();
        PluginInstaller::remove(id, &rt.paths.plugins, &NoopPluginPlatformHooks).unwrap();
        drop(guard);
        assert!(!dir.exists());
        assert_eq!(rt.status()["protocols"], json!(["probe"]));
        assert!(!other.0.lock().unwrap().contains(&"stop".to_string()));
        rt.shutdown().await;
    }

    #[test]
    fn plus_can_only_be_disabled_after_removing_the_protected_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        fs::write(&paths.settings, r#"{"AppleIdPlusOn":true}"#).unwrap();
        let protected = tmp.path().join(crate::identity::APPLE_TPM_PROFILE);
        fs::create_dir(&protected).unwrap();
        let rt = CoreRuntime::new(paths, vec![]);
        let disable = json!({"AppleIdPlusOn":false});
        assert_eq!(rt.update_settings(&disable).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert!(rt.settings.load().unwrap().apple_id_plus_on);
        rt.update_settings(&json!({"AppleIdOn":false})).unwrap();
        fs::remove_dir(protected).unwrap();
        rt.update_settings(&disable).unwrap();
        assert!(!rt.settings.load().unwrap().apple_id_plus_on);
    }

    #[tokio::test]
    async fn applies_committed_changes_and_stops_each_instance_once() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        fs::write(&paths.settings, r#"{"Language":"en","LocalSendOn":true}"#).unwrap();
        let probe = Arc::new(Probe::default());
        let rt = CoreRuntime::new(paths, vec![spec(probe.clone())]);
        let mut events = rt.subscribe();
        assert_eq!(rt.status()["protocols"], json!(["probe"]));
        rt.settings().unwrap();
        assert!(rt.update_settings(&json!({"Language":42})).is_err());
        assert!(events.try_recv().is_err());
        rt.update_settings(&json!({"Language":"zh"})).unwrap();
        assert_eq!(events.try_recv().unwrap()["event"], "settings.changed");
        rt.update_settings(&json!({"LocalSendOn":false})).unwrap();
        assert_eq!(rt.status()["protocols"], json!([]));
        rt.update_settings(&json!({"LocalSendOn":true})).unwrap();
        rt.shutdown().await;
        assert_eq!(
            *probe.0.lock().unwrap(),
            ["en", "zh", "zh", "stop", "zh", "stop"]
        );
    }

    #[tokio::test]
    async fn observes_only_allowed_fields_and_clears_disconnected_state() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        fs::write(&paths.settings, r#"{"LocalSendOn":true}"#).unwrap();
        let probe = Arc::new(Probe::default());
        let mut rt = CoreRuntime::new(paths, vec![spec(probe.clone())]);
        let mut events = rt.subscribe();
        let (tx, rx) = watch::channel(None);
        rt.listen(rx);
        tx.send(Some(
            json!({"radio":"on","ssid":"private","password":"secret"}),
        ))
        .unwrap();
        let frame = timeout(Duration::from_secs(2), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            frame,
            json!({"event":"service.changed","data":{"do":"service_state","radio":"on"}})
        );
        assert_eq!(rt.status()["serviceState"], frame["data"]);
        assert_eq!(
            probe.0.lock().unwrap().last().unwrap(),
            &frame["data"].to_string()
        );
        tx.send(None).unwrap();
        assert_eq!(
            timeout(Duration::from_secs(2), events.recv())
                .await
                .unwrap()
                .unwrap()["data"],
            Value::Null
        );
        assert!(rt.status()["serviceState"].is_null());
        rt.shutdown().await;
        assert!(tx.is_closed());
        assert!(matches!(
            events.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
    }

    #[tokio::test]
    async fn diagnostic_scans_are_isolated_until_reload() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(tmp.path(), tmp.path());
        let plugins = paths.plugins.clone();
        fs::write(&paths.settings, "invalid").unwrap();
        let rt = CoreRuntime::new(paths, vec![]);
        assert_eq!(rt.status()["settingsLoaded"], false);
        fs::create_dir_all(plugins.join("broken")).unwrap();
        assert_eq!(
            rt.plugins(Some(&plugins))["broken"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(rt.status()["brokenPlugins"], 0);
        let mut events = rt.subscribe();
        rt.reload_plugins();
        assert_eq!(events.try_recv().unwrap()["event"], "plugins.changed");
        assert_eq!(rt.status()["brokenPlugins"], 1);
        rt.shutdown().await;
    }
}
