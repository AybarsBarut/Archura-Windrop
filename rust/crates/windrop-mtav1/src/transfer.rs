// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Synchronous HTTPS/WSS server and Stored `{index}/{filename}` ZIP archive preparation for MTA v1.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windrop_transfer::atomic::AtomicTempFile;
use windrop_transfer::names::{is_sendable_url, sanitize_incoming_name};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
};
use tungstenite::handshake::derive_accept_key;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::{CloseFrame, Role};
use tungstenite::{Message, WebSocket};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::crypto::{
    generate_task_id, make_send_request, make_status, make_version_negotiation, FileSpec,
    SendRequest, TransferStatus, WsMessage, PROTOCOL_VERSION, STATUS_ERROR, STATUS_OK,
    STATUS_USER_REFUSE,
};

const CHUNK_SIZE: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(80);
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const FINAL_STATUS_GRACE: Duration = Duration::from_secs(5);
const MAX_OUTGOING_INLINE_TEXT_BYTES: usize = 64 * 1024;
const MAX_INCOMING_INLINE_TEXT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    Done,
    Declined,
    Failed(String),
    Cancelled,
}

pub type ProgressFn = Arc<dyn Fn(u64, u64) + Send + Sync>;

#[derive(Debug, Default)]
struct ServiceRadioState {
    effective_mode: Option<String>,
    radio: Option<String>,
    mode_changing: bool,
}

/// Tracks sanitized `service_state` updates and coordinates waiting for Windows to own Wi-Fi.
#[derive(Debug, Default)]
pub struct ServiceRadioGate {
    state: Mutex<ServiceRadioState>,
    changed: Condvar,
}

fn is_radio_always_held(mode: Option<&str>) -> bool {
    matches!(mode, Some("concurrent" | "dedicated"))
}

impl ServiceRadioGate {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply a `service_state` payload. Returns `true` if `is_concurrent()` changed.
    pub fn update(&self, msg: &serde_json::Value) -> bool {
        let mut guard = self.state.lock().unwrap();
        let was_concurrent = is_radio_always_held(guard.effective_mode.as_deref());
        if let Some(mode) = msg["effectiveMode"]
            .as_str()
            .or_else(|| msg["mode"].as_str())
        {
            guard.effective_mode = Some(mode.to_owned());
        }
        if let Some(radio) = msg["radio"].as_str() {
            guard.radio = Some(radio.to_owned());
        }
        if let Some(changing) = msg["modeChanging"].as_bool() {
            guard.mode_changing = changing;
        }
        let now_concurrent = is_radio_always_held(guard.effective_mode.as_deref());
        self.changed.notify_all();
        was_concurrent != now_concurrent
    }

    #[must_use]
    pub fn is_concurrent(&self) -> bool {
        is_radio_always_held(self.state.lock().unwrap().effective_mode.as_deref())
    }

    /// Wait until Windows owns the Wi-Fi adapter (`radio == "off"` and `!mode_changing`).
    /// Returns `Ok(true)` if we actually waited for the service to hand the card back,
    /// `Ok(false)` if the card was already idle (or no service state was reported).
    pub fn wait_until_windows_owns_wifi(
        &self,
        cancel: &AtomicBool,
        timeout: Duration,
    ) -> Result<bool, String> {
        let deadline = Instant::now() + timeout;
        let mut waited = false;
        let mut guard = self.state.lock().unwrap();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            if is_radio_always_held(guard.effective_mode.as_deref()) {
                return Err("mtav1_concurrent".into());
            }
            let ready = guard.radio.is_none()
                || (guard.radio.as_deref() == Some("off") && !guard.mode_changing);
            if ready {
                return Ok(waited);
            }
            let now = Instant::now();
            if now >= deadline {
                return Err("timed out waiting for service to release Wi-Fi adapter".into());
            }
            waited = true;
            let step = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(200));
            let (next, _) = self
                .changed
                .wait_timeout(guard, step)
                .map_err(|_| "radio gate poisoned".to_owned())?;
            guard = next;
        }
    }
}

// Windows assigns the GO address only after association. Resolve it at accept
// time, before TLS or activity tracking. Never fall back to another NIC.
pub type LocalEndpoint = Arc<dyn Fn(IpAddr) -> bool + Send + Sync>;

#[derive(Default)]
struct ControlPeer {
    active: Mutex<Option<IpAddr>>,
}

impl ControlPeer {
    fn claim(&self, ip: IpAddr) -> bool {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return false;
        }
        *active = Some(ip);
        true
    }

    fn allows(&self, ip: IpAddr) -> bool {
        *self.active.lock().unwrap() == Some(ip)
    }

    fn close(&self) {
        *self.active.lock().unwrap() = None;
    }
}

struct ServerShared {
    control: ControlPeer,
    device_name: String,
    sender_id: String,
    task_id: String,
    specs: Vec<FileSpec>,
    total_size: u64,
    zip_file: Mutex<File>,
    zip_len: u64,
    cancel: Arc<AtomicBool>,
    progress: ProgressFn,
    outcome_tx: mpsc::SyncSender<SendOutcome>,
    download_finished: AtomicBool,
    contacted: AtomicBool,
    last_activity: Mutex<Instant>,
}

impl ServerShared {
    fn touch_activity(&self) {
        if let Ok(mut guard) = self.last_activity.lock() {
            *guard = Instant::now();
        }
    }

    fn idle_elapsed(&self) -> Duration {
        self.last_activity
            .lock()
            .map_or(Duration::ZERO, |t| t.elapsed())
    }
}

/// Prepared Stored ZIP payload (`{index}/{filename}`) + metadata for MTA v1.
pub struct PreparedZip {
    pub file: File,
    pub zip_len: u64,
    pub specs: Vec<FileSpec>,
    pub total_size: u64,
}

fn parse_inline_text_bytes(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() || bytes.len() > MAX_OUTGOING_INLINE_TEXT_BYTES {
        return None;
    }
    let trimmed_bom = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let text = std::str::from_utf8(trimmed_bom).ok()?;
    if text.contains('\0') || text.trim().is_empty() {
        return None;
    }
    Some(text.to_owned())
}

pub fn prepare_zip(paths: &[PathBuf], cancel: &AtomicBool) -> Result<PreparedZip, String> {
    let mut entries = Vec::<(PathBuf, String, FileSpec)>::new();
    for root in paths {
        collect_input(root, None, &mut entries, cancel)?;
    }
    if entries.len() > MAX_ZIP_ENTRIES {
        return Err("too many files for one MTA transfer".into());
    }
    if entries.is_empty() {
        return Err("no files selected to send".into());
    }

    let tmp = tempfile::tempfile().map_err(|e| format!("create temp zip: {e}"))?;
    let mut writer = ZipWriter::new(tmp);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut specs = Vec::with_capacity(entries.len());
    let mut total_size = 0u64;
    let inline_eligible_root = paths.len() == 1 && !paths[0].is_dir() && entries.len() == 1;

    for (idx, (path, rel, mut spec)) in entries.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let capture_inline = inline_eligible_root
            && spec.size > 0
            && spec.size <= MAX_OUTGOING_INLINE_TEXT_BYTES as u64
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
        let mut captured = if capture_inline {
            Vec::with_capacity(spec.size as usize)
        } else {
            Vec::new()
        };
        let mut overflow = false;
        let archive_name = format!("{idx}/{}", rel.replace('\\', "/"));
        writer
            .start_file(&archive_name, opts)
            .map_err(|e| format!("zip entry header: {e}"))?;
        let mut src =
            File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let mut buf = vec![0u8; CHUNK_SIZE];
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let n = src
                .read(&mut buf)
                .map_err(|e| format!("read {}: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            if capture_inline && !overflow {
                if captured.len().saturating_add(n) <= MAX_OUTGOING_INLINE_TEXT_BYTES {
                    captured.extend_from_slice(&buf[..n]);
                } else {
                    overflow = true;
                    captured.clear();
                }
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("write zip: {e}"))?;
        }
        if capture_inline && !overflow {
            spec.text_content = parse_inline_text_bytes(&captured);
        }
        total_size = total_size.saturating_add(spec.size);
        specs.push(spec);
    }

    let mut file = writer
        .finish()
        .map_err(|e| format!("finish zip: {e}"))?;
    let zip_len = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("seek zip end: {e}"))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("rewind zip: {e}"))?;

    Ok(PreparedZip {
        file,
        zip_len,
        specs,
        total_size,
    })
}

/// Prepare a single-entry Stored ZIP (`0/sharedText.txt`) carrying inline `catShareText`.
pub fn prepare_urls_zip(urls: &[String], cancel: &AtomicBool) -> Result<PreparedZip, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    if urls.is_empty() {
        return Err("no valid URLs to send".into());
    }
    let mut valid = Vec::with_capacity(urls.len());
    for raw in urls {
        let trimmed = raw.trim();
        if !is_sendable_url(trimmed) {
            return Err("invalid URL in payload".into());
        }
        valid.push(trimmed);
    }
    let text = valid.join("\n");
    if text.len() > MAX_OUTGOING_INLINE_TEXT_BYTES {
        return Err("URL payload too large".into());
    }
    let bytes = text.as_bytes();
    let total_size = bytes.len() as u64;

    let tmp = tempfile::tempfile().map_err(|e| format!("create temp zip: {e}"))?;
    let mut writer = ZipWriter::new(tmp);
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer
        .start_file("0/sharedText.txt", opts)
        .map_err(|e| format!("zip entry header: {e}"))?;
    writer
        .write_all(bytes)
        .map_err(|e| format!("write zip: {e}"))?;
    let mut file = writer
        .finish()
        .map_err(|e| format!("finish zip: {e}"))?;
    let zip_len = file
        .seek(SeekFrom::End(0))
        .map_err(|e| format!("seek zip end: {e}"))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|e| format!("rewind zip: {e}"))?;

    Ok(PreparedZip {
        file,
        zip_len,
        specs: vec![FileSpec {
            name: "sharedText.txt".to_owned(),
            size: total_size,
            mime_type: "text/plain".to_owned(),
            text_content: Some(text),
        }],
        total_size,
    })
}

fn collect_input(
    path: &Path,
    prefix: Option<&str>,
    out: &mut Vec<(PathBuf, String, FileSpec)>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("stat {}: {e}", path.display()))?;
    let leaf = path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("file");
    let rel = match prefix {
        Some(p) => format!("{p}/{leaf}"),
        None => leaf.to_owned(),
    };
    if meta.is_file() {
        out.push((
            path.to_path_buf(),
            rel,
            FileSpec {
                name: leaf.to_owned(),
                size: meta.len(),
                mime_type: guess_mime(path).to_owned(),
                text_content: None,
            },
        ));
    } else if meta.is_dir() {
        let mut children: Vec<PathBuf> = std::fs::read_dir(path)
            .map_err(|e| format!("read dir {}: {e}", path.display()))?
            .filter_map(|e| e.ok().map(|x| x.path()))
            .collect();
        children.sort();
        for child in children {
            collect_input(&child, Some(&rel), out, cancel)?;
        }
    }
    Ok(())
}

