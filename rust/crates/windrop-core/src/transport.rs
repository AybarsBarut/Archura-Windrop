// SPDX-License-Identifier: GPL-2.0-only
//! Supervised protocol processes. Only fixed application binaries are launched here.
use crate::{
    airdrop_engine::{has_apple_identity, AirdropEngine, AirdropOptions},
    identity,
    networking::{LanAddress, LanCandidate},
    persistence::AppPaths,
    plugin_host::{IncomingDecision, PluginBridgeEngine, WorkerSink},
    plugin_runtime::BridgeWorker,
    protocols::{ProtocolSpec, Readiness, ShareProtocol},
    settings::Settings,
};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    sync::{broadcast, mpsc, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};

type Network = (String, u8);
type Bus = broadcast::Sender<Value>;
pub type Tasks = Arc<Mutex<Vec<JoinHandle<()>>>>;

#[derive(Clone)]
pub struct Launch {
    pub name: String,
    pub app: PathBuf,
    pub plugin: Option<Arc<PluginBridgeEngine>>,
    pub events: Bus,
    pub tasks: Tasks,
    pub gate: Arc<tokio::sync::Mutex<()>>,
}

impl Launch {
    pub fn enabled(&self, s: &Settings) -> bool {
        match self.name.as_str() {
            "airdrop" => s.discoverable,
            "localsend" => s.local_send_on,
            "quickshare" => s.quick_share_on,
            "mta" => s.mta_on,
            "mtav1" => s.mta_v1_on,
            "xiaomi" | "xiaomi-lyra" => s.xiaomi_share_on,
            "huaweishare" => s.huawei_share_on,
            _ => self
                .plugin
                .as_ref()
                .is_some_and(|p| !s.plugins_off.contains(&p.manifest.id)),
        }
    }

    fn applet_name(&self) -> Option<&'static str> {
        if self.plugin.is_some() {
            return None;
        }
        match self.name.as_str() {
            "airdrop" => Some("airdrop"),
            "localsend" => Some("localsend"),
            "mta" => Some("mta"),
            "mtav1" => Some("mtav1"),
            "quickshare" => Some("quickshare"),
            "xiaomi" | "xiaomi-lyra" => Some("xiaomi"),
            _ => None,
        }
    }

    pub fn program(&self) -> PathBuf {
        self.resolve_command().0
    }

    /// Resolves `(executable, prefix_args)`. Prefers the unified multi-call
    /// `windrop-engine.exe` for GPL-2.0 built-ins; keeps `windrop-huaweishare.exe`
    /// (GPL-3.0) and `windrop-plugin-host.exe` standalone, and falls back to
    /// standalone `windrop-<stem>.exe` when `windrop-engine.exe` is absent.
    pub fn resolve_command(&self) -> (PathBuf, Vec<String>) {
        if let Some(applet) = self.applet_name() {
            let unified = self.app.join("windrop-engine.exe");
            if unified.is_file() {
                return (unified, vec![applet.to_string()]);
            }
        }
        let stem = if self.plugin.is_some() {
            "plugin-host"
        } else if self.name == "xiaomi-lyra" {
            "xiaomi"
        } else {
            &self.name
        };
        (self.app.join(format!("windrop-{stem}.exe")), Vec::new())
    }

    pub fn spec(self) -> ProtocolSpec {
        let enabled = self.clone();
        let peer = self.plugin.clone();
        let request = peer.clone();
        let (peer_prefix, request_prefix) = match self.name.as_str() {
            "localsend" => ("ls:", "lsr:"),
            "mta" => ("mta:", "mr:"),
            "mtav1" => ("mtav1:", "mv1r:"),
            "xiaomi" => ("mi:", "xr:"),
            "xiaomi-lyra" => ("mlx:", "xlyra:"),
            "quickshare" => ("qs:", "qr:"),
            "huaweishare" => ("hw:", "hr:"),
            _ => ("", ""),
        };
        ProtocolSpec {
            name: self.name.clone(),
            enabled: Box::new(move |s| enabled.enabled(s)),
            owns_peer: Box::new(move |id| {
                (!peer_prefix.is_empty() && id.starts_with(peer_prefix))
                    || peer.as_ref().is_some_and(|p| p.is_peer(id))
            }),
            owns_request: Box::new(move |id| {
                (!request_prefix.is_empty() && id.starts_with(request_prefix))
                    || request.as_ref().is_some_and(|p| p.is_request(id))
            }),
            detect: Box::new(Readiness::yes),
            sends_urls: self.plugin.as_ref().map_or_else(
                || matches!(self.name.as_str(), "airdrop" | "localsend" | "quickshare" | "mtav1"),
                |p| p.sends_urls(),
            ),
            untrusted_names: self.name != "airdrop",
            resident: false,
            create: Box::new(move || Adapter::start(self.clone())),
        }
    }

    fn emit(&self, event: &str, data: Value) {
        let _ = self
            .events
            .send(json!({"event":event,"protocol":self.name,"data":data}));
    }

    /// Passes the worker's log lines on to the desktop client's engine.log.
    fn log(&self, lines: Option<mpsc::Receiver<String>>) {
        let Some(mut lines) = lines else { return };
        let launch = self.clone();
        tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                launch.emit("protocol.log", json!({"line":line}));
            }
        });
    }

    fn network(&self, xiaomi_interface: &str) -> Network {
        protocol_network(&self.name, &LanAddress::live_candidates(), xiaomi_interface)
    }

    /// Quick Share and MTA v1 discovery also work over Bluetooth alone.
    fn runs_without_lan(&self) -> bool {
        matches!(self.name.as_str(), "airdrop" | "quickshare" | "mtav1")
            || self.plugin.as_ref().is_some_and(|p| p.runs_without_lan())
    }

    async fn spawn(&self, mut settings: Settings, net: &Network) -> Result<Child, String> {
        let (binary, mut args) = self.resolve_command();
        if !binary.is_file() {
            return Err("protocol executable unavailable".into());
        }
        if self.name == "airdrop" {
            let preserve = settings.preserve_timestamps;
            let identity = AppPaths::data_dir()
                .ok()
                .map(|data| identity::apple_identity_dir(&data));
            let opts = AirdropOptions::from_settings(&mut settings, preserve, identity);
            opts.check_identity()?;
            if opts.apple_id_on && !opts.identity_dir.as_deref().is_some_and(has_apple_identity) {
                self.emit(
                    "protocol.log",
                    json!({"line":"AirDrop: the Apple ID identity is on but incomplete; starting without it"}),
                );
            }
            let mut engine = AirdropEngine::start_with_spec(
                &crate::airdrop_engine::build_launch_spec(binary, &opts),
            )
            .map_err(|e| e.to_string())?;
            self.log(engine.take_logs());
            return Ok(Child::Air(Box::new(engine)));
        }
        if let Some(p) = &self.plugin {
            args.extend([p.manifest.id.clone(), net.0.clone(), net.1.to_string()]);
        } else {
            args.extend([
                "--name".into(),
                settings.device_name,
                "--folder".into(),
                settings.save_folder,
                "--address".into(),
                net.0.clone(),
                "--prefix".into(),
                net.1.to_string(),
            ]);
        }
        if self.name == "xiaomi-lyra" {
            args.push("--lyra".into());
            args.push("--xiaomi-mode".into());
            args.push(
                if settings.xiaomi_mode == "everyone" {
                    "everyone"
                } else {
                    "account"
                }
                .into(),
            );
        }
        let mut worker =
            BridgeWorker::spawn(&binary, &args, Some(&self.app), &[]).map_err(|e| e.to_string())?;
        self.log(worker.take_logs());
        if let Some(p) = &self.plugin {
            let ack = timeout(Duration::from_secs(5), worker.events.recv())
                .await
                .ok()
                .flatten();
            let Some(denied) = ack
                .as_ref()
                .filter(|v| v["ready"] == true)
                .and_then(|v| v["denied"].as_array())
            else {
                worker.stop().await;
                return Err("AppContainer launch failed".into());
            };
            for permission in &p.manifest.permissions {
                p.set_permission_denied(permission, denied.iter().any(|v| v == permission));
            }
        } else {
            worker
                .send_json(&json!({"do":"config","values":{
                    "preserveTimestamps":settings.preserve_timestamps,
                    "discoverable":settings.discoverable,
                    "takeAll":false
                }}))
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(Child::Bridge(Box::new(worker)))
    }
}

