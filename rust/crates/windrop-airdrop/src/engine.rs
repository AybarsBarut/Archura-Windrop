// SPDX-License-Identifier: GPL-2.0-only
//! The engine's shared state: events to the driving program, the settings the
//! receiver reads on every request, and the incoming transfers it holds.
use crate::extract::{live_photos, Stored};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{oneshot, Notify};

pub const PROTOCOL: u32 = 1;
pub const PROGRESS_GAP: Duration = Duration::from_millis(100);
pub const ASK_LONGEST: Duration = Duration::from_secs(300);
/// Large media can take iOS well over 30 s to prepare before /Upload (#444).
pub const UPLOAD_DUE: Duration = Duration::from_secs(120);

/// Serialized by a single writer. Terminal events and commands keep FIFO
/// order; only intermediate byte counts may be coalesced under pressure.
enum Output {
    Event(Value),
    Fence(oneshot::Sender<()>),
}

pub struct Events {
    writer: Option<std::sync::mpsc::SyncSender<Output>>,
    #[cfg(test)]
    capture: Option<Mutex<Box<dyn Write + Send>>>,
    pub closed: Arc<AtomicBool>,
}

fn line(value: &Value, batch: &mut Vec<u8>) {
    if serde_json::to_writer(&mut *batch, value).is_ok() { batch.push(b'\n'); }
}

impl Events {
    pub fn stdout() -> Arc<Events> {
        let (tx, rx) = std::sync::mpsc::sync_channel(128);
        let closed = Arc::new(AtomicBool::new(false));
        let failed = closed.clone();
        std::thread::Builder::new().name("airdrop-events".into()).spawn(move || {
            let mut batch = Vec::with_capacity(4096);
            let mut out = std::io::stdout();
            while let Ok(first) = rx.recv() {
                batch.clear();
                let mut fence = None;
                for item in std::iter::once(first).chain(rx.try_iter().take(31)) {
                    match item {
                        Output::Event(v) => line(&v, &mut batch),
                        Output::Fence(done) => { fence = Some(done); break; }
                    }
                    if batch.len() >= 64 * 1024 { break; }
                }
                if out.write_all(&batch).and_then(|_| out.flush()).is_err() {
                    failed.store(true, Ordering::Release);
                    break;
                }
                if let Some(done) = fence { let _ = done.send(()); }
                if batch.capacity() > 256 * 1024 { batch = Vec::with_capacity(4096); }
            }
        }).expect("start event writer");
        Arc::new(Self { writer: Some(tx), closed, #[cfg(test)] capture: None })
    }

    pub async fn drain(&self) {
        let (tx, rx) = oneshot::channel();
        if let Some(writer) = &self.writer {
            if writer.send(Output::Fence(tx)).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(2), rx).await;
            }
        }
    }

    pub fn say(&self, event: &str, fields: Value) {
        if self.closed.load(Ordering::Acquire) { return; }
        let mut m = match fields { Value::Object(m) => m, _ => Map::new() };
        m.insert("event".into(), Value::String(event.into()));
        let progress = (event == "incoming" || (event == "send" && m.get("state").and_then(Value::as_str) == Some("sending")))
            && m.get("done").and_then(Value::as_u64).is_some_and(|n| n > 0);
        let value = Value::Object(m);
        if let Some(tx) = &self.writer {
            let item = Output::Event(value);
            if progress {
                let _ = tx.try_send(item);
            } else if tx.send(item).is_err() {
                self.closed.store(true, Ordering::Release);
            }
        } else {
            #[cfg(test)]
            if let Some(out) = &self.capture {
                let mut bytes = Vec::new();
                line(&value, &mut bytes);
                out.lock().unwrap().write_all(&bytes).unwrap();
            }
        }
    }
}

pub(crate) fn progress_gap(total: Option<u64>) -> Duration {
    match total {
        Some(n) if n >= 1024 * 1024 * 1024 => Duration::from_millis(200),
        Some(n) if n <= 1024 * 1024 => Duration::from_millis(50),
        _ => PROGRESS_GAP,
    }
}

