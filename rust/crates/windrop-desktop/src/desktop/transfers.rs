#[path = "notifications.rs"]
mod notifications;
use super::*;
use windrop_win_shell::{contract::ToastPayload, toast::{show_toast, dismiss_ask}};
use windrop_core::{
    default_target::{DefaultDevices, DefaultTarget},
    device_roster::{DeviceRoster, PeerDevice, TransferRequest},
    history::{TransferHistory, TransferRecord},
    settings::Settings,
    trusted_senders,
    xiaomi_pairing::XiaomiSharePairing,
};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

fn auto_accept_offer(protocol: &str, msg: &Value, mode: &str, remembered: bool) -> bool {
    let trusted = protocol == "xiaomi-lyra" && msg["trusted"] == true;
    // Public Xiaomi transfers are unauthenticated by design. Enabling
    // Everyone mode never bypasses this gate: they are stored automatically
    // only when the user also selected AutoAcceptMode == "everyone".
    let public_xiaomi = protocol == "xiaomi-lyra" && msg["public"] == true;
    let waits = msg["waits"] != false;
    // Huawei offers have no authenticated contact identity. Only the
    // explicit Everyone policy permits unattended acceptance.
    if matches!(family(protocol), "localsend" | "huawei") || public_xiaomi {
        mode == "everyone"
    } else {
        (protocol == "airdrop" || trusted)
            && (!waits
                || mode == "everyone"
                || (mode == "contacts" && (msg["contact"] == true || trusted))
                || remembered)
    }
}

// One meter per transfer; use monotonic time and the original WPF smoothing.
#[derive(Default)]
struct Meter {
    previous: Option<(Instant, u64)>,
    last_progress: Option<Instant>,
    rate: Option<f64>,
    done: u64,
}
impl Meter {
    // Progress notifications can keep arriving with the same byte count.
    fn expire(&mut self, now: Instant) -> bool {
        if self.last_progress.is_some_and(|at| now.saturating_duration_since(at).as_secs() >= 2) {
            self.last_progress = None;
            self.previous = None;
            return self.rate.take().is_some();
        }
        false
    }

    fn update(&mut self, bytes: u64, now: Instant) {
        if bytes < self.done {
            *self = Self::default();
        }
        self.expire(now);
        // Zero can seed a new transfer. After a stall only forward progress
        // may seed the next sample, even if a timer already expired the rate.
        if self.previous.is_none() && bytes == self.done && bytes != 0 {
            return;
        }
        if bytes > self.done {
            self.last_progress = Some(now);
        }
        self.done = bytes;
        let (last, base) = *self.previous.get_or_insert((now, bytes));
        let dt = now.saturating_duration_since(last).as_secs_f64();
        if dt >= 0.25 && bytes > base {
            let current = (bytes - base) as f64 / dt;
            self.rate = Some(self.rate.map_or(current, |old| old * 0.65 + current * 0.35));
            self.previous = Some((now, bytes));
        }
    }
    fn label(&self, mut base: String, enabled: bool) -> String {
        if enabled {
            if let Some(bps) = self.rate.filter(|v| *v >= 1024.) {
                let (divisor, unit) = if bps >= 1048576. {
                    (1048576., "MB/s")
                } else {
                    (1024., "KB/s")
                };
                base.push_str(&format!(" · {:.1} {unit}", bps / divisor));
            }
        }
        base
    }
}
fn percent(key: &str, progress: f64) -> String {
    L::t(key).replace("{0:P0}", &format!("{:.0}%", progress * 100.))
}
fn outgoing_records(
    peer: &str,
    files: Vec<String>,
    status: &str,
    error: &str,
    transferred: u64,
) -> Vec<TransferRecord> {
    use windrop_core::media_and_folders::SendRules;
    let make = || TransferRecord {
        direction: "sent".into(),
        peer: peer.to_owned(),
        status: status.to_owned(),
        error: error.to_owned(),
        ..Default::default()
    };
    if files.iter().all(|v| TransferHistory::is_web_url(v)) {
        return files
            .into_iter()
            .map(|url| TransferRecord {
                name: TransferHistory::short_url_label(&url),
                url,
                ..make()
            })
            .collect();
    }
    let first = SendRules::name(&files[0]);
    let name = if files.len() == 1 {
        first
    } else {
        L::f("send.summary", &[&first, &files.len(), &(files.len() - 1)])
    };
    let mut has_directory = false;
    let bytes = files
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .inspect(|m| has_directory |= m.is_dir())
        .filter(|m| m.is_file())
        .fold(0u64, |sum, m| sum.saturating_add(m.len()));
    vec![TransferRecord {
        name,
        paths: files,
        // Directory contents are included in worker progress, not file metadata.
        bytes: if has_directory || bytes == 0 { bytes.max(transferred) } else { bytes },
        ..make()
    }]
}

#[path = "relay_cleanup.rs"]
mod relay_cleanup;

struct RelayOrigin {
    from: String,
    cleanup: Option<relay_cleanup::Batch>,
}

// A transfer can outlive its discovery row. Keep its radio state on the job
// so losing the peer cannot hide a transfer or leave an old /Ask protected.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AirSend {
    Connecting,
    Offer,
    Transferring,
}

struct Outgoing {
    device: String,
    peer_name: String,
    air: Option<AirSend>,
    relay_from: Option<RelayOrigin>,
    items: Vec<String>,
    progress: f64,
    armed: Option<Instant>,
    meter: Meter,
}
struct Incoming {
    protocol: String,
    what: String,
    total: u64,
    progress: f64,
    meter: Meter,
    receiving: bool,
    token: String,
    icon: Option<PathBuf>,
    deferred: Option<ToastPayload>,
    /// The "Always accept" entry for this sender, if its Apple ID was verified.
    always: Option<String>,
}
#[derive(Default)]
pub(super) struct Transfers {
    pub(super) cameras: windrop_core::cameras::Catalog,
    peers: Vec<PeerDevice>,
    // (discovery generation, durable selector, presence). No receive-policy lookup.
    links: HashMap<String, (String, String, String)>,
    // Pin the UI selection itself, not just the send-time address lookup.
    air_targets: HashMap<String, String>,
    plugin_labels: HashMap<String, String>,
    stale: HashMap<String, Instant>,
    outgoing: HashMap<String, Outgoing>,
    pub(super) completed_send: Option<(String, String, u64, f64)>,
    outcomes: HashMap<String, String>,
    reset_at: HashMap<String, Instant>,
    incoming: HashMap<String, Incoming>,
    foreground: bool,
    workers: HashSet<String>,
    service_concurrent: bool,
    mtav1_radio_holds: HashSet<String>,
    looking: Option<Instant>,
    pairing: XiaomiSharePairing,
    pub pulse: u64,
    // A session latch set only on a live, completed transfer. Never infer
    // success by diffing on-disk history: older records may have no stable ID.
    pub transfer_succeeded: bool,
    pub batch: u64,
    last_batch: Option<Instant>,
    defaults: Option<windrop_core::default_target::DefaultAutoDispatch>,
    pub auto_status: Value,
}
fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn link_identity(protocol:&str,id:&str,msg:&Value)->(String,String) {
    if protocol=="localsend" && msg["pinnedTls"]==true && id.strip_prefix("ls:").is_some_and(|fp|fp.len()==64 && fp.bytes().all(|b|b.is_ascii_hexdigit())) {
        return (id.to_ascii_lowercase(),"online".into())
    }
    if protocol.starts_with("plugin:") {
        let presence=match field(msg,"presence") {
            "online"=>"online","offline"=>"offline",_=>"unknown"
        };
        let scope=field(msg,"stableScope");
        let stable=if scope.len()==64 && scope.bytes().all(|b|b.is_ascii_hexdigit()) && id.starts_with(&format!("{protocol}:")){
            format!("{scope}:{id}")
        }else{String::new()};
        return (stable,presence.into())
    }
    (String::new(),"online".into())
}

#[test]
fn linked_plugin_scope_and_presence(){
    let id="plugin:sample:node";
    let identity=|scope:&str|link_identity("plugin:sample",id,&json!({"stableScope":scope,"presence":"offline"}));
    assert_eq!(identity("bad"),(String::new(),"offline".into()));
    assert_ne!(identity(&"a".repeat(64)),identity(&"b".repeat(64)));
    assert_eq!(link_identity("plugin:sample",id,&json!({})),(String::new(),"unknown".into()));
    assert_eq!(link_identity("airdrop",id,&json!({"stableScope":"a".repeat(64)})).0,"");
}

fn family(protocol: &str) -> &str {
    match protocol {
        "mta" => "mta2",
        "huaweishare" => "huawei",
        p => p,
    }
}
fn worker(protocol: &str) -> &str {
    match protocol {
        "mta2" => "mta",
        "huawei" => "huaweishare",
        p => p,
    }
}

// Only bind AirDrop pairs to already accepted files. Never make a path from the live hint.
fn live_pairs(folder: &Path, paths: &[String], hint: &Value) -> std::collections::HashMap<usize, usize> {
    use windrop_transfer::media::MediaTypes;
    let mut pairs = std::collections::HashMap::new();
    let Some(rows) = hint.as_array().filter(|rows| !rows.is_empty()) else { return pairs };
    let mut names = std::collections::HashMap::new();
    for (index, path) in paths.iter().map(Path::new).enumerate() {
        if path.parent() == Some(folder) && path.is_file() && !path.is_symlink() {
            if let Some(name) = path.file_name().and_then(|v| v.to_str()) {
                names.insert(name, index);
            }
        }
    }
    let mut used = HashSet::new();
    for row in rows {
        let Some([Value::String(still), Value::String(movie)]) = row.as_array().map(Vec::as_slice) else { continue };
        let (Some(&a), Some(&b)) = (names.get(still.as_str()), names.get(movie.as_str())) else { continue };
        if MediaTypes::is_image(still) && movie.to_ascii_lowercase().ends_with(".mov")
            && !pairs.contains_key(&a) && used.insert(b)
        {
            pairs.insert(a, b);
        }
    }
    pairs
}

fn describe(msg: &Value) -> String {
    use windrop_core::media_and_folders::MediaTypes;
    let mut counts = [0, 0, msg["links"].as_u64().unwrap_or_default(), 0];
    for file in msg["files"].as_array().into_iter().flatten() {
        let name = file.as_str().unwrap_or_else(|| field(file, "name"));
        let kind = field(file, "type");
        if MediaTypes::is_image(name) || kind.starts_with("image/") {
            counts[0] += 1;
        } else if MediaTypes::is_video(name) || kind.starts_with("video/") {
            counts[1] += 1;
        } else {
            counts[3] += 1;
        }
    }
    let parts = ["what.photos","what.videos","what.links","what.files"]
        .into_iter().zip(counts).filter(|(_, n)| *n > 0)
        .map(|(key,n)| L::f(key, &[&n])).collect::<Vec<_>>();
    if parts.is_empty() { L::t("what.some") } else { parts.join(&L::t("what.join")) }
}
// Sorting moves the original and its optional JPEG in place. Only the primary
// file belongs in paths, which both history and toast copy actions consume.
fn remember_received_group(
    file: &mut String,
    index: usize,
    group: &[PathBuf],
    originals: &mut std::collections::BTreeMap<usize, String>,
) {
    if let Some(primary) = group.last() {
        *file = primary.to_string_lossy().into_owned();
    }
    if let [original, _] = group {
        originals.insert(index, original.to_string_lossy().into_owned());
    }
}

fn record(core: &CoreRuntime, item: TransferRecord) -> Result<(), String> {
    let mut items = core.history();
    items.insert(0, item);
    core.save_history(&items).map_err(err)
}
impl Transfers {
    // Match WPF SyncMtaRadioYield. Pending prompts do not own the radio.
    // Derive from all live jobs so one completion cannot unpause another send.
    pub fn radio_activity(&self) -> (bool, bool) {
        let air = self.outgoing.values().any(|job| job.air == Some(AirSend::Transferring))
            || self.incoming.values().any(|r| r.protocol == "airdrop" && r.receiving);
        let mta = self.peers.iter().any(|p| worker(&p.protocol) == "mta" && p.busy)
            || self.incoming.values().any(|r| worker(&r.protocol) == "mta");
        (air, mta)
    }

    pub fn mtav1_busy(&self) -> bool {
        self.peers.iter().any(|p| worker(&p.protocol) == "mtav1" && p.busy)
            || self.incoming.values().any(|r| worker(&r.protocol) == "mtav1")
            || !self.mtav1_radio_holds.is_empty()
    }