enum Child {
    Air(Box<AirdropEngine>),
    Bridge(Box<BridgeWorker>),
}
impl Child {
    async fn recv(&mut self) -> Option<Value> {
        match self {
            Self::Air(a) => a.recv_event().await.map(|e| Value::Object(e.payload)),
            Self::Bridge(w) => w.events.recv().await,
        }
    }
    async fn send(&mut self, msg: &Value) -> bool {
        timeout(Duration::from_secs(3), async {
            match self {
                Self::Air(a) => a.send_raw(msg).await,
                Self::Bridge(w) => w.send_json(msg).await.is_ok(),
            }
        })
        .await
        .unwrap_or(false)
    }
    async fn stop(&mut self) {
        match self {
            Self::Air(a) => {
                let _ = a.stop().await;
            }
            Self::Bridge(w) => w.stop().await,
        }
    }
}

struct Sink(mpsc::Sender<Value>);
impl WorkerSink for Sink {
    fn write_line(&self, line: &str) -> bool {
        serde_json::from_str(line).is_ok_and(|v| self.0.try_send(v).is_ok())
    }
    fn is_alive(&self) -> bool {
        !self.0.is_closed()
    }
    fn stop(&self) {
        let _ = self.0.try_send(json!({"do":"quit"}));
    }
}

#[derive(Default)]
struct Session {
    input: Mutex<Option<mpsc::Sender<Value>>>,
    looking: AtomicBool,
    yielding: AtomicBool,
    service_state: Mutex<Option<Value>>,
    sends: Mutex<HashSet<String>>,
    /// Transfers the worker reported as running.
    busy: Mutex<HashSet<String>>,
    calls: Mutex<HashMap<String, (i64, Instant)>>,
}
struct Adapter {
    name: String,
    plugin: Option<Arc<PluginBridgeEngine>>,
    session: Arc<Session>,
    config: watch::Sender<Option<Settings>>,
}

