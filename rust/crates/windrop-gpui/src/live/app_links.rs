// SPDX-License-Identifier: GPL-2.0-only
//! Desktop-only app connections. No global MCP grant or path supplied by the caller.
use super::{Desktop, Snapshot, transfers::Transfers};
use windrop_api::{LIMIT, Request, Target, VERSION, identity};
use windrop_core::{
    linked_devices::{available, discoverable},
    media_and_folders::SendRules,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{mpsc, oneshot, watch},
    task::{JoinHandle, JoinSet},
    time::timeout,
};

#[derive(Clone, Default)]
pub struct View {
    pub enabled: bool,
    pub apps: Vec<(String, Option<bool>)>,
    pub failed: bool,
}
impl View {
    fn allowed(&self, path: &str) -> bool {
        self.enabled
            && self
                .apps
                .iter()
                .any(|(p, on)| p == path && *on == Some(true))
    }
    fn load(file: &Path) -> Self {
        let mut v = Self::default();
        if std::fs::metadata(file).is_ok_and(|m| m.len() <= 131072) {
            if let Ok(data) = std::fs::read(file) {
                if let Ok((enabled, apps)) =
                    serde_json::from_slice::<(bool, Vec<(String, Option<bool>)>)>(&data)
                {
                    v.enabled = enabled;
                    v.apps = apps
                        .into_iter()
                        .filter(|(p, on)| on.is_some() && windrop_api::local_path(p))
                        .take(32)
                        .collect();
                }
            }
        }
        v
    }
    fn save(&self, file: &Path) -> io::Result<()> {
        use std::io::Write;
        let granted: Vec<_> = self.apps.iter().filter(|(_, on)| on.is_some()).collect();
        let mut tmp =
            tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
        tmp.write_all(&serde_json::to_vec(&(self.enabled, granted))?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(file)?;
        Ok(())
    }
    fn remember(&mut self, path: &str) {
        if self.apps.len() < 32 && !self.apps.iter().any(|(p, _)| p == path) {
            self.apps.push((path.into(), None));
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_survive_restart_but_not_pending_requests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("links.json");
        let app = r"C:\Tools\Downloads.exe";
        let other = r"C:\Other\Downloads.exe";
        let mut v = View::load(&file);
        assert!(!v.enabled);
        v.enabled = true;
        v.remember(app);
        v.remember(app);
        v.remember(other);
        assert_eq!(v.apps.len(), 2);
        assert!(!v.allowed(app));
        v.apps[0].1 = Some(true);
        v.save(&file).unwrap();
        let mut loaded = View::load(&file);
        assert_eq!(loaded.apps.len(), 1);
        assert!(loaded.allowed(app));
        assert!(!loaded.allowed(other));
        loaded.enabled = false;
        assert!(!loaded.allowed(app));
        loaded.save(&file).unwrap();
        assert!(!View::load(&file).allowed(app));
        std::fs::write(&file, b"{").unwrap();
        assert!(!View::load(&file).enabled);
    }

    #[test]
    fn watch_only_advances_on_changes_and_terminal_is_final() {
        let mut job = Job::new("task".into(), "app".into(), "device".into());
        let (tx, mut rx) = oneshot::channel();
        job.waiters.push(tx);
        job.update("sending", 0.5, 100, false);
        assert_eq!(rx.try_recv().unwrap().unwrap()["seq"], 1);
        job.update("sending", 0.5, 100, false);
        job.update("partial", 0.5, 100, true);
        job.update("sent", 1.0, 200, true);
        assert_eq!(job.state["seq"], 2);
        assert_eq!(job.state["state"], "partial");
        assert_eq!(job.state["terminal"], true);
    }
}

type Reply = Result<Value, &'static str>;
pub(super) struct Call {
    path: String,
    req: Request,
    tx: oneshot::Sender<Reply>,
}
fn pipe(first: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .create(identity::endpoint()?)
}
async fn exchange(
    p: &mut NamedPipeServer,
    tx: mpsc::Sender<Call>,
    allowed: watch::Receiver<View>,
) -> io::Result<()> {
    let path = identity::peer(p.as_raw_handle(), true)?
        .to_str()
        .ok_or(io::ErrorKind::InvalidData)?
        .to_owned();
    if !windrop_api::local_path(&path) || path.len() > 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let len = p.read_u32_le().await?;
    if u64::from(len) > LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut data = vec![0; len as usize];
    p.read_exact(&mut data).await?;
    let req: Request = serde_json::from_slice(&data)?;
    let ask = async {
        if !req.valid() {
            return Err("invalid_arguments");
        }
        // No filesystem checks for an unlinked app. The actor checks again at dispatch.
        let req = if !allowed.borrow().allowed(&path) {
            if !matches!(req, Request::Status {}) {
                let (reply, rx) = oneshot::channel();
                tx.send(Call {
                    path,
                    req: Request::Status {},
                    tx: reply,
                })
                .await
                .map_err(|_| "offline")?;
                let _ = rx.await;
                return Err("not_linked");
            }
            req
        } else {
            req
        };
        match &req {
            Request::SendFiles { paths, .. } => {
                let files = paths.clone();
                let valid = tokio::task::spawn_blocking(move || SendRules::check(&files).is_none())
                    .await
                    .unwrap_or(false);
                if !valid {
                    return Err("invalid_files");
                }
            }
            Request::SendLink { url, .. }
                if !windrop_core::history::TransferHistory::is_web_url(url) =>
            {
                return Err("invalid_url");
            }
            _ => (),
        }
        let (reply, rx) = oneshot::channel();
        tx.send(Call {
            path,
            req,
            tx: reply,
        })
        .await
        .map_err(|_| "offline")?;
        rx.await.map_err(|_| "offline")?
    };
    let result = tokio::select! {
        biased;
        _=p.read_u8()=>return Ok(()),
        r=ask=>r,
    };
    let mut bytes = serde_json::to_vec(&match result {
        Ok(v) => json!({"ok":true,"data":v}),
        Err(e) => json!({"ok":false,"error":e}),
    })?;
    if bytes.len() as u64 > LIMIT {
        bytes = br#"{"ok":false,"error":"too_large"}"#.to_vec();
    }
    p.write_u32_le(bytes.len() as u32).await?;
    p.write_all(&bytes).await?;
    let _ = p.read_u8().await;
    Ok(())
}
async fn serve(
    mut listener: NamedPipeServer,
    tx: mpsc::Sender<Call>,
    allowed: watch::Receiver<View>,
) -> io::Result<()> {
    let mut workers = JoinSet::new();
    loop {
        while workers.try_join_next().is_some() {}
        if workers.len() >= 16 {
            workers.join_next().await;
        }
        if let Err(e) = listener.connect().await {
            // A client may already have closed before ConnectNamedPipe ran.
            if matches!(e.raw_os_error(), Some(109 | 232 | 233)) {
                listener = pipe(false)?;
                continue;
            }
            return Err(e);
        }
        let mut p = std::mem::replace(&mut listener, pipe(false)?);
        let (tx, allowed) = (tx.clone(), allowed.clone());
        workers.spawn(async move {
            let _ = timeout(Duration::from_secs(15), exchange(&mut p, tx, allowed)).await;
        });
    }
}

struct Job {
    id: String,
    owner: String,
    device: String,
    state: Value,
    done: bool,
    waiters: Vec<oneshot::Sender<Reply>>,
}
impl Job {
    fn new(id: String, owner: String, device: String) -> Self {
        Self {
            state: json!({"id":id,"state":"asking","progress":0,"bytes":0,"seq":0,"terminal":false}),
            id,
            owner,
            device,
            done: false,
            waiters: vec![],
        }
    }
    fn update(&mut self, state: &str, progress: f64, bytes: u64, done: bool) {
        if self.done
            || (self.state["state"] == state
                && self.state["progress"].as_f64() == Some(progress)
                && self.state["bytes"] == bytes
                && !done)
        {
            return;
        }
        self.done = done;
        self.state = json!({"id":self.id,"state":state,"progress":progress,"bytes":bytes,
            "seq":self.state["seq"].as_u64().unwrap_or(0)+1,"terminal":done});
        self.notify();
    }
    fn notify(&mut self) {
        for tx in self.waiters.drain(..) {
            let _ = tx.send(Ok(self.state.clone()));
        }
    }
}

pub(super) struct Server {
    file: PathBuf,
    tx: mpsc::Sender<Call>,
    rx: mpsc::Receiver<Call>,
    allowed: watch::Sender<View>,
    task: Option<JoinHandle<io::Result<()>>>,
    jobs: VecDeque<Job>,
    discovery: Option<Instant>,
    tick: Instant,
}
impl Drop for Server {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}
impl Server {
    pub fn new(d: &Desktop, view: &mut View) -> Self {
        let file = d.core.paths().settings.with_file_name("app-links-v1.json");
        *view = View::load(&file);
        let (tx, rx) = mpsc::channel(16);
        let mut server = Self {
            file,
            tx,
            rx,
            allowed: watch::channel(view.clone()).0,
            task: None,
            jobs: VecDeque::new(),
            discovery: None,
            tick: Instant::now(),
        };
        server.start(view);
        server
    }
    fn start(&mut self, v: &mut View) {
        if !v.enabled || self.task.is_some() {
            return;
        }
        if let Some(listener) = (!windrop_win_platform::uac::is_elevated())
            .then(|| pipe(true).ok())
            .flatten()
        {
            self.task = Some(tokio::spawn(serve(
                listener,
                self.tx.clone(),
                self.allowed.subscribe(),
            )));
        } else {
            v.enabled = false;
            v.failed = true;
        }
    }
    pub fn change(&mut self, v: &mut View, app: Option<String>, on: bool) {
        v.failed = false;
        if let Some(app) = app {
            let Some(row) = v.apps.iter_mut().find(|(p, _)| p == &app) else {
                return;
            };
            row.1 = Some(on);
        } else {
            v.enabled = on;
        }
        if !v.enabled {
            if let Some(t) = self.task.take() {
                t.abort();
            }
            self.discovery = None;
        }
        self.start(v);
        if v.save(&self.file).is_err() {
            // Fail closed. Do not silently persist a grant when revocation failed.
            v.failed = true;
            v.enabled = false;
            if let Some(t) = self.task.take() {
                t.abort();
            }
            let _ = std::fs::remove_file(&self.file);
        }
        self.allowed.send_replace(v.clone());
        self.jobs.retain(|j| v.allowed(&j.owner));
    }
    pub async fn next(&mut self) -> Option<Call> {
        self.rx.recv().await
    }
    pub fn check_listener(&mut self, v: &mut View) -> bool {
        if !self.task.as_ref().is_some_and(|t| t.is_finished()) {
            return false;
        }
        self.task = None;
        self.start(v);
        if !v.enabled {
            self.allowed.send_replace(v.clone());
            self.jobs.clear();
            self.discovery = None;
        }
        true
    }
    pub fn browsing(&self) -> bool {
        self.discovery
            .is_some_and(|t| t.elapsed() < Duration::from_secs(12))
    }
    pub fn refresh(&mut self, tr: &mut Transfers) {
        let terminal = tr.completed_send.take();
        let heartbeat = self.tick.elapsed() >= Duration::from_secs(4);
        if heartbeat {
            self.tick = Instant::now();
        }
        for job in self.jobs.iter_mut().filter(|j| !j.done) {
            if let Some((_, state, bytes, progress)) =
                terminal.as_ref().filter(|(id, ..)| id == &job.id)
            {
                job.update(
                    state,
                    if state == "sent" { 1.0 } else { *progress },
                    *bytes,
                    true,
                );
            } else if let Some((pct, bytes)) = tr.job_progress(&job.id) {
                if bytes > 0 || pct > 0.0 {
                    job.update("sending", pct, bytes, false);
                }
            } else {
                job.update(
                    "interrupted",
                    job.state["progress"].as_f64().unwrap_or_default(),
                    job.state["bytes"].as_u64().unwrap_or_default(),
                    true,
                );
            }
            if heartbeat {
                job.notify();
            }
        }
    }
    pub fn handle(
        &mut self,
        call: Call,
        d: &Desktop,
        s: &mut Snapshot,
        tr: &mut Transfers,
        racing: bool,
    ) -> bool {
        let Call { path, req, tx } = call;
        if tx.is_closed() {
            return false;
        }
        let view = &mut s.app_links;
        if !view.enabled {
            let _ = tx.send(Err("disabled"));
            return false;
        }
        view.remember(&path);
        let linked = view.allowed(&path);
        if matches!(req, Request::Status {}) {
            let _ = tx.send(Ok(
                json!({"api":VERSION,"version":windrop_core::APP_VERSION,"linked":linked}),
            ));
            return false;
        }
        if !linked {
            let _ = tx.send(Err("not_linked"));
            return false;
        }
        let browse = matches!(req, Request::Devices {});
        if let Request::Watch { id, after } = &req {
            if let Some(j) = self
                .jobs
                .iter_mut()
                .find(|j| j.owner == path && j.id == *id)
            {
                if !j.done && j.state["seq"] == *after {
                    j.waiters.retain(|w| !w.is_closed());
                    if j.waiters.len() < 4 {
                        j.waiters.push(tx);
                    } else {
                        let _ = tx.send(Err("busy"));
                    }
                    return false;
                }
            }
        }
        let _ = tx.send(self.route(&path, req, d, s, tr, racing));
        browse
    }
    fn route(
        &mut self,
        path: &str,
        req: Request,
        d: &Desktop,
        s: &Snapshot,
        tr: &mut Transfers,
        racing: bool,
    ) -> Reply {
        match req {
            Request::Status {} => Err("invalid_arguments"),
            Request::Devices {} => {
                self.discovery = Some(Instant::now());
                let devices = s
                    .devices
                    .iter()
                    .filter(|p| discoverable(p))
                    .take(80)
                    .map(|p| {
                        json!({"name":p["name"],"kind":p["deviceKind"],"available":available(p),
                        "target":Target::capture(p,s.links.revision)})
                    })
                    .collect::<Vec<_>>();
                Ok(json!({"devices":devices}))
            }
            Request::Transfer { id } | Request::Watch { id, .. } => self
                .jobs
                .iter()
                .find(|j| j.id == id && j.owner == path)
                .map(|j| j.state.clone())
                .ok_or("unknown_job"),
            Request::Cancel { id } => {
                let j = self
                    .jobs
                    .iter()
                    .find(|j| j.id == id && j.owner == path && !j.done)
                    .ok_or("unknown_job")?;
                tr.cancel_confirmed(d, &j.device, &id)
                    .map_err(|_| "cancel_failed")?;
                Ok(json!({"id":id,"state":"cancel_requested"}))
            }
            input => {
                if racing {
                    return Err("busy");
                }
                let (target, files) = match input {
                    Request::SendFiles { target, paths } => (target, paths),
                    Request::SendLink { target, url } => (target, vec![url]),
                    _ => return Err("invalid_arguments"),
                };
                if target.revision != s.links.revision
                    || tr.outgoing_id(&target.id).is_some()
                    || !s.devices.iter().any(|p| {
                        available(p)
                            && Target::capture(p, s.links.revision).as_ref() == Some(&target)
                    })
                {
                    return Err("stale_device");
                }
                if self.jobs.len() >= 128 {
                    let i = self.jobs.iter().position(|j| j.done).ok_or("busy")?;
                    self.jobs.remove(i);
                }
                tr.command(d, "send_to_devices", &target.send(&files))
                    .map_err(|_| "send_failed")?;
                let id = tr
                    .outgoing_id(&target.id)
                    .ok_or("unknown_outcome")?
                    .to_owned();
                let job = Job::new(id, path.into(), target.id);
                let result = job.state.clone();
                self.jobs.push_back(job);
                Ok(result)
            }
        }
    }
}