    pub fn set_service_concurrent(&mut self, on: bool) {
        self.service_concurrent = on;
    }

    pub fn clear_mtav1_holds(&mut self) {
        self.mtav1_radio_holds.clear();
    }

    pub fn yield_workers(&self) -> impl Iterator<Item=&String> {
        self.workers.iter().filter(|id| matches!(id.as_str(), "mta" | "mtav1" | "quickshare")
            || id.starts_with("plugin:"))
    }

    pub fn cancel_defaults(&mut self) {
        self.batch = self.batch.wrapping_add(1);
        self.defaults = None;
        self.auto_status = Value::Null;
    }
    pub fn merge_batch(&mut self, staged: &mut Vec<String>, paths: Vec<String>) {
        self.cancel_defaults();
        if !self
            .last_batch
            .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            staged.clear();
        }
        self.last_batch = Some(Instant::now());
        for item in paths {
            if !staged.contains(&item) {
                staged.push(item);
            }
        }
    }
    pub fn poll_defaults(&mut self, d: &Desktop, batch: u64) -> bool {
        if self.batch != batch {
            return false;
        }
        let Ok(s) = d.core.settings() else {
            return false;
        };
        let Some(book) = windrop_core::linked_devices::Book::load(&s.linked_devices) else {
            self.cancel_defaults();
            self.auto_status = json!({"phase":"blocked","reasons":[L::t("link.invalid")]});
            return false;
        };
        let (blocked, targets): (Vec<_>, Vec<_>) = DefaultDevices::load(&s.default_devices)
            .into_iter()
            .partition(|target| book.overlaps_default(target));
        let skipped = blocked.iter().map(|t| L::f("link.skipped", &[&t.name])).collect::<Vec<_>>();
        let files = d.staged.lock().unwrap().clone();
        if targets.is_empty() || files.is_empty() {
            self.cancel_defaults();
            if !files.is_empty() && !skipped.is_empty() {
                self.auto_status = json!({"phase":"blocked","reasons":skipped});
            }
            return false;
        }
        let now = Instant::now();
        let session = self.defaults.get_or_insert_with(|| {
            let mut a = windrop_core::default_target::DefaultAutoDispatch::new();
            a.start(&targets, now, None);
            a
        });
        if session.targets() != targets.as_slice() {
            self.cancel_defaults();
            return false;
        }
        let peers = self
            .peers
            .iter()
            .filter(|p| !self.stale.contains_key(&p.id))
            .cloned()
            .collect::<Vec<_>>();
        let ready = session.poll(&peers, &s, now);
        let waiting = session.is_waiting();
        let pending = session
            .pending()
            .iter()
            .map(|d| d.name.clone())
            .collect::<Vec<_>>();
        let reasons = skipped.into_iter().chain(session
            .disabled()
            .iter()
            .map(|t| {
                let reason = DefaultDevices::protocol_blocked_reason(t, &s);
                if reason.is_empty() { L::f("def.ambiguous", &[&t.name]) } else { reason }
            }))
            .collect::<Vec<_>>();
        self.auto_status = if waiting || session.timed_out() || !reasons.is_empty() {
            json!({"phase":if waiting{"waiting"}else if session.timed_out(){"timeout"}else{"blocked"},"pendingNames":pending,"pendingCount":pending.len(),"seconds":session.remaining_seconds(now),"dispatchedCount":session.dispatched_device_ids().len(),"reasons":reasons})
        } else {
            Value::Null
        };
        if !ready.is_empty() {
            if let Err(e) = self.send(&d.core, files, ready.into_iter().map(|p| p.id).collect()) {
                eprintln!("default dispatch: {e}");
            }
        }
        waiting
    }

    // Re-read certificate material only after the last live transfer completes.
    #[allow(dead_code)]
    pub fn reload_identity(&mut self,core:&CoreRuntime,s:&Settings)->bool{
        if !s.apple_id_on || !self.workers.contains("airdrop"){return true}
        if !self.incoming.is_empty() || !self.outgoing.is_empty(){return false}
        if core.protocol("protocol.stop",&json!({"protocol":"airdrop"})).is_err(){return false}
        self.workers.remove("airdrop");
        self.air_stopped();
        self.reconcile(core,s);
        true
    }
    pub fn reconcile(&mut self, core: &CoreRuntime, s: &Settings) {
        let mut wanted = HashSet::new();
        for (name, on) in [
            ("airdrop", s.discoverable && !core.lan_only()),
            ("mta", s.mta_on),
            ("mtav1", s.mta_v1_on),
            ("localsend", s.local_send_on),
            ("quickshare", s.quick_share_on),
            ("huaweishare", s.huawei_share_on),
            ("xiaomi", s.xiaomi_share_on),
            ("xiaomi-lyra", s.xiaomi_share_on),
        ] {
            if on {
                wanted.insert(name.to_string());
            }
        }
        self.plugin_labels.clear();
        if let Some(plugins) = core.plugins(None)["plugins"].as_array() {
            for item in plugins {
                let id = field(item, "id");
                if !s.plugins_off.iter().any(|x| x == id) {
                    let protocol = format!("plugin:{id}");
                    let label = field(item, "name");
                    self.plugin_labels.insert(protocol.clone(), if label.is_empty() { id } else { label }.to_owned());
                    wanted.insert(protocol);
                }
            }
        }
        if self.workers.contains("airdrop") && !wanted.contains("airdrop") {
            self.air_stopped();
        }
        self.workers.retain(|p| {
            if wanted.contains(p) {
                return true;
            }
            let _ = core.protocol("protocol.stop", &json!({"protocol":p}));
            self.peers.retain(|d| worker(&d.protocol) != p);
            self.links.retain(|id,_|self.peers.iter().any(|d|d.id==*id));
            if p == "mtav1" {
                self.mtav1_radio_holds.clear();
            }
            false
        });
        for name in wanted {
            if self.workers.contains(&name) {
                continue;
            }
            match core.protocol(
                "protocol.start",
                &json!({"protocol":name,"folder":s.effective_save_folder()}),
            ) {
                Ok(_) => {
                    if self.looking.is_some() {
                        let _ = core.protocol("protocol.look", &json!({"protocol":name,"on":true}));
                    }
                    self.workers.insert(name);
                }
                Err(e) => eprintln!("{name}: {e}"),
            }
        }
    }
    pub fn look(&mut self, core: &CoreRuntime, on: bool) {
        if self.looking.is_some() == on {
            return;
        }
        self.looking = on.then(Instant::now);
        for protocol in &self.workers {
            let _ = core.protocol("protocol.look", &json!({"protocol":protocol,"on":on}));
        }
    }
    pub fn has_air_work(&self) -> bool {
        self.incoming.values().any(|r| r.protocol == "airdrop")
            || self.outgoing.values().any(|job| job.air.is_some())
    }

    // An outgoing job is already "asking" while queued or connecting.
    // Only a live /Ask needs the same channel while waiting for a decision.
    pub fn has_air_offer(&self) -> bool {
        self.incoming.values().any(|r| r.protocol == "airdrop" && !r.receiving)
            || self.outgoing.values().any(|job| job.air == Some(AirSend::Offer))
    }

    pub fn wake_empty_radar(&self, core: &CoreRuntime) {
        if self.is_looking() && self.finished() && self.workers.contains("airdrop")
            && !self.peers.iter().any(|p| p.protocol == "airdrop" && !self.stale.contains_key(&p.id))
        {
            // The engine rate-limits BLE pulses and suppresses them during transfers.
            let _ = core.protocol("protocol.look", &json!({"protocol":"airdrop","on":true}));
        }
    }

    pub fn finished(&self) -> bool {
        self.incoming.is_empty() && self.outgoing.is_empty()
    }
    pub fn idle(&self) -> bool {
        self.looking.is_none() && self.finished()
    }
    pub fn is_looking(&self) -> bool {
        self.looking.is_some()
    }
    fn reset_completed(&mut self, now: Instant) -> bool {
        let mut changed = false;
        for p in &mut self.peers {
            if self.reset_at.get(&p.id).is_some_and(|at| now >= *at) {
                self.reset_at.remove(&p.id);
                if !p.busy && matches!(p.state.as_str(), "sent" | "cancelled") {
                    p.state.clear();
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn sweep(&mut self) -> bool {
        let secs = match self.looking {
            None => 600,
            Some(at) if at.elapsed().as_secs() < 20 => 20,
            _ => 5,
        };
        let before = self.peers.len();
        self.peers.retain(|p| {
            p.busy
                || p.ask.is_some()
                || !self
                    .stale
                    .get(&p.id)
                    .is_some_and(|t| t.elapsed().as_secs() >= secs)
        });
        self.prune_results();
        let mut changed = self.peers.len() != before;
        let now = Instant::now();
        changed |= self.reset_completed(now);
        for recv in self.incoming.values_mut() {
            changed |= recv.meter.expire(now);
        }
        for send in self.outgoing.values_mut() {
            changed |= send.meter.expire(now);
            if send.armed.is_some_and(|t| t.elapsed().as_secs() >= 3) {
                send.armed = None;
                changed = true;
            }
        }
        changed
    }
    pub fn targets(&self, s: &Settings) -> Vec<Value> {
        DefaultDevices::load(&s.default_devices)
            .iter()
            .map(|t| {
                json!({"id":t.key,"name":t.name,"protocol":t.protocol,
            "present":self.peers.iter().any(|d|t.matches(d)&&!self.stale.contains_key(&d.id))})
            })
            .collect()
    }
    pub fn devices(&self, s: &Settings) -> Vec<Value> {
        let defaults = DefaultDevices::load(&s.default_devices);
        self.peers.iter().map(|p|{
            let send=self.outgoing.values().find(|v|v.device==p.id);
            let pct=send.map_or(if p.state=="sent"{1.}else{0.},|v|v.progress);
            let ask=p.ask.as_ref().and_then(|a|{
                let info=self.incoming.get(&a.id)?;
                Some(json!({"id":a.id,"sender":a.sender,"model":a.model,"what":info.what,
                    "wants":L::f("ask.wants",&[&info.what]),"peerId":a.peer_id,"peerAddress":a.peer_address,
                    "status":if info.receiving {
                        let text=if info.total>0{percent("req.receivingPct",info.progress)}else{L::t("req.receiving")};
                        info.meter.label(text,s.show_transfer_speed)
                    }else{L::t("req.waiting")},"progress":info.progress,
                    "receiving":info.receiving,"receiveProgressKnown":info.total>0,"totalBytes":info.total}))
            });
            let model=p.model.to_lowercase();
            // AirDrop cameras can report a MacBook compatibility model. Use the
            // complete sender name for the icon, never for identity or trust.
            let sender = p.ask.as_ref().map(|a| a.sender.as_str())
                .filter(|name| !name.is_empty()).unwrap_or(&p.name);
            let camera = p.protocol == "airdrop" && self.cameras.contains(sender);
            let kind=if camera {"camera"} else if model.contains("pad")||model.contains("tablet"){"tablet"}else if model.contains("book")||model.contains("laptop"){"laptop"}
                else if model.contains("desktop")||model.contains("windows")||model.contains("imac"){"desktop"}else{"phone"};
            let mut status=match p.state.as_str(){
                "sending"|"finishing"=>send.map_or_else(||percent("send.sending",pct),|v|v.meter.label(percent("send.sending",pct),s.show_transfer_speed&&p.state=="sending")),
                "asking"|"sent"|"declined"|"cancelled"=>L::t(&format!("send.{}",p.state)),
                "failed"|"partial"=>self.outcomes.get(&p.id).cloned().unwrap_or_else(||L::t("send.failedTitle")),
                _=>String::new()
            };
            let concurrent_blocked = self.service_concurrent && worker(&p.protocol) == "mtav1";
            let unsupported = p.unsupported || concurrent_blocked;
            if status.is_empty() {
                if concurrent_blocked {
                    status = L::t("mtav1.concurrentHint");
                } else if p.unsupported {
                    status = L::t("dev.mtaV1");
                }
            }
            let link=self.links.get(&p.id);
            json!({"id":p.id,"name":p.name,"model":p.model,"protocol":p.protocol,"address":p.address,
                "generation":link.map(|v|&v.0),"stableKey":link.map(|v|&v.1),"presence":link.map(|v|&v.2),
                "protocolLabel":self.plugin_labels.get(&p.protocol).cloned().unwrap_or_else(||DefaultTarget::protocol_label(&p.protocol)),"isMta":p.protocol=="mta2","unsupported":unsupported,
                "deviceKind":kind,"artIconUrl":null,"status":status,"progress":pct,"busy":p.busy,
                "stale":self.stale.contains_key(&p.id),"confirmCancel":send.is_some_and(|v|v.armed.is_some()),
                "isDefault":DefaultDevices::contains(&defaults,p),"canCancel":p.busy,"state":p.state,"ask":ask,"forAsk":p.for_ask})
        }).collect()
    }
    pub fn set_foreground(&mut self, active: bool) {
        self.foreground = active;
        if !active && !cfg!(test) {
            for req in self.incoming.values_mut().filter(|r| !r.receiving) {
                if let Some(ask) = req.deferred.take() {
                    let _ = show_toast(&ask);
                }
            }
        }
    }
    pub fn pending_token(&self, token: &str) -> Option<String> {
        self.incoming
            .iter()
            .find(|(_, req)| req.token == token && !req.receiving)
            .map(|(id, _)| id.clone())
    }
    fn clear_request(&mut self, id: &str) {
        if let Some(req) = self.incoming.remove(id) {
            if !req.receiving && req.deferred.is_none() {
                dismiss_ask(&req.token);
            }
        }
        for p in &mut self.peers {
            if p.ask.as_ref().is_some_and(|a| a.id == id) {
                p.ask = None;
            }
        }
        self.peers.retain(|p| !p.for_ask || p.ask.is_some());
    }
    // A browse target is valid for one discovery only. Never revive it by
    // name or by address. A live upload can outlast that target; keep just
    // the request as a non-sendable row until a new peer can adopt it.
    fn retire_air_target(&mut self, id: &str, remove: bool) {
        self.stale.entry(id.into()).or_insert_with(Instant::now);
        let Some(i) = self.peers.iter().position(|p| p.protocol == "airdrop" && p.id == id) else { return };
        if self.peers[i].busy {
            return;
        }
        if let Some(req) = self.peers[i].ask.take() {
            self.peers.remove(i);
            DeviceRoster::attach_with_protocol(&mut self.peers, "airdrop", req);
        } else if remove {
            self.peers.remove(i);
        }
    }

    fn retire_old_address(&mut self, address: &str) {
        if address.is_empty() { return; }
        self.peers.retain(|p| {
            p.protocol != "airdrop" || p.busy || p.ask.is_some()
                || !self.stale.contains_key(&p.id)
                || !DeviceRoster::same_peer(p, address)
        });
    }

    pub fn air_stopped(&mut self) {
        self.air_targets.clear();
        self.clear_worker("airdrop");
    }

    // The supervisor stops forwarding frames before sending quit, so the UI
    // cannot rely on the old worker's final peer_gone or lost events.
    pub fn clear_worker(&mut self, protocol: &str) {
        let ended: Vec<_> = self.incoming.iter()
            .filter(|(_, r)| r.protocol == protocol)
            .map(|(id, _)| id.clone()).collect();
        for id in ended { self.clear_request(&id); }
        // The supervisor reports failed outgoing jobs before "stopped".
        // Also discard orphaned jobs if we missed the terminal frame.
        self.outgoing.retain(|_, job| {
            if protocol == "airdrop" {
                return job.air.is_none();
            }
            job.air.is_some() || !self.peers.iter().any(|p| p.id == job.device && p.protocol == protocol)
        });
        self.peers.retain(|p| p.protocol != protocol);
        self.prune_results();
    }

    fn prune_results(&mut self) {
        self.links.retain(|id,_|self.peers.iter().any(|p|&p.id==id));
        self.stale.retain(|id, _| self.peers.iter().any(|p| &p.id == id));
        self.outcomes.retain(|id, _| self.peers.iter().any(|p| &p.id == id));
        self.reset_at.retain(|id, _| self.peers.iter().any(|p| &p.id == id));
    }

    fn receive_row(&mut self, protocol: &str, msg: &Value, sender: &str, model: &str) {
        let peer = msg["peer"].as_str().filter(|s| !s.is_empty());
        let address = msg["address"].as_str().filter(|s| !s.is_empty())
            .or_else(|| if protocol == "airdrop" { peer } else { None });
        if protocol == "airdrop" {
            self.retire_old_address(address.unwrap_or_default());
        }
        DeviceRoster::attach_with_protocol(&mut self.peers, family(protocol), TransferRequest {
            id: field(msg, "id").into(),
            sender: sender.into(),
            model: model.into(),
            peer_id: peer.map(str::to_owned),
            peer_address: address.map(str::to_owned),
        });
    }

    fn recover_incoming(&mut self, msg: &Value) {
        let id = field(msg, "id");
        // Progress comes only from the built-in receiver after it accepted
        // an upload. Rebuild the display, never issue a second answer.
        if !self.incoming.contains_key(id) {
            self.incoming.insert(id.into(), Incoming {
                protocol: "airdrop".into(), what: L::t("what.some"), total: 0,
                progress: 0., meter: Meter::default(), receiving: true,
                icon: None, deferred: None, token: Uuid::new_v4().to_string(), always: None,
            });
            self.receive_row("airdrop", msg, "AirDrop", "");
        } else if let Some(req) = self.peers.iter().filter(|p| p.protocol == "airdrop")
            .filter_map(|p| p.ask.as_ref()).find(|r| r.id == id && r.peer_address.is_none())
            .cloned()
        {
            if msg["address"].is_string() || msg["peer"].is_string() {
                self.receive_row("airdrop", msg, &req.sender, &req.model);
            }
        }
    }

    #[allow(dead_code)]
    pub(super) fn race_protocols(&self) -> Value {
        json!(windrop_transfer::tuning::PROTOCOLS
            .into_iter().filter(|p|self.workers.contains(*p)).collect::<Vec<_>>())
    }
    #[allow(dead_code)]
    pub(super) fn race_recipient(&self, ids:&Value, protocol:&str)->bool{
        let Some([id])=ids.as_array().map(Vec::as_slice) else{return false};
        self.peers.iter().any(|p|id.as_str()==Some(p.id.as_str()) && worker(&p.protocol)==protocol)
    }
    #[allow(dead_code)]
    pub(super) fn race_peer(&self, protocol:&str, id:&str, path:&str)->Option<&str>{
        let item=self.outgoing.get(id)?;
        if item.relay_from.is_some() || item.items.len()!=1 || item.items[0]!=path{return None}
        self.peers.iter().find(|p|p.id==item.device && worker(&p.protocol)==protocol).map(|p|p.id.as_str())
    }

    pub fn event(&mut self, core: &CoreRuntime, frame: &Value) -> Result<bool, String> {
        let protocol = field(frame, "protocol");
        let msg = &frame["data"];
        let id = field(msg, "id");
        let event = field(msg, "event");
        if protocol == "airdrop" && event == "ready" {
            self.air_stopped();
            return Ok(false);
        }
        if id.is_empty() && event != "pairing_ready" {
            return Ok(false);
        }
        let target;
        let id = if protocol == "airdrop" && event == "peer" && field(msg, "targetId").starts_with("airdrop:") {
            let token = field(msg, "targetId");
            if let Some(old) = self.air_targets.insert(id.into(), token.into()) {
                if old != token {
                    self.retire_air_target(&old, true);
                }
            }
            token
        } else if protocol == "airdrop" && event == "peer_gone" {
            target = self.air_targets.remove(id);
            target.as_deref().unwrap_or(id)
        } else {
            id
        };
        match event {
            "peer" => {
                let fresh=self.stale.remove(id).is_some() || !self.peers.iter().any(|p|p.id==id && !p.for_ask);
                if protocol == "airdrop" {
                    self.retire_old_address(msg["address"].as_str().unwrap_or_else(|| field(msg, "id")));
                }
                let index = self
                    .peers
                    .iter()
                    .position(|p| p.id == id)
                    .unwrap_or_else(|| {
                        self.peers
                            .push(PeerDevice::new(id, field(msg, "name"), family(protocol)));
                        self.peers.len() - 1
                    });
                let p = &mut self.peers[index];
                if worker(&p.protocol) != protocol {
                    return Ok(false);
                }
                let (stable,presence)=link_identity(protocol,id,msg);
                let link=self.links.entry(id.into()).or_default();
                if fresh || link.0.is_empty() || link.1 != stable ||
                    (stable.is_empty() && (p.name!=field(msg,"name") || p.model!=field(msg,"model") || link.2!=presence
                        || msg["address"].as_str().is_some_and(|address|address!=p.address))) {
                    link.0=Uuid::new_v4().to_string();
                }
                link.1=stable;
                link.2=presence;
                p.name = field(msg, "name").into();
                p.model = field(msg, "model").into();
                p.unsupported = msg["unsupported"] == true;
                p.address = msg["address"].as_str().unwrap_or_else(|| {
                    if protocol == "airdrop" { field(msg, "id") } else { "" }
                }).into();
                DeviceRoster::adopt(&mut self.peers, index);
            }
            "radio_need" if protocol == "mtav1" => {
                if msg["on"] == true {
                    self.mtav1_radio_holds.insert(id.into());
                } else {
                    self.mtav1_radio_holds.remove(id);
                }
            }
            "peer_gone" => {
                if self
                    .peers
                    .iter()
                    .any(|p| p.id == id && worker(&p.protocol) == protocol)
                {
                    if protocol == "airdrop" {
                        self.retire_air_target(id, msg["superseded"] == true);
                    } else {
                        self.stale.insert(id.into(), Instant::now());
                    }
                }
            }
            "pairing_ready" if protocol == "xiaomi" => {
                self.pairing.ready(
                    field(msg, "address"),
                    msg["port"]
                        .as_u64()
                        .and_then(|v| v.try_into().ok())
                        .unwrap_or_default(),
                );
            }
            "asked" => {
                let sender = msg["sender"].as_str().unwrap_or("Windrop");
                let model = field(msg, "model");
                let mut what = describe(msg);
                if protocol == "quickshare" {
                    let pin = field(msg, "pin");
                    if pin.len() != 4 || !pin.bytes().all(|c| c.is_ascii_digit()) {
                        core.protocol(
                            "transfer.answer",
                            &json!({"protocol":protocol,"id":id,"accept":false}),
                        )?;
                        return Ok(false);
                    }
                    what.push_str(" · ");
                    what.push_str(&L::f("qs.pin", &[&pin]));
                }
                let s = core.settings().map_err(err)?;
                // Only AirDrop senders with a verified Apple ID are eligible for
                // remembered sender rules: anyone can copy a name and model.
                let account = msg["account"].as_str().filter(|_| protocol == "airdrop");
                let always = trusted_senders::entry(sender, model, account);
                // Failure to persist the menu must not interrupt the current offer.
                if let Some(key) = always.as_ref().filter(|k| s.recent_senders.first() != Some(*k)) {
                    let mut recent = s.recent_senders.clone();
                    recent.retain(|v| !trusted_senders::covers(v, key));
                    recent.insert(0, key.clone());
                    recent.truncate(8);
                    if let Err(e) = core.update_settings(&json!({"RecentSenders":recent})) {
                        eprintln!("saving recent senders: {e}");
                    }
                }
                let remembered = match trusted_senders::find(&s.always_accept, sender, model, account) {
                    trusted_senders::Match::No => false,
                    trusted_senders::Match::Yes => true,
                    // An entry from an older version gets its Apple ID now. Unless that
                    // is saved, the name alone would keep matching: ask instead.
                    trusted_senders::Match::Complete(list) => core
                        .update_settings(&json!({"AlwaysAccept":list}))
                        .map_err(|e| eprintln!("saving a trusted sender: {e}"))
                        .is_ok(),
                };
                let waits = msg["waits"] != false;
                let auto = auto_accept_offer(protocol, msg, &s.auto_accept_mode, remembered);
                if waits && auto {
                    core.protocol(
                        "transfer.answer",
                        &json!({"protocol":protocol,"id":id,"accept":true}),
                    )?;
                }
                let token = Uuid::new_v4().to_string();
                let icon = notifications::icon(protocol, msg);
                let mut deferred = None;
                if waits && !auto {
                    let ask = ToastPayload::Ask {
                        id: token.clone(),
                        sender: sender.into(),
                        what: what.clone(),
                        protocol: protocol.into(),
                        hero_image_path: icon.clone(),
                        allow_always: always.is_some(),
                        title_text: if protocol == "airdrop" {
                            L::f("ask.title", &[&sender])
                        } else {
                            L::f("ask.via", &[&sender, &protocol])
                        },
                        accept_label: L::t("accept"),
                        always_accept_label: L::t("accept.always"),
                        decline_label: L::t("decline"),
                    };
                    if self.foreground || cfg!(test) {
                        deferred = Some(ask);
                    } else {
                        let _ = show_toast(&ask);
                    }
                }
                self.incoming.insert(
                    id.into(),
                    Incoming {
                        protocol: protocol.into(),
                        what,
                        total: msg["total"].as_u64().unwrap_or_default(),
                        progress: 0.,
                        meter: Meter::default(),
                        receiving: auto || !waits,
                        icon,
                        deferred,
                        token,
                        always,
                    },
                );
                self.receive_row(protocol, msg, sender, model);
                return Ok(waits && !auto);
            }
            "incoming" | "answered" => {
                if event == "incoming" && protocol == "airdrop" {
                    self.recover_incoming(msg);
                }
                if let Some(req) = self.incoming.get_mut(id).filter(|r| r.protocol == protocol) {
                    if event == "answered" && matches!(field(msg, "how"), "declined" | "expired" | "left") {
                        self.clear_request(id);
                        return Ok(false);
                    }
                    if !req.receiving {
                        dismiss_ask(&req.token);
                        req.deferred = None;
                    }
                    req.receiving = true;
                    if let Some(done) = msg["done"].as_u64() {
                        req.meter.update(done, Instant::now());
                    }
                    if let Some(bytes) = msg["total"].as_u64() {
                        req.total = bytes;
                    }
                    if req.total > 0 {
                        req.progress = (req.meter.done as f64 / req.total as f64).min(1.);
                    }
                }
            }
            "stored" | "lost" => {
                let Some(req) = self.incoming.get(id).filter(|r| r.protocol == protocol) else {
                    return Ok(false);
                };
                let sender = self
                    .peers
                    .iter()
                    .filter_map(|p| p.ask.as_ref())
                    .find(|a| a.id == id)
                    .map(|r| r.sender.clone())
                    .unwrap_or_default();
                if event == "stored" {
                    let mut paths = Vec::new();
                    let settings = core.settings().map_err(err)?;
                    let folder = msg["folder"]
                        .as_str()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| settings.effective_save_folder());
                    for name in msg["names"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        let rel = Path::new(name);
                        let mut comps = rel.components().peekable();
                        if comps.peek().is_some()
                            && comps.all(|c| matches!(c, std::path::Component::Normal(_)))
                        {
                            let candidate = folder.join(rel);
                            if windrop_transfer::paths::is_inside_folder(&candidate, &folder) {
                                paths.push(candidate.to_string_lossy().into_owned());
                            }
                        }
                    }
                    let mut relay = None;
                    let mut relay_missing = false;
                    if settings.relay_on && !protocol.starts_with("plugin:") {
                        use windrop_core::relay::Relay;
                        let rules = Relay::working(&Relay::load(&settings.relay_rules), &settings);
                        let source = self
                            .peers
                            .iter()
                            .filter_map(|p| p.ask.as_ref())
                            .find(|a| a.id == id)
                            .and_then(|a| a.peer_id.as_deref());
                        if let Some(target) =
                            Relay::target_for(&rules, family(protocol), source, &sender)
                        {
                            relay = self
                                .peers
                                .iter()
                                .find(|d| {
                                    target.is_device(d)
                                        && !d.for_ask
                                        && !self.stale.contains_key(&d.id)
                                })
                                .map(|d| d.id.clone());
                            relay_missing = relay.is_none();
                        }
                    }
                    // Never move, convert or forward files outside the configured receive directory.
                    let trusted_dir = folder.canonicalize().is_ok_and(|path| {
                        Some(path) == settings.effective_save_folder().canonicalize().ok()
                    });
                    let trusted = trusted_dir && !protocol.starts_with("plugin:");
                    let pairs = if trusted && protocol == "airdrop" {
                        live_pairs(&folder, &paths, &msg["live"])
                    } else {
                        Default::default()
                    };
                    let link = notifications::link(msg, &paths, trusted);
                    let url = link.as_str();
                    let mut originals = Default::default();
                    if trusted {
                        let language = if settings.sort_folder_language == "auto" {
                            L::code()
                        } else {
                            &settings.sort_folder_language
                        };
                        // A movie can precede its still. Move it once, with the still and optional JPEG.
                        let movies: HashSet<_> = pairs.values().copied().collect();
                        for index in 0..paths.len() {
                            if movies.contains(&index) { continue; }
                            let file = &paths[index];
                            let source = PathBuf::from(&file);
                            if !source.is_file() || source.is_symlink() {
                                continue;
                            }
                            let converted = if settings.auto_convert_heic
                                && windrop_transfer::media::MediaTypes::is_heic(&source)
                            {
                                match windrop_media::heic::try_convert_heic_to_jpg(&source) {
                                    Ok(path) => Some(path),
                                    Err(_) => {
                                        eprintln!("HEIC/HEIF conversion failed, keeping the original");
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            let mut group = vec![source.clone()];
                            if let Some(path) = converted {
                                group.push(path);
                            }
                            let top_level = source.parent().is_some_and(|p| {
                                p == folder
                                    || (p.canonicalize().ok().is_some()
                                        && p.canonicalize().ok() == folder.canonicalize().ok())
                            });
                            if top_level
                                && windrop_core::receive_sort::should_sort_received(
                                    settings.sort_received_files,
                                    !url.is_empty(),
                                    relay.as_deref(),
                                    &source,
                                )
                            {
                                let paired = pairs.get(&index).copied();
                                if let Some(movie) = paired {
                                    group.push(PathBuf::from(&paths[movie]));
                                }
                                windrop_core::receive_sort::organize(
                                    &folder, &source, &mut group, paired.is_some(), None, language,
                                );
                                if let Some(movie) = paired {
                                    if let Some(path) = group.pop() {
                                        paths[movie] = path.to_string_lossy().into_owned();
                                    }
                                }
                            }
                            remember_received_group(&mut paths[index], index, &group, &mut originals);
                        }
                    }
                    if settings.auto_copy_received_text {
                        if let Some(text) = notifications::copy_text(&paths, url, trusted) {
                            let _ = clipboard::set_clipboard_text(&text);
                        }
                    }
                    let forward = if trusted_dir {
                        paths
                            .iter()
                            .filter(|p| Path::new(p).is_file() && !Path::new(p).is_symlink())
                            .cloned()
                            .collect::<Vec<_>>()
                    } else {
                        vec![]
                    };
                    let name = paths
                        .first()
                        .and_then(|p| Path::new(p).file_name())
                        .and_then(|p| p.to_str())
                        .unwrap_or(&req.what)
                        .to_string();
                    let item = TransferRecord {
                        peer: sender,
                        live_photo: !pairs.is_empty(),
                        name,
                        paths,
                        original_paths: originals,
                        url: url.into(),
                        bytes: req.total.max(req.meter.done),
                        ..Default::default()
                    };
                    let token = req.token.clone();
                    let icon = req.icon.clone();
                    if let Err(error) = record(core, item.clone()) {
                        self.clear_request(id);
                        return Err(error);
                    }
                    self.transfer_succeeded = true;
                    self.pulse += 1;
                    let mut relayed = false;
                    if let Some(target) = relay {
                        let items = windrop_core::relay::Relay::items_to_send(url, forward);
                        if !items.is_empty() {
                            let cleanup = if trusted && !settings.mta_relay_keep_local && url.is_empty()
                                && item.original_paths.is_empty()
                                && items == item.paths && items.len() == msg["names"].as_array().map_or(0, Vec::len)
                            {
                                relay_cleanup::Batch::capture(&folder, &items)
                            } else {
                                None
                            };
                            let origin = RelayOrigin { from: item.peer.clone(), cleanup };
                            match self.send_with_origin(core, items, vec![target], Some(origin), false) {
                                Ok(()) => relayed = true,
                                Err(e) => { relay_missing = true; eprintln!("relay: {e}"); }
                            }
                        }
                    }
                    if !self.foreground && !cfg!(test) && !relayed {
                        if relay_missing {
                            notifications::done(&token, L::t("mta.relay.noTargetTitle"),
                                L::f("mta.relay.noTargetBody", &[&item.peer]), Some(folder));
                        } else {
                            notifications::received(item, token, folder, icon, trusted);
                        }
                    }
                } else if !self.foreground && !cfg!(test) && field(msg, "reason") != "cancelled" {
                    notifications::done(&req.token, L::f("done.lost", &[&sender]), field(msg, "reason").into(), None);
                }
                self.clear_request(id);
            }
            "send" => {
                let Some(send) = self.outgoing.get_mut(id) else {
                    return Ok(false);
                };
                if send.air.is_some() != (protocol == "airdrop") {
                    return Ok(false);
                }
                let state = field(msg, "state");
                let terminal = matches!(state, "done" | "sent" | "declined" | "failed" | "cancelled");
                if let Some(phase) = &mut send.air {
                    *phase = match state {
                        "asking" if msg["phase"] == "ask" => AirSend::Offer,
                        "sending" | "finishing" => AirSend::Transferring,
                        _ => AirSend::Connecting,
                    };
                }
                let peer = self
                    .peers
                    .iter_mut()
                    .find(|p| p.id == send.device && worker(&p.protocol) == protocol);
                let listed = peer.is_some();
                let mut detached;
                let p = match peer {
                    Some(p) => p,
                    None if terminal && send.air.is_some() => {
                        // Finish history without recreating a discovery target.
                        // With no live row, keep any local relay copy.
                        detached = PeerDevice::new(&send.device, &send.peer_name, protocol);
                        &mut detached
                    }
                    None => return Ok(false),
                };
                if let Some(done) = msg["done"].as_u64().or_else(|| msg["sent"].as_u64()) {
                    if state == "sending" {
                        send.meter.update(done, Instant::now());
                    } else {
                        send.meter.done = done;
                    }
                    if let Some(total) = msg["total"].as_u64().filter(|n| *n > 0) {
                        send.progress = (done as f64 / total as f64).min(1.);
                    }
                }
                p.state = if state == "done" { "sent" } else { state }.into();
                if terminal {
                    p.busy = false;
                    let mut send = self.outgoing.remove(id).expect("active transfer");
                    let count = send.items.len();
                    let indices = if p.state == "sent" && msg["allFilesSent"] == false {
                        msg["sentItems"]
                            .as_array()
                            .map(|a| a.iter().filter_map(Value::as_u64).collect::<HashSet<_>>())
                    } else {
                        None
                    };
                    let mut ok = Vec::new();
                    let mut missed = Vec::new();
                    for (index, file) in send.items.into_iter().enumerate() {
                        if indices
                            .as_ref()
                            .is_some_and(|items| !items.contains(&(index as u64)))
                        {
                            missed.push(file)
                        } else {
                            ok.push(file)
                        }
                    }
                    let mut batch = Vec::new();
                    let mut outcome = None;
                    if !missed.is_empty() {
                        outcome = Some(L::f("send.partial", &[&ok.len(), &count]));
                        p.state = "partial".into();
                        batch.extend(outgoing_records(&p.name, ok, "done", "", send.meter.done));
                        batch.extend(outgoing_records(
                            &p.name,
                            missed,
                            "failed",
                            &L::t("send.notDelivered"),
                            0,
                        ));
                    } else {
                        let reason = field(msg, "reason");
                        if p.state == "failed" {
                            let key = windrop_core::media_and_folders::SendRules::failure_status_key(reason);
                            let text = if key == "send.genericFailure" {
                                if reason.is_empty() {
                                    L::t("send.failedTitle")
                                } else {
                                    L::t("send.failed") + reason
                                }
                            } else {
                                L::t("send.failed") + &L::t(key)
                            };
                            outcome = Some(text);
                        }
                        let status = if p.state == "sent" { "done" } else { &p.state };
                        batch.extend(outgoing_records(
                            &p.name,
                            ok,
                            status,
                            reason,
                            send.meter.done,
                        ));
                    }
                    self.completed_send = Some((id.to_owned(), p.state.clone(), send.meter.done, send.progress));
                    if let Some(text) = outcome.as_ref().filter(|_| listed) {
                        self.outcomes.insert(p.id.clone(), text.clone());
                    }
                    let cleaned = listed && !self.stale.contains_key(&p.id)
                        && send.relay_from.as_mut().and_then(|o| o.cleanup.take()).is_some_and(|files| {
                        core.settings().is_ok_and(|s| !s.mta_relay_keep_local
                            && files.finish(&s.effective_save_folder(), &p.state, protocol, msg))
                    });
                    // Match 3.2.0: completion is feedback, not a permanent device state.
                    if listed && matches!(p.state.as_str(), "sent" | "cancelled") {
                        let ms = if p.state == "sent" { 3500 } else { 2200 };
                        self.reset_at.insert(p.id.clone(), Instant::now() + std::time::Duration::from_millis(ms));
                    }
                    if !self.foreground && !cfg!(test) {
                        let summary = batch.first().map(|row| {
                            if row.is_link() && count > 1 { L::f("send.summary", &[&row.name, &count, &(count - 1)]) }
                            else { row.name.clone() }
                        }).unwrap_or_default();
                        let detail = || outcome.clone().unwrap_or_default();
                        match (send.relay_from, p.state.as_str()) {
                            (Some(RelayOrigin { from, .. }), state) => {
                                let folder = core.settings().ok().map(|s| s.effective_save_folder());
                                let (title, body) = match state {
                                    "sent" => (L::f("mta.relay.doneTitle", &[&from,&p.name]), L::f(if cleaned { "mta.relay.doneClean" } else { "mta.relay.doneKept" }, &[&summary])),
                                    "partial" => (L::t("send.partialTitle"), L::f("mta.relay.keptLocal", &[&detail()])),
                                    _ => (L::f("mta.relay.failedTitle", &[&from]), L::f("mta.relay.keptLocal", &[&detail()])),
                                };
                                notifications::done(id, title, body, folder);
                            }
                            (None, "sent") => notifications::done(id, L::f("done.sent", &[&p.name]), summary, None),
                            (None, "partial") => notifications::done(id, L::t("send.partialTitle"), detail(), None),
                            (None, "failed") => notifications::done(id, L::t("send.failedTitle"), detail(), None),
                            _ => {}
                        }
                    }
                    batch.extend(core.history());
                    core.save_history(&batch).map_err(err)?;
                    self.transfer_succeeded |= count > 0 && p.state == "sent"
                        && msg["allFilesSent"] != false && msg["confirmed"] != false;
                }
            }
            _ => {}
        }
        Ok(false)
    }
    fn send(
        &mut self,
        core: &CoreRuntime,
        files: Vec<String>,
        devices: Vec<String>,
    ) -> Result<(), String> {
        self.send_with_origin(core, files, devices, None, false)
    }
    fn send_with_origin(
        &mut self,
        core: &CoreRuntime,
        files: Vec<String>,
        devices: Vec<String>,
        mut relay_from: Option<RelayOrigin>,
        pinned: bool,
    ) -> Result<(), String> {
        if files.is_empty() {
            return Err("empty payload".into());
        }
        let urls = files.iter().all(|item| TransferHistory::is_web_url(item));
        if devices.is_empty() {
            return Err("no recipients".into());
        }
        let mut errors = vec![];
        for key in devices {
            // A rediscovered row may no longer carry the original busy flag.
            if let Some(job) = self.outgoing.values().find(|job| job.air.is_some() && job.device == key) {
                errors.push(format!("{}: {}", job.peer_name, L::t("link.busy")));
                continue;
            }
            if self.service_concurrent
                && self
                    .peers
                    .iter()
                    .any(|p| p.id == key && worker(&p.protocol) == "mtav1")
            {
                errors.push(L::t("mtav1.concurrentHint"));
                continue;
            }
            let Some(p) = self
                .peers
                .iter_mut()
                .find(|p| p.id == key && !p.busy && !p.for_ask && !p.unsupported && !self.stale.contains_key(&key))
            else {
                // The radar snapshot may outlive a sendable peer. Do not
                // expose the routing key or retry against a replacement.
                let peer = self.peers.iter().filter(|p| p.id == key)
                    .max_by_key(|p| (!p.for_ask, p.busy));
                let reason = match peer {
                    Some(p) if p.busy && !p.for_ask => "link.busy",
                    _ if self.stale.contains_key(&key) => "link.changed",
                    Some(_) => "link.blocked",
                    None => "link.changed",
                };
                let message = L::t(reason);
                let name = peer.map(|p| p.name.trim()).unwrap_or_default();
                errors.push(if name.is_empty() || name.contains(&key) {
                    message
                } else {
                    format!("{name}: {message}")
                });
                continue;
            };
            let id = Uuid::new_v4().to_string();
            let payload = if urls { "urls" } else { "files" };
            let selector=if pinned && p.protocol=="localsend"{format!("pinned:{}",p.id)}else{p.id.clone()};
            match core.protocol(
                "transfer.send",
                &json!({"protocol":worker(&p.protocol),"id":id,"peer":selector,(payload):files}),
            ) {
                Ok(_) => {
                    p.busy = true;
                    self.outcomes.remove(&key);
                    self.reset_at.remove(&key);
                    p.state = "asking".into();
                    self.outgoing.insert(
                        id,
                        Outgoing {
                            device: key,
                            peer_name: p.name.clone(),
                            air: (p.protocol == "airdrop").then_some(AirSend::Connecting),
                            relay_from: relay_from.take(),
                            items: files.clone(),
                            progress: 0.,
                            armed: None,
                            meter: Meter::default(),
                        },
                    );
                }
                Err(e) => {
                    p.state = "failed".into();
                    self.outcomes
                        .insert(key, L::t("send.failed") + &e.to_string());
                    errors.push(format!("{}: {e}", p.name));
                }
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        Ok(())
    }
    pub(super) fn job_progress(&self, id:&str)->Option<(f64,u64)> {
        self.outgoing.get(id).map(|job|(job.progress,job.meter.done))
    }
    /// Keep an explicit accessibility confirmation bound to exactly one transfer.
    pub(super) fn outgoing_id(&self, device:&str)->Option<&str> {
        self.outgoing.iter().find(|(_,s)|s.device==device).map(|(id,_)|id.as_str())
    }
    pub(super) fn cancel_confirmed(&mut self,d:&Desktop,device:&str,id:&str)->Result<(),String> {
        let send=self.outgoing.get_mut(id).filter(|s|s.device==device).ok_or("transfer expired")?;
        let p=self.peers.iter().find(|p|p.id==device).ok_or("unknown device")?;
        if let Some(origin)=&mut send.relay_from { origin.cleanup=None; }
        d.core.protocol("transfer.cancel",&json!({"protocol":worker(&p.protocol),"id":id}))?;
        send.armed=None;
        Ok(())
    }
    pub fn command(&mut self, d: &Desktop, cmd: &str, a: &Value) -> Reply {
        let core = &d.core;
        let device = field(a, "deviceId");
        match cmd {
            "dismiss_default_dispatch" => self.cancel_defaults(),
            "send_to_devices" => {
                self.cancel_defaults();
                let files: Vec<String> = if a["files"].is_null() {
                    d.staged.lock().unwrap().clone()
                } else {
                    serde_json::from_value(a["files"].clone()).map_err(err)?
                };
                let devices:Vec<String> = serde_json::from_value(a["deviceIds"].clone()).map_err(err)?;
                if let Some(guard)=a.get("linkGuard") {
                    let [id]=devices.as_slice() else{return Err(L::t("link.changed"))};
                    let current=self.devices(&core.settings().map_err(err)?);
                    let p=current.iter().find(|p|p["id"]==*id && p["generation"]==guard["generation"]
                        && p["protocol"]==guard["protocol"] && windrop_core::linked_devices::available(p))
                        .ok_or_else(||L::t("link.changed"))?;
                    self.send_with_origin(core,files,devices,None,!field(p,"stableKey").is_empty())?;
                }else{
                    self.send(core, files, devices)?;
                }
            }
            "arm_or_cancel_transfer" => {
                if let Some((id, send)) = self.outgoing.iter_mut().find(|(_, s)| s.device == device)
                {
                    if send.armed.is_some_and(|at| at.elapsed().as_secs() < 3) {
                        let id = id.clone();
                        self.cancel_confirmed(d, device, &id)?;
                    } else {
                        send.armed = Some(Instant::now());
                    }
                }
            }
            "disarm_all_cancels" => {
                for send in self.outgoing.values_mut() {
                    send.armed = None;
                }
            }
            "answer_request" => {
                let id = field(a, "requestId");
                let request = self.incoming.get_mut(id).ok_or("offer expired")?;
                let accept = a["accept"] == true;
                core.protocol(
                    "transfer.answer",
                    &json!({"protocol":request.protocol,"id":id,"accept":accept}),
                )?;
                if accept {
                    dismiss_ask(&request.token);
                    request.deferred = None;
                    request.receiving = true;
                    if let Some(key) = request.always.clone().filter(|_| a["alwaysAccept"] == true) {
                        let mut names = core.settings().map_err(err)?.always_accept;
                        if !names.contains(&key) {
                            names.push(key);
                            core.update_settings(&json!({"AlwaysAccept":names}))
                                .map_err(err)?;
                        }
                    }
                } else {
                    self.clear_request(id);
                }
            }
            "toggle_default_device" => {
                let p = self
                    .peers
                    .iter()
                    .find(|p| p.id == device)
                    .ok_or("unknown device")?;
                let mut defaults =
                    DefaultDevices::load(&core.settings().map_err(err)?.default_devices);
                let added = DefaultDevices::toggle(&mut defaults, p);
                core.update_settings(&json!({"DefaultDevices":DefaultDevices::save(&defaults)}))
                    .map_err(err)?;
                return Ok(json!(added));
            }
            "set_default_targets" => {
                let targets = a["targets"]
                    .as_array()
                    .ok_or("targets required")?
                    .iter()
                    .map(|v| {
                        DefaultTarget::new(field(v, "protocol"), field(v, "id"), field(v, "name"))
                    })
                    .collect::<Vec<_>>();
                core.update_settings(&json!({"DefaultDevices":DefaultDevices::save(&targets)}))
                    .map_err(err)?;
            }
            "xiaomi_pairing_info" => {
                if !core.module_enabled(windrop_core::modules::Modules::XIAOMI) {
                    self.pairing = Default::default();
                    return Err(L::t("mx.err.notInstalled"));
                }
                if self.pairing.pairing().is_none() {
                    core.protocol(
                        "protocol.start",
                        &json!({"protocol":"xiaomi","qrPreview":true}),
                    )?;
                    return Ok(json!({"ip":"","port":0,"ssid":"","ready":false,"qrDataUrl":""}));
                }
                self.pairing
                    .use_name(core.settings().map_err(err)?.device_name);
                // Only auto-detect on initial load. An empty input is intentional.
                let ssid = a["ssid"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| XiaomiSharePairing::read_network_hint().ssid);
                let key = if ssid.is_empty() {
                    ""
                } else {
                    field(a, "networkKey")
                };
                let payload = self.pairing.pairing_payload(&ssid, key)?;
                let info = self.pairing.pairing().ok_or("not ready")?;
                return Ok(
                    json!({"ip":info.address,"port":info.port,"ssid":ssid,"ready":true,
                    "qrDataUrl":windrop_media::qr::generate_png_data_url(&payload).map_err(err)?}),
                );
            }
            _ => return Err(format!("unknown desktop command: {cmd}")),
        }
        Ok(Value::Null)
    }
}

#[cfg(test)]
#[path = "upload_refusal.rs"]
mod upload_refusal;

#[cfg(test)]
mod transfer_parity {
    use super::*;

    #[test]
    fn huawei_auto_accept_requires_everyone() {
        let offer = json!({"waits": true, "contact": false});
        for protocol in ["huaweishare", "huawei"] {
            assert!(auto_accept_offer(protocol, &offer, "everyone", false));
            for mode in ["off", "contacts", ""] {
                assert!(!auto_accept_offer(protocol, &offer, mode, false));
                let flags = json!({"waits": true, "contact": true, "trusted": true});
                assert!(!auto_accept_offer(protocol, &flags, mode, true));
            }
        }
        assert!(!auto_accept_offer("unknown", &offer, "everyone", false));
    }

    #[test]
    fn public_xiaomi_only_auto_accepts_in_everyone_mode() {
        let public = json!({"public": true, "trusted": false, "waits": true});
        assert!(auto_accept_offer("xiaomi-lyra", &public, "everyone", false));
        assert!(!auto_accept_offer(
            "xiaomi-lyra",
            &public,
            "contacts",
            false
        ));
        assert!(!auto_accept_offer("xiaomi-lyra", &public, "off", false));

        let trusted = json!({"trusted": true, "waits": true});
        assert!(auto_accept_offer(
            "xiaomi-lyra",
            &trusted,
            "contacts",
            false
        ));
        assert!(!auto_accept_offer("xiaomi-lyra", &trusted, "off", false));

        let local = json!({"waits": true});
        assert!(auto_accept_offer("localsend", &local, "everyone", false));
        assert!(!auto_accept_offer("localsend", &local, "contacts", false));
        assert!(auto_accept_offer("airdrop", &local, "contacts", true));
    }

    #[test]
    fn mixed_batch_keeps_one_copy_path_per_item_after_sorting() {
        let mut item = TransferRecord::default();
        let groups = [
            vec!["Pictures/photo (1).HEIF", "Pictures/photo (1).jpg"],
            vec!["Pictures/plain.jpg"],
            vec!["Pictures/second.heic", "Pictures/second.jpg"],
            vec!["Pictures/unconverted.heif"],
        ];
        for (index, names) in groups.into_iter().enumerate() {
            let group = names.into_iter().map(PathBuf::from).collect::<Vec<_>>();
            let mut file = String::new();
            remember_received_group(&mut file, index, &group, &mut item.original_paths);
            item.paths.push(file);
        }
        assert_eq!(item.paths, [
            "Pictures/photo (1).jpg", "Pictures/plain.jpg",
            "Pictures/second.jpg", "Pictures/unconverted.heif",
        ]);
        assert_eq!(item.original_paths.len(), 2);
        assert_eq!(item.original_paths[&0], "Pictures/photo (1).HEIF");
        assert_eq!(item.original_paths[&2], "Pictures/second.heic");
    }

    fn with_airdrop(test: impl FnOnce(&CoreRuntime, &mut Transfers)) {
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreRuntime::new(
            windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
            vec![],
        );
        let mut tr = Transfers::default();
        tr.foreground = true;
        test(&core, &mut tr);
    }

    fn air(core: &CoreRuntime, tr: &mut Transfers, data: Value) {
        tr.event(core, &json!({"protocol":"airdrop","data":data})).unwrap();
    }

    fn queue_air(tr: &mut Transfers, id: &str) {
        let mut peer = PeerDevice::new(id, id, "airdrop");
        peer.busy = true;
        peer.state = "asking".into();
        tr.peers.push(peer);
        tr.outgoing.insert(id.into(), Outgoing {
            device: id.into(), peer_name: "Phone".into(), air: Some(AirSend::Connecting), items: vec!["a.txt".into()],
            relay_from: None, progress: 0., armed: None, meter: Meter::default(),
        });
    }

    #[test]
    fn only_live_air_offers_hold_the_channel_across_retries_and_parallel_requests() {
        with_airdrop(|core, tr| {
            queue_air(tr, "tx");
            let phase = |tr: &mut Transfers, phase: &str| {
                air(core, tr, json!({"event":"send","id":"tx","state":"asking","phase":phase}));
            };
            assert!(tr.has_air_work() && !tr.has_air_offer());
            phase(tr, "connect");
            assert!(!tr.has_air_offer());
            phase(tr, "ask");
            assert!(tr.has_air_offer() && !tr.radio_activity().0);
            phase(tr, "connect");
            assert!(!tr.has_air_offer());
            phase(tr, "ask");
            air(core, tr, json!({"event":"asked","id":"rx","sender":"iPad","peer":"fe80::2","waits":true}));
            phase(tr, "connect");
            assert!(tr.has_air_offer() && !tr.radio_activity().0);
            air(core, tr, json!({"event":"answered","id":"rx","how":"declined"}));
            assert!(!tr.has_air_offer() && tr.has_air_work());
            phase(tr, "ask");
            air(core, tr, json!({"event":"send","id":"tx","state":"sending","done":0}));
            assert!(!tr.has_air_offer() && tr.radio_activity().0);
        });
    }

    #[test]
    fn unavailable_send_targets_do_not_leak_routing_keys_or_start_transfers() {
        with_airdrop(|core, tr| {
            let key = "airdrop:sample-peer";
            let rejected = |tr: &mut Transfers, reason: &str, prefix: &str| {
                let error = tr.send(core, vec!["a.txt".into()], vec![key.into()]).unwrap_err();
                assert_eq!(error, format!("{prefix}{}", L::t(reason)));
                assert!(!error.contains(key));
                assert!(tr.outgoing.is_empty());
                assert!(core.history().is_empty());
            };
            rejected(tr, "link.changed", "");
            tr.peers.push(PeerDevice::new(key, "Phone", "airdrop"));
            tr.stale.insert(key.into(), Instant::now());
            rejected(tr, "link.changed", "Phone: ");
            tr.peers[0].busy = true;
            rejected(tr, "link.busy", "Phone: ");
            tr.stale.clear();
            tr.peers[0].busy = false;
            tr.peers[0].for_ask = true;
            rejected(tr, "link.blocked", "Phone: ");
            tr.peers.push(PeerDevice::new(key, "Sender", "airdrop"));
            tr.peers[1].busy = true;
            rejected(tr, "link.busy", "Sender: ");
            tr.peers[1].busy = false;
            tr.peers[1].unsupported = true;
            rejected(tr, "link.blocked", "Sender: ");
            tr.peers[1].name = key.into();
            rejected(tr, "link.blocked", "");
        });
    }

    #[test]
    fn air_send_tracks_retry_and_terminal_even_after_the_peer_row_disappears() {
        with_airdrop(|core, tr| {
            queue_air(tr, "tx");
            air(core, tr, json!({"event":"send","id":"tx","state":"asking","phase":"ask"}));
            tr.peers.clear();
            tr.event(core, &json!({"protocol":"mta","data":{
                "event":"send","id":"tx","state":"failed"
            }})).unwrap();
            assert!(tr.has_air_offer());
            air(core, tr, json!({"event":"send","id":"tx","state":"asking","phase":"connect"}));
            assert!(!tr.has_air_offer() && tr.has_air_work());
            air(core, tr, json!({"event":"send","id":"tx","state":"asking","phase":"ask"}));
            assert!(tr.has_air_offer());
            air(core, tr, json!({"event":"send","id":"tx","state":"sending"}));
            assert!(tr.radio_activity().0 && !tr.has_air_offer());
            air(core, tr, json!({"event":"send","id":"tx","state":"failed"}));
            assert!(tr.finished() && !tr.radio_activity().0 && !tr.has_air_work());
        });
    }

    #[test]
    fn upload_refusal_releases_the_radio_and_records_failure_once() {
        for listed in [true, false] {
            with_airdrop(|core, tr| {
                queue_air(tr, "tx");
                air(core, tr, json!({"event":"send","id":"tx","state":"finishing"}));
                assert!(tr.radio_activity().0);
                if !listed {
                    tr.peers.clear();
                }
                // The built-in transport translates /Upload refusal before dispatch.
                let failed = json!({"event":"send","id":"tx","state":"failed","reason":"upload_refused"});
                air(core, tr, failed.clone());
                air(core, tr, failed);
                assert!(tr.finished() && !tr.has_air_work() && !tr.radio_activity().0);
                if listed {
                    assert!(!tr.peers[0].busy);
                    assert_eq!(tr.peers[0].state, "failed");
                } else {
                    assert!(tr.peers.is_empty() && tr.outcomes.is_empty());
                }
                let history = core.history();
                assert_eq!(history.len(), 1);
                assert_eq!(history[0].status, "failed");
                assert_eq!(history[0].error, "upload_refused");
            });
        }
    }

    #[test]
    fn upload_refusal_distinguishes_an_early_rejection_from_a_missing_receipt() {
        for (reason, phase, key) in [
            ("upload_refused", "upload", "send.notDelivered"),
            ("upload_refused", "receipt", "send.notDelivered"),
            ("unconfirmed", "receipt", "send.unconfirmed"),
        ] {
            with_airdrop(|core, tr| {
                queue_air(tr, "tx");
                let event = json!({"event":"send","id":"tx","state":"failed","reason":reason,"phase":phase});
                air(core, tr, event);
                assert_eq!(tr.outcomes["tx"], L::t("send.failed") + &L::t(key));
                assert_eq!(core.history()[0].error, reason);
                assert!(tr.finished() && !tr.has_air_work());
            });
        }
    }

    #[test]
    fn prompt_waits_for_a_live_completed_transfer() {
        for frame in [
            json!({"event":"send","id":"tx","state":"sending"}),
            json!({"event":"send","id":"tx","state":"declined"}),
            json!({"event":"send","id":"tx","state":"cancelled"}),
            json!({"event":"send","id":"tx","state":"failed"}),
            json!({"event":"send","id":"tx","state":"sent","confirmed":false}),
            json!({"event":"send","id":"tx","state":"done","allFilesSent":false,"sentItems":[]}),
        ] {
            with_airdrop(|core, tr| {
                queue_air(tr, "tx");
                air(core, tr, frame);
                assert!(!tr.transfer_succeeded);
            });
        }
        with_airdrop(|core, tr| {
            queue_air(tr, "tx");
            air(core, tr, json!({"event":"send","id":"tx","state":"done"}));
            assert!(tr.transfer_succeeded);
            assert!(!Transfers::default().transfer_succeeded);
        });
    }

    #[test]
    fn a_rediscovered_target_cannot_duplicate_a_live_job_or_lose_its_receipt() {
        with_airdrop(|core, tr| {
            queue_air(tr, "tx");
            tr.peers[0] = PeerDevice::new("tx", "new name", "airdrop");
            let duplicate = tr.send(core, vec!["b.txt".into()], vec!["tx".into()]);
            assert_eq!(duplicate.unwrap_err(), format!("Phone: {}", L::t("link.busy")));
            assert_eq!(tr.outgoing.len(), 1);
            tr.peers.clear();
            air(core, tr, json!({"event":"send","id":"tx","state":"sent","done":80}));
            assert!(tr.finished() && tr.peers.is_empty() && tr.reset_at.is_empty());
            let history = core.history();
            assert_eq!(history.len(), 1);
            assert_eq!(history[0].peer, "Phone");
            assert_eq!(history[0].status, "done");
        });
    }

    #[test]
    fn air_stop_or_next_ready_clears_a_missed_terminal_without_a_peer_row() {
        with_airdrop(|core, tr| {
            for stopped in [true, false] {
                queue_air(tr, "tx");
                air(core, tr, json!({"event":"send","id":"tx","state":"asking","phase":"ask"}));
                tr.peers.clear();
                tr.clear_worker("xiaomi-lyra");
                assert!(tr.has_air_offer());
                if stopped {
                    tr.air_stopped();
                } else {
                    air(core, tr, json!({"event":"ready"}));
                }
                assert!(tr.finished() && !tr.has_air_offer());
            }
        });
    }

    #[test]
    fn air_offer_expiry_releases_only_the_matching_request() {
        with_airdrop(|core, tr| {
            for id in ["rx1", "rx2"] {
                air(core, tr, json!({"event":"asked","id":id,"sender":id,"waits":true}));
            }
            air(core, tr, json!({"event":"answered","id":"rx1","how":"expired"}));
            assert!(!tr.incoming.contains_key("rx1") && tr.has_air_offer());
            air(core, tr, json!({"event":"answered","id":"rx2","how":"left"}));
            assert!(tr.finished() && !tr.has_air_offer() && !tr.has_air_work());
        });
    }

    #[test]
    fn radio_yield_tracks_parallel_airdrop_jobs_and_mta() {
        with_airdrop(|core, tr| {
            queue_air(tr, "a");
            queue_air(tr, "b");
            tr.peers.push(PeerDevice::new("c", "c", "mta2"));
            assert_eq!(tr.radio_activity(), (false, false));
            air(core, tr, json!({"event":"send","id":"a","state":"asking","phase":"ask"}));
            air(core, tr, json!({"event":"send","id":"b","state":"asking","phase":"connect"}));
            assert!(tr.has_air_offer() && !tr.radio_activity().0);
            air(core, tr, json!({"event":"send","id":"a","state":"sending"}));
            assert_eq!(tr.radio_activity(), (true, false));
            air(core, tr, json!({"event":"send","id":"b","state":"finishing"}));
            air(core, tr, json!({"event":"send","id":"a","state":"sent"}));
            tr.peers[2].busy = true;
            assert_eq!(tr.radio_activity(), (true, true));
            air(core, tr, json!({"event":"send","id":"b","state":"sent"}));
            assert_eq!(tr.radio_activity(), (false, true));
            tr.peers[2].busy = false;
            assert_eq!(tr.radio_activity(), (false, false));
        });
    }

    #[test]
    fn stopped_lyra_drops_old_radar_and_offer_but_keeps_other_protocols() {
        with_airdrop(|core, tr| {
            let id = "mlx:192.168.1.3:1234";
            let lyra = |data: Value| json!({"protocol":"xiaomi-lyra","data":data});
            tr.event(core, &lyra(json!({"event":"peer","id":id,"name":"phone"}))).unwrap();
            tr.event(core, &lyra(json!({"event":"asked","id":"xlyra:1","sender":"phone",
                "waits":true,"peer":id}))).unwrap();
            air(core, tr, json!({"event":"peer","id":"fe80::1","name":"iPad"}));
            assert!(tr.incoming.contains_key("xlyra:1") && tr.links.contains_key(id));
            tr.clear_worker("xiaomi-lyra");
            assert!(tr.incoming.is_empty() && !tr.links.contains_key(id));
            assert_eq!(tr.peers.len(), 1);
            assert_eq!(tr.peers[0].protocol, "airdrop");
        });
    }

    #[test]
    fn always_accept_needs_the_same_verified_apple_id() {
        const MINE: &str = "aid:00112233445566778899aabbccddeeff";
        const OTHER: &str = "aid:ffeeddccbbaa99887766554433221100";
        with_airdrop(|core, tr| {
            let mut n = 0;
            // (accepted without asking, has an "Always accept" button). No engine runs
            // here, so the answer to an accepted offer comes back as this error.
            let mut offer = |tr: &mut Transfers, account: Value| {
                n += 1;
                let id = format!("r{n}");
                match tr.event(core, &json!({"protocol":"airdrop","data":{"event":"asked","id":id,
                    "sender":"Ivan's iPhone","model":"iPhone","peer":format!("fe80::{n}"),
                    "waits":true,"contact":false,"account":account}}))
                {
                    Err(e) => { assert!(e.contains("not active"), "{e}"); (true, false) }
                    Ok(_) => (false, matches!(&tr.incoming[&id].deferred,
                        Some(ToastPayload::Ask { allow_always: true, .. }))),
                }
            };
            let list = || core.settings().unwrap().always_accept;
            // Not verified: asks, and offers no button.
            assert_eq!(offer(tr, Value::Null), (false, false));
            assert!(core.settings().unwrap().recent_senders.is_empty());
            // An entry from an older version: a phone without a verified Apple ID still
            // asks, the first one with it completes the entry.
            core.update_settings(&json!({"AlwaysAccept":["Ivan's iPhone|iPhone"]})).unwrap();
            assert_eq!(offer(tr, Value::Null), (false, false));
            assert_eq!(list(), ["Ivan's iPhone|iPhone"]);
            assert!(offer(tr, json!(MINE)).0);
            let mine = format!("Ivan's iPhone|iPhone|{MINE}");
            assert_eq!(list(), [mine.clone()]);
            assert_eq!(core.settings().unwrap().recent_senders, [mine.clone()]);
            // From now on the same name on another iPhone asks.
            assert!(offer(tr, json!(MINE)).0);
            assert_eq!(offer(tr, json!(OTHER)), (false, true));
            assert_eq!(offer(tr, Value::Null), (false, false));
            assert_eq!(list(), [mine]);
        });
    }

    #[test]
    fn linked_reappearance_invalidates_session_even_with_reused_handle(){
        with_airdrop(|core,tr|{
            let event=json!({"event":"peer","id":"fe80::1","name":"iPad","targetId":"airdrop:one"});
            air(core,tr,event.clone());
            let rows=||Settings::default();
            let entry=windrop_core::linked_devices::Entry::capture(&tr.devices(&rows())[0]);
            air(core,tr,event.clone());
            assert!(entry.resolve(&tr.devices(&rows())).is_some());
            air(core,tr,json!({"event":"peer_gone","id":"fe80::1"}));
            assert!(entry.resolve(&tr.devices(&rows())).is_none());
            air(core,tr,event);
            assert!(entry.resolve(&tr.devices(&rows())).is_none());
        });
    }

    #[test]
    fn reverse_receive_uses_current_target_not_grey_predecessor() {
        with_airdrop(|core, tr| {
            for handle in ["airdrop:old", "airdrop:new"] {
                air(core, tr, json!({"event":"peer","id":"fe80::1","address":"fe80::1",
                    "targetId":handle,"name":"phone"}));
            }
            air(core, tr, json!({"event":"asked","id":"rx","sender":"phone",
                "peer":"fe80::1","address":"fe80::1%20","waits":false}));
            let rows = tr.devices(&Settings::default());
            let row = rows.iter().find(|r|r["ask"]["id"]=="rx").unwrap();
            assert_eq!(row["id"], "airdrop:new");
            assert_eq!(rows.len(), 1);
            assert!(tr.stale.contains_key("airdrop:old"));
            air(core, tr, json!({"event":"stored","id":"rx","names":["a.txt"]}));
            assert!(tr.finished());
            assert!(tr.devices(&Settings::default())[0]["ask"].is_null());
        });
    }

    #[test]
    fn reverse_receive_after_lost_browse_clears_placeholder_on_finish() {
        with_airdrop(|core, tr| {
            air(core, tr, json!({"event":"peer","id":"fe80::1","address":"fe80::1",
                "targetId":"airdrop:old","name":"phone"}));
            air(core, tr, json!({"event":"peer_gone","id":"fe80::1"}));
            air(core, tr, json!({"event":"asked","id":"rx","sender":"phone",
                "peer":"fe80::1","waits":false}));
            let rows = tr.devices(&Settings::default());
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["forAsk"], true);
            assert_eq!(rows[0]["stale"], false);
            air(core, tr, json!({"event":"lost","id":"rx","reason":"cancelled"}));
            assert!(tr.finished());
            assert!(tr.devices(&Settings::default()).is_empty());
        });
    }

    #[test]
    fn reverse_receive_keeps_live_offer_when_search_stops_then_restarts() {
        with_airdrop(|core, tr| {
            let publish = |tr: &mut Transfers, target: &str| {
                air(core, tr, json!({"event":"peer","id":"fe80::1","address":"fe80::1",
                    "targetId":target,"name":"phone"}));
            };
            publish(tr, "airdrop:one");
            air(core, tr, json!({"event":"asked","id":"rx","sender":"phone","peer":"fe80::1","waits":false}));
            air(core, tr, json!({"event":"incoming","id":"rx","done":1,"total":2}));
            air(core, tr, json!({"event":"peer_gone","id":"fe80::1"}));
            assert!(tr.has_air_work() && tr.peers[0].for_ask);
            publish(tr, "airdrop:two");
            let rows = tr.devices(&Settings::default());
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0]["id"], "airdrop:two");
            assert_eq!(rows[0]["ask"]["progress"], 0.5);
            air(core, tr, json!({"event":"stored","id":"rx","names":["a.txt"]}));
            assert!(!tr.has_air_work());
            assert!(tr.peers[0].ask.is_none());
        });
    }

    #[test]
    fn camera_asks_override_compatibility_model_only_for_display() {
        for (protocol, name, model, expected) in [
            ("airdrop", "Nikon ZR", "MacBookPro18,1", "camera"),
            ("airdrop", "Nikon ZR", "", "camera"),
            ("airdrop", "Nikon ZR", "iPhone16,1", "camera"),
            ("airdrop", "Nikon Zf", "MacBookPro18,1", "camera"),
            ("airdrop", "Nikon Z8", "MacBookPro18,1", "camera"),
            ("airdrop", "Nikon Z9", "MacBookPro18,1", "camera"),
            ("airdrop", "RICOH GR", "MacBookPro18,1", "camera"),
            ("airdrop", "RICOH GR III", "RICOH GR III", "camera"),
            ("airdrop", "RICOH GR IIIx", "", "camera"),
            ("airdrop", "RICOH GR IV", "iPhone16,1", "camera"),
            ("airdrop", "Ricoh GR III", "", "camera"),
            ("airdrop", "Ricoh GR IIIx", "", "camera"),
            ("airdrop", "Ricoh GR IV", "", "camera"),
            ("airdrop", "GR III", "", "camera"),
            ("airdrop", "GR IIIx", "", "camera"),
            ("airdrop", "GR IV", "", "camera"),
            ("airdrop", "RICOH GR IV Pro", "MacBookPro18,1", "laptop"),
            ("airdrop", "Ricoh GR IIIx Studio", "iPhone16,1", "phone"),
            ("airdrop", "RICOH GR II", "iPhone16,1", "camera"),
            ("airdrop", "Studio", "RICOH GR III", "phone"),
            ("localsend", "RICOH GR III", "Windows", "desktop"),
            ("airdrop", "Nikon ZR Pro", "MacBookPro18,1", "laptop"),
            ("airdrop", "Nikon Z f", "MacBookPro18,1", "camera"),
            ("airdrop", "Nikon Zoe Phone", "iPhone16,1", "phone"),
            ("airdrop", "Nikon Zoe's iPhone", "iPhone16,1", "phone"),
            ("airdrop", "Nikon Z70", "MacBookPro18,1", "laptop"),
            ("airdrop", "Studio", "Nikon ZR", "phone"),
            ("airdrop", "Canon EOS R5", "MacBookPro18,1", "camera"),
            ("airdrop", "Nikon D850", "MacBookPro18,1", "camera"),
            ("localsend", "Nikon ZR", "Windows", "desktop"),
            ("localsend", "Canon EOS R5", "Windows", "desktop"),
        ] {
            let mut tr = Transfers::default();
            let mut peer = PeerDevice::new("fixture", name, protocol);
            peer.model = model.into();
            tr.peers.push(peer);
            assert_eq!(tr.devices(&Settings::default())[0]["deviceKind"], expected);
        }
        for sender in ["Nikon ZR", "RICOH GR", "RICOH GR III", "Ricoh GR IIIx", "GR IV"] {
            with_airdrop(|core, tr| {
                air(core, tr, json!({"event":"asked","id":"rx","sender":sender,
                    "model":"MacBookPro18,1","waits":true}));
                let rows = tr.devices(&Settings::default());
                assert_eq!(rows[0]["deviceKind"], "camera", "{sender}");
                assert_eq!(rows[0]["ask"]["model"], "MacBookPro18,1");
                assert_eq!(rows[0]["protocol"], "airdrop");
                assert_eq!(rows[0]["forAsk"], true);
            });
        }
    }

    #[test]
    fn reverse_receive_recovers_progress_after_missed_ask() {
        with_airdrop(|core, tr| {
            air(core, tr, json!({"event":"incoming","id":"rx","address":"fe80::9","done":50,"total":100}));
            assert_eq!(tr.radio_activity(), (true,false));
            assert_eq!(tr.devices(&Settings::default())[0]["ask"]["progress"], 0.5);
            air(core, tr, json!({"event":"lost","id":"rx","reason":"cancelled"}));
            assert!(tr.finished() && tr.peers.is_empty());
        });
    }

    #[test]
    fn reverse_receive_engine_ready_drops_old_handles_only() {
        with_airdrop(|core, tr| {
            tr.peers.push(PeerDevice::new("ls:other","other","localsend"));
            air(core, tr, json!({"event":"peer","id":"fe80::1","targetId":"airdrop:old","name":"phone"}));
            air(core, tr, json!({"event":"asked","id":"rx","sender":"phone","waits":false}));
            air(core, tr, json!({"event":"ready"}));
            assert!(tr.air_targets.is_empty() && tr.finished());
            assert_eq!(tr.peers.len(), 1);
            assert_eq!(tr.peers[0].id,"ls:other");
        });
    }

    #[test]
    fn air_selection_cannot_follow_reused_address() {
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreRuntime::new(
            windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
            vec![],
        );
        let mut tr = Transfers::default();
        for target in ["airdrop:first", "airdrop:second"] {
            tr.event(&core, &json!({"protocol":"airdrop","data":{
                "event":"peer", "id":"fe80::1","targetId":target,"name":"phone"
            }})).unwrap();
        }
        assert!(tr.stale.contains_key("airdrop:first"));
        assert!(!tr.stale.contains_key("airdrop:second"));
        tr.event(&core, &json!({"protocol":"airdrop","data":{
            "event":"peer_gone","id":"fe80::1"
        }})).unwrap();
        assert!(tr.stale.contains_key("airdrop:second"));
        assert!(tr.air_targets.is_empty());
    }

    #[test]
    fn airdrop_send_feedback_releases_the_peer_and_keeps_upload_failures_visible() {
        for (state, expiry) in [("sent", Some(3500)), ("cancelled", Some(2200)), ("failed", None)] {
            with_airdrop(|core, tr| {
                let mut p = PeerDevice::new("phone","phone","airdrop");
                p.busy = true;
                p.state = "finishing".into();
                tr.peers.push(p);
                tr.outgoing.insert("tx".into(), Outgoing {
                    device:"phone".into(), peer_name:"phone".into(), air:Some(AirSend::Transferring), items:vec!["a.txt".into()], relay_from:None,
                    progress:0., armed:None, meter:Meter::default(),
                });
                let before = Instant::now();
                let mut event = json!({"event":"send","id":"tx","state":state});
                if state == "failed" {
                    event["reason"] = json!("upload_refused");
                }
                assert!(tr.radio_activity().0);
                air(core, tr, event.clone());
                assert!(tr.finished() && !tr.has_air_work() && !tr.peers[0].busy);
                if let Some(ms) = expiry {
                    assert!(!tr.reset_completed(before + std::time::Duration::from_millis(ms-1)));
                    assert_eq!(tr.peers[0].state, state);
                    assert!(tr.reset_completed(Instant::now() + std::time::Duration::from_millis(ms)));
                    assert_eq!(tr.peers[0].state, "");
                } else {
                    air(core, tr, event);
                    assert!(!tr.reset_completed(Instant::now() + std::time::Duration::from_secs(5)));
                    assert_eq!(tr.peers[0].state, "failed");
                    assert_eq!(tr.outcomes["phone"], L::t("send.failed") + &L::t("send.notDelivered"));
                    let history = core.history();
                    assert_eq!(history.len(), 1);
                    assert_eq!(history[0].status, "failed");
                    assert_eq!(history[0].error, "upload_refused");
                }
            });
        }
    }

    #[test]
    fn stored_live_pair_moves_together_without_guessing_by_stem() {
        with_airdrop(|core, tr| {
            let tmp = tempfile::tempdir().unwrap();
            let folder = tmp.path();
            core.update_settings(&json!({
                "SaveFolder": folder, "SortReceivedFiles": true, "SortFolderLanguage": "en",
                "AutoConvertHeic": false, "AutoCopyReceivedText": false
            })).unwrap();
            std::fs::create_dir(folder.join("Pictures")).unwrap();
            std::fs::write(folder.join("Pictures/motion.MOV"), b"existing").unwrap();
            let names = ["motion.MOV", "still.jpg", "still.mov"];
            for name in names { std::fs::write(folder.join(name), name).unwrap(); }
            air(core, tr, json!({"event":"asked","id":"rx","sender":"Phone","waits":false}));
            air(core, tr, json!({"event":"stored","id":"rx","folder":folder,"names":names,
                "live":[["missing.jpg","still.mov"],["still.jpg","motion.MOV"]]}));
            let history = core.history();
            let item = &history[0];
            assert!(item.live_photo);
            assert_eq!(item.paths.len(), 3);
            for (path, expected) in item.paths.iter().zip(["Pictures/motion (1).MOV", "Pictures/still (1).jpg", "Video/still.mov"]) {
                assert_eq!(Path::new(path), folder.join(expected));
                assert!(Path::new(path).is_file());
            }
            assert_eq!(std::fs::read(folder.join("Pictures/motion.MOV")).unwrap(), b"existing");
        });
    }

    #[test]
    fn relay_completion_rechecks_settings_and_peer() {
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreRuntime::new(
            windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()), vec![],
        );
        let path = tmp.path().join("relay.txt");
        std::fs::write(&path, "keep me").unwrap();
        for (keep, stale) in [(true, false), (false, true), (false, false)] {
            let items = vec![path.display().to_string()];
            let cleanup = relay_cleanup::Batch::capture(tmp.path(), &items);
            core.update_settings(&json!({"SaveFolder":tmp.path(),"MtaRelayKeepLocal":keep})).unwrap();
            let mut x = Transfers::default();
            let mut peer = PeerDevice::new("test", "Phone", "airdrop");
            peer.busy = true;
            x.peers.push(peer);
            if stale {
                x.stale.insert("test".into(), Instant::now());
            }
            x.outgoing.insert("job".into(), Outgoing {
                device: "test".into(),
                peer_name: "Phone".into(),
                air: Some(AirSend::Connecting),
                relay_from: Some(RelayOrigin { from: "Tablet".into(), cleanup }),
                items, progress: 0., armed: None, meter: Meter::default(),
            });
            x.event(&core, &json!({"protocol":"airdrop","data":{
                "event":"send","id":"job","state":"done"
            }})).unwrap();
            assert_eq!(path.exists(), keep || stale);
        }
    }

    fn check_stalled_rate(expire_by_timer: bool) {
        use std::time::Duration;
        let mut meter = Meter::default();
        let t = Instant::now();
        meter.update(0, t);
        meter.update(4096, t + Duration::from_millis(500));
        meter.update(4096, t + Duration::from_secs(2));
        assert!(!meter.expire(t + Duration::from_millis(2499)));
        let deadline = t + Duration::from_millis(2500);
        if expire_by_timer {
            assert!(meter.expire(deadline));
        } else {
            meter.update(4096, deadline);
        }
        assert!(meter.previous.is_none());
        meter.update(4096, t + Duration::from_secs(3));
        assert!(meter.previous.is_none());
        assert_eq!(meter.done, 4096);
        assert_eq!(meter.label("42%".into(), true), "42%");
        assert!(!meter.expire(t + Duration::from_secs(3)));
        meter.update(8192, t + Duration::from_secs(4));
        assert!(meter.rate.is_none());
        meter.update(9216, t + Duration::from_millis(4500));
        assert_eq!(meter.label("50%".into(), true), "50% · 2.0 KB/s");
    }

    #[test]
    fn stalled_rate_expires_once_and_resumes_without_old_samples() {
        check_stalled_rate(true);
    }

    #[test]
    fn duplicate_progress_expires_rate_without_reseeding_it() {
        check_stalled_rate(false);
    }

    #[test]
    fn mixed_history_counts_directory_progress_without_double_counting_files() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file.txt");
        let dir = tmp.path().join("folder");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(&file, b"abc").unwrap();
        std::fs::write(dir.join("child.txt"), b"12345").unwrap();
        let file = file.to_string_lossy().into_owned();
        let dir = dir.to_string_lossy().into_owned();
        let bytes = |paths, sent| outgoing_records("peer", paths, "done", "", sent)[0].bytes;
        assert_eq!(bytes(vec![file.clone(), dir.clone()], 8), 8);
        assert_eq!(bytes(vec![file.clone(), dir.clone()], 0), 3);
        assert_eq!(bytes(vec![dir], 5), 5);
        assert_eq!(bytes(vec![file], 8), 3);
    }

    #[test]
    fn rate_and_partial_completion() {
        let mut meter = Meter::default();
        let t = Instant::now();
        meter.update(0, t);
        meter.update(1024, t + std::time::Duration::from_millis(100));
        assert_eq!(meter.label("42%".into(), true), "42%");
        meter.update(262144, t + std::time::Duration::from_millis(250));
        assert_eq!(meter.label("42%".into(), true), "42% · 1.0 MB/s");
        assert_eq!(meter.label("42%".into(), false), "42%");
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreRuntime::new(
            windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
            vec![],
        );
        let mut x = Transfers::default();
        let mut peer = PeerDevice::new("test", "Phone", "airdrop");
        peer.busy = true;
        x.peers.push(peer);
        x.outgoing.insert(
            "job".into(),
            Outgoing {
                device: "test".into(),
                peer_name: "Phone".into(),
                air: Some(AirSend::Connecting),
                relay_from: None,
                items: vec!["a.txt".into(), "b.txt".into()],
                progress: 0.,
                armed: None,
                meter: Meter::default(),
            },
        );
        x.event(&core,&json!({"protocol":"airdrop","data":{"event":"send","id":"job","state":"done","allFilesSent":false,"sentItems":[1]}})).unwrap();
        assert!(x.outgoing.is_empty() && !x.peers[0].busy);
        assert_eq!(x.peers[0].state, "partial");
        let history = core.history();
        assert_eq!(history.len(), 2);
        assert!(history
            .iter()
            .any(|r| r.status == "done" && r.paths == ["b.txt"]));
        assert!(history
            .iter()
            .any(|r| r.status == "failed" && r.paths == ["a.txt"]));
    }
}

#[test]
fn mtav1_unsupported_peer_projects_status_blocks_send_and_joins_yield_workers() {
    let mut tr = Transfers::default();
    let dir = tempfile::tempdir().unwrap();
    let core = CoreRuntime::new(
        windrop_core::persistence::AppPaths::new(dir.path(), dir.path()),
        Vec::new(),
    );
    tr.workers.insert("mtav1".into());
    assert!(tr.yield_workers().any(|w| w == "mtav1"));

    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": {
                "event": "peer",
                "id": "mtav1:80f1",
                "name": "vivo X200",
                "model": "vivo · MTA v1",
                "unsupported": true
            }
        }),
    )
    .unwrap();

    let rows = tr.devices(&Settings::default());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["unsupported"], true);
    assert_eq!(rows[0]["status"], L::t("dev.mtaV1"));
    assert!(tr
        .send(&core, vec!["C:\\tmp\\a.txt".into()], vec!["mtav1:80f1".into()])
        .is_err());

    tr.set_service_concurrent(true);
    let rows_concurrent = tr.devices(&Settings::default());
    assert_eq!(rows_concurrent[0]["unsupported"], true);
    assert_eq!(rows_concurrent[0]["status"], L::t("mtav1.concurrentHint"));
    let send_err = tr
        .send(&core, vec!["C:\\tmp\\a.txt".into()], vec!["mtav1:80f1".into()])
        .unwrap_err();
    assert_eq!(send_err, L::t("mtav1.concurrentHint"));
    tr.set_service_concurrent(false);

    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": { "event": "radio_need", "id": "rx1", "on": true }
        }),
    )
    .unwrap();
    assert!(tr.mtav1_busy());
    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": { "event": "radio_need", "id": "rx1", "on": false }
        }),
    )
    .unwrap();
    assert!(!tr.mtav1_busy());

    let mut busy_peer = PeerDevice::new("mtav1:80f2", "Peer", "mtav1");
    busy_peer.busy = true;
    tr.peers.push(busy_peer);
    assert!(tr.mtav1_busy());
}