impl Adapter {
    fn start(launch: Launch) -> Arc<Self> {
        let (config, rx) = watch::channel(None);
        let session = Arc::new(Session::default());
        let adapter = Arc::new(Self {
            name: launch.name.clone(),
            plugin: launch.plugin.clone(),
            session: session.clone(),
            config,
        });
        let tasks = launch.tasks.clone();
        let mut handles = tasks.lock().unwrap();
        handles.retain(|t| !t.is_finished());
        handles.push(tokio::spawn(supervise(launch, session, rx)));
        adapter
    }
}

impl ShareProtocol for Adapter {
    fn apply(&self, s: &Settings) {
        self.config.send_if_modified(|current| {
            if current.as_ref().is_some_and(|old| {
                old.device_name == s.device_name
                    && old.save_folder == s.save_folder
                    && old.preserve_timestamps == s.preserve_timestamps
                    && old.discoverable == s.discoverable
                    && old.ask == s.ask
                    && old.service_id == s.service_id
                    && old.apple_id_on == s.apple_id_on
                    && old.media_format == s.media_format
                    && old.receive == s.receive
                    && (self.name != "xiaomi-lyra" || old.xiaomi_mode == s.xiaomi_mode)
                    && (!matches!(self.name.as_str(), "xiaomi" | "xiaomi-lyra")
                        || old.xiaomi_interface == s.xiaomi_interface)
            }) {
                return false;
            }
            *current = Some(s.clone());
            true
        });
    }
    fn stop(&self) {
        self.config.send_replace(None);
    }
    fn online(&self) -> bool {
        self.session.input.lock().unwrap().is_some()
    }
    fn look(&self, on: bool) {
        self.session.looking.store(on, Ordering::Release);
        let _ = self.submit(&json!({"do":"look","on":on}));
    }
    fn answer(&self, id: &str, accept: bool) {
        let _ = self.submit(&json!({"do":"answer","id":id,"accept":accept}));
    }
    fn cancel(&self, id: &str) {
        let _ = self.submit(&json!({"do":"cancel","id":id}));
    }
    fn send_files(&self, id: &str, peer: &str, files: &[String]) {
        let _ = self.submit(&json!({"do":"send","id":id,"peer":peer,"files":files}));
    }
    fn send_urls(&self, id: &str, peer: &str, urls: &[String]) {
        let _ = self.submit(&json!({"do":"send_urls","id":id,"peer":peer,"urls":urls}));
    }
    fn set_radio_yield(&self, on: bool) {
        if let Some(p) = &self.plugin {
            p.set_radio_yield(on)
        } else {
            self.session.yielding.store(on, Ordering::Release);
            let _ = self.submit(&json!({"do":"radio_yield","on":on}));
        }
    }
    fn notify_service_state(&self, state: &Value) {
        if self.plugin.is_none()
            && matches!(self.name.as_str(), "mtav1" | "airdrop")
            && state["do"] == "service_state"
        {
            *self.session.service_state.lock().unwrap() = Some(state.clone());
            let _ = self.submit(state);
        }
    }
    fn submit(&self, cmd: &Value) -> Result<(), String> {
        if cmd["do"] == "reply" {
            let plugin = self.plugin.as_ref().ok_or("not a plugin")?;
            let mut calls = self.session.calls.lock().unwrap();
            let key = cmd["id"].as_str().ok_or("missing call ID")?;
            let (seq, _) = calls.get(key).ok_or("expired plugin call")?;
            let reply = json!({"do":"reply","seq":seq,"ok":cmd["ok"],"error":cmd["error"],"text":cmd["text"],"button":cmd["button"]});
            if !plugin.post_command(&reply) {
                return Err("plugin offline or busy".into());
            }
            calls.remove(key);
            return Ok(());
        }
        if matches!(cmd["do"].as_str(), Some("send" | "send_urls")) {
            let id = cmd["id"].as_str().ok_or("missing send ID")?;
            if id.starts_with("plugin:") || id.starts_with("pluginreq:") {
                return Err("reserved send ID".into());
            }
            let mut sends = self.session.sends.lock().unwrap();
            if sends.contains(id) {
                return Err("duplicate send ID".into());
            }
            self.queue(cmd)?;
            sends.insert(id.to_owned());
            return Ok(());
        }
        self.queue(cmd)
    }
}