fn guess_mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("mp4") => "video/mp4",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("txt" | "log") => "text/plain",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("apk") => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

/// Running ephemeral HTTPS/WSS server for one outgoing MTA v1 session.
pub struct SenderServer {
    pub port: u16,
    pub task_id: String,
    stop: Arc<AtomicBool>,
    shared: Arc<ServerShared>,
    outcome_rx: mpsc::Receiver<SendOutcome>,
    accept_handle: Option<thread::JoinHandle<()>>,
}

impl SenderServer {
    pub fn start(
        device_name: String,
        sender_id: String,
        prepared: PreparedZip,
        extra_ips: &[IpAddr],
        allowed_local: LocalEndpoint,
        cancel: Arc<AtomicBool>,
        progress: ProgressFn,
    ) -> Result<Self, String> {
        let tls_cfg = build_server_tls_config(extra_ips)?;
        let listener = TcpListener::bind(("0.0.0.0", 0))
            .map_err(|e| format!("bind HTTPS/WSS server: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("local_addr: {e}"))?
            .port();

        let task_id = generate_task_id();
        let (outcome_tx, outcome_rx) = mpsc::sync_channel(8);
        let shared = Arc::new(ServerShared {
            control: ControlPeer::default(),
            device_name,
            sender_id,
            task_id: task_id.clone(),
            specs: prepared.specs,
            total_size: prepared.total_size,
            zip_file: Mutex::new(prepared.file),
            zip_len: prepared.zip_len,
            cancel,
            progress,
            outcome_tx,
            download_finished: AtomicBool::new(false),
            contacted: AtomicBool::new(false),
            last_activity: Mutex::new(Instant::now()),
        });

        let stop = Arc::new(AtomicBool::new(false));
        let stop_loop = Arc::clone(&stop);
        let shared_loop = Arc::clone(&shared);
        let accept_handle = thread::spawn(move || {
            while !stop_loop.load(Ordering::Relaxed) && !shared_loop.cancel.load(Ordering::Relaxed)
            {
                match listener.accept() {
                    Ok((stream, peer)) => {
                        if !stream.local_addr().is_ok_and(|addr| allowed_local(addr.ip()))
                            || peer.ip().is_unspecified()
                        {
                            continue;
                        }
                        shared_loop.contacted.store(true, Ordering::Release);
                        let tls = Arc::clone(&tls_cfg);
                        let sh = Arc::clone(&shared_loop);
                        let st = Arc::clone(&stop_loop);
                        thread::spawn(move || serve_tls_connection(stream, tls, sh, st));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(e) => {
                        eprintln!("mtav1: server accept error: {e}");
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });

        Ok(Self {
            port,
            task_id,
            stop,
            shared,
            outcome_rx,
            accept_handle: Some(accept_handle),
        })
    }

    /// The phone has opened a connection to this server.
    pub fn contacted(&self) -> bool {
        self.shared.contacted.load(Ordering::Acquire)
    }

    pub fn wait_outcome(&self, cancel: &AtomicBool, idle_timeout: Duration) -> SendOutcome {
        self.wait_outcome_with(cancel, idle_timeout, || {})
    }

    /// `tick` runs a few times a second until the outcome is known. It must not block.
    pub fn wait_outcome_with(
        &self,
        cancel: &AtomicBool,
        idle_timeout: Duration,
        mut tick: impl FnMut(),
    ) -> SendOutcome {
        self.shared.touch_activity();
        loop {
            tick();
            if cancel.load(Ordering::Relaxed) {
                self.stop.store(true, Ordering::Relaxed);
                return SendOutcome::Cancelled;
            }
            match self.outcome_rx.recv_timeout(Duration::from_millis(150)) {
                Ok(out) => {
                    self.stop.store(true, Ordering::Relaxed);
                    return out;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let idle = self.shared.idle_elapsed();
                    if self.shared.download_finished.load(Ordering::Acquire)
                        && idle >= FINAL_STATUS_GRACE
                    {
                        self.stop.store(true, Ordering::Relaxed);
                        return SendOutcome::Done;
                    }
                    if idle >= idle_timeout {
                        self.stop.store(true, Ordering::Relaxed);
                        return SendOutcome::Failed("peer connection timed out".into());
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return SendOutcome::Failed("server stopped unexpectedly".into());
                }
            }
        }
    }
}

impl Drop for SenderServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.accept_handle.take() {
            let _ = h.join();
        }
    }
}

#[allow(deprecated)]
fn build_server_tls_config(extra_ips: &[IpAddr]) -> Result<Arc<ServerConfig>, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut sans = vec![
        "localhost".to_owned(),
        "127.0.0.1".to_owned(),
        "192.168.137.1".to_owned(),
        "192.168.49.1".to_owned(),
    ];
    for ip in extra_ips {
        let s = ip.to_string();
        if !sans.contains(&s) {
            sans.push(s);
        }
    }
    let ck = rcgen::generate_simple_self_signed(sans)
        .map_err(|e| format!("generate TLS cert: {e}"))?;
    let cert_der = ck.cert.der().clone();
    let key_der = PrivateKeyDer::try_from(ck.key_pair.serialize_der())
        .map_err(|e| format!("encode TLS key: {e}"))?;
    let mut cfg = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .map_err(|e| format!("ServerConfig: {e}"))?;
    cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(cfg))
}

fn serve_tls_connection(
    stream: TcpStream,
    tls_cfg: Arc<ServerConfig>,
    shared: Arc<ServerShared>,
    stop: Arc<AtomicBool>,
) {
    let Ok(peer) = stream.peer_addr() else { return };
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let conn = match ServerConnection::new(tls_cfg) {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut tls = StreamOwned::new(conn, stream);

    let head = match read_http_head(&mut tls) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("mtav1: server TLS/HTTP head error: {e}");
            return;
        }
    };
    if stop.load(Ordering::Acquire) || shared.cancel.load(Ordering::Acquire) {
        return;
    }
    let (path, query) = match head.target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (head.target.as_str(), ""),
    };

    if head.method == "GET" && path == "/websocket" {
        let ws_key = head
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
            .map(|(_, v)| v.as_str());
        let Some(ws_key) = ws_key else {
            let _ = tls.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
            let _ = tls.flush();
            return;
        };
        if !shared.control.claim(peer.ip()) {
            let _ = tls.write_all(b"HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\n\r\n");
            return;
        }
        let accept = derive_accept_key(ws_key.as_bytes());
        let resp = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        if tls.write_all(resp.as_bytes()).is_err() || tls.flush().is_err() {
            shared.control.close();
            return;
        }
        let ws = WebSocket::from_raw_socket(tls, Role::Server, None);
        run_sender_ws(ws, &shared, &stop);
        shared.control.close();
    } else if head.method == "GET" && path == "/download" {
        let req_task = query
            .split('&')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == "taskId")
            .map(|(_, v)| v);
        if !shared.control.allows(peer.ip()) || req_task != Some(shared.task_id.as_str()) {
            let _ = tls.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
            let _ = tls.flush();
            return;
        }
        serve_zip_download(&mut tls, &shared, &stop);
    } else {
        let _ = tls.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        let _ = tls.flush();
    }
}

struct HttpRequestHead {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

fn read_http_head<S: Read>(stream: &mut S) -> std::io::Result<HttpRequestHead> {
    let mut raw = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "EOF before end of HTTP headers",
            ));
        }
        raw.push(byte[0]);
        if raw.len() > MAX_HTTP_HEADER_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "HTTP header too large",
            ));
        }
        if raw.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let text = std::str::from_utf8(&raw[..raw.len() - 4])
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "non-UTF-8 HTTP head"))?;
    let mut lines = text.split("\r\n");
    let req_line = lines
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "missing request line"))?;
    let mut parts = req_line.split_whitespace();
    let method = parts
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "missing method"))?
        .to_owned();
    let target = parts
        .next()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "missing target"))?
        .to_owned();

    let mut headers = Vec::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    Ok(HttpRequestHead {
        method,
        target,
        headers,
    })
}