#[test]
fn mtav1_stored_text_and_url_feed_link_and_auto_copy_policy() {
    let mut tr = Transfers::default();
    let dir = tempfile::tempdir().unwrap();
    let recv_dir = dir.path().join("recv");
    std::fs::create_dir_all(&recv_dir).unwrap();
    let core = CoreRuntime::new(
        windrop_core::persistence::AppPaths::new(dir.path(), dir.path()),
        Vec::new(),
    );
    core.update_settings(&json!({
        "SaveFolder": recv_dir.to_string_lossy(),
        "AutoCopyReceivedText": false
    }))
    .unwrap();

    // 1. Plain UTF-8 text file received via MTA v1.
    let plain_text = "你好 MTA v1\n第二行";
    let plain_path = recv_dir.join("note.txt");
    std::fs::write(&plain_path, plain_text).unwrap();
    let plain_paths = vec![plain_path.to_string_lossy().into_owned()];
    assert!(notifications::link(&json!({}), &plain_paths, true).is_empty());
    assert_eq!(
        notifications::copy_text(&plain_paths, "", true).as_deref(),
        Some(plain_text)
    );
    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": {
                "event": "asked",
                "id": "mv1r:text1",
                "sender": "Mi 10S",
                "model": "MTA v1",
                "files": ["note.txt"],
                "total": plain_text.len(),
                "waits": false
            }
        }),
    )
    .unwrap();
    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": {
                "event": "stored",
                "id": "mv1r:text1",
                "names": ["note.txt"],
                "folder": recv_dir.to_string_lossy()
            }
        }),
    )
    .unwrap();

    // 2. Single URL file received via MTA v1.
    let url = "https://example.com/mtav1";
    let url_path = recv_dir.join("sharedText.txt");
    std::fs::write(&url_path, url).unwrap();
    let url_paths = vec![url_path.to_string_lossy().into_owned()];
    assert_eq!(notifications::link(&json!({}), &url_paths, true), url);
    assert_eq!(
        notifications::copy_text(&url_paths, url, true).as_deref(),
        Some(url)
    );
    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": {
                "event": "asked",
                "id": "mv1r:url1",
                "sender": "Mi 10S",
                "model": "MTA v1",
                "links": 1,
                "files": [],
                "total": url.len(),
                "waits": false
            }
        }),
    )
    .unwrap();
    tr.event(
        &core,
        &json!({
            "protocol": "mtav1",
            "data": {
                "event": "stored",
                "id": "mv1r:url1",
                "names": ["sharedText.txt"],
                "folder": recv_dir.to_string_lossy()
            }
        }),
    )
    .unwrap();

    let history = core.history();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].url, url);
    assert_eq!(history[0].name, "sharedText.txt");
    assert!(history[1].url.is_empty());
    assert_eq!(history[1].name, "note.txt");
}