impl Adapter {
    fn queue(&self, cmd: &Value) -> Result<(), String> {
        if let Some(p) = &self.plugin {
            use windrop_contracts::plugin_manifest::permissions;
            let id = cmd["id"].as_str().unwrap_or("");
            match cmd["do"].as_str() {
                Some("send" | "send_urls") => {
                    if !p.is_peer(cmd["peer"].as_str().unwrap_or("")) {
                        return Err("wrong plugin peer".into());
                    }
                    if (cmd["do"] == "send" && !p.allows(permissions::SEND_FILES))
                        || (cmd["do"] == "send_urls" && !p.sends_urls())
                    {
                        return Err("send permission denied".into());
                    }
                }
                Some("answer") if !p.is_request(id) || !p.allows(permissions::RECEIVE_FILES) => {
                    return Err("wrong plugin request".into())
                }
                Some("cancel") if id.starts_with("pluginreq:") && !p.is_request(id) => {
                    return Err("wrong plugin request".into())
                }
                Some("ui_action") => {
                    let source = cmd["source"].as_str().unwrap_or("");
                    match source {
                        "bar" if !p.allows(permissions::UI_BAR) => {
                            return Err("ui-bar permission denied".into())
                        }
                        "tray" if !p.allows(permissions::UI_MENU) => {
                            return Err("ui-menu permission denied".into())
                        }
                        "peer" => {
                            if !p.allows(permissions::UI_MENU) {
                                return Err("ui-menu permission denied".into());
                            }
                            if !p.is_peer(cmd["peer"].as_str().unwrap_or("")) {
                                return Err("wrong plugin peer".into());
                            }
                        }
                        "bar" | "tray" => {}
                        _ => return Err("invalid ui_action source".into()),
                    }
                }
                _ => {}
            }
            if p.post_command(cmd) {
                return Ok(());
            }
        } else if let Some(tx) = self.session.input.lock().unwrap().as_ref() {
            if tx.try_send(cmd.clone()).is_ok() {
                return Ok(());
            }
        }
        Err("worker is offline or busy".into())
    }
}

fn protocol_network(protocol: &str, candidates: &[LanCandidate], xiaomi_interface: &str) -> Network {
    if protocol == "quickshare" {
        return (all_networks(candidates), 24);
    }
    if protocol == "huaweishare" {
        return huawei_network(candidates);
    }
    if matches!(protocol, "xiaomi" | "xiaomi-lyra") {
        return crate::networking::select_xiaomi_network(candidates, xiaomi_interface)
            .map(|(ip, prefix)| (ip.to_string(), prefix))
            .unwrap_or_default();
    }
    crate::networking::select_lan_address_with_prefix(candidates, None)
        .map(|(ip, prefix)| (ip.to_string(), prefix))
        .unwrap_or_default()
}

// Huawei discovery is subnet-scoped. Prefer a usable station over a
// competing Ethernet default route, retaining the actual interface mask.
fn huawei_network(candidates: &[LanCandidate]) -> Network {
    let ranked = crate::networking::rank_lan_candidates(candidates);
    ranked.iter().find(|c| c.interface_name.eq_ignore_ascii_case("windrop"))
        .or_else(|| ranked.first())
        .map(|c| (c.addr.to_string(), c.prefix_len()))
        .unwrap_or_default()
}

/// `ip/prefix,ip/prefix` of the adapters with a gateway, in a stable order.
fn all_networks(candidates: &[LanCandidate]) -> String {
    let usable = |c: &&LanCandidate| {
        let own = c.is_windrop_tap();
        c.has_gateway() && (own || !c.is_overlay_vpn() && !c.is_virtual_adapter())
    };
    let mut nets: Vec<_> = candidates
        .iter()
        .filter(usable)
        .map(|c| {
            (
                c.is_windrop_tap(),
                format!("{}/{}", c.ipv4, c.prefix_len()),
            )
        })
        .collect();
    nets.sort();
    let nets: Vec<_> = nets.into_iter().map(|n| n.1).collect();
    nets.join(",")
}

// A lost LAN must stop LAN-only workers even if they support address updates.
fn keep_worker(plugin: Option<&PluginBridgeEngine>, current: &Network, next: &Network) -> bool {
    current == next
        || plugin.is_some_and(|p| {
            (!next.0.is_empty() || p.runs_without_lan()) && p.update_network(&next.0, next.1)
        })
}

fn expire_calls(session: &Session, plugin: &PluginBridgeEngine) {
    session.calls.lock().unwrap().retain(|_, (seq, when)| {
        if when.elapsed() < Duration::from_secs(60) {
            return true;
        }
        plugin.post_command(&json!({"do":"reply","seq":seq,"ok":false,"error":"host timeout"}));
        false
    });
}

// Subscribe before spawning so a login/logout during startup isn't lost.
fn lyra_identity_change(protocol: &str, mode: &str) -> impl std::future::Future<Output = ()> {
    let changes = (protocol == "xiaomi-lyra" && mode != "everyone")
        .then(|| crate::xiaomi_account::ACCOUNT_CHANGED.subscribe());
    async move {
        match changes {
            Some(mut rx) => { let _ = rx.changed().await; }
            None => std::future::pending().await,
        }
    }
}