/// What the receiver reads on every request, so a change applies to the next one.
#[derive(Clone)]
pub struct SettingsData {
    pub name: String,
    pub model: String,
    pub dest: PathBuf,
    pub ask: bool,
    pub port: u16,
    pub flags: u32,
    pub max_receive_percent: u64,
    pub interface_index: u32,
    pub preserve_timestamps: bool,
    pub media_mode: crate::receiver::MediaMode,
}

pub type Settings = Arc<Mutex<SettingsData>>;

pub fn public(s: &SettingsData) -> Value {
    json!({"name": s.name, "folder": s.dest.to_string_lossy(), "ask": s.ask})
}

/// One incoming transfer from its ask to its last file.
pub struct Accepted {
    pub key: String,
    pub total: Mutex<Option<u64>>,
    pub address: Mutex<Option<String>>,
    pub folder: Mutex<Option<PathBuf>>,
    pub uploading: AtomicBool,
    pub cancelled: AtomicBool,
    pub links_stored: AtomicBool,
    pub abort: Notify,
    pub(crate) lease: Mutex<Option<crate::receiver::Lease>>,
    pub(crate) accepted_request: std::sync::OnceLock<plist::Dictionary>,
    terminal: AtomicBool,
    claimed: Notify,
    said: Mutex<Option<Instant>>,
}

impl Accepted {
    fn new(key: String, total: Option<u64>, address: Option<String>) -> Arc<Self> {
        Arc::new(Accepted {
            key,
            total: Mutex::new(total),
            address: Mutex::new(address),
            folder: Mutex::new(None),
            uploading: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            links_stored: AtomicBool::new(false),
            abort: Notify::new(),
            lease: Mutex::new(None),
            accepted_request: Default::default(),
            terminal: AtomicBool::new(false),
            claimed: Notify::new(),
            said: Mutex::new(None),
        })
    }
    fn addr(&self) -> Value {
        self.address.lock().unwrap_or_else(|e| e.into_inner()).clone().map(Value::String).unwrap_or(Value::Null)
    }
}

/// A file as the ask announces it.
pub struct Announced {
    pub name: String,
    pub size: Option<u64>,
    pub kind: String,
}

/// Turns what the receiver sees into events, and holds a sender's ask until
/// the driving program answers it.
pub struct Incoming {
    pub events: Arc<Events>,
    pub settings: Settings,
    // The channel is already in use during /Ask and while iOS prepares the
    // upload. Keep this separate from the elapsed upload timer for BLE yield.
    pending: Mutex<HashMap<String, Arc<Accepted>>>,
    waiting: Mutex<HashMap<String, oneshot::Sender<bool>>>,
    active: Mutex<HashMap<String, Arc<Accepted>>>,
    receiving_since: Mutex<Option<Instant>>,
    // Only active browsers subscribe. Never persist a sender as a receiver.
    pub(crate) reverse_hint: tokio::sync::broadcast::Sender<(std::net::SocketAddrV6, Instant)>,
    next: AtomicU64,
}

impl Incoming {
    pub fn new(events: Arc<Events>, settings: Settings) -> Arc<Self> {
        Arc::new(Incoming {
            events,
            settings,
            pending: Mutex::new(HashMap::new()),
            waiting: Mutex::new(HashMap::new()),
            active: Mutex::new(HashMap::new()),
            receiving_since: Mutex::new(None),
            reverse_hint: tokio::sync::broadcast::channel(1).0,
            next: AtomicU64::new(1),
        })
    }