fn run_sender_ws(
    mut ws: WebSocket<StreamOwned<ServerConnection, TcpStream>>,
    shared: &ServerShared,
    stop: &AtomicBool,
) {
    shared.touch_activity();
    eprintln!("mtav1: ws connected");
    let _ = ws
        .get_mut()
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(250)));

    let ver_msg = make_version_negotiation(1, PROTOCOL_VERSION);
    let mut offered = false;
    if ws.send(Message::Text(ver_msg.serialize().into())).is_err() {
        let _ = shared
            .outcome_tx
            .send(SendOutcome::Failed("failed to send versionNegotiation".into()));
        return;
    }

    loop {
        if stop.load(Ordering::Relaxed) || shared.cancel.load(Ordering::Relaxed) {
            let _ = shared.outcome_tx.send(SendOutcome::Cancelled);
            return;
        }
        let msg = match ws.read() {
            Ok(Message::Text(text)) => {
                shared.touch_activity();
                text
            }
            Ok(Message::Ping(p)) => {
                shared.touch_activity();
                let _ = ws.send(Message::Pong(p));
                continue;
            }
            Ok(Message::Close(_)) => {
                let outcome = if shared.download_finished.load(Ordering::Acquire) {
                    SendOutcome::Done
                } else {
                    SendOutcome::Failed("peer closed websocket".into())
                };
                let _ = shared.outcome_tx.send(outcome);
                return;
            }
            Ok(_) => continue,
            Err(tungstenite::Error::Io(ref e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => {
                let outcome = if shared.download_finished.load(Ordering::Acquire) {
                    SendOutcome::Done
                } else {
                    SendOutcome::Failed(format!("websocket read failed: {e}"))
                };
                let _ = shared.outcome_tx.send(outcome);
                return;
            }
        };

        let Some(parsed) = WsMessage::parse(msg.as_str()) else {
            continue;
        };
        let lower = parsed.name.to_ascii_lowercase();
        match parsed.msg_type.as_str() {
            // This socket has exactly one pending negotiation. Some receivers
            // use their own counter or report a higher maximum version. Stay
            // on the advertised v1 and never emit two offers for duplicate ACKs.
            "ack" if lower == "versionnegotiation" && !offered => {
                offered = true;
                let req = build_send_request(shared);
                let mut req_msg = make_send_request(ver_msg.id + 1, &req);
                // Native receivers use the per-item manifest as well as the summary.
                if let Some(body) = req_msg.payload.as_mut() {
                    body["file"] = serde_json::Value::Array(shared.specs.iter().map(|item| {
                        serde_json::json!({"name": item.name, "size": item.size, "mimeType": item.mime_type})
                    }).collect());
                }
                if ws.send(Message::Text(req_msg.serialize().into())).is_err() {
                    let _ = shared
                        .outcome_tx
                        .send(SendOutcome::Failed("failed to send sendRequest".into()));
                    return;
                }
            }
            "action" if lower == "status" => {
                let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
                let outcome = match parsed
                    .payload
                    .as_ref()
                    .and_then(|v| serde_json::from_value::<TransferStatus>(v.clone()).ok())
                {
                    Some(st) if !status_matches(&st, &shared.task_id) => continue,
                    Some(st) if st.status_type == STATUS_OK && !offered => continue,
                    Some(st) if st.status_type == STATUS_OK => {
                        shared.download_finished.store(true, Ordering::Release);
                        let total = shared.total_size.max(1);
                        (shared.progress)(total, total);
                        SendOutcome::Done
                    }
                    Some(st) if st.status_type == STATUS_USER_REFUSE => SendOutcome::Declined,
                    Some(st) => SendOutcome::Failed(format!(
                        "peer reported status {}: {}",
                        st.status_type, st.reason
                    )),
                    None => SendOutcome::Failed("invalid status payload".into()),
                };
                eprintln!("mtav1: ws status outcome={outcome:?}");
                let _ = shared.outcome_tx.send(outcome);
                return;
            }
            "action" if lower == "wlanbandwidth" => {
                let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
            }
            _ => {}
        }
    }
}

fn status_matches(status: &TransferStatus, task_id: &str) -> bool {
    // Some phones only echo one field, some send a bare type/reason.
    // A supplied ID, however, must belong to this transfer.
    (status.task_id.is_empty() || status.task_id == task_id)
        && (status.id.is_empty() || status.id == task_id)
}

fn build_send_request(shared: &ServerShared) -> SendRequest {
    let count = shared.specs.len();
    let mime_type = if count == 1 {
        shared.specs[0].mime_type.clone()
    } else {
        let first = shared
            .specs
            .first()
            .map_or("application/octet-stream", |s| s.mime_type.as_str());
        if shared.specs.iter().all(|s| s.mime_type == first) {
            first.to_owned()
        } else {
            "*/*".to_owned()
        }
    };
    let file_name = shared
        .specs
        .first()
        .map_or_else(String::new, |s| s.name.clone());
    let cat_share_text = if count == 1 {
        shared.specs[0].text_content.clone()
    } else {
        None
    };
    SendRequest {
        task_id: shared.task_id.clone(),
        id: shared.task_id.clone(),
        sender_id: shared.sender_id.clone(),
        sender_name: shared.device_name.clone(),
        file_name,
        mime_type,
        file_count: count,
        total_size: shared.total_size,
        thumbnail: None,
        cat_share_text,
    }
}

fn serve_zip_download(
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    shared: &ServerShared,
    stop: &AtomicBool,
) {
    shared.touch_activity();
    eprintln!("mtav1: download started len={}", shared.zip_len);
    let header = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        shared.zip_len
    );
    if tls.write_all(header.as_bytes()).is_err() {
        return;
    }

    let mut file = match shared
        .zip_file
        .lock()
        .ok()
        .and_then(|f| f.try_clone().ok())
    {
        Some(f) => f,
        None => return,
    };
    if file.seek(SeekFrom::Start(0)).is_err() {
        return;
    }

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut sent = 0u64;
    let total = shared.zip_len.max(1);
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    loop {
        if stop.load(Ordering::Relaxed) || shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        let Ok(n) = file.read(&mut buf) else {
            return;
        };
        if n == 0 {
            break;
        }
        if tls.write_all(&buf[..n]).is_err() {
            return;
        }
        shared.touch_activity();
        sent = sent.saturating_add(n as u64);
        if last_emit.elapsed() >= PROGRESS_INTERVAL {
            (shared.progress)(sent.min(total), total);
            last_emit = Instant::now();
        }
    }
    if tls.flush().is_err() {
        return;
    }
    shared.download_finished.store(true, Ordering::Release);
    shared.touch_activity();
    tls.conn.send_close_notify();
    let _ = tls.flush();
    eprintln!("mtav1: download finished sent={sent}");
    (shared.progress)(total, total);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingOffer {
    pub task_id: String,
    pub sender_name: String,
    pub file_name: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub text_content: Option<String>,
}

/// Returns a safe `.txt` filename for an incoming `catShareText` share
/// without ever deriving the filename from the message body.
pub fn safe_inline_text_filename(raw_file_name: &str, text: &str) -> String {
    let trimmed_name = raw_file_name.trim();
    let mut clean = if !trimmed_name.is_empty() {
        sanitize_incoming_name(trimmed_name)
    } else if is_sendable_url(text.trim()) {
        "MTA v1 link".to_owned()
    } else {
        "MTA v1 text".to_owned()
    };
    let has_txt_ext = Path::new(&clean)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
    if !has_txt_ext {
        clean.push_str(".txt");
    }
    clean
}

fn drain_and_close_ws(ws: &mut WebSocket<StreamOwned<ClientConnection, TcpStream>>) {
    let _ = ws
        .get_mut()
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(250)));
    let drain_deadline = Instant::now() + Duration::from_secs(3);
    let mut peer_closed = false;
    while Instant::now() < drain_deadline {
        match ws.read() {
            Ok(Message::Text(t)) => {
                if let Some(m) = WsMessage::parse(t.as_str()) {
                    if m.msg_type == "action" {
                        let _ = ws.send(Message::Text(m.make_ack(None).serialize().into()));
                    } else if m.msg_type == "ack" && m.name.eq_ignore_ascii_case("status") {
                        break;
                    }
                }
            }
            Ok(Message::Close(_)) | Err(_) => {
                peer_closed = true;
                break;
            }
            Ok(_) => {}
        }
    }
    if !peer_closed {
        let _ = ws.close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "ok".into(),
        }));
        let _ = ws.read();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiveOutcome {
    Stored(Vec<String>),
    Declined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReceiveError {
    pub stage: &'static str,
    pub reason: String,
}

impl ReceiveError {
    fn new(stage: &'static str, reason: impl Into<String>) -> Self {
        Self {
            stage,
            reason: reason.into(),
        }
    }
}

impl std::fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

#[derive(Debug, Default)]
struct AcceptAnyMtaServerCert;

impl ServerCertVerifier for AcceptAnyMtaServerCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[allow(deprecated)]
fn build_mta_client_config() -> Arc<ClientConfig> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    Arc::new(
        ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyMtaServerCert))
            .with_no_client_auth(),
    )
}

const TCP_CONNECT_ATTEMPTS: usize = 15;
const TCP_RETRY_INTERVAL: Duration = Duration::from_millis(800);
const TCP_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

fn connect_tls_with_retry(
    tls_cfg: &Arc<ClientConfig>,
    host: &str,
    port: u16,
    cancel: &AtomicBool,
) -> Result<StreamOwned<ClientConnection, TcpStream>, ReceiveError> {
    let server_name = ServerName::try_from(host.to_owned())
        .map_err(|e| ReceiveError::new("connect", format!("invalid server name '{host}': {e}")))?;
    let mut last_stage = "connect";
    let mut last_err = String::new();
    for attempt in 1..=TCP_CONNECT_ATTEMPTS {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReceiveError::new(last_stage, "cancelled"));
        }
        let tcp_res = match host.parse::<IpAddr>() {
            Ok(ip) => TcpStream::connect_timeout(&SocketAddr::new(ip, port), TCP_CONNECT_TIMEOUT),
            Err(_) => TcpStream::connect((host, port)),
        };
        match tcp_res {
            Ok(stream) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
                match ClientConnection::new(Arc::clone(tls_cfg), server_name.clone()) {
                    Ok(mut conn) => {
                        let mut sock = stream;
                        match conn.complete_io(&mut sock) {
                            Ok(_) => {
                                eprintln!(
                                    "mtav1: rx TLS established host={host} port={port} attempt={attempt}"
                                );
                                return Ok(StreamOwned::new(conn, sock));
                            }
                            Err(e) => {
                                last_stage = "handshake";
                                last_err = format!("TLS handshake failed: {e}");
                                eprintln!(
                                    "mtav1: rx TLS handshake retry host={host} port={port} attempt={attempt}: {e}"
                                );
                            }
                        }
                    }
                    Err(e) => {
                        return Err(ReceiveError::new(
                            "handshake",
                            format!("ClientConnection: {e}"),
                        ));
                    }
                }
            }
            Err(e) => {
                last_stage = "connect";
                last_err = format!("TCP connect failed: {e}");
                eprintln!(
                    "mtav1: rx TCP connect retry host={host} port={port} attempt={attempt}: {e}"
                );
            }
        }
        if attempt < TCP_CONNECT_ATTEMPTS {
            let deadline = Instant::now() + TCP_RETRY_INTERVAL;
            while Instant::now() < deadline {
                if cancel.load(Ordering::Relaxed) {
                    return Err(ReceiveError::new(last_stage, "cancelled"));
                }
                thread::sleep(Duration::from_millis(80));
            }
        }
    }
    Err(ReceiveError::new(
        last_stage,
        format!("connect {host}:{port} failed: {last_err}"),
    ))
}

fn compact_status_frame(msg_id: u32, task_id: &str, status_type: i32) -> String {
    format!(
        "action:{msg_id}:status?{}",
        serde_json::json!({
            "id": task_id,
            "taskId": task_id,
            "type": status_type,
        })
    )
}