async fn supervise(
    launch: Launch,
    session: Arc<Session>,
    mut config: watch::Receiver<Option<Settings>>,
) {
    let _exclusive = launch.gate.lock().await;
    if config.changed().await.is_err() {
        return;
    }
    let mut retry = 1;
    loop {
        let Some(settings) = config.borrow_and_update().clone() else {
            break;
        };
        let xiaomi_interface = settings.xiaomi_interface.clone();
        let mut net = launch.network(&xiaomi_interface);
        if net.0.is_empty() && !launch.runs_without_lan() {
            launch.emit("protocol.waiting", json!({"reason":"no LAN"}));
        } else {
            let identity = lyra_identity_change(&launch.name, &settings.xiaomi_mode);
            tokio::pin!(identity);
            match launch.spawn(settings, &net).await {
                Ok(mut child) => {
                    if config.borrow().is_none() || config.has_changed().is_err() {
                        child.stop().await;
                        break;
                    }
                    let (tx, mut rx) = mpsc::channel(64);
                    if let Some(p) = &launch.plugin {
                        p.attach_worker(Arc::new(Sink(tx.clone())), &net.0, net.1);
                    }
                    *session.input.lock().unwrap() = Some(tx);
                    if session.yielding.load(Ordering::Acquire) {
                        child.send(&json!({"do":"radio_yield","on":true})).await;
                    }
                    if session.looking.load(Ordering::Acquire) {
                        child.send(&json!({"do":"look","on":true})).await;
                    }
                    if launch.plugin.is_none()
                        && matches!(launch.name.as_str(), "mtav1" | "airdrop")
                    {
                        let cached = session.service_state.lock().unwrap().clone();
                        if let Some(st) = cached {
                            child.send(&st).await;
                        }
                    }
                    launch.emit("protocol.started", json!({}));
                    let mut tick = tokio::time::interval(Duration::from_secs(3));
                    tick.tick().await;
                    let since = Instant::now();
                    loop {
                        tokio::select! {
                            _ = config.changed() => break,
                            _ = &mut identity => break,
                            _ = tick.tick(), if launch.name != "airdrop" => {
                                let plugin = launch.plugin.as_deref();
                                if let Some(p) = plugin { expire_calls(&session, p); }
                                let next = launch.network(&xiaomi_interface);
                                // A new address must not cut a transfer short.
                                if next != net && !session.busy.lock().unwrap().is_empty() { continue; }
                                if !keep_worker(plugin, &net, &next) { break; }
                                net = next;
                            }
                            msg = rx.recv() => {
                                let Some(msg) = msg else { break };
                                if msg["do"] == "quit" || !child.send(&msg).await { break; }
                            }
                            event = child.recv() => {
                                let Some(event) = event else { break };
                                forward(&launch, &session, event);
                            }
                        }
                    }
                    session.input.lock().unwrap().take();
                    drop(rx);
                    if let Some(p) = &launch.plugin {
                        p.detach_worker();
                    }
                    session.calls.lock().unwrap().clear();
                    session.busy.lock().unwrap().clear();
                    for id in session.sends.lock().unwrap().drain() {
                        launch.emit("protocol.event",json!({"event":"send","id":id,"state":"failed","reason":"worker stopped"}));
                    }
                    child.stop().await;
                    launch.emit("protocol.stopped", json!({}));
                    if since.elapsed().as_secs() > 10 {
                        retry = 1;
                    }
                }
                Err(reason) => launch.emit("protocol.failed", json!({"reason":reason})),
            }
        }
        if config.borrow().is_none() || config.has_changed().is_err() {
            break;
        }
        tokio::select! {_=sleep(Duration::from_secs(retry))=>{},_=config.changed()=>{}}
        retry = (retry * 2).min(15);
    }
}

