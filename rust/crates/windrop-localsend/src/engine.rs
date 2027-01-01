// SPDX-License-Identifier: GPL-2.0-only
//! Session ownership and receive-side state transitions. No session mutex
//! is held across a network await or while waiting for the user's answer.
use crate::{
    discovery::Peer,
    http::{self, Body, Query, Wire},
    tls::Identity,
    PROTOCOL_NAME, PROTOCOL_VERSION, REQ_PREFIX,
};
use windrop_transfer::{
    atomic::{AsyncAtomicTempFile, AtomicTempFile},
    names::sanitize_incoming_relative_path,
    paths::is_inside_folder,
    progress::{ProgressTracker, TransferCancellation},
    time::{FileTimestampSet, FileTimestamps},
};
use serde_json::{json, Value};
use sha2::Digest;
use std::{
    collections::{BTreeMap, HashMap},
    io,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    io::BufReader,
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, Notify},
    time::timeout,
};
use uuid::Uuid;

type Reply = (u16, Value);
fn status(code: u16) -> Reply {
    (code, Value::Null)
}
pub(crate) fn random_id() -> String {
    Uuid::new_v4().simple().to_string()
}

#[derive(Clone)]
pub struct Config {
    pub name: String,
    pub folder: PathBuf,
    pub discoverable: bool,
    pub preserve_timestamps: bool,
    pub take_all: bool,
}
impl Config {
    pub fn new(name: String, folder: PathBuf) -> Self {
        Self {
            name,
            folder,
            discoverable: true,
            preserve_timestamps: true,
            take_all: false,
        }
    }
}
struct RxFile {
    dirs: Vec<String>,
    name: String,
    size: u64,
    token: String,
    hash: Option<String>,
    times: FileTimestampSet,
    done: u64,
    saved: Option<String>,
    uploading: bool,
}
impl RxFile {
    fn try_begin_upload(&mut self) -> bool {
        !std::mem::replace(&mut self.uploading, true)
    }
    fn end_upload(&mut self) {
        self.uploading = false
    }
    fn display_name(&self) -> String {
        if self.dirs.is_empty() {
            self.name.clone()
        } else {
            format!("{}/{}", self.dirs.join("/"), self.name)
        }
    }
    fn target_folder(&self, root: &Path) -> io::Result<PathBuf> {
        if self.dirs.is_empty() {
            return Ok(root.to_path_buf());
        }
        let mut target = root.to_path_buf();
        for dir in &self.dirs {
            target.push(dir);
        }
        if !is_inside_folder(&target, root) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        std::fs::create_dir_all(&target)?;
        if !is_inside_folder(&target, root) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(target)
    }
    fn parse(f: &Value) -> Option<Self> {
        let time = |k: &str| {
            f["metadata"][k]
                .as_str()
                .and_then(FileTimestamps::parse_iso_utc)
        };
        let (dirs, name) =
            sanitize_incoming_relative_path(f["fileName"].as_str().unwrap_or("file"));
        Some(Self {
            dirs,
            name,
            size: if f["size"].is_null() {
                0
            } else {
                f["size"].as_i64()?.try_into().ok()?
            },
            token: random_id(),
            hash: f["sha256"].as_str().map(str::to_owned),
            times: FileTimestampSet {
                created_utc: time("created"),
                modified_utc: time("modified"),
                accessed_utc: time("accessed"),
            },
            done: 0,
            saved: None,
            uploading: false,
        })
    }
    fn save(&mut self, file: AtomicTempFile, preserve: bool) -> io::Result<()> {
        let path = file.commit(&self.name)?;
        if preserve && self.times.has_any() {
            FileTimestamps::apply_received(&path, self.times, false);
        }
        let leaf = path.file_name().unwrap().to_string_lossy().into_owned();
        self.saved = Some(if self.dirs.is_empty() {
            leaf
        } else {
            format!("{}/{leaf}", self.dirs.join("/"))
        });
        Ok(())
    }
}
struct Session {
    request: String,
    id: String,
    from: IpAddr,
    folder: PathBuf,
    files: BTreeMap<String, RxFile>,
    decision: Option<oneshot::Sender<bool>>,
    cancel: TransferCancellation,
    last: Instant,
    tracker: ProgressTracker,
    done: u64,
    preserve: bool,
}
impl Session {
    fn matches(&self, q: &Query, ip: IpAddr) -> bool {
        self.from == ip && q.get("sessionId") == Some(&self.id)
    }
    fn stored(&self) -> Value {
        let mut names = vec![];
        let mut times = json!({});
        for file in self.files.values() {
            if let Some(name) = &file.saved {
                names.push(name);
                if self.preserve && file.times.has_any() {
                    times[name] = Value::Object(file.times.to_json())
                }
            }
        }
        let mut event = json!({"event":"stored","id":self.request,"folder":self.folder,"names":names,"protocol":PROTOCOL_NAME});
        if times.as_object().is_some_and(|t| !t.is_empty()) {
            event["times"] = times
        }
        event
    }
    fn progress(&mut self, engine: &Engine, force: bool) {
        let update = self.tracker.update(self.done);
        if let Some(p) = update.or_else(|| force.then(|| self.tracker.snapshot())) {
            engine.emit(json!({"event":"incoming","id":self.request,"done":p.done,"total":p.total}))
        }
    }
}
pub struct Engine {
    pub(crate) identity: Identity,
    pub(crate) port: u16,
    pub(crate) config: Mutex<Config>,
    pub(crate) peers: Mutex<HashMap<String, Arc<Peer>>>,
    pub(crate) sends: Mutex<HashMap<String, TransferCancellation>>,
    pub(crate) looking: AtomicBool,
    pub(crate) announce: Notify,
    pub(crate) stop: TransferCancellation,
    events: mpsc::UnboundedSender<Value>,
    session: Mutex<Option<Session>>,
}
impl Engine {
    pub fn new(
        config: Config,
        identity: Identity,
        port: u16,
    ) -> (Arc<Self>, mpsc::UnboundedReceiver<Value>) {
        let (events, rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                identity,
                port,
                events,
                config: Mutex::new(config),
                peers: Mutex::default(),
                sends: Mutex::default(),
                session: Mutex::default(),
                looking: AtomicBool::new(false),
                announce: Notify::new(),
                stop: TransferCancellation::new(),
            }),
            rx,
        )
    }
    pub fn configure(&self, config: Config) {
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
        self.announce.notify_one()
    }
    pub(crate) fn emit(&self, event: Value) {
        let _ = self.events.send(event);
    }
    pub fn info(&self, port: bool) -> Value {
        let mut info = json!({
            "alias": self.config.lock().unwrap_or_else(|e| e.into_inner()).name,
            "version": PROTOCOL_VERSION,
            "deviceModel": "Windows",
            "deviceType": "desktop",
            "fingerprint": self.identity.fingerprint,
            "download": false,
        });
        if port {
            info["port"] = json!(self.port);
            info["protocol"] = json!("https")
        }
        info
    }
    fn lose(&self, slot: &mut Option<Session>, reason: &str) {
        if let Some(s) = slot.take() {
            s.cancel.cancel();
            self.emit(json!({"event":"lost","id":s.request,"reason":reason}))
        }
    }
    pub fn cancel(&self, id: &str) {
        if let Some(token) = self.sends.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
            token.cancel()
        }
        let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|s| s.request == id) {
            self.lose(&mut slot, "cancelled")
        }
    }
    pub fn answer(&self, id: &str, accept: bool) {
        let tx = self
            .session
            .lock()
            .unwrap()
            .as_mut()
            .filter(|s| s.request == id)
            .and_then(|s| s.decision.take());
        if let Some(tx) = tx {
            let _ = tx.send(accept);
        } else if !accept {
            self.cancel(id)
        }
    }
    pub fn shutdown(&self) {
        self.stop.cancel();
        self.lose(&mut self.session.lock().unwrap_or_else(|e| e.into_inner()), "cancelled");
        for p in self.peers.lock().unwrap_or_else(|e| e.into_inner()).drain().map(|(_, p)| p) {
            self.emit(json!({"event":"peer_gone","id":p.id}))
        }
    }
    fn expire(&self, now: Instant) {
        self.peers.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, p| {
            if now.saturating_duration_since(p.seen) < Duration::from_secs(75) {
                true
            } else {
                self.emit(json!({"event":"peer_gone","id":p.id}));
                false
            }
        });
        let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if slot
            .as_ref()
            .is_some_and(|s| now.saturating_duration_since(s.last) >= Duration::from_secs(120))
        {
            self.lose(&mut slot, "timed out")
        }
    }
    /// Run until shutdown, then drop outstanding connections and their staging files.
    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        self.run_server(Some(listener)).await;
    }

    // Discovery still runs when another app owns the TCP port (#934).
    pub(crate) async fn run_server(self: Arc<Self>, listener: Option<TcpListener>) {
        self.run_with_clock(listener, Instant::now).await;
    }

    pub(crate) async fn run_with_clock(self: Arc<Self>, listener: Option<TcpListener>, now: impl Fn() -> Instant) {
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                _ = self.stop.cancelled() => break,
                _ = tick.tick() => self.expire(now()),
                Some(_) = tasks.join_next() => {},
                result = async {
                    match &listener {
                        Some(tcp) => tcp.accept().await,
                        None => std::future::pending().await,
                    }
                }, if tasks.len() < 128 => {
                    if let Ok((tcp, addr)) = result {
                        let engine = self.clone();
                        tasks.spawn(async move {
                            let _ = engine.handle(tcp, addr.ip().to_canonical()).await;
                        });
                    }
                }
            }
        }
        tasks.shutdown().await;
    }
    async fn handle(&self, tcp: TcpStream, ip: IpAddr) -> io::Result<()> {
        tcp.set_nodelay(true)?;
        let mut w: Wire = timeout(Duration::from_secs(10), async {
            let mut first = [0];
            tcp.peek(&mut first).await?;
            let stream: Box<dyn http::Stream> = if first[0] == 0x16 {
                Box::new(self.identity.server.accept(tcp).await?)
            } else {
                Box::new(tcp)
            };
            Ok::<_, io::Error>(BufReader::new(stream))
        })
        .await??;
        let (head, mut body) = timeout(Duration::from_secs(15), Body::head(&mut w)).await??;
        let mut fields = head.split_ascii_whitespace();
        let method = fields.next().unwrap_or_default();
        let (path, q) = http::target(fields.next().unwrap_or_default())?;
        let (code, data) = match (method, path) {
            ("GET", "info") => (200, self.info(false)),
            ("POST", "prepare-upload" | "register") => {
                // About 250 bytes per file: room for folders with tens of thousands of files (#657).
                let limit = if path == "register" { 65536 } else { 16 << 20 };
                match timeout(Duration::from_secs(30), body.collect(&mut w, limit))
                    .await?
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                    .filter(Value::is_object)
                {
                    None => status(400),
                    Some(v) if path == "register" => {
                        self.remember(&v, ip);
                        (200, self.info(false))
                    }
                    Some(v) => self.prepare(v, ip).await,
                }
            }
            ("POST", "upload") => self.upload(&q, ip, &mut body, &mut w).await,
            ("POST", "cancel") => {
                let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref().is_some_and(|s| s.matches(&q, ip)) {
                    self.lose(&mut slot, "cancelled")
                }
                status(200)
            }
            _ => status(404),
        };
        http::reply(&mut w, code, data).await
    }
    async fn prepare(&self, v: Value, ip: IpAddr) -> Reply {
        let Some(entries) = v["files"].as_object() else {
            return status(400);
        };
        let config = self.config.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if !config.discoverable {
            return status(403);
        }
        if self.session.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
            return status(409);
        }
        let mut files = BTreeMap::new();
        let mut list = vec![];
        let mut total = 0u64;
        for (key, f) in entries {
            let id = f["id"].as_str().unwrap_or(key);
            if !f.is_object() || id.is_empty() || files.contains_key(id) {
                continue;
            }
            let Some(file) = RxFile::parse(f) else {
                continue;
            };
            let Some(sum) = total.checked_add(file.size) else {
                return status(400);
            };
            total = sum;
            list.push(json!({"name":file.display_name(),"type":f["fileType"].as_str().unwrap_or("application/octet-stream")}));
            files.insert(id.to_owned(), file);
        }
        if files.is_empty() {
            return status(400);
        }
        let peer = self.register(&v["info"], ip);
        let sender = peer.as_ref().map_or_else(
            || v["info"]["alias"].as_str().unwrap_or("LocalSend"),
            |p| &p.name,
        );
        let request = format!("{REQ_PREFIX}{}", random_id());
        let (tx, rx) = oneshot::channel();
        let session = Session {
            request: request.clone(),
            id: random_id(),
            from: ip,
            folder: config.folder,
            files,
            decision: Some(tx),
            cancel: self.stop.child(),
            last: Instant::now(),
            tracker: ProgressTracker::new(total),
            done: 0,
            preserve: config.preserve_timestamps,
        };
        {
            let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                return status(409);
            }
            *slot = Some(session);
            self.emit(json!({
                "event": "asked",
                "id": request,
                "sender": sender,
                "model": peer.as_ref().map_or("LocalSend", |p| &p.model),
                "files": list,
                "waits": true,
                "contact": false,
                "protocol": PROTOCOL_NAME,
                "peer": peer.as_ref().map(|p| &p.id),
            }));
        }
        if config.take_all {
            self.answer(&request, true)
        }
        let accepted = matches!(timeout(Duration::from_secs(60), rx).await, Ok(Ok(true)));
        let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = slot.as_mut().filter(|s| s.request == request) else {
            return status(403);
        };
        if !accepted {
            self.lose(&mut slot, "declined");
            return status(403);
        }
        let mut setup = || -> io::Result<Reply> {
            std::fs::create_dir_all(&s.folder)?;
            s.last = Instant::now();
            s.progress(self, true);
            if total == 0 {
                let empty_hash = hex::encode(sha2::Sha256::digest([]));
                if s.files.values().any(|file| {
                    file.hash
                        .as_ref()
                        .is_some_and(|h| !h.eq_ignore_ascii_case(&empty_hash))
                }) {
                    return Ok(status(422));
                }
                for file in s.files.values_mut() {
                    let target = file.target_folder(&s.folder)?;
                    file.save(AtomicTempFile::new(&target, 0, false)?, s.preserve)?;
                }
                self.emit(s.stored());
                return Ok(status(204));
            }
            let mut tokens = json!({});
            for (id, file) in &s.files {
                tokens[id] = json!(file.token)
            }
            Ok((200, json!({"sessionId":s.id,"files":tokens})))
        };
        match setup() {
            Ok(r) => {
                if r.0 == 422 {
                    self.lose(&mut slot, "SHA-256 mismatch");
                } else if r.0 == 204 {
                    slot.take();
                }
                r
            }
            Err(e) => {
                self.lose(&mut slot, &e.to_string());
                status(500)
            }
        }
    }
    async fn upload(&self, q: &Query, ip: IpAddr, body: &mut Body, w: &mut Wire) -> Reply {
        let (Some(fid), Some(token), Some(sid)) =
            (q.get("fileId"), q.get("token"), q.get("sessionId"))
        else {
            return status(400);
        };
        let (folder, dirs, size, hash, cancel) = {
            let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
            let Some(s) = slot.as_mut().filter(|s| s.matches(q, ip)) else {
                return status(403);
            };
            let Some(file) = s
                .files
                .get_mut(fid)
                .filter(|f| f.saved.is_none() && f.token == *token)
            else {
                return status(403);
            };
            if s.decision.is_some() || !file.try_begin_upload() {
                return status(409);
            }
            (
                s.folder.clone(),
                file.dirs.clone(),
                file.size,
                file.hash.clone(),
                s.cancel.clone(),
            )
        };
        let receive = async {
            let target = if dirs.is_empty() {
                folder.clone()
            } else {
                let root = folder.clone();
                tokio::task::spawn_blocking(move || -> io::Result<PathBuf> {
                    let mut target = root.clone();
                    for dir in &dirs {
                        target.push(dir);
                    }
                    if !is_inside_folder(&target, &root) {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    std::fs::create_dir_all(&target)?;
                    if !is_inside_folder(&target, &root) {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    Ok(target)
                })
                .await
                .map_err(io::Error::other)??
            };
            let mut temp = AsyncAtomicTempFile::new(&target, size, hash.is_some()).await?;
            let mut buf = vec![0; windrop_transfer::tuning::size("localsend","receiveCopy")];
            loop {
                let n = body.read(w, &mut buf).await?;
                if n == 0 {
                    break;
                }
                temp.write_all(&buf[..n]).await?;
                let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
                let s = slot
                    .as_mut()
                    .filter(|s| &s.id == sid)
                    .ok_or(io::ErrorKind::Interrupted)?;
                s.last = Instant::now();
                s.done += n as u64;
                s.files.get_mut(fid).unwrap().done += n as u64;
                s.progress(self, false);
            }
            if temp.bytes_written() != size {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "short upload"));
            }
            temp.finish().await
        };
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return status(500),
            result = receive => result,
        };
        let mut slot = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = slot.as_mut().filter(|s| &s.id == sid) else {
            return status(500);
        };
        let file = s.files.get_mut(fid).unwrap();
        file.end_upload();
        let saved = result.and_then(|temp| {
            if let Some(expected) = hash {
                if !expected.eq_ignore_ascii_case(&temp.sha256().unwrap()) {
                    return Ok(false);
                }
            }
            file.save(temp, s.preserve)?;
            Ok(true)
        });
        match saved {
            Err(e) => {
                self.lose(&mut slot, &e.to_string());
                status(500)
            }
            Ok(false) => {
                s.done -= file.done;
                file.done = 0;
                status(422)
            }
            Ok(true) => {
                s.progress(self, true);
                if s.files.values().all(|f| f.saved.is_some()) {
                    self.emit(s.stored());
                    slot.take();
                }
                status(200)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selftest::temp;
    use std::{fs, net::Ipv4Addr};

    #[tokio::test]
    async fn save_failure_releases_session_and_skips_directories() {
        let d = temp().unwrap();
        let root = d.path();
        let blocker = root.join("existing.txt");
        fs::write(&blocker, "keep").unwrap();
        fs::create_dir(root.join("report.txt")).unwrap();
        fs::create_dir(root.join("report (1).txt")).unwrap();
        let mut cfg = Config::new("receiver".into(), blocker.join("downloads"));
        cfg.take_all = true;
        let (engine, mut events) = Engine::new(cfg.clone(), Identity::load(None).unwrap(), 0);
        let request = json!({"files":{"fixture":{"fileName":"report.txt","size":0}}});
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(engine.prepare(request.clone(), ip).await.0, 500);
        assert_eq!(events.try_recv().unwrap()["event"], "asked");
        assert_eq!(events.try_recv().unwrap()["event"], "lost");
        assert!(events.try_recv().is_err());
        cfg.folder = root.into();
        engine.configure(cfg);
        assert_eq!(engine.prepare(request, ip).await.0, 204);
        assert_eq!(fs::metadata(root.join("report (2).txt")).unwrap().len(), 0);
        assert_eq!(fs::read(blocker).unwrap(), b"keep");
    }
    #[tokio::test]
    async fn decision_exclusion_decline_and_expiry() {
        let dir = temp().unwrap();
        let mut cfg = Config::new("receiver".into(), dir.path().into());
        cfg.discoverable = false;
        let (engine, mut events) = Engine::new(cfg.clone(), Identity::load(None).unwrap(), 0);
        let req = json!({"files":{"x":{"size":5}}});
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(engine.prepare(req.clone(), ip).await.0, 403);
        cfg.discoverable = true;
        engine.configure(cfg.clone());
        let other = engine.clone();
        let data = req.clone();
        let task = tokio::spawn(async move { other.prepare(data, ip).await });
        let asked = events.recv().await.unwrap();
        assert_eq!(asked["event"], "asked");
        assert_eq!(engine.prepare(req.clone(), ip).await.0, 409);
        engine.answer(asked["id"].as_str().unwrap(), false);
        assert_eq!(task.await.unwrap().0, 403);
        assert_eq!(events.recv().await.unwrap()["reason"], "declined");
        cfg.take_all = true;
        engine.configure(cfg);
        assert_eq!(engine.prepare(req, ip).await.0, 200);
        engine.expire(Instant::now() + Duration::from_secs(121));
        assert!(engine.session.lock().unwrap_or_else(|e| e.into_inner()).is_none());
        engine.remember(&json!({"fingerprint":"other"}), ip);
        engine.expire(Instant::now() + Duration::from_secs(76));
        assert!(engine.peers.lock().unwrap_or_else(|e| e.into_inner()).is_empty());
        let mut found = vec![];
        while let Ok(e) = events.try_recv() {
            found.push(e["event"].clone())
        }
        assert_eq!(found, ["asked", "incoming", "lost", "peer", "peer_gone"]);
    }

    #[tokio::test]
    async fn accepts_every_file_of_a_large_folder() {
        let d = temp().unwrap();
        let mut cfg = Config::new("receiver".into(), d.path().into());
        cfg.take_all = true;
        let (engine, mut events) = Engine::new(cfg, Identity::load(None).unwrap(), 0);
        let files: serde_json::Map<String, Value> = (0..13_000)
            .map(|i| (format!("id{i}"), json!({"fileName": format!("album/{i}.webp"), "size": 1})))
            .collect();
        let (code, reply) = engine
            .prepare(json!({"files": files}), IpAddr::V4(Ipv4Addr::LOCALHOST))
            .await;
        assert_eq!(code, 200);
        assert_eq!(reply["files"].as_object().unwrap().len(), 13_000);
        assert_eq!(events.try_recv().unwrap()["files"].as_array().unwrap().len(), 13_000);
    }

    #[tokio::test]
    async fn folder_transfer_preserves_hierarchy_and_blocks_traversal() {
        let d = temp().unwrap();
        let root = d.path();
        let mut cfg = Config::new("receiver".into(), root.into());
        cfg.take_all = true;
        let (engine, mut events) = Engine::new(cfg, Identity::load(None).unwrap(), 0);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        // Zero-byte batch with nested folders, hidden files, same-name files in different dirs,
        // same-name collision inside one dir, and path-traversal attempts.
        let req = json!({
            "files": {
                "f1": {"fileName": "相册/2024/00000001.webp", "size": 0},
                "f2": {"fileName": "相册/2025/00000001.webp", "size": 0},
                "f3": {"fileName": "相册/2024/.ehviewer", "size": 0},
                "f4": {"fileName": "相册/2024/00000001.webp", "size": 0},
                "f5": {"fileName": "../../escape.txt", "size": 0},
                "f6": {"fileName": r"C:\Windows\note.txt", "size": 0}
            }
        });
        assert_eq!(engine.prepare(req, ip).await.0, 204);
        assert!(root.join("相册").join("2024").join("00000001.webp").is_file());
        assert!(root.join("相册").join("2024").join("00000001 (1).webp").is_file());
        assert!(root.join("相册").join("2025").join("00000001.webp").is_file());
        assert!(root.join("相册").join("2024").join(".ehviewer").is_file());
        assert!(root.join("escape.txt").is_file());
        assert!(root.join("Windows").join("note.txt").is_file());

        let mut stored = None;
        while let Ok(ev) = events.try_recv() {
            if ev["event"] == "stored" {
                stored = Some(ev);
            }
        }
        let stored = stored.expect("stored event");
        let names: Vec<&str> = stored["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(names.contains(&"相册/2024/00000001.webp"));
        assert!(names.contains(&"相册/2024/00000001 (1).webp"));
        assert!(names.contains(&"相册/2025/00000001.webp"));
        assert!(names.contains(&"相册/2024/.ehviewer"));
        assert!(names.contains(&"escape.txt"));
        assert!(names.contains(&"Windows/note.txt"));
    }

    #[tokio::test]
    async fn long_sibling_albums_do_not_mix_pages_or_metadata() {
        let d = temp().unwrap();
        let root = d.path();
        let mut cfg = Config::new("receiver".into(), root.into());
        cfg.take_all = true;
        let (engine, mut events) = Engine::new(cfg, Identity::load(None).unwrap(), 0);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let base = "a".repeat(170);
        let req = json!({
            "files": {
                "1": {"fileName": format!("download/{base}1/page.webp"), "size": 0},
                "2": {"fileName": format!("download/{base}2/page.webp"), "size": 0},
                "3": {"fileName": format!("download/{base}1/.ehviewer"), "size": 0}
            }
        });
        assert_eq!(engine.prepare(req, ip).await.0, 204);
        let mut stored = None;
        while let Ok(ev) = events.try_recv() {
            if ev["event"] == "stored" {
                stored = Some(ev);
            }
        }
        let stored = stored.expect("stored event");
        let names = stored["names"].as_array().unwrap();
        assert_eq!(names.len(), 3);
        let mut pages = std::collections::BTreeSet::new();
        for value in names {
            let name = value.as_str().unwrap();
            assert!(root.join(name).is_file());
            assert_eq!(name.split('/').count(), 3);
            if let Some(album) = name.strip_suffix("/page.webp") {
                pages.insert(album);
            }
        }
        assert_eq!(pages.len(), 2);
        assert!(pages.iter().any(|album| root.join(album).join(".ehviewer").is_file()));
        assert!(!root.join("download/page.webp").exists());
    }

    #[tokio::test]
    async fn folder_transfer_uploads_non_empty_file_into_nested_subdir() {
        let d = temp().unwrap();
        let root = d.path();
        let mut cfg = Config::new("receiver".into(), root.into());
        cfg.take_all = true;
        let (engine, mut events) = Engine::new(cfg, Identity::load(None).unwrap(), 0);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        let payload = b"hello nested localsend";
        let (code, reply) = engine
            .prepare(
                json!({"files": {"f1": {"fileName": "docs/sub/readme.txt", "size": payload.len()}}}),
                ip,
            )
            .await;
        assert_eq!(code, 200);
        let sid = reply["sessionId"].as_str().unwrap().to_owned();
        let token = reply["files"]["f1"].as_str().unwrap().to_owned();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_engine = engine.clone();
        let srv = tokio::spawn(async move { server_engine.serve(listener).await });

        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "POST /api/localsend/v2/upload?sessionId={sid}&fileId=f1&token={token} HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        stream.write_all(req.as_bytes()).await.unwrap();
        stream.write_all(payload).await.unwrap();
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).await.unwrap();
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(resp_str.starts_with("HTTP/1.1 200"), "unexpected response: {resp_str}");

        let saved = root.join("docs").join("sub").join("readme.txt");
        assert_eq!(fs::read(&saved).unwrap(), payload);

        let mut stored = None;
        while let Ok(ev) = events.try_recv() {
            if ev["event"] == "stored" {
                stored = Some(ev);
            }
        }
        let stored = stored.expect("stored event");
        assert_eq!(stored["names"], json!(["docs/sub/readme.txt"]));

        engine.shutdown();
        let _ = srv.await;
    }
}