pub fn receive_from_peer<F, P>(
    host: &str,
    port: u16,
    save_folder: &Path,
    cancel: &AtomicBool,
    on_offer: F,
    mut on_progress: P,
) -> Result<ReceiveOutcome, ReceiveError>
where
    F: FnOnce(&IncomingOffer) -> bool,
    P: FnMut(u64, u64),
{
    let tls_cfg = build_mta_client_config();
    let tls_ws = connect_tls_with_retry(&tls_cfg, host, port, cancel)?;
    let ws_url = format!("wss://{host}:{port}/websocket");
    let (mut ws, _) = tungstenite::client(&ws_url, tls_ws)
        .map_err(|e| ReceiveError::new("handshake", format!("WSS connect {ws_url}: {e}")))?;
    eprintln!("mtav1: rx WS connected {ws_url}");

    let offer = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReceiveError::new("negotiation", "cancelled"));
        }
        let msg = ws
            .read()
            .map_err(|e| ReceiveError::new("negotiation", format!("WS read failed: {e}")))?;
        let Ok(text) = msg.into_text() else {
            continue;
        };
        let Some(parsed) = WsMessage::parse(text.as_str()) else {
            continue;
        };
        let lower = parsed.name.to_ascii_lowercase();
        if parsed.msg_type == "action" && lower == "versionnegotiation" {
            let ack = parsed.make_ack(Some(serde_json::json!({
                "version": PROTOCOL_VERSION,
                "threadLimit": 5,
            })));
            ws.send(Message::Text(ack.serialize().into()))
                .map_err(|e| {
                    ReceiveError::new("negotiation", format!("send versionNegotiation ack: {e}"))
                })?;
        } else if parsed.msg_type == "action" && lower == "wlanbandwidth" {
            let ack = parsed.make_ack(Some(serde_json::json!({"speed": "10.00"})));
            ws.send(Message::Text(ack.serialize().into()))
                .map_err(|e| {
                    ReceiveError::new("negotiation", format!("send wlanBandwidth ack: {e}"))
                })?;
        } else if parsed.msg_type == "action" && lower == "sendrequest" {
            let payload = parsed
                .payload
                .as_ref()
                .ok_or_else(|| ReceiveError::new("offer", "sendRequest missing payload"))?;
            let mut req: SendRequest = serde_json::from_value(payload.clone())
                .map_err(|e| ReceiveError::new("offer", format!("invalid sendRequest: {e}")))?;
            if !req.normalize_ids() {
                return Err(ReceiveError::new("offer", "sendRequest missing taskId and id"));
            }
            if req.file_count > MAX_ZIP_ENTRIES {
                return Err(ReceiveError::new("offer", "too many MTA files"));
            }
            // Ack sendRequest immediately before prompting the user so Android senders
            // do not time out waiting for the ack while the popup is shown.
            ws.send(Message::Text(parsed.make_ack(None).serialize().into()))
                .map_err(|e| {
                    ReceiveError::new("offer", format!("send sendRequest ack: {e}"))
                })?;
            let inline_text = req
                .cat_share_text
                .filter(|text| req.file_count <= 1 && !text.trim().is_empty());
            let offer = if let Some(text) = inline_text {
                if text.len() > MAX_INCOMING_INLINE_TEXT_BYTES {
                    let err_msg = make_status(
                        99,
                        &TransferStatus {
                            task_id: req.task_id.clone(),
                            id: req.task_id,
                            status_type: STATUS_ERROR,
                            reason: "inline text payload exceeds limit".to_owned(),
                        },
                    );
                    let _ = ws.send(Message::Text(err_msg.serialize().into()));
                    drain_and_close_ws(&mut ws);
                    return Err(ReceiveError::new(
                        "offer",
                        "inline text payload exceeds limit",
                    ));
                }
                let file_name = safe_inline_text_filename(&req.file_name, &text);
                let total_bytes = text.len() as u64;
                IncomingOffer {
                    task_id: req.task_id,
                    sender_name: req.sender_name,
                    file_name,
                    file_count: 1,
                    total_bytes,
                    text_content: Some(text),
                }
            } else {
                IncomingOffer {
                    task_id: req.task_id,
                    sender_name: req.sender_name,
                    file_name: req.file_name,
                    file_count: req.file_count.max(1),
                    total_bytes: req.total_size,
                    text_content: None,
                }
            };
            break offer;
        } else if parsed.msg_type == "action" && lower == "status" {
            let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
            return Err(ReceiveError::new("negotiation", "sender cancelled"));
        } else if parsed.msg_type == "action" {
            let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
        }
    };

    let logged_file = if offer.text_content.is_some() {
        "<inline-text>"
    } else {
        offer.file_name.as_str()
    };
    eprintln!(
        "mtav1: rx offer sender={} file={} count={} bytes={} inline_text={} task_id={}",
        offer.sender_name,
        logged_file,
        offer.file_count,
        offer.total_bytes,
        offer.text_content.is_some(),
        offer.task_id
    );

    if !on_offer(&offer) {
        let reject_msg = make_status(
            99,
            &TransferStatus {
                task_id: offer.task_id.clone(),
                id: offer.task_id.clone(),
                status_type: STATUS_USER_REFUSE,
                reason: "user refuse".to_owned(),
            },
        );
        let _ = ws.send(Message::Text(reject_msg.serialize().into()));
        let _ = ws
            .get_mut()
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(300)));
        let _ = ws.read();
        let _ = ws.close(None);
        if cancel.load(Ordering::Relaxed) {
            return Err(ReceiveError::new("consent", "cancelled"));
        }
        return Ok(ReceiveOutcome::Declined);
    }

    if let Some(text) = offer.text_content.as_deref() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReceiveError::new("unpack", "cancelled"));
        }
        std::fs::create_dir_all(save_folder)
            .map_err(|e| ReceiveError::new("unpack", format!("create save folder: {e}")))?;
        let mut atomic = AtomicTempFile::new(save_folder, text.len() as u64, false)
            .map_err(|e| ReceiveError::new("unpack", format!("stage inline text: {e}")))?;
        atomic
            .write_all(text.as_bytes())
            .map_err(|e| ReceiveError::new("unpack", format!("write inline text: {e}")))?;
        let final_path = atomic
            .commit(&offer.file_name)
            .map_err(|e| ReceiveError::new("unpack", format!("commit inline text: {e}")))?;
        let saved_name = final_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&offer.file_name)
            .to_owned();
        let final_total = text.len().max(1) as u64;
        on_progress(final_total, final_total);
        let status_wire = compact_status_frame(1, &offer.task_id, STATUS_OK);
        if let Err(e) = ws.send(Message::Text(status_wire.into())) {
            eprintln!("mtav1: rx inline text saved; completion status send failed: {e}");
        }
        drain_and_close_ws(&mut ws);
        return Ok(ReceiveOutcome::Stored(vec![saved_name]));
    }

    // Download ZIP over a TLS HTTP/1.1 keep-alive connection and
    // keep the socket open until after the WS status exchange finishes (MIUI 127 fix).
    let mut tls_dl = connect_tls_with_retry(&tls_cfg, host, port, cancel)
        .map_err(|e| ReceiveError::new("download", e.reason))?;
    let http_req = format!(
        "GET /download?taskId={} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n",
        offer.task_id
    );
    tls_dl
        .write_all(http_req.as_bytes())
        .and_then(|()| tls_dl.flush())
        .map_err(|e| ReceiveError::new("download", format!("write GET /download: {e}")))?;

    let mut tmp_zip = tempfile::tempfile()
        .map_err(|e| ReceiveError::new("download", format!("create temp zip: {e}")))?;
    let downloaded_bytes = download_http_body_to_file(
        &mut tls_dl,
        &mut tmp_zip,
        offer.total_bytes,
        cancel,
        &mut on_progress,
    )
    .map_err(|e| ReceiveError::new("download", e))?;
    eprintln!("mtav1: rx downloaded zip bytes={downloaded_bytes}");

    // Check the ZIP directory before success but avoid decompressing the whole
    // batch inside MIUI's short completion window.
    if let Err(reason) = verify_batch(&mut tmp_zip, offer.file_count, offer.total_bytes) {
        let failure = compact_status_frame(1, &offer.task_id, STATUS_ERROR);
        let _ = ws.send(Message::Text(failure.into()));
        return Err(ReceiveError::new("unpack", reason));
    }
    let status_wire = compact_status_frame(1, &offer.task_id, STATUS_OK);
    ws.send(Message::Text(status_wire.into()))
        .map_err(|e| ReceiveError::new("download", format!("send completion status: {e}")))?;

    let max_unpacked = offer
        .total_bytes
        .max(downloaded_bytes)
        .saturating_mul(4)
        .max(64 * 1024 * 1024);
    let names = extract_zip_to_folder(&mut tmp_zip, save_folder, max_unpacked, cancel)
        .map_err(|e| ReceiveError::new("unpack", e))?;
    let final_total = offer.total_bytes.max(downloaded_bytes).max(1);
    on_progress(final_total, final_total);

    // Briefly drain trailing frames from MIUI senders and ack any post-transfer action.
    drain_and_close_ws(&mut ws);
    drop(tls_dl);
    Ok(ReceiveOutcome::Stored(names))
}

fn read_crlf_line<S: Read>(stream: &mut S, max_len: usize) -> Result<String, String> {
    let mut buf = Vec::with_capacity(64);
    let mut byte = [0u8; 1];
    loop {
        let n = stream
            .read(&mut byte)
            .map_err(|e| format!("read HTTP chunk line: {e}"))?;
        if n == 0 {
            return Err("unexpected EOF while reading chunked header".into());
        }
        buf.push(byte[0]);
        if buf.len() > max_len {
            return Err("HTTP chunk header line too large".into());
        }
        if buf.ends_with(b"\r\n") {
            buf.truncate(buf.len() - 2);
            return String::from_utf8(buf)
                .map_err(|_| "non-UTF-8 HTTP chunk header line".to_owned());
        }
    }
}

fn download_http_body_to_file<S: Read>(
    stream: &mut S,
    dest: &mut File,
    expected_total: u64,
    cancel: &AtomicBool,
    on_progress: &mut impl FnMut(u64, u64),
) -> Result<u64, String> {
    let mut header_buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    while !header_buf.ends_with(b"\r\n\r\n") {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let n = stream
            .read(&mut byte)
            .map_err(|e| format!("read HTTP status/headers: {e}"))?;
        if n == 0 {
            return Err("unexpected EOF while reading /download headers".into());
        }
        header_buf.push(byte[0]);
        if header_buf.len() > MAX_HTTP_HEADER_BYTES {
            return Err("HTTP response headers too large".into());
        }
    }
    let header_str = String::from_utf8_lossy(&header_buf);
    let status_line = header_str.lines().next().unwrap_or_default();
    if !status_line.contains(" 200 ") {
        return Err(format!("sender HTTP /download failed: {status_line}"));
    }
    let mut content_length = None;
    let mut is_chunked = false;
    for line in header_str.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse::<u64>().ok();
            } else if k.trim().eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                is_chunked = true;
            }
        }
    }

    let total = content_length.unwrap_or(expected_total).max(1);
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut received = 0u64;
    let mut last_emit = Instant::now() - Duration::from_secs(1);

    if is_chunked {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let size_line = read_crlf_line(stream, 256)?;
            let hex_part = size_line.split(';').next().unwrap_or("").trim();
            let mut chunk_rem = usize::from_str_radix(hex_part, 16)
                .map_err(|_| format!("invalid HTTP chunk size: {size_line}"))?;
            if chunk_rem == 0 {
                // Consume optional trailer lines until the terminating blank line.
                loop {
                    let trailer = read_crlf_line(stream, MAX_HTTP_HEADER_BYTES)?;
                    if trailer.is_empty() {
                        break;
                    }
                }
                break;
            }
            while chunk_rem > 0 {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled".into());
                }
                let to_read = chunk_rem.min(buf.len());
                let n = stream
                    .read(&mut buf[..to_read])
                    .map_err(|e| format!("read chunked ZIP body: {e}"))?;
                if n == 0 {
                    return Err("unexpected EOF inside HTTP chunk".into());
                }
                dest.write_all(&buf[..n])
                    .map_err(|e| format!("write temp ZIP: {e}"))?;
                chunk_rem -= n;
                received = received.saturating_add(n as u64);
                if last_emit.elapsed() >= PROGRESS_INTERVAL {
                    on_progress(received.min(total), total);
                    last_emit = Instant::now();
                }
            }
            let sep = read_crlf_line(stream, 16)?;
            if !sep.is_empty() {
                return Err("missing CRLF after HTTP chunk".into());
            }
        }
    } else {
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let remaining = content_length.map_or(buf.len(), |cl| {
                usize::try_from(cl.saturating_sub(received))
                    .unwrap_or(buf.len())
                    .min(buf.len())
            });
            if remaining == 0 {
                break;
            }
            let n = match stream.read(&mut buf[..remaining]) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => return Err(format!("read ZIP body: {e}")),
            };
            dest.write_all(&buf[..n])
                .map_err(|e| format!("write temp ZIP: {e}"))?;
            received = received.saturating_add(n as u64);
            if last_emit.elapsed() >= PROGRESS_INTERVAL {
                on_progress(received.min(total), total);
                last_emit = Instant::now();
            }
        }
    }

    dest.flush().map_err(|e| format!("flush temp ZIP: {e}"))?;
    dest.seek(SeekFrom::Start(0))
        .map_err(|e| format!("rewind temp ZIP: {e}"))?;
    on_progress(received, total.max(received));
    Ok(received)
}