fn forward(launch: &Launch, session: &Session, event: Value) {
    let mut msg = if let Some(p) = &launch.plugin {
        match p.process_incoming(&event, Instant::now()) {
            IncomingDecision::ForwardEvent(v) => v,
            IncomingDecision::Drop => return,
            IncomingDecision::ReplyError { seq, error } => {
                p.post_command(&json!({"do":"reply","seq":seq,"ok":false,"error":error}));
                return;
            }
            IncomingDecision::AuthorizedCall { seq, name, args } => {
                let mut calls = session.calls.lock().unwrap();
                if calls.len() >= 32 {
                    p.post_command(&json!({"do":"reply","seq":seq,"ok":false,"error":"host busy"}));
                } else {
                    let id = uuid::Uuid::new_v4().to_string();
                    calls.insert(id.clone(), (seq, Instant::now()));
                    launch.emit("plugin.call", json!({"id":id,"name":name,"args":args}));
                }
                return;
            }
        }
    } else {
        event
    };
    if msg["event"] == "busy" && launch.plugin.is_none() {
        let mut busy = session.busy.lock().unwrap();
        let id = msg["id"].as_str().unwrap_or_default();
        if msg["on"] == true {
            busy.insert(id.to_owned());
        } else {
            busy.remove(id);
        }
        return;
    }
    if msg["event"] == "send" {
        // A refused /Upload follows an accepted /Ask. Report a terminal
        // failure to both the send tracker and clients, distinct from a decline.
        if launch.plugin.is_none() && launch.name == "airdrop" && msg["state"] == "refused" {
            msg["state"] = json!("failed");
            msg["reason"] = json!("upload_refused");
        }
        let Some(id) = msg["id"].as_str() else { return };
        let mut sends = session.sends.lock().unwrap();
        if !sends.contains(id) {
            return;
        }
        if matches!(
            msg["state"].as_str(),
            Some("sent" | "done" | "declined" | "cancelled" | "failed")
        ) {
            sends.remove(id);
        }
    }
    if msg["event"].is_string() {
        launch.emit("protocol.event", msg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windrop_contracts::plugin_manifest::PluginManifest;

    fn event_channel(name: &str) -> (Launch, broadcast::Receiver<Value>) {
        let (events, rx) = broadcast::channel(4);
        let launch = Launch {
            name: name.into(),
            app: PathBuf::new(),
            plugin: None,
            events,
            tasks: Default::default(),
            gate: Default::default(),
        };
        (launch, rx)
    }

    #[test]
    fn airdrop_upload_refusal_finishes_only_the_matching_send_once() {
        let (launch, mut rx) = event_channel("airdrop");
        let session = Arc::new(Session::default());
        let (tx, mut commands) = mpsc::channel(2);
        *session.input.lock().unwrap() = Some(tx);
        let adapter = Adapter {
            name: launch.name.clone(),
            plugin: None,
            session: session.clone(),
            config: watch::channel(None).0,
        };
        session.sends.lock().unwrap().insert("other".into());
        let send = json!({"do":"send", "id":"tx", "peer":"phone", "files":["a.txt"]});
        for phase in ["upload", "receipt"] {
            // Reuse the same ID to check that the first refusal retired it.
            adapter.submit(&send).unwrap();
            assert_eq!(commands.try_recv().unwrap(), send);
            let refusal = json!({
                "event":"send", "id":"tx", "state":"refused", "phase":phase,
                "confirmed":false, "submitted":42
            });
            forward(&launch, &session, refusal.clone());
            let event = rx.try_recv().unwrap();
            assert_eq!(event["event"], "protocol.event");
            assert_eq!(event["protocol"], "airdrop");
            assert_eq!(event["data"], json!({
                "event":"send", "id":"tx", "state":"failed", "reason":"upload_refused",
                "phase":phase, "confirmed":false, "submitted":42
            }));
            assert_eq!(*session.sends.lock().unwrap(), HashSet::from(["other".to_owned()]));
            forward(&launch, &session, refusal);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn airdrop_offer_declines_and_unrelated_events_keep_their_meaning() {
        for (protocol, kind, state, terminal) in [
            ("airdrop", "send", "declined", true),
            ("airdrop", "send", "sending", false),
            ("airdrop", "send", "sent", true),
            ("airdrop", "send", "cancelled", true),
            ("airdrop", "send", "failed", true),
            ("airdrop", "answered", "refused", false),
            ("localsend", "send", "refused", false),
        ] {
            let (launch, mut rx) = event_channel(protocol);
            let session = Session::default();
            session.sends.lock().unwrap().insert("tx".into());
            let msg = json!({"event":kind, "id":"tx", "state":state});
            forward(&launch, &session, msg.clone());
            assert_eq!(rx.try_recv().unwrap()["data"], msg);
            assert_eq!(session.sends.lock().unwrap().contains("tx"), !terminal);
        }
    }

    #[test]
    fn upgrade_dispatch_preserves_legacy_and_standalone_workers() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().to_owned();
        let mut launch = Launch {
            name: "xiaomi-lyra".into(),
            app: app.clone(),
            plugin: None,
            events: broadcast::channel(1).0,
            tasks: Default::default(),
            gate: Default::default(),
        };
        assert_eq!(launch.resolve_command(), (app.join("windrop-xiaomi.exe"), vec![]));
        let engine = app.join("windrop-engine.exe");
        std::fs::write(&engine, b"fixture").unwrap();
        for name in ["airdrop", "mta", "mtav1", "localsend", "quickshare", "xiaomi", "xiaomi-lyra"] {
            launch.name = name.into();
            let applet = name.trim_end_matches("-lyra");
            assert_eq!(launch.resolve_command(), (engine.clone(), vec![applet.into()]));
        }
        launch.name = "huaweishare".into();
        assert_eq!(launch.resolve_command(), (app.join("windrop-huaweishare.exe"), vec![]));
    }

    #[test]
    fn huawei_prefers_station_to_ethernet_and_falls_back() {
        let mut list = [
            LanCandidate::from_cidr("vEthernet", "ExternalSwitch", "192.168.1.5/24", Some("192.168.1.1".parse().unwrap())).unwrap(),
            LanCandidate::from_cidr("windrop", "TAP", "192.168.10.129/25", Some("192.168.10.130".parse().unwrap())).unwrap(),
        ];
        assert_eq!(huawei_network(&list), ("192.168.10.129".into(), 25));
        list[1].ipv4 = "169.254.1.1".parse().unwrap();
        assert_eq!(huawei_network(&list), ("192.168.1.5".into(), 24));
        assert_eq!(huawei_network(&[]), Network::default());
    }

    #[test]
    fn xiaomi_interface_stays_on_wifi_when_ethernet_returns() {
        let ethernet = LanCandidate::from_cidr(
            "Ethernet", "Realtek", "10.10.0.2/24", Some("10.10.0.1".parse().unwrap()),
        ).unwrap();
        let wifi = LanCandidate::from_cidr(
            "windrop", "TAP-Windows Adapter V9", "10.20.0.2/24",
            Some("10.20.0.1".parse().unwrap()),
        ).unwrap();
        for protocol in ["xiaomi", "xiaomi-lyra"] {
            // Automatic mode now prefers Wi-Fi despite Ethernet enumerating first.
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), wifi.clone()], ""),
                ("10.20.0.2".into(), 24));
            for candidates in [vec![wifi.clone()], vec![ethernet.clone(), wifi.clone()],
                vec![wifi.clone(), ethernet.clone()]] {
                assert_eq!(protocol_network(protocol, &candidates, "  WINDROP  "),
                    ("10.20.0.2".into(), 24));
            }
            // A missing or unconfigured pinned interface never switches to Ethernet.
            assert_eq!(protocol_network(protocol, &[ethernet.clone()], "windrop"), Network::default());
            let mut renewed = wifi.clone();
            renewed.ipv4 = "169.254.5.168".parse().unwrap();
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), renewed.clone()], "windrop"), Network::default());
            renewed.ipv4 = "10.30.0.20".parse().unwrap();
            renewed.mask = crate::networking::prefix_to_mask(25);
            renewed.gateway = Some("10.30.0.1".parse().unwrap());
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), renewed], "windrop"),
                ("10.30.0.20".into(), 25));
        }
        assert_eq!(protocol_network("localsend", &[ethernet, wifi], "windrop"),
            ("10.10.0.2".into(), 24));
    }

    #[test]
    fn xiaomi_follows_wifi_across_takeover_and_handback_without_ethernet() {
        let ethernet = LanCandidate::from_cidr(
            "Ethernet", "Realtek", "10.10.0.2/24", Some("10.10.0.1".parse().unwrap()),
        ).unwrap();
        let mut native = LanCandidate::from_cidr(
            "Custom wireless name", "Wireless adapter", "10.20.0.2/24",
            Some("10.20.0.1".parse().unwrap()),
        ).unwrap();
        native.is_wifi = true;
        let station = LanCandidate::from_cidr(
            "windrop", "TAP-Windows Adapter V9", "10.20.0.3/24",
            Some("10.20.0.1".parse().unwrap()),
        ).unwrap();
        for protocol in ["xiaomi", "xiaomi-lyra"] {
            for (wifi, expected) in [(native.clone(), "10.20.0.2"),
                (station.clone(), "10.20.0.3"), (native.clone(), "10.20.0.2")] {
                for selector in ["", " @WiFi "] {
                    assert_eq!(protocol_network(protocol, &[ethernet.clone(), wifi.clone()], selector),
                        (expected.into(), 24));
                }
            }
            assert_eq!(protocol_network(protocol, &[native.clone(), station.clone(), ethernet.clone()], "@wifi"),
                ("10.20.0.3".into(), 24));
            assert_eq!(protocol_network(protocol, &[ethernet.clone()], "@wifi"), Network::default());
            assert_eq!(protocol_network(protocol, &[ethernet.clone()], ""), ("10.10.0.2".into(), 24));
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), native.clone()], "Ethernet"),
                ("10.10.0.2".into(), 24));
            let mut apipa = native.clone();
            apipa.ipv4 = "169.254.1.2".parse().unwrap();
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), apipa], "@wifi"), Network::default());
            assert_eq!(protocol_network(protocol, &[], ""), Network::default());
            let mut renewed = native.clone();
            renewed.ipv4 = "10.30.0.20".parse().unwrap();
            renewed.mask = crate::networking::prefix_to_mask(25);
            renewed.gateway = Some("10.30.0.1".parse().unwrap());
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), renewed], "@wifi"),
                ("10.30.0.20".into(), 25));
            // Explicit names retain strict binding, including while the named Wi-Fi is gone.
            assert_eq!(protocol_network(protocol, &[ethernet.clone(), station.clone()], "Custom wireless name"),
                Network::default());
        }
        let mut misleading = ethernet.clone();
        misleading.interface_name = "Wi-Fi".into();
        assert_eq!(protocol_network("xiaomi", &[misleading], "@wifi"), Network::default());
        let mut vpn = native.clone();
        vpn.description = "WireGuard Tunnel".into();
        assert_eq!(protocol_network("xiaomi", &[vpn], "@wifi"), Network::default());
        assert_eq!(protocol_network("localsend", &[ethernet.clone(), native.clone()], "@wifi"),
            ("10.10.0.2".into(), 24));
        assert_eq!(protocol_network("xiaomi", &[ethernet, native], ""),
            ("10.20.0.2".into(), 24));
    }

    #[test]
    fn changing_xiaomi_interface_restarts_only_xiaomi_workers() {
        for name in ["xiaomi", "xiaomi-lyra", "localsend"] {
            let (config, mut updates) = watch::channel(None);
            let adapter = Adapter {
                name: name.into(), plugin: None,
                session: Arc::new(Session::default()), config,
            };
            let mut settings = Settings::default();
            adapter.apply(&settings);
            updates.borrow_and_update();
            settings.xiaomi_interface = "windrop".into();
            adapter.apply(&settings);
            assert_eq!(updates.has_changed().unwrap(), name != "localsend");
            if name != "localsend" {
                assert_eq!(updates.borrow_and_update().as_ref().unwrap().xiaomi_interface, "windrop");
                adapter.apply(&settings);
                assert!(!updates.has_changed().unwrap());
            }
        }
    }

    #[tokio::test]
    async fn xiaomi_identity_change_only_restarts_account_lyra() {
        let account = lyra_identity_change("xiaomi-lyra", "account");
        let public = lyra_identity_change("xiaomi-lyra", "everyone");
        let qr = lyra_identity_change("xiaomi", "account");
        crate::xiaomi_account::ACCOUNT_CHANGED.send_replace(());
        let replacement = lyra_identity_change("xiaomi-lyra", "account");
        tokio::select! {
            biased;
            _ = public => panic!("public worker restarted"),
            _ = qr => panic!("QR worker restarted"),
            _ = replacement => panic!("new worker received a stale signal"),
            _ = account => (),
            _ = sleep(Duration::from_secs(1)) => panic!("old worker missed identity change"),
        }
    }

    #[test]
    fn quick_share_listens_on_every_real_adapter() {
        let adapter = |name: &str, description: &str, cidr: &str, gateway: Option<&str>| {
            let mut c = LanCandidate::from_cidr(name, description, cidr, None).unwrap();
            c.gateway = gateway.map(|g| g.parse().unwrap());
            c
        };
        let list = [
            adapter(
                "windrop",
                "TAP-Windows Adapter V9",
                "192.168.1.8/24",
                Some("192.168.1.1"),
            ),
            adapter("Ethernet", "Realtek", "10.0.0.5/16", Some("10.0.0.1")),
            adapter("Ethernet 2", "Realtek", "10.9.0.5/16", None),
            adapter(
                "vEthernet",
                "Hyper-V Virtual Ethernet",
                "172.20.0.1/20",
                Some("172.20.0.2"),
            ),
        ];
        assert_eq!(all_networks(&list), "10.0.0.5/16,192.168.1.8/24");
        assert_eq!(all_networks(&[]), "");
    }

    #[test]
    fn network_changes_restart_static_workers_and_update_dynamic_workers() {
        let old = ("192.168.10.2".into(), 24);
        let next = ("10.2.3.4".into(), 16);
        assert!(keep_worker(None, &old, &old));
        assert!(!keep_worker(None, &old, &next));
        let manifest = PluginManifest::parse(
            r#"{
            "id":"org.example.transport","api":3,"name":"test","version":"1.0.0",
            "kind":"transport","entry":{"type":"exe","program":"test.exe"},
            "permissions":["lan","send-files","network-events"]
        }"#,
            false,
        )
        .unwrap();
        let plugin = PluginBridgeEngine::new(manifest, PathBuf::new());
        let (tx, mut rx) = mpsc::channel(2);
        plugin.attach_worker(Arc::new(Sink(tx)), &old.0, old.1);
        assert!(keep_worker(Some(&plugin), &old, &next));
        assert_eq!(
            rx.try_recv().unwrap(),
            json!({"do":"network","address":next.0,"prefix":16})
        );
        assert!(!keep_worker(Some(&plugin), &next, &Network::default()));
        plugin.set_permission_denied("network-events", true);
        assert!(!keep_worker(Some(&plugin), &next, &old));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn mtav1_builtin_adapter_caches_and_forwards_service_state() {
        let (_cfg, _rx) = watch::channel(None);
        let session = Arc::new(Session::default());
        let (tx, mut rx) = mpsc::channel(4);
        *session.input.lock().unwrap() = Some(tx);

        let mtav1 = Adapter {
            name: "mtav1".into(),
            plugin: None,
            session: session.clone(),
            config: _cfg.clone(),
        };
        let state = json!({"do": "service_state", "effectiveMode": "concurrent", "radio": "on"});
        mtav1.notify_service_state(&state);
        assert_eq!(rx.try_recv().unwrap(), state);
        assert_eq!(
            session.service_state.lock().unwrap().as_ref(),
            Some(&state)
        );

        let other = Adapter {
            name: "mta".into(),
            plugin: None,
            session: Arc::new(Session::default()),
            config: _cfg.clone(),
        };
        other.notify_service_state(&state);
        assert!(other.session.service_state.lock().unwrap().is_none());

        let air_session = Arc::new(Session::default());
        let (air_tx, mut air_rx) = mpsc::channel(4);
        *air_session.input.lock().unwrap() = Some(air_tx);
        let airdrop = Adapter {
            name: "airdrop".into(),
            plugin: None,
            session: air_session.clone(),
            config: _cfg,
        };
        let coex_state = json!({
            "do": "service_state",
            "radio": "on",
            "keepBleBeaconDuringTransfer": true
        });
        airdrop.notify_service_state(&coex_state);
        assert_eq!(air_rx.try_recv().unwrap(), coex_state);
        assert_eq!(
            air_session.service_state.lock().unwrap().as_ref(),
            Some(&coex_state)
        );
    }

    #[test]
    fn mtav1_builtin_spec_enables_send_urls() {
        let launch = Launch {
            name: "mtav1".into(),
            app: PathBuf::new(),
            plugin: None,
            events: broadcast::channel(1).0,
            tasks: Default::default(),
            gate: Default::default(),
        };
        assert!(launch.spec().sends_urls);
    }
}