    /// Say a request; with `waits` the answer arrives on the receiver.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &self,
        sender: Value,
        model: Value,
        files: &[Announced],
        urls: &[String],
        waits: bool,
        contact: bool,
        account: Option<String>,
        icon: String,
        address: Option<String>,
    ) -> (Arc<Accepted>, Option<oneshot::Receiver<bool>>) {
        let key = format!("r{}", self.next.fetch_add(1, Ordering::Relaxed));
        let total = if files.is_empty() { None } else {
            files.iter().try_fold(0u64, |sum, f| sum.checked_add(f.size?))
        };
        let acc = Accepted::new(key.clone(), total, address.clone());
        self.pending.lock().unwrap().insert(key.clone(), acc.clone());
        let rx = waits.then(|| {
            let (tx, rx) = oneshot::channel();
            self.waiting.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone(), tx);
            rx
        });
        let fl: Vec<Value> = files.iter().map(|f| json!({"name": f.name, "size": f.size, "type": f.kind})).collect();
        self.events.say(
            "asked",
            json!({"id": key, "sender": sender, "model": model, "files": fl, "links": urls.len(), "urls": urls,
                   "contact": contact, "account": account, "icon": icon, "total": total, "waits": waits, "peer": address, "address": address}),
        );
        (acc, rx)
    }

    pub fn forget(&self, key: &str) {
        self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(key);
    }

    pub fn busy(&self) -> bool {
        !self.pending.lock().unwrap().is_empty() || self.receiving_for().is_some()
    }

    fn end_offer(&self, acc: &Accepted) {
        self.pending.lock().unwrap().remove(&acc.key);
        acc.claimed.notify_one();
    }

    pub fn answered(&self, acc: &Accepted, how: &str) {
        if acc.terminal.load(Ordering::Acquire) { return; }
        if how != "accepted" {
            acc.terminal.store(true, Ordering::Release);
            self.end_offer(acc);
        }
        self.events.say("answered", json!({"id": acc.key, "how": how, "peer": acc.addr(), "address": acc.addr()}));
    }

    pub fn answer(&self, key: &str, accept: bool) -> bool {
        match self.waiting.lock().unwrap_or_else(|e| e.into_inner()).remove(key) {
            Some(tx) => {
                let _ = tx.send(accept);
                true
            }
            None => false,
        }
    }

    /// Give up on an accepted sender that uploads nothing.
    pub fn watch_overdue(self: &Arc<Self>, acc: Arc<Accepted>) {
        let me = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                _ = acc.claimed.notified() => return,
                _ = tokio::time::sleep(UPLOAD_DUE) => {}
            }
            if !acc.uploading.swap(true, Ordering::AcqRel) {
                me.failed(&acc, "nothing arrived");
            }
        });
    }

    /// The sender went away between /Ask and /Upload: say so now rather than
    /// after UPLOAD_DUE.
    pub fn ask_abandoned(&self, acc: &Accepted) {
        if acc.cancelled.load(Ordering::Acquire) || acc.uploading.swap(true, Ordering::AcqRel) {
            return;
        }
        self.failed(acc, "connection lost before upload");
    }

    pub fn upload_started(&self, accepted: Option<Arc<Accepted>>, total: Option<u64>, address: Option<String>) -> Option<Arc<Accepted>> {
        let acc = match accepted {
            None => {
                // Asking first means nothing comes in that was not asked about.
                if self.settings.lock().unwrap_or_else(|e| e.into_inner()).ask {
                    return None;
                }
                let (a, _) = self.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), address.clone());
                self.answered(&a, "accepted");
                a
            }
            Some(a) => {
                if a.uploading.load(Ordering::Acquire) {
                    return None;
                }
                a
            }
        };
        {
            let mut active = self.active.lock().unwrap_or_else(|e| e.into_inner());
            if acc.cancelled.load(Ordering::Acquire)
                || acc.uploading.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
            {
                return None;
            }
            if active.is_empty() {
                *self.receiving_since.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
            }
            active.insert(acc.key.clone(), acc.clone());
        }
        self.end_offer(&acc);
        if total.is_some() {
            *acc.total.lock().unwrap_or_else(|e| e.into_inner()) = total;
        }
        *acc.folder.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.settings.lock().unwrap_or_else(|e| e.into_inner()).dest.clone());
        {
            let mut a = acc.address.lock().unwrap_or_else(|e| e.into_inner());
            if a.is_none() {
                *a = address;
            }
        }
        if acc.links_stored.load(Ordering::Acquire) {
            return Some(acc);
        }
        let t = *acc.total.lock().unwrap_or_else(|e| e.into_inner());
        self.events.say("incoming", json!({"id": acc.key, "done": 0, "total": t, "peer": acc.addr(), "address": acc.addr()}));
        Some(acc)
    }

    pub fn progress(&self, acc: &Accepted, done: u64) {
        if acc.links_stored.load(Ordering::Acquire) || acc.terminal.load(Ordering::Acquire) { return; }
        let total = *acc.total.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        {
            let mut said = acc.said.lock().unwrap_or_else(|e| e.into_inner());
            if said.is_some_and(|t| now.duration_since(t) < progress_gap(total)) {
                return;
            }
            *said = Some(now);
        }
        // A peer may advertise a smaller estimate than the extracted payload.
        let shown = total.map_or(done, |t| done.min(t));
        self.events.say("incoming", json!({"id": acc.key, "done": shown, "total": total, "peer": acc.addr(), "address": acc.addr()}));
    }

    pub fn receiving_for(&self) -> Option<Duration> {
        if self.active.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
            return None;
        }
        self.receiving_since.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed())
    }

    pub fn cancel(&self, key: &str) -> bool {
        if self.answer(key, false) {
            return true;
        }
        let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned();
        let acc = pending.or_else(|| self.active.lock().unwrap_or_else(|e| e.into_inner()).get(key).cloned());
        match acc {
            Some(a) => {
                a.cancelled.store(true, Ordering::Release);
                a.abort.notify_one();
                if !a.uploading.swap(true, Ordering::AcqRel) {
                    self.failed(&a, "cancelled");
                }
                true
            }
            None => false,
        }
    }

    // A mixed link offer was reported stored during /Ask. Its optional
    // sidecar still owns a radio slot but must not start a second UI job.
    fn finish_upload(&self, acc: &Accepted) -> bool {
        self.end_offer(acc);
        self.active.lock().unwrap_or_else(|e| e.into_inner()).remove(&acc.key);
        acc.lease.lock().unwrap_or_else(|e| e.into_inner()).take();
        !acc.links_stored.load(Ordering::Acquire) && !acc.terminal.swap(true, Ordering::AcqRel)
    }

    pub fn stored(&self, acc: &Accepted, names: &[Stored]) {
        self.finish_store(acc, names, None);
    }

    pub(crate) fn stored_upload(&self, acc: &Accepted, names: &[Stored], bytes: u64,
                                received: Duration, ack_sent: bool) {
        self.finish_store(acc, names, Some((bytes, received, ack_sent)));
    }

    fn finish_store(&self, acc: &Accepted, names: &[Stored], upload: Option<(u64, Duration, bool)>) {
        if !self.finish_upload(acc) { return; }
        let preserve = self.settings.lock().unwrap_or_else(|e| e.into_inner()).preserve_timestamps;
        let mut times = Map::new();
        if preserve {
            for s in names {
                if s.mtime.is_some() || s.ctime.is_some() || s.atime.is_some() {
                    let mut r = Map::new();
                    if let Some(v) = s.mtime { r.insert("mtime".into(), json!(v)); }
                    if let Some(v) = s.ctime { r.insert("ctime".into(), json!(v)); }
                    if let Some(v) = s.atime { r.insert("atime".into(), json!(v)); }
                    times.insert(s.name.clone(), Value::Object(r));
                }
            }
        }
        let folder = acc.folder.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| self.settings.lock().unwrap_or_else(|e| e.into_inner()).dest.clone());
        let list: Vec<&str> = names.iter().map(|s| s.name.as_str()).collect();
        let mut fields = json!({"id": acc.key, "folder": folder.to_string_lossy(), "names": list, "live": live_photos(names),
                                "peer": acc.addr(), "address": acc.addr()});
        if !times.is_empty() {
            fields["times"] = Value::Object(times);
        }
        // Keep timing tied to this request, even when another upload finishes
        // concurrently or the response could not be written after committing.
        if let Some((bytes, received, ack_sent)) = upload {
            fields["bytes"] = json!(bytes);
            fields["receive_ms"] = json!(received.as_millis());
            fields["ack_sent"] = json!(ack_sent);
        }
        self.events.say("stored", fields);
    }

    pub fn failed(&self, acc: &Accepted, reason: &str) {
        if !self.finish_upload(acc) { return; }
        self.events.say("lost", json!({"id": acc.key, "reason": reason, "peer": acc.addr(), "address": acc.addr()}));
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    pub(crate) fn incoming() -> (Arc<Incoming>, Arc<Mutex<Vec<u8>>>) {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let events = Arc::new(Events { writer: None, capture: Some(Mutex::new(Box::new(Shared(buf.clone())))),
            closed: Arc::new(AtomicBool::new(false)) });
        let settings = Arc::new(Mutex::new(SettingsData {
            name: "t".into(),
            model: "m".into(),
            dest: PathBuf::from("."),
            ask: false,
            port: 0,
            flags: 0,
            max_receive_percent: 30,
            interface_index: 0,
            preserve_timestamps: true,
            media_mode: crate::receiver::MediaMode::Compatible,
        }));
        (Incoming::new(events, settings), buf)
    }

    pub(crate) fn lost_reasons(buf: &Arc<Mutex<Vec<u8>>>) -> Vec<String> {
        String::from_utf8_lossy(&buf.lock().unwrap_or_else(|e| e.into_inner()))
            .lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["event"] == "lost")
            .map(|v| v["reason"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    #[test]
    fn stored_upload_keeps_timing_on_the_request_even_if_ack_failed() {
        let (inc, buf) = incoming();
        let (a, _) = inc.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), None);
        inc.answered(&a, "accepted");
        inc.upload_started(Some(a.clone()), Some(42), None).unwrap();
        inc.stored_upload(&a, &[], 42, Duration::from_millis(17), false);
        inc.failed(&a, "late error");
        let stored: Vec<Value> = String::from_utf8_lossy(&buf.lock().unwrap())
            .lines().filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|v| v["event"] == "stored").collect();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0]["id"], a.key.as_str());
        assert_eq!(stored[0]["bytes"], 42);
        assert_eq!(stored[0]["receive_ms"], 17);
        assert_eq!(stored[0]["ack_sent"], false);
        assert!(lost_reasons(&buf).is_empty());
    }

    #[test]
    fn incoming_has_priority_from_offer_until_last_transfer_ends() {
        let (inc, _) = incoming();
        let offer = || inc.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), None).0;
        assert!(!inc.busy());
        let first = offer();
        assert!(inc.busy());
        inc.answered(&first, "accepted");
        assert!(inc.busy() && inc.receiving_for().is_none());
        let second = offer();
        inc.answered(&second, "declined");
        assert!(inc.busy());
        inc.upload_started(Some(first.clone()), None, None).unwrap();
        assert!(inc.busy() && inc.receiving_for().is_some());
        inc.failed(&first, "cancelled");
        assert!(!inc.busy());
        let links = offer();
        inc.stored(&links, &[]);
        assert!(!inc.busy());
    }

    #[test]
    fn link_sidecar_does_not_reopen_a_completed_receive() {
        let (inc, buf) = incoming();
        let (acc, _) = inc.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), None);
        inc.stored(&acc, &[]);
        acc.links_stored.store(true, Ordering::Release);
        let len = buf.lock().unwrap().len();
        inc.upload_started(Some(acc.clone()), None, None).unwrap();
        inc.progress(&acc, 12);
        inc.stored(&acc, &[]);
        assert!(!inc.busy());
        assert_eq!(buf.lock().unwrap().len(), len);
    }

    #[test]
    fn cancel_in_preparation_rejects_late_upload_exactly_once() {
        let (inc, buf) = incoming();
        let (a, _) = inc.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), None);
        inc.answered(&a, "accepted");
        assert!(inc.cancel(&a.key));
        assert!(!inc.busy());
        assert!(inc.upload_started(Some(a.clone()), None, None).is_none());
        inc.ask_abandoned(&a);
        inc.failed(&a, "duplicate");
        assert_eq!(lost_reasons(&buf), ["cancelled"]);
    }

    #[test]
    fn upload_grace_is_two_minutes() {
        assert_eq!(UPLOAD_DUE, Duration::from_secs(120));
    }

    #[test]
    fn abandoned_ask_is_lost_once_and_not_after_upload() {
        let (inc, buf) = incoming();
        let (acc, _) = inc.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), None);
        inc.ask_abandoned(&acc);
        inc.ask_abandoned(&acc);
        assert_eq!(lost_reasons(&buf), vec!["connection lost before upload".to_string()]);
        // The overdue timer finds it handled.
        assert!(acc.uploading.load(Ordering::Acquire));

        let (inc, buf) = incoming();
        let (acc, _) = inc.open(Value::Null, Value::Null, &[], &[], false, false, None, String::new(), None);
        assert!(inc.upload_started(Some(acc.clone()), None, None).is_some());
        inc.ask_abandoned(&acc);
        assert!(lost_reasons(&buf).is_empty());
    }
}