fn strip_mtav1_index_prefix(raw_name: &str) -> Result<String, String> {
    let normalized = raw_name.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    let mut parts = trimmed.splitn(2, '/');
    let leaf = match (parts.next(), parts.next()) {
        (Some(prefix), Some(rest))
            if !prefix.is_empty() && prefix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            rest
        }
        _ => trimmed,
    };
    let leaf_path = Path::new(leaf);
    if leaf_path.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(format!("unsafe archive entry path: {raw_name}"));
    }
    let clean = leaf_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(sanitize_incoming_name)
        .unwrap_or_else(|| sanitize_incoming_name(leaf));
    Ok(clean)
}

const MAX_ZIP_ENTRIES: usize = 4096;

fn verify_batch(file: &mut File, count: usize, bytes: u64) -> Result<(), String> {
    let mut zip = ZipArchive::new(file).map_err(|e| format!("open downloaded ZIP: {e}"))?;
    if zip.len() > MAX_ZIP_ENTRIES {
        return Err("too many MTA archive entries".into());
    }
    let mut actual = (0usize, 0u64);
    for idx in 0..zip.len() {
        let entry = zip.by_index_raw(idx).map_err(|e| format!("ZIP entry {idx}: {e}"))?;
        if !entry.is_dir() {
            actual.0 += 1;
            actual.1 = actual.1.checked_add(entry.size()).ok_or("MTA size overflow")?;
        }
    }
    // MTA-rs treats totalSize=0 as unknown; count remains authoritative.
    if actual.0 != count || (bytes != 0 && actual.1 != bytes) {
        return Err(format!("MTA batch mismatch: expected {count}/{bytes}, got {}/{}", actual.0, actual.1));
    }
    Ok(())
}

#[test]
fn incomplete_batch_and_stale_status_are_not_success() {
    let mut tmp = tempfile::tempfile().unwrap();
    let mut writer = ZipWriter::new(&mut tmp);
    writer.start_file("0/test.txt", SimpleFileOptions::default()).unwrap();
    writer.write_all(b"abc").unwrap();
    writer.finish().unwrap();
    assert!(verify_batch(&mut tmp, 1, 3).is_ok());
    assert!(verify_batch(&mut tmp, 1, 0).is_ok());
    assert!(verify_batch(&mut tmp, 2, 0).is_err());
    assert!(verify_batch(&mut tmp, 2, 3).is_err());
    assert!(verify_batch(&mut tmp, 1, 4).is_err());
    let task = "-355403191669629663";
    let msg = WsMessage::parse(&compact_status_frame(9, task, STATUS_OK)).unwrap();
    let status: TransferStatus = serde_json::from_value(msg.payload.unwrap()).unwrap();
    assert_eq!(status.id, task);
    assert_eq!(status.task_id, task);
    assert!(status_matches(&status, task));
    assert!(!status_matches(&status, "888"));
}

fn extract_zip_to_folder(
    tmp_zip: &mut File,
    save_folder: &Path,
    max_total_bytes: u64,
    cancel: &AtomicBool,
) -> Result<Vec<String>, String> {
    std::fs::create_dir_all(save_folder)
        .map_err(|e| format!("create save folder {}: {e}", save_folder.display()))?;
    let mut archive =
        ZipArchive::new(tmp_zip).map_err(|e| format!("open downloaded ZIP: {e}"))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(format!(
            "archive contains too many entries ({} > {MAX_ZIP_ENTRIES})",
            archive.len()
        ));
    }
    let mut saved_names = Vec::new();
    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut total_written: u64 = 0;

    for idx in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| format!("read ZIP entry {idx}: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        if total_written.saturating_add(entry.size()) > max_total_bytes {
            return Err(format!(
                "archive exceeds maximum unpacked size ({max_total_bytes} bytes)"
            ));
        }
        let clean_name = {
            let name = entry.name().map_err(|e| format!("ZIP entry {idx} name: {e}"))?;
            strip_mtav1_index_prefix(&name)?
        };
        let mut atomic = AtomicTempFile::new(save_folder, entry.size(), false)
            .map_err(|e| format!("stage {}: {e}", clean_name))?;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let n = entry
                .read(&mut buf)
                .map_err(|e| format!("decompress {}: {e}", clean_name))?;
            if n == 0 {
                break;
            }
            total_written = total_written.saturating_add(n as u64);
            if total_written > max_total_bytes {
                return Err(format!(
                    "archive exceeds maximum unpacked size ({max_total_bytes} bytes)"
                ));
            }
            atomic
                .write_all(&buf[..n])
                .map_err(|e| format!("write {}: {e}", clean_name))?;
        }
        let final_path = atomic
            .commit(&clean_name)
            .map_err(|e| format!("commit {}: {e}", clean_name))?;
        if let Some(file_name) = final_path.file_name().and_then(|s| s.to_str()) {
            saved_names.push(file_name.to_owned());
        }
    }
    Ok(saved_names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::client::danger::ServerCertVerifier;

    #[test]
    fn download_requires_the_active_control_peer() {
        let peer = ControlPeer::default();
        let phone = "192.168.49.2".parse().unwrap();
        let other = "192.168.49.3".parse().unwrap();
        assert!(!peer.allows(phone));
        assert!(peer.claim(phone));
        assert!(!peer.claim(other));
        assert!(!peer.claim(phone));
        assert!(peer.allows(phone));
        assert!(!peer.allows(other));
        peer.close();
        assert!(!peer.allows(phone));
    }

    #[test]
    fn service_radio_gate_waits_for_release_and_blocks_concurrent() {
        let gate = Arc::new(ServiceRadioGate::new());
        let cancel = AtomicBool::new(false);
        assert!(!gate
            .wait_until_windows_owns_wifi(&cancel, Duration::from_secs(1))
            .unwrap());

        assert!(gate.update(&serde_json::json!({
            "effectiveMode": "concurrent",
            "radio": "on"
        })));
        assert_eq!(
            gate.wait_until_windows_owns_wifi(&cancel, Duration::from_secs(1))
                .unwrap_err(),
            "mtav1_concurrent"
        );
        // Dedicated mode also holds the Wi-Fi card continuously without handing it back to Windows.
        assert!(!gate.update(&serde_json::json!({
            "effectiveMode": "dedicated",
            "radio": "on"
        })));
        assert!(gate.is_concurrent());
        assert_eq!(
            gate.wait_until_windows_owns_wifi(&cancel, Duration::from_secs(1))
                .unwrap_err(),
            "mtav1_concurrent"
        );

        assert!(gate.update(&serde_json::json!({
            "effectiveMode": "ondemand",
            "radio": "on",
            "modeChanging": true
        })));
        let gate_bg = Arc::clone(&gate);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(80));
            gate_bg.update(&serde_json::json!({
                "effectiveMode": "ondemand",
                "radio": "off",
                "modeChanging": false
            }));
        });
        assert!(gate
            .wait_until_windows_owns_wifi(&cancel, Duration::from_secs(2))
            .unwrap());

        // Cancel interrupts a pending wait immediately.
        gate.update(&serde_json::json!({
            "effectiveMode": "ondemand",
            "radio": "on"
        }));
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(
            gate.wait_until_windows_owns_wifi(&cancel, Duration::from_secs(2))
                .unwrap_err(),
            "cancelled"
        );
    }
    use rustls::pki_types::{ServerName, UnixTime};
    use rustls::{ClientConfig, ClientConnection};

    #[test]
    fn prepared_zip_uses_indexed_stored_entries_without_data_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("hello.txt");
        std::fs::write(&file, b"hello mta v1").unwrap();

        let cancel = AtomicBool::new(false);
        let mut prep = prepare_zip(&[file], &cancel).unwrap();
        assert_eq!(prep.specs.len(), 1);
        assert_eq!(prep.total_size, 12);

        let mut hdr = [0u8; 30];
        prep.file.read_exact(&mut hdr).unwrap();
        assert_eq!(&hdr[0..4], b"PK\x03\x04");
        let flags = u16::from_le_bytes([hdr[6], hdr[7]]);
        assert_eq!(flags & 0x0008, 0, "Stored entry must not set bit 3");
        let method = u16::from_le_bytes([hdr[8], hdr[9]]);
        assert_eq!(method, 0);

        prep.file.seek(SeekFrom::Start(0)).unwrap();
        let mut archive = zip::ZipArchive::new(prep.file).unwrap();
        assert_eq!(archive.by_index(0).unwrap().name().unwrap(), "0/hello.txt");
    }

    #[test]
    #[allow(deprecated)]
    fn localhost_sender_server_completes_ws_and_download() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sample.bin");
        let payload = vec![0x5Au8; 64 * 1024];
        std::fs::write(&src, &payload).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let prep = prepare_zip(&[src], &cancel).unwrap();
        let seen_progress = Arc::new(Mutex::new(Vec::<(u64, u64)>::new()));
        let seen_clone = Arc::clone(&seen_progress);
        let server = SenderServer::start(
            "TestPC".into(),
            "80f1".into(),
            prep,
            &[],
            Arc::new(|ip| ip.is_loopback()),
            Arc::clone(&cancel),
            Arc::new(move |done, total| {
                seen_clone.lock().unwrap().push((done, total));
            }),
        )
        .unwrap();

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client_cfg = Arc::new(
            ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyMtaServerCert))
                .with_no_client_auth(),
        );
        let port = server.port;
        let task_id = server.task_id.clone();

        let client_handle = thread::spawn(move || {
            let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let sname = ServerName::try_from("localhost").unwrap();
            let tls = StreamOwned::new(
                ClientConnection::new(Arc::clone(&client_cfg), sname.clone()).unwrap(),
                tcp,
            );
            let url = format!("wss://127.0.0.1:{port}/websocket");
            let (mut ws, _) = tungstenite::client(url, tls).unwrap();

            let ver = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(ver.name, "versionNegotiation");
            let mut ack = ver.make_ack(Some(serde_json::json!({"version": 2})));
            ack.id = 42;
            for _ in 0..2 {
                ws.send(Message::Text(ack.serialize().into())).unwrap();
            }

            let req = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(req.name, "sendRequest");
            assert_eq!(req.payload.as_ref().unwrap()["taskId"], task_id);
            let body = req.payload.as_ref().unwrap();
            assert_eq!(body["id"], task_id);
            assert_eq!(body["file"][0]["name"], "sample.bin");
            assert_eq!(body["file"][0]["size"], 65536);
            assert!(task_id.parse::<i64>().is_ok());
            ws.send(Message::Text(req.make_ack(None).serialize().into()))
                .unwrap();

            // Fetch ZIP payload
            let tcp_dl = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut tls_dl = StreamOwned::new(
                ClientConnection::new(client_cfg, sname).unwrap(),
                tcp_dl,
            );
            write!(
                tls_dl,
                "GET /download?taskId={task_id} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            tls_dl.flush().unwrap();
            let mut resp = Vec::new();
            tls_dl.read_to_end(&mut resp).unwrap();
            let split = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let body = &resp[split + 4..];
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap();
            let mut unzipped = Vec::new();
            archive.by_index(0).unwrap().read_to_end(&mut unzipped).unwrap();
            assert_eq!(unzipped.len(), 64 * 1024);

            let status = make_status(
                0,
                &TransferStatus {
                    task_id,
                    id: String::new(),
                    status_type: STATUS_OK,
                    reason: String::new(),
                },
            );
            ws.send(Message::Text(status.serialize().into())).unwrap();
            let ack = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(ack.msg_type, "ack");
            assert_eq!(ack.name, "status");
        });

        let out = server.wait_outcome(&cancel, Duration::from_secs(10));
        client_handle.join().unwrap();
        assert_eq!(out, SendOutcome::Done);
        assert!(!seen_progress.lock().unwrap().is_empty());
    }

    #[test]
    fn read_http_head_preserves_trailing_bytes() {
        let mut cursor =
            std::io::Cursor::new(b"GET /websocket HTTP/1.1\r\nHost: localhost\r\n\r\nTRAILING");
        let head = read_http_head(&mut cursor).unwrap();
        assert_eq!(head.method, "GET");
        assert_eq!(head.target, "/websocket");
        assert_eq!(head.headers, vec![("Host".to_owned(), "localhost".to_owned())]);
        let mut rest = Vec::new();
        cursor.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"TRAILING");
    }

    #[test]
    #[allow(deprecated)]
    fn sender_server_completes_when_ws_closes_after_download_finishes() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("close_after_dl.bin");
        std::fs::write(&src, vec![0xA5u8; 4096]).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let prep = prepare_zip(&[src], &cancel).unwrap();
        let server = SenderServer::start(
            "TestPC".into(),
            "12ab".into(),
            prep,
            &[],
            Arc::new(|ip| ip.is_loopback()),
            Arc::clone(&cancel),
            Arc::new(|_, _| {}),
        )
        .unwrap();

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client_cfg = Arc::new(
            ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyMtaServerCert))
                .with_no_client_auth(),
        );
        let port = server.port;
        let task_id = server.task_id.clone();

        let client_handle = thread::spawn(move || {
            let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let sname = ServerName::try_from("localhost").unwrap();
            let tls = StreamOwned::new(
                ClientConnection::new(Arc::clone(&client_cfg), sname.clone()).unwrap(),
                tcp,
            );
            let url = format!("wss://127.0.0.1:{port}/websocket");
            let (mut ws, _) = tungstenite::client(url, tls).unwrap();

            let ver = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            ws.send(Message::Text(
                ver.make_ack(Some(serde_json::json!({"version": 1})))
                    .serialize()
                    .into(),
            ))
            .unwrap();
            let req = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            ws.send(Message::Text(req.make_ack(None).serialize().into()))
                .unwrap();

            let tcp_dl = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut tls_dl = StreamOwned::new(
                ClientConnection::new(client_cfg, sname).unwrap(),
                tcp_dl,
            );
            write!(
                tls_dl,
                "GET /download?taskId={task_id} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            tls_dl.flush().unwrap();
            let mut resp = Vec::new();
            tls_dl.read_to_end(&mut resp).unwrap();
            assert!(resp.starts_with(b"HTTP/1.1 200 OK"));

            let _ = ws.close(None);
        });

        let out = server.wait_outcome(&cancel, Duration::from_secs(10));
        client_handle.join().unwrap();
        assert_eq!(out, SendOutcome::Done);
    }

    #[test]
    fn receive_from_peer_accept_and_decline_roundtrip_via_sender_server() {
        // Accept path
        let src_dir = tempfile::tempdir().unwrap();
        let save_dir = tempfile::tempdir().unwrap();
        let src_file = src_dir.path().join("photo.jpg");
        let payload = vec![0xABu8; 48 * 1024];
        std::fs::write(&src_file, &payload).unwrap();

        let cancel = Arc::new(AtomicBool::new(false));
        let prep = prepare_zip(&[src_file], &cancel).unwrap();
        let server = SenderServer::start(
            "Phone".into(),
            "80f1".into(),
            prep,
            &[],
            Arc::new(|ip| ip.is_loopback()),
            Arc::clone(&cancel),
            Arc::new(|_, _| {}),
        )
        .unwrap();
        let port = server.port;
        let save_path = save_dir.path().to_path_buf();
        let cancel_rx = Arc::clone(&cancel);

        let rx_thread = thread::spawn(move || {
            let mut progress = Vec::new();
            let outcome = receive_from_peer(
                "127.0.0.1",
                port,
                &save_path,
                &cancel_rx,
                |offer| offer.file_name == "photo.jpg" && offer.file_count == 1,
                |done, total| progress.push((done, total)),
            )
            .unwrap();
            (outcome, progress)
        });

        assert_eq!(
            server.wait_outcome(&cancel, Duration::from_secs(10)),
            SendOutcome::Done
        );
        let (rx_outcome, progress) = rx_thread.join().unwrap();
        assert_eq!(rx_outcome, ReceiveOutcome::Stored(vec!["photo.jpg".into()]));
        assert!(!progress.is_empty());
        assert_eq!(
            std::fs::read(save_dir.path().join("photo.jpg")).unwrap(),
            payload
        );

        // Decline path
        let src2 = src_dir.path().join("note.txt");
        std::fs::write(&src2, b"decline me").unwrap();
        let prep2 = prepare_zip(&[src2], &cancel).unwrap();
        let server2 = SenderServer::start(
            "Phone".into(),
            "80f2".into(),
            prep2,
            &[],
            Arc::new(|ip| ip.is_loopback()),
            Arc::clone(&cancel),
            Arc::new(|_, _| {}),
        )
        .unwrap();
        let port2 = server2.port;
        let save_path2 = save_dir.path().to_path_buf();
        let cancel_rx2 = Arc::clone(&cancel);
        let rx_decline = thread::spawn(move || {
            receive_from_peer(
                "127.0.0.1",
                port2,
                &save_path2,
                &cancel_rx2,
                |_| false,
                |_, _| {},
            )
            .unwrap()
        });
        assert_eq!(
            server2.wait_outcome(&cancel, Duration::from_secs(10)),
            SendOutcome::Declined
        );
        assert_eq!(rx_decline.join().unwrap(), ReceiveOutcome::Declined);
        assert!(!save_dir.path().join("note.txt").exists());
    }

    #[test]
    fn mta_client_verifier_accepts_distinct_ephemeral_certs() {
        let cert1 = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let cert2 = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let verifier = AcceptAnyMtaServerCert;
        let server_name = ServerName::try_from("192.168.49.1".to_owned()).unwrap();
        let now = UnixTime::now();
        verifier
            .verify_server_cert(cert1.cert.der(), &[], &server_name, &[], now)
            .unwrap();
        verifier
            .verify_server_cert(cert2.cert.der(), &[], &server_name, &[], now)
            .unwrap();
    }

    #[test]
    fn download_http_body_decodes_chunked_encoding_without_eof() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6;ext=1\r\n world\r\n0\r\n\r\nKEEPALIVE";
        let mut cursor = std::io::Cursor::new(&raw[..]);
        let mut dest = tempfile::tempfile().unwrap();
        let cancel = AtomicBool::new(false);
        let got = download_http_body_to_file(&mut cursor, &mut dest, 11, &cancel, &mut |_, _| {})
            .unwrap();
        assert_eq!(got, 11);
        let mut body = Vec::new();
        dest.read_to_end(&mut body).unwrap();
        assert_eq!(body, b"hello world");
        let mut rest = Vec::new();
        cursor.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"KEEPALIVE");
    }

    #[test]
    fn receive_error_reports_connect_stage_for_unreachable_peer() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let err = receive_from_peer("invalid host!", 8443, dir.path(), &cancel, |_| true, |_, _| {})
            .unwrap_err();
        assert_eq!(err.stage, "connect");
    }

    #[test]
    fn extract_zip_never_writes_outside_the_folder() {
        // None: refused. Some: saved inside the folder under this name.
        for (name, expected) in [
            ("0/../evil.txt", None),
            ("../evil.txt", None),
            ("0/..\\evil.txt", None),
            ("/evil.txt", Some("evil.txt")),
            ("0//evil.txt", None),
        ] {
            let mut tmp = tempfile::tempfile().unwrap();
            let mut writer = ZipWriter::new(&mut tmp);
            writer.start_file(name, SimpleFileOptions::default()).unwrap();
            writer.write_all(b"x").unwrap();
            writer.finish().unwrap();
            tmp.seek(SeekFrom::Start(0)).unwrap();

            let dest = tempfile::tempdir().unwrap();
            let saved = extract_zip_to_folder(&mut tmp, dest.path(), 1024, &AtomicBool::new(false));
            assert_eq!(saved.ok(), expected.map(|n| vec![n.to_owned()]), "{name}");
            let files = std::fs::read_dir(dest.path()).unwrap().count();
            assert_eq!(files, usize::from(expected.is_some()), "{name}");
        }
    }

    #[test]
    fn extract_zip_rejects_archives_exceeding_unpacked_budget() {
        let mut tmp = tempfile::tempfile().unwrap();
        {
            let mut writer = ZipWriter::new(&mut tmp);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            writer.start_file("0/big.bin", opts).unwrap();
            writer.write_all(&vec![0u8; 4096]).unwrap();
            writer.finish().unwrap();
        }
        tmp.seek(SeekFrom::Start(0)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);
        let err = extract_zip_to_folder(&mut tmp, dir.path(), 1024, &cancel).unwrap_err();
        assert!(err.contains("maximum unpacked size"), "{err}");
        assert!(!dir.path().join("big.bin").exists());
    }

    #[test]
    fn prepare_zip_populates_cat_share_text_for_single_small_utf8_txt_only() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = AtomicBool::new(false);

        let bom_txt = dir.path().join("note.txt");
        std::fs::write(&bom_txt, b"\xEF\xBB\xBFhello \xe4\xb8\xad\xe6\x96\x87").unwrap();
        let prep = prepare_zip(std::slice::from_ref(&bom_txt), &cancel).unwrap();
        assert_eq!(prep.specs[0].text_content.as_deref(), Some("hello 中文"));

        // Invalid UTF-8
        let bad_utf8 = dir.path().join("bad.txt");
        std::fs::write(&bad_utf8, b"\xff\xfe\xfd").unwrap();
        assert!(prepare_zip(&[bad_utf8], &cancel).unwrap().specs[0]
            .text_content
            .is_none());

        // NUL byte
        let nul_txt = dir.path().join("nul.txt");
        std::fs::write(&nul_txt, b"abc\0def").unwrap();
        assert!(prepare_zip(&[nul_txt], &cancel).unwrap().specs[0]
            .text_content
            .is_none());

        // Whitespace-only
        let ws_txt = dir.path().join("empty.txt");
        std::fs::write(&ws_txt, b"   \r\n  ").unwrap();
        assert!(prepare_zip(&[ws_txt], &cancel).unwrap().specs[0]
            .text_content
            .is_none());

        // > 64 KiB
        let big_txt = dir.path().join("big.txt");
        std::fs::write(&big_txt, vec![b'a'; MAX_OUTGOING_INLINE_TEXT_BYTES + 1]).unwrap();
        assert!(prepare_zip(&[big_txt], &cancel).unwrap().specs[0]
            .text_content
            .is_none());

        // Non-.txt extension
        let bin = dir.path().join("data.bin");
        std::fs::write(&bin, b"hello").unwrap();
        assert!(prepare_zip(std::slice::from_ref(&bin), &cancel).unwrap().specs[0]
            .text_content
            .is_none());

        // Multi-file batch
        let second = dir.path().join("second.txt");
        std::fs::write(&second, b"world").unwrap();
        let multi = prepare_zip(&[bom_txt, second], &cancel).unwrap();
        assert!(multi.specs.iter().all(|s| s.text_content.is_none()));

        // Directory containing a single .txt file must not emit inline catShareText
        let sub_dir = dir.path().join("sub");
        std::fs::create_dir(&sub_dir).unwrap();
        std::fs::write(sub_dir.join("inside.txt"), b"from directory").unwrap();
        let from_dir = prepare_zip(&[sub_dir], &cancel).unwrap();
        assert!(from_dir.specs[0].text_content.is_none());
    }

    #[test]
    fn prepare_urls_zip_embeds_cat_share_text_and_stored_zip_fallback() {
        let cancel = AtomicBool::new(false);
        let url = "https://example.com/share?id=42".to_owned();
        let mut prep = prepare_urls_zip(std::slice::from_ref(&url), &cancel).unwrap();
        assert_eq!(prep.specs.len(), 1);
        assert_eq!(prep.specs[0].name, "sharedText.txt");
        assert_eq!(prep.specs[0].mime_type, "text/plain");
        assert_eq!(prep.specs[0].text_content.as_deref(), Some(url.as_str()));

        let mut hdr = [0u8; 30];
        prep.file.read_exact(&mut hdr).unwrap();
        let flags = u16::from_le_bytes([hdr[6], hdr[7]]);
        assert_eq!(flags & 0x0008, 0, "Stored entry must not set bit 3");
        let method = u16::from_le_bytes([hdr[8], hdr[9]]);
        assert_eq!(method, 0);

        prep.file.seek(SeekFrom::Start(0)).unwrap();
        let mut archive = zip::ZipArchive::new(prep.file).unwrap();
        let mut entry = archive.by_index(0).unwrap();
        assert_eq!(entry.name().unwrap(), "0/sharedText.txt");
        let mut content = String::new();
        entry.read_to_string(&mut content).unwrap();
        assert_eq!(content, url);

        assert!(prepare_urls_zip(&["ftp://not-web".into(), "   ".into()], &cancel).is_err());
        assert!(
            prepare_urls_zip(&["https://example.com/ok".into(), "ftp://not-web".into()], &cancel)
                .is_err()
        );
    }

    #[test]
    fn safe_inline_text_filename_sanitizes_and_forces_txt_extension() {
        assert_eq!(safe_inline_text_filename("Shared Text", "hi"), "Shared Text.txt");
        assert_eq!(safe_inline_text_filename("evil.exe", "hi"), "evil.exe.txt");
        assert_eq!(safe_inline_text_filename("../../CON", "hi"), "_CON.txt");
        assert_eq!(safe_inline_text_filename("   ", "https://example.com/a"), "MTA v1 link.txt");
        assert_eq!(safe_inline_text_filename("", "\n  DEMO_PRIVATE_LINE  \n"), "MTA v1 text.txt");
        assert_eq!(safe_inline_text_filename("note.TXT", "body"), "note.TXT");
    }

    #[test]
    #[allow(deprecated)]
    fn receive_from_peer_ignores_cat_share_text_for_multi_file_and_downloads_zip() {
        let save_dir = tempfile::tempdir().unwrap();
        let tls_cfg = build_server_tls_config(&[]).unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let download_hit = Arc::new(AtomicBool::new(false));
        let dl_hit_srv = Arc::clone(&download_hit);

        let mut zip_buf = std::io::Cursor::new(Vec::<u8>::new());
        {
            let mut writer = ZipWriter::new(&mut zip_buf);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer.start_file("0/a.txt", opts).unwrap();
            writer.write_all(b"alpha").unwrap();
            writer.start_file("1/b.txt", opts).unwrap();
            writer.write_all(b"beta").unwrap();
            writer.finish().unwrap();
        }
        let zip_bytes = zip_buf.into_inner();
        let zip_for_srv = zip_bytes.clone();

        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let conn = ServerConnection::new(Arc::clone(&tls_cfg)).unwrap();
                let mut tls = StreamOwned::new(conn, stream);
                let head = read_http_head(&mut tls).unwrap();
                if head.target.starts_with("/websocket") {
                    let ws_key = head
                        .headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                        .map(|(_, v)| v.as_str())
                        .unwrap();
                    let accept_key = derive_accept_key(ws_key.as_bytes());
                    let resp = format!(
                        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_key}\r\n\r\n"
                    );
                    tls.write_all(resp.as_bytes()).unwrap();
                    tls.flush().unwrap();
                    let mut ws = WebSocket::from_raw_socket(tls, Role::Server, None);
                    ws.send(Message::Text(
                        make_version_negotiation(0, PROTOCOL_VERSION).serialize().into(),
                    ))
                    .unwrap();
                    let _vn_ack = ws.read().unwrap();
                    let req = SendRequest {
                        task_id: "t-multi-1".into(),
                        id: "t-multi-1".into(),
                        sender_id: "cafe".into(),
                        sender_name: "Mi 10S".into(),
                        file_name: "a.txt".into(),
                        mime_type: "text/plain".into(),
                        file_count: 2,
                        total_size: 9,
                        thumbnail: None,
                        cat_share_text: Some("should be ignored".into()),
                    };
                    ws.send(Message::Text(make_send_request(1, &req).serialize().into()))
                        .unwrap();
                    let _req_ack = ws.read().unwrap();
                    // Keep WS open while download arrives on the second connection.
                    thread::spawn(move || {
                        let status_raw = ws.read().unwrap();
                        let parsed = WsMessage::parse(status_raw.to_text().unwrap()).unwrap();
                        assert_eq!(parsed.name, "status");
                        let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
                    });
                } else if head.target.starts_with("/download") {
                    dl_hit_srv.store(true, Ordering::SeqCst);
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        zip_for_srv.len()
                    );
                    tls.write_all(header.as_bytes()).unwrap();
                    tls.write_all(&zip_for_srv).unwrap();
                    tls.flush().unwrap();
                }
            }
        });

        let cancel = AtomicBool::new(false);
        let outcome = receive_from_peer(
            "127.0.0.1",
            port,
            save_dir.path(),
            &cancel,
            |offer| {
                assert_eq!(offer.file_count, 2);
                assert!(offer.text_content.is_none());
                true
            },
            |_, _| {},
        )
        .unwrap();
        srv.join().unwrap();

        assert!(download_hit.load(Ordering::SeqCst), "multi-file batch must download ZIP");
        assert_eq!(outcome, ReceiveOutcome::Stored(vec!["a.txt".into(), "b.txt".into()]));
        assert_eq!(std::fs::read_to_string(save_dir.path().join("a.txt")).unwrap(), "alpha");
        assert_eq!(std::fs::read_to_string(save_dir.path().join("b.txt")).unwrap(), "beta");
    }

    #[test]
    #[allow(deprecated)]
    fn receive_from_peer_ignores_empty_or_whitespace_cat_share_text_and_downloads_zip() {
        for inline in ["", "   \r\n\t  "] {
            let save_dir = tempfile::tempdir().unwrap();
            let tls_cfg = build_server_tls_config(&[]).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let download_hit = Arc::new(AtomicBool::new(false));
            let dl_hit_srv = Arc::clone(&download_hit);
            let inline_owned = inline.to_owned();

            let mut zip_buf = std::io::Cursor::new(Vec::<u8>::new());
            {
                let mut writer = ZipWriter::new(&mut zip_buf);
                let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
                writer.start_file("0/real.txt", opts).unwrap();
                writer.write_all(b"real zip content").unwrap();
                writer.finish().unwrap();
            }
            let zip_bytes = zip_buf.into_inner();

            let srv = thread::spawn(move || {
                for _ in 0..2 {
                    let (stream, _) = listener.accept().unwrap();
                    let conn = ServerConnection::new(Arc::clone(&tls_cfg)).unwrap();
                    let mut tls = StreamOwned::new(conn, stream);
                    let head = read_http_head(&mut tls).unwrap();
                    if head.target.starts_with("/websocket") {
                        let ws_key = head
                            .headers
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                            .map(|(_, v)| v.as_str())
                            .unwrap();
                        let accept_key = derive_accept_key(ws_key.as_bytes());
                        let resp = format!(
                            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_key}\r\n\r\n"
                        );
                        tls.write_all(resp.as_bytes()).unwrap();
                        tls.flush().unwrap();
                        let mut ws = WebSocket::from_raw_socket(tls, Role::Server, None);
                        ws.send(Message::Text(
                            make_version_negotiation(0, PROTOCOL_VERSION).serialize().into(),
                        ))
                        .unwrap();
                        let _vn_ack = ws.read().unwrap();
                        let req = SendRequest {
                            task_id: "t-empty-1".into(),
                            id: "t-empty-1".into(),
                            sender_id: "cafe".into(),
                            sender_name: "Mi 10S".into(),
                            file_name: "real.txt".into(),
                            mime_type: "text/plain".into(),
                            file_count: 1,
                            total_size: 16,
                            thumbnail: None,
                            cat_share_text: Some(inline_owned.clone()),
                        };
                        ws.send(Message::Text(make_send_request(1, &req).serialize().into()))
                            .unwrap();
                        let _req_ack = ws.read().unwrap();
                        thread::spawn(move || {
                            let status_raw = ws.read().unwrap();
                            let parsed = WsMessage::parse(status_raw.to_text().unwrap()).unwrap();
                            let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
                        });
                    } else if head.target.starts_with("/download") {
                        dl_hit_srv.store(true, Ordering::SeqCst);
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            zip_bytes.len()
                        );
                        tls.write_all(header.as_bytes()).unwrap();
                        tls.write_all(&zip_bytes).unwrap();
                        tls.flush().unwrap();
                    }
                }
            });

            let cancel = AtomicBool::new(false);
            let outcome = receive_from_peer(
                "127.0.0.1",
                port,
                save_dir.path(),
                &cancel,
                |offer| {
                    assert!(offer.text_content.is_none());
                    true
                },
                |_, _| {},
            )
            .unwrap();
            srv.join().unwrap();

            assert!(download_hit.load(Ordering::SeqCst), "empty/blank catShareText must download ZIP");
            assert_eq!(outcome, ReceiveOutcome::Stored(vec!["real.txt".into()]));
            assert_eq!(
                std::fs::read_to_string(save_dir.path().join("real.txt")).unwrap(),
                "real zip content"
            );
        }
    }

    #[test]
    #[allow(deprecated)]
    fn receive_from_peer_inline_text_never_leaks_body_into_filename_or_error() {
        let secret = "DEMO_PRIVATE_LINE\nsecond line";
        let spawn_ws_server = || {
            let tls_cfg = build_server_tls_config(&[]).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let download_hit = Arc::new(AtomicBool::new(false));
            let dl_hit_srv = Arc::clone(&download_hit);
            let handle = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let conn = ServerConnection::new(tls_cfg).unwrap();
                let mut tls = StreamOwned::new(conn, stream);
                let head = read_http_head(&mut tls).unwrap();
                if head.target.starts_with("/download") {
                    dl_hit_srv.store(true, Ordering::SeqCst);
                    return;
                }
                let ws_key = head
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                    .map(|(_, v)| v.as_str())
                    .unwrap();
                let accept_key = derive_accept_key(ws_key.as_bytes());
                let resp = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_key}\r\n\r\n"
                );
                tls.write_all(resp.as_bytes()).unwrap();
                tls.flush().unwrap();
                let mut ws = WebSocket::from_raw_socket(tls, Role::Server, None);
                ws.send(Message::Text(
                    make_version_negotiation(0, PROTOCOL_VERSION).serialize().into(),
                ))
                .unwrap();
                let _vn_ack = ws.read().unwrap();
                let req = SendRequest {
                    task_id: "t-priv-1".into(),
                    id: "t-priv-1".into(),
                    sender_id: "cafe".into(),
                    sender_name: "Mi 10S".into(),
                    file_name: String::new(),
                    mime_type: "text/plain".into(),
                    file_count: 1,
                    total_size: secret.len() as u64,
                    thumbnail: None,
                    cat_share_text: Some(secret.to_owned()),
                };
                ws.send(Message::Text(make_send_request(1, &req).serialize().into()))
                    .unwrap();
                let _req_ack = ws.read().unwrap();
                if let Ok(Message::Text(raw)) = ws.read() {
                    if let Some(parsed) = WsMessage::parse(raw.as_str()) {
                        let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
                    }
                }
            });
            (port, download_hit, handle)
        };

        // Valid destination: fixed placeholder filename, no /download hit.
        let save_dir = tempfile::tempdir().unwrap();
        let (port, dl_hit, srv) = spawn_ws_server();
        let cancel = AtomicBool::new(false);
        let outcome = receive_from_peer(
            "127.0.0.1",
            port,
            save_dir.path(),
            &cancel,
            |offer| {
                assert_eq!(offer.file_name, "MTA v1 text.txt");
                assert_eq!(offer.text_content.as_deref(), Some(secret));
                true
            },
            |_, _| {},
        )
        .unwrap();
        srv.join().unwrap();
        assert!(!dl_hit.load(Ordering::SeqCst));
        assert_eq!(outcome, ReceiveOutcome::Stored(vec!["MTA v1 text.txt".into()]));
        assert_eq!(
            std::fs::read_to_string(save_dir.path().join("MTA v1 text.txt")).unwrap(),
            secret
        );

        // Failing destination (regular file instead of directory): error must not leak body or filename.
        let blocker_dir = tempfile::tempdir().unwrap();
        let blocker_file = blocker_dir.path().join("not-a-dir");
        std::fs::write(&blocker_file, b"x").unwrap();
        let (port2, _dl_hit2, srv2) = spawn_ws_server();
        let err = receive_from_peer(
            "127.0.0.1",
            port2,
            &blocker_file,
            &cancel,
            |_| true,
            |_, _| {},
        )
        .unwrap_err();
        let _ = srv2.join();
        assert_eq!(err.stage, "unpack");
        assert!(!err.reason.contains("DEMO_PRIVATE_LINE"), "{err}");
        assert!(!err.reason.contains("MTA v1 text.txt"), "{err}");
    }

    #[test]
    #[allow(deprecated)]
    fn receive_from_peer_handles_cat_share_text_without_download_accept_and_decline() {
        let run_case = |accept: bool| -> (ReceiveOutcome, i32, bool) {
            let save_dir = tempfile::tempdir().unwrap();
            let tls_cfg = build_server_tls_config(&[]).unwrap();
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let text = "你好 MTA v1\n第二行 https://example.com/x".to_owned();
            let text_for_srv = text.clone();
            let download_hit = Arc::new(AtomicBool::new(false));
            let dl_hit_srv = Arc::clone(&download_hit);

            let srv = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let conn = ServerConnection::new(tls_cfg).unwrap();
                let mut tls = StreamOwned::new(conn, stream);
                let head = read_http_head(&mut tls).unwrap();
                if head.target.starts_with("/download") {
                    dl_hit_srv.store(true, Ordering::SeqCst);
                    return -1;
                }
                let ws_key = head
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
                    .map(|(_, v)| v.as_str())
                    .unwrap();
                let accept_key = derive_accept_key(ws_key.as_bytes());
                let resp = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept_key}\r\n\r\n"
                );
                tls.write_all(resp.as_bytes()).unwrap();
                tls.flush().unwrap();
                let mut ws = WebSocket::from_raw_socket(tls, Role::Server, None);
                ws.send(Message::Text(make_version_negotiation(0, PROTOCOL_VERSION).serialize().into()))
                    .unwrap();
                let _vn_ack = ws.read().unwrap();
                let req = SendRequest {
                    task_id: "t-text-1".into(),
                    id: "t-text-1".into(),
                    sender_id: "cafe".into(),
                    sender_name: "Mi 10S".into(),
                    file_name: "evil.exe".into(),
                    mime_type: "text/plain".into(),
                    file_count: 1,
                    total_size: text_for_srv.len() as u64,
                    thumbnail: None,
                    cat_share_text: Some(text_for_srv),
                };
                ws.send(Message::Text(make_send_request(1, &req).serialize().into()))
                    .unwrap();
                let _req_ack = ws.read().unwrap();
                let status_raw = ws.read().unwrap();
                let parsed = WsMessage::parse(status_raw.to_text().unwrap()).unwrap();
                assert_eq!(parsed.name, "status");
                let st: TransferStatus =
                    serde_json::from_value(parsed.payload.clone().unwrap()).unwrap();
                let _ = ws.send(Message::Text(parsed.make_ack(None).serialize().into()));
                st.status_type
            });

            let cancel = AtomicBool::new(false);
            let outcome = receive_from_peer(
                "127.0.0.1",
                port,
                save_dir.path(),
                &cancel,
                |offer| {
                    assert_eq!(offer.file_name, "evil.exe.txt");
                    assert_eq!(offer.text_content.as_deref(), Some(text.as_str()));
                    accept
                },
                |_, _| {},
            )
            .unwrap();
            let status_code = srv.join().unwrap();
            if accept {
                let saved = std::fs::read_to_string(save_dir.path().join("evil.exe.txt")).unwrap();
                assert_eq!(saved, text);
            } else {
                assert!(!save_dir.path().join("evil.exe.txt").exists());
            }
            (outcome, status_code, download_hit.load(Ordering::SeqCst))
        };

        let (acc_out, acc_status, acc_dl) = run_case(true);
        assert_eq!(acc_out, ReceiveOutcome::Stored(vec!["evil.exe.txt".into()]));
        assert_eq!(acc_status, STATUS_OK);
        assert!(!acc_dl, "inline catShareText must not request /download");

        let (dec_out, dec_status, dec_dl) = run_case(false);
        assert_eq!(dec_out, ReceiveOutcome::Declined);
        assert_eq!(dec_status, STATUS_USER_REFUSE);
        assert!(!dec_dl);
    }

    #[test]
    #[allow(deprecated)]
    fn oem_receiver_ignoring_cat_share_text_still_downloads_zip_fallback() {
        let cancel = Arc::new(AtomicBool::new(false));
        let url = "https://example.com/fallback".to_owned();
        let prep = prepare_urls_zip(std::slice::from_ref(&url), &cancel).unwrap();
        let server = SenderServer::start(
            "TestPC".into(),
            "80f9".into(),
            prep,
            &[],
            Arc::new(|ip| ip.is_loopback()),
            Arc::clone(&cancel),
            Arc::new(|_, _| {}),
        )
        .unwrap();

        let _ = rustls::crypto::ring::default_provider().install_default();
        let client_cfg = Arc::new(
            ClientConfig::builder()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnyMtaServerCert))
                .with_no_client_auth(),
        );
        let port = server.port;
        let task_id = server.task_id.clone();

        let client_handle = thread::spawn(move || {
            let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let sname = ServerName::try_from("localhost").unwrap();
            let tls = StreamOwned::new(
                ClientConnection::new(Arc::clone(&client_cfg), sname.clone()).unwrap(),
                tcp,
            );
            let (mut ws, _) =
                tungstenite::client(format!("wss://127.0.0.1:{port}/websocket"), tls).unwrap();

            let ver = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            ws.send(Message::Text(
                ver.make_ack(Some(serde_json::json!({"version": 1})))
                    .serialize()
                    .into(),
            ))
            .unwrap();
            let req = WsMessage::parse(ws.read().unwrap().to_text().unwrap()).unwrap();
            assert_eq!(req.payload.as_ref().unwrap()["catShareText"], url);
            ws.send(Message::Text(req.make_ack(None).serialize().into()))
                .unwrap();

            // Ignore catShareText and download the Stored ZIP fallback.
            let tcp_dl = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let mut tls_dl = StreamOwned::new(
                ClientConnection::new(client_cfg, sname).unwrap(),
                tcp_dl,
            );
            write!(
                tls_dl,
                "GET /download?taskId={task_id} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            tls_dl.flush().unwrap();
            let mut resp = Vec::new();
            tls_dl.read_to_end(&mut resp).unwrap();
            let split = resp.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let body = &resp[split + 4..];
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap();
            let mut content = String::new();
            archive.by_index(0).unwrap().read_to_string(&mut content).unwrap();
            assert_eq!(content, url);

            let status = make_status(
                0,
                &TransferStatus {
                    task_id,
                    id: String::new(),
                    status_type: STATUS_OK,
                    reason: String::new(),
                },
            );
            ws.send(Message::Text(status.serialize().into())).unwrap();
            let _ack = ws.read().unwrap();
        });

        assert_eq!(server.wait_outcome(&cancel, Duration::from_secs(10)), SendOutcome::Done);
        client_handle.join().unwrap();
    }
}
