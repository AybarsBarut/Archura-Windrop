// SPDX-License-Identifier: GPL-2.0-only
//! AirDrop HTTPS receiver: binds on awdl0 (or ::1 in loopback mode), announces
//! `_airdrop._tcp.local` over mDNS, and streams `/Discover`, `/Ask`, `/Upload`
//! directly to the destination folder without temporary archive files.

use crate::beacon::Beacon;
use crate::engine::{Accepted, Announced, Events, Incoming, Settings, ASK_LONGEST};
use crate::extract::{Budget, Extractor, StoreError, MAX_ARCHIVE_MEMBERS};
use crate::http::{self, BodyError, Conn, Framing, Head, MAX_CHUNK_LINE_BYTES};
use crate::zip;
use crate::identity;
use crate::mdns;
use crate::common::{names, store};
use plist::Value as PlistValue;
use regex::Regex;
use socket2::{Domain, Protocol, SockRef, Socket, Type};
use std::collections::HashSet;
use std::io;
use std::net::{Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinHandle;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;

mod disk;
mod reserve;
pub(crate) use reserve::Lease;

pub const SERVICE_TYPE: &str = "_airdrop._tcp.local";
pub const DEFAULT_INTERFACE: &str = "awdl0";
pub const DEFAULT_PORT: u16 = 8771;
pub const DEFAULT_FLAGS: u32 = 0x3fb;
pub const DEFAULT_MODEL: &str = "MacBookPro18,3";
pub const DEFAULT_MAX_RECEIVE_PERCENT: u64 = 30;
pub const DECLINED_STATUS: u16 = 401;
pub const MAX_NAME_CHARS: usize = 63;
pub const MAX_CONCURRENT_UPLOADS: usize = 2;
pub const READ_IDLE_TIMEOUT: Duration = Duration::from_secs(120);
pub const INITIAL_READ: Duration = Duration::from_secs(60);
pub const MIN_READ_BYTES_PER_SECOND: f64 = 64.0 * 1024.0;
pub const COMPLETE_CHUNK_WAIT: Duration = Duration::from_millis(40);
pub const END_MARKER_WAIT: Duration = Duration::from_millis(500);
pub const MAX_METADATA_BYTES: u64 = 1024 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

/// Media capabilities advertised in `/Discover` and `/Ask` responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaMode {
    /// Version 1 baseline: iPhone transcodes HEIC to JPEG and HEVC to H.264.
    #[default]
    Compatible,
    /// Version 3 codecs only: iPhone keeps HEVC/ProRes videos lossless without
    /// slow on-device transcoding, while still converting HEIC photos to JPEG
    /// because `ContainerFormats` (`public.heif-standard`) is omitted.
    Split,
    /// Full Version 3 capabilities: iPhone sends original HEIC photos, Live Photos,
    /// and HEVC/ProRes videos untouched.
    Original,
}

impl MediaMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "original" => Self::Original,
            "split" => Self::Split,
            _ => Self::Compatible,
        }
    }

    pub fn capabilities(self) -> &'static [u8] {
        match self {
            Self::Compatible => MEDIA_CAPABILITIES,
            Self::Split => MEDIA_CAPABILITIES_SPLIT,
            Self::Original => MEDIA_CAPABILITIES_ORIGINAL,
        }
    }
}

const MEDIA_CAPABILITIES: &[u8] = br#"{"Version":1}"#;
/// Apple PFMediaCapabilities v3 codecs-only profile: advertises hardware HEVC
/// and ProRes decode while omitting `public.heif-standard` and Live Photo keys,
/// so iOS avoids slow video transcoding yet converts HEIC photos to JPEG.
const MEDIA_CAPABILITIES_SPLIT: &[u8] =
    br#"{"SupportsAdjustmentBaseResources":true,"Version":3,"Codecs":{"hvc1":{"Profiles":{"VTIsHDRAllowedOnDevice":true,"VTSupportedProfiles":[1,2,3,4],"VTDoViIsHardwareAccelerated":true,"VTDoViSupportedLevels":["01","02","03","04","05","06","07","08","09"],"VTPerProfileSupport":{"1":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"2":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"3":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"4":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186}},"VTDoViSupportedProfiles":["05","08"]}},"CodecSupport":{"VTIsHDRAllowedOnDevice":true,"VTCodecSupportDict":{"hvc1":{"VTIsHDRAllowedOnDevice":true,"VTPerProfileSupport":{"1":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"2":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"3":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"4":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186}},"VTSupportedProfiles":[1,2,3,4]},"apcs":{"VTIsHardwareAccelerated":true},"apcn":{"VTIsHardwareAccelerated":true},"apch":{"VTIsHardwareAccelerated":true},"apco":{"VTIsHardwareAccelerated":true},"ap4x":{"VTIsHardwareAccelerated":true},"ap4h":{"VTIsHardwareAccelerated":true}}}}}"#;
/// Apple PFMediaCapabilities v3, as a live iOS 26 iPhone and Apple Silicon Mac answer
/// /Discover (#444). iOS ignores the old Version 1 keys and transcodes HEIC to JPEG
/// and HEVC to H.264 before /Ask.
const MEDIA_CAPABILITIES_ORIGINAL: &[u8] =
    br#"{"SupportsAdjustmentBaseResources":true,"Version":3,"Codecs":{"hvc1":{"Profiles":{"VTIsHDRAllowedOnDevice":true,"VTSupportedProfiles":[1,2,3,4],"VTDoViIsHardwareAccelerated":true,"VTDoViSupportedLevels":["01","02","03","04","05","06","07","08","09"],"VTPerProfileSupport":{"1":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"2":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"3":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"4":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186}},"VTDoViSupportedProfiles":["05","08"]}},"CodecSupport":{"VTIsHDRAllowedOnDevice":true,"VTCodecSupportDict":{"hvc1":{"VTIsHDRAllowedOnDevice":true,"VTPerProfileSupport":{"1":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"2":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"3":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186},"4":{"VTMaxPlaybackLevel":186,"VTIsHardwareAccelerated":true,"VTMaxDecodeLevel":186}},"VTSupportedProfiles":[1,2,3,4]},"apcs":{"VTIsHardwareAccelerated":true},"apcn":{"VTIsHardwareAccelerated":true},"apch":{"VTIsHardwareAccelerated":true},"apco":{"VTIsHardwareAccelerated":true},"ap4x":{"VTIsHardwareAccelerated":true},"ap4h":{"VTIsHardwareAccelerated":true}}}},"ContainerFormats":{"public.heif-standard":{"HeifSubtypes":["public.avci","public.avif","public.heic","public.heics","public.heif"]}},"Vendor":{"com.apple":{"LivePhotoFormatVersion":"1","AssetBundleFormatVersion":"1"}}}"#;

static UPLOAD_SLOTS: OnceLock<Arc<Semaphore>> = OnceLock::new();

fn upload_slots() -> &'static Arc<Semaphore> {
    UPLOAD_SLOTS.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_UPLOADS)))
}

pub fn spare_ports() -> Vec<u16> {
    (8771..8780).chain(18771..18780).chain(28771..28780).collect()
}

pub fn valid_name(name: &str) -> Result<String, String> {
    if name.is_empty() || names::has_unsafe_char(name) || name.chars().count() > MAX_NAME_CHARS {
        return Err(format!("1-{MAX_NAME_CHARS} characters, no path separators or control characters"));
    }
    Ok(name.to_string())
}

pub fn valid_model(model: &str) -> Result<String, String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[A-Za-z]+[0-9]+,[0-9]+$").unwrap());
    if !re.is_match(model) {
        return Err("an Apple model identifier such as MacBookPro18,3".into());
    }
    Ok(model.to_string())
}

pub fn valid_percent(v: u64) -> Result<u64, String> {
    if !(1..=90).contains(&v) {
        return Err("an integer from 1 to 90".into());
    }
    Ok(v)
}

pub fn expand_user(raw: &str) -> PathBuf {
    if raw == "~" || raw.starts_with("~/") || raw.starts_with("~\\") {
        let home = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);
        if let Some(h) = home {
            return if raw.len() <= 2 { h } else { h.join(&raw[2..]) };
        }
    }
    PathBuf::from(raw)
}

pub fn valid_dir(raw: &str) -> Result<PathBuf, String> {
    let expanded = expand_user(raw);
    let dest = std::fs::canonicalize(&expanded).unwrap_or(expanded);
    #[cfg(windows)]
    let dest = {
        let s = dest.to_string_lossy();
        if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else if let Some(plain) = s.strip_prefix(r"\\?\") {
            PathBuf::from(plain)
        } else {
            dest
        }
    };
    if !dest.is_dir() {
        return Err(format!("{} is not an existing directory", dest.display()));
    }
    Ok(dest)
}

pub fn is_web_link(item: &str) -> bool {
    let lower = item.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) || store::link_breaking(item) {
        return false;
    }
    let rest = item.split_once("://").map(|x| x.1).unwrap_or("");
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty()
}

const SHARED_TEXT: &str = "shared-text.txt";

/// Only a batch consisting entirely of URLs represents shortcuts. Keep original
/// whitespace and order when a share contains a caption or free-form text.
fn shared_items(ask: &plist::Dictionary, has_files: bool) -> (Vec<String>, Option<String>) {
    let Some(items) = ask.get("Items").and_then(|v| v.as_array()) else {
        return (Vec::new(), None);
    };
    let contains_web_link = |s: &str| {
        let lower = s.to_ascii_lowercase();
        lower.contains("http://") || lower.contains("https://")
    };
    let mut parts = Vec::new();
    for item in items {
        if let Some(s) = item.as_string() {
            parts.push(s);
        } else if let Some(dict) = item.as_dictionary() {
            for (key, value) in dict {
                let Some(s) = value.as_string() else { continue };
                // Metadata such as a type identifier is not part of the payload.
                if matches!(key.to_ascii_lowercase().as_str(), "text" | "title" | "string" | "public.plain-text")
                    || contains_web_link(s)
                {
                    parts.push(s);
                }
            }
        }
    }
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    let mut mixed = false;
    for part in &parts {
        let url = part.trim_start_matches('\u{feff}').trim();
        if url.is_empty() {
            continue;
        }
        if names::is_sendable_url(url) && !url.contains(['<', '>', '"']) {
            if seen.insert(url) {
                urls.push(url.to_owned());
            }
        } else {
            mixed = true;
        }
    }
    if mixed {
        // File-only offers can also carry descriptive strings in Items.
        if has_files && !parts.iter().any(|s| contains_web_link(s)) {
            return (Vec::new(), None);
        }
        return (Vec::new(), Some(parts.join("\n")));
    }
    (urls, None)
}

fn store_shared_text(dest: &std::path::Path, text: &str) -> io::Result<String> {
    use std::io::Write;
    let (name, mut file) = store::open_new(dest, SHARED_TEXT)?;
    let path = dest.join(&name);
    if let Err(e) = file.write_all(text.as_bytes()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    drop(file);
    store::mark_as_downloaded(&path);
    Ok(name)
}

fn save_preview_icon(ask: &plist::Dictionary, key: &str) -> String {
    let Some(icon) = ask.get("FileIcon").and_then(|v| v.as_data()) else {
        return String::new();
    };
    if icon.len() < 16 || icon.len() > MAX_PREVIEW_BYTES {
        return String::new();
    }
    let ext = if icon.starts_with(&[0xff, 0xd8, 0xff]) {
        ".jpg"
    } else if icon.starts_with(b"\x89PNG\r\n\x1a\n") {
        ".png"
    } else if icon.starts_with(b"\x00\x00\x00\x0cjP  ") || icon.starts_with(&[0xff, 0x4f, 0xff, 0x51]) {
        ".jp2"
    } else {
        return String::new();
    };
    let root = std::env::temp_dir().join("windrop-previews");
    if std::fs::create_dir_all(&root).is_err() {
        return String::new();
    }
    let clean = root.clone();
    tokio::task::spawn_blocking(move || {
    if let Ok(entries) = std::fs::read_dir(&clean) {
        let mut items: Vec<(std::time::SystemTime, PathBuf)> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| {
                let p = e.path();
                if !e.file_name().to_string_lossy().starts_with("ask-") || !e.file_type().ok()?.is_file() {
                    return None;
                }
                let m = e.metadata().ok()?.modified().ok()?;
                Some((m, p))
            })
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.0));
        for (_, stale) in items.into_iter().skip(24) {
            let _ = std::fs::remove_file(stale);
        }
    }
    });
    let out = root.join(format!("ask-{}-{}{}", names::safe_name(key, "icon"), uuid::Uuid::new_v4(), ext));
    use std::io::Write;
    if std::fs::File::create_new(&out).and_then(|mut f| f.write_all(icon)).is_ok() {
        out.to_string_lossy().into_owned()
    } else {
        String::new()
    }
}

pub(crate) fn set_send_budget(sock: &TcpStream, cap: usize) {
    let r = SockRef::from(sock);
    let target = windrop_transfer::tuning::size("airdrop", "tcpSend").min(cap);
    let _ = r.set_send_buffer_size(target);
    if let (Ok(tx), Ok(rx)) = (r.send_buffer_size(), r.recv_buffer_size()) {
        windrop_transfer::tuning::socket_observed(tx, rx);
    }
}

pub fn tune_socket(sock: &TcpStream) {
    let _ = sock.set_nodelay(true);
    let r = SockRef::from(sock);
    use windrop_transfer::tuning;
    let ceiling = if crate::control::pressure() { 2 * 1024 * 1024 } else { 8 * 1024 * 1024 };
    let _ = r.set_recv_buffer_size(tuning::size("airdrop","tcpReceive").min(ceiling));
    let _ = r.set_send_buffer_size(tuning::size("airdrop","tcpSend").min(ceiling));
    if let (Ok(tx),Ok(rx))=(r.send_buffer_size(),r.recv_buffer_size()){
        tuning::socket_observed(tx,rx);
    }
}

fn is_port_blocked(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied)
        || matches!(e.raw_os_error(), Some(10013 | 10048))
}

fn bind_spare(preferred: u16) -> io::Result<(TcpListener, u16)> {
    let mut ports = vec![preferred];
    for p in spare_ports() {
        if p != preferred {
            ports.push(p);
        }
    }
    let last_idx = ports.len() - 1;
    for (i, port) in ports.into_iter().enumerate() {
        let sock = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
        sock.set_only_v6(true)?;
        // Leave SO_REUSEADDR off so a bound or Hyper-V excluded port is reported honestly.
        let _ = sock.set_reuse_address(false);
        match sock.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into()) {
            Ok(()) => {
                sock.listen(128)?;
                sock.set_nonblocking(true)?;
                let listener = TcpListener::from_std(sock.into())?;
                return Ok((listener, port));
            }
            Err(e) if is_port_blocked(&e) && i < last_idx => {
                log::warn!("port {port} unavailable ({e}), trying the next");
            }
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

pub struct Receiving {
    events: Arc<Events>,
    settings: Settings,
    incoming: Arc<Incoming>,
    tls: Arc<ServerConfig>,
    loopback: bool,
    stop_tx: Option<watch::Sender<bool>>,
    accept_task: Option<JoinHandle<()>>,
    announcer_task: Option<JoinHandle<()>>,
    address_tx: Option<watch::Sender<Ipv6Addr>>,
    index: u32,
    beacon: Option<tokio::task::JoinHandle<Beacon>>,
    said: Option<(bool, Option<String>)>,
}

impl Receiving {
    pub fn new(events: Arc<Events>, settings: Settings, incoming: Arc<Incoming>, tls: Arc<ServerConfig>, loopback: bool) -> Self {
        Receiving {
            events,
            settings,
            incoming,
            tls,
            loopback,
            stop_tx: None,
            accept_task: None,
            announcer_task: None,
            address_tx: None,
            index: 0,
            beacon: None,
            said: None,
        }
    }

    pub fn active(&self) -> bool {
        self.stop_tx.is_some()
    }

    /// The link-local address rotated on the same interface (a hot MAC
    /// rotation, #440). The listener is on [::] and connections in flight
    /// stay up: only the announced AAAA changes. False when not receiving
    /// here, and the caller restarts instead.
    pub fn update_address(&mut self, index: u32, address: Ipv6Addr) -> bool {
        if self.stop_tx.is_none() || index != self.index {
            return false;
        }
        let Some(tx) = &self.address_tx else { return false };
        if tx.send(address).is_err() {
            return false;
        }
        let port = self.settings.lock().unwrap_or_else(|e| e.into_inner()).port;
        log::info!("receiving address rotated on ifIndex {index} -> {address} (port {port} kept)");
        true
    }

    fn say(&mut self, on: bool, reason: Option<&str>, port: u16) {
        let key = (on, reason.map(str::to_string));
        if self.said.as_ref() != Some(&key) {
            self.said = Some(key);
            self.events.say("receiving", serde_json::json!({"on": on, "reason": reason, "port": port}));
        }
    }

    pub fn start(&mut self, index: u32, address: Ipv6Addr) -> bool {
        if self.stop_tx.is_some() {
            return true;
        }
        let (preferred_port, flags, name, dest) = {
            let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            s.interface_index = index;
            (s.port, s.flags, s.name.clone(), s.dest.clone())
        };
        let (listener, port) = match bind_spare(preferred_port) {
            Ok(x) => x,
            Err(e) => {
                let held = e.kind() == io::ErrorKind::AddrInUse || e.raw_os_error() == Some(10048);
                let reason = if held { "port_held".to_string() } else { e.to_string() };
                self.say(false, Some(&reason), preferred_port);
                return false;
            }
        };
        self.settings.lock().unwrap_or_else(|e| e.into_inner()).port = port;
        self.index = index;
        let (stop_tx, stop_rx) = watch::channel(false);
        self.stop_tx = Some(stop_tx);

        let acceptor = TlsAcceptor::from(self.tls.clone());
        let settings = self.settings.clone();
        let incoming = self.incoming.clone();
        let loopback = self.loopback;
        let mut accept_stop = stop_rx.clone();
        self.accept_task = Some(tokio::spawn(async move {
            let connections = Arc::new(Semaphore::new(12));
            loop {
                let accepted = tokio::select! {
                    r = listener.accept() => r,
                    _ = accept_stop.changed() => break,
                };
                let (tcp, peer) = match accepted {
                    Ok(x) => x,
                    Err(e) => {
                        log::debug!("receiver accept error: {e}");
                        continue;
                    }
                };
                let SocketAddr::V6(v6) = peer else { continue };
                let ok_scope = if loopback { v6.ip().is_loopback() } else { v6.scope_id() == index };
                if !ok_scope {
                    continue;
                }
                let Ok(session) = connections.clone().try_acquire_owned() else { continue };
                let Ok(buffers) = crate::control::memory().try_acquire_many(2) else { continue };
                let peer_ip = v6.ip().to_string();
                log::info!("connection from [{peer_ip}]:{}", v6.port());
                tune_socket(&tcp);
                let acc_clone = acceptor.clone();
                let st_clone = settings.clone();
                let inc_clone = incoming.clone();
                let conn_stop = accept_stop.clone();
                tokio::spawn(async move {
                    let _limits = (session, buffers);
                    serve_tls(tcp, v6, peer_ip, acc_clone, st_clone, inc_clone, conn_stop).await;
                });
            }
        }));

        if !self.loopback {
            let service_id = std::env::var("WINDROP_SERVICE_ID")
                .ok()
                .filter(|v| !v.is_empty())
                .unwrap_or_else(|| hex::encode(rand::random::<[u8; 6]>()));
            let svc = mdns::Service::new(
                SERVICE_TYPE,
                &name,
                &format!("{service_id}.local"),
                address,
                port,
                &format!("flags={flags}"),
            );
            let rx = stop_rx;
            let (address_tx, address_rx) = watch::channel(address);
            self.address_tx = Some(address_tx);
            self.announcer_task = Some(tokio::spawn(mdns::announce(svc, index, rx, address_rx)));
        }

        log::info!("receiving as {name} on port {port} into {}", dest.display());
        if std::env::var("WINDROP_BLE_STANDBY").as_deref() == Ok("1") {
            self.beacon = Some(tokio::task::spawn_blocking(|| Beacon::acquire(false)));
        }
        self.say(true, None, port);
        true
    }

    pub async fn stop(&mut self, reason: Option<&str>) {
        if let Some(b) = self.beacon.take() {
            // Await the handle off the command path, then join the COM
            // publisher thread on the blocking pool, never the reactor.
            tokio::spawn(async move {
                if let Ok(lease) = b.await {
                    let _ = tokio::task::spawn_blocking(move || drop(lease)).await;
                }
            });
        }
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
            self.address_tx = None;
            for mut task in [self.announcer_task.take(), self.accept_task.take()].into_iter().flatten() {
                if tokio::time::timeout(Duration::from_secs(2), &mut task).await.is_err() {
                    task.abort();
                    let _ = task.await;
                }
            }
            let port = self.settings.lock().unwrap_or_else(|e| e.into_inner()).port;
            self.say(false, reason, port);
        }
    }
}

async fn serve_tls(
    tcp: TcpStream,
    peer_addr: std::net::SocketAddrV6,
    peer_ip: String,
    acceptor: TlsAcceptor,
    settings: Settings,
    incoming: Arc<Incoming>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let peer_port = peer_addr.port();
    let tls = tokio::select! {
        r = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)) => match r {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                log::info!("TLS handshake with [{peer_ip}]:{peer_port} failed: {e}");
                return;
            }
            Err(_) => {
                log::info!("TLS handshake with [{peer_ip}]:{peer_port} failed: timed out");
                return;
            }
        },
        _ = stop_rx.changed() => return,
    };

    let certificates: Arc<[_]> = tls.get_ref().1.peer_certificates().unwrap_or_default()
        .iter().map(|c| c.clone().into_owned()).collect();
    let mut conn = Conn::new(tls);
    let mut accepted: Option<Arc<Accepted>> = None;

    loop {
        let head = tokio::select! {
            r = conn.read_head(READ_IDLE_TIMEOUT) => match r {
                Ok(Some(h)) => h,
                Ok(None) | Err(_) => break,
            },
            _ = stop_rx.changed() => break,
        };
        let method = head.first.as_str();
        let path = head.second.as_str();
        match method {
            "HEAD" => {
                let _ = conn.respond(200, &[("Content-Length", "0".into())], &[]).await;
            }
            "GET" => {
                let _ = conn
                    .respond(
                        200,
                        &[("Content-Type", "application/octet-stream".into()), ("Content-Length", "1".into())],
                        b"\n",
                    )
                    .await;
            }
            "POST" if path == "/Upload" => {
                let keep = handle_upload(&mut conn, &head, &mut accepted, &peer_ip, &settings, &incoming, &mut stop_rx).await;
                if !keep {
                    break;
                }
            }
            "POST" if path == "/Discover" || path == "/Ask" => {
                if head.header("Expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
                    && (conn.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.is_err() || conn.flush().await.is_err())
                {
                    break;
                }
                let body = match conn.read_small_body(&head, MAX_METADATA_BYTES, READ_IDLE_TIMEOUT).await {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = reject(&mut conn, path, e.status, &e.message).await;
                        break;
                    }
                };
                let chain = certificates.clone();
                let checked = tokio::task::spawn_blocking(move || {
                    let dict = plist::from_bytes::<PlistValue>(&body).ok()
                        .and_then(|v| v.into_dictionary()).unwrap_or_default();
                    let result = identity::snapshot(dict.get("SenderRecordData").and_then(|v| v.as_data()), &chain);
                    (dict, result)
                }).await;
                let Ok((dict, Some(snapshot))) = checked else {
                    let _ = reject(&mut conn, path, 401, "not one of the contacts (Contacts Only)").await;
                    break;
                };
                if path == "/Discover" {
                    let sc = if snapshot.contact { 200 } else { 100 };
                    let reply = identity_plist(&settings, Some(sc), snapshot.record);
                    if answer(&mut conn, &reply, false).await.is_err() {
                        break;
                    }
                    // A successful /Discover confirms reachability, not a listening
                    // port or identity. Never use a sender-supplied destination.
                    if peer_addr.ip().is_unicast_link_local() {
                        let _ = incoming.reverse_hint.send((peer_addr, std::time::Instant::now()));
                    }
                } else {
                    log::info!("the sender's Apple ID is {} (certificate: {}, record: {})",
                        if snapshot.account.is_some() { "verified" } else { "not verified" },
                        !certificates.is_empty(), dict.contains_key("SenderRecordData"));
                    let keep = handle_ask(&mut conn, &dict, snapshot, &peer_ip, &mut accepted, &settings, &incoming, &mut stop_rx).await;
                    if !keep {
                        break;
                    }
                }
            }
            "POST" => {
                let _ = reject(&mut conn, path, 400, "unknown endpoint").await;
                break;
            }
            _ => {
                let _ = reject(&mut conn, path, 400, "unsupported method").await;
                break;
            }
        }
    }
    // The sender closed or reset the connection after /Ask and before /Upload (#444).
    if let Some(acc) = accepted.take() {
        if !acc.links_stored.load(Ordering::Acquire) {
            incoming.ask_abandoned(&acc);
        }
    }
}

async fn reject<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    path: &str,
    status: u16,
    reason: &str,
) -> io::Result<()> {
    log::warn!("{path} rejected: {reason}");
    conn.respond(
        status,
        &[("Content-Length", "0".into()), ("Connection", "close".into())],
        &[],
    )
    .await
}

async fn answer<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    body: &[u8],
    close: bool,
) -> io::Result<()> {
    let mut headers = vec![
        ("Content-Type", "application/octet-stream".into()),
        ("Content-Length", body.len().to_string()),
    ];
    if close {
        headers.push(("Connection", "close".into()));
    }
    conn.respond(200, &headers, body).await
}

fn identity_plist(settings: &Settings, status_code: Option<i64>, record: Option<Vec<u8>>) -> Vec<u8> {
    let (name, model, media_mode) = {
        let s = settings.lock().unwrap_or_else(|e| e.into_inner());
        (s.name.clone(), s.model.clone(), s.media_mode)
    };
    let caps = media_mode.capabilities();
    let mut dict = plist::Dictionary::new();
    dict.insert("ReceiverMediaCapabilities".into(), PlistValue::Data(caps.to_vec()));
    dict.insert("ReceiverComputerName".into(), PlistValue::String(name));
    dict.insert("ReceiverModelName".into(), PlistValue::String(model));
    if let Some(rec) = record {
        dict.insert("ReceiverRecordData".into(), PlistValue::Data(rec));
    }
    if let Some(sc) = status_code {
        dict.insert("StatusCode".into(), PlistValue::Integer(sc.into()));
    }
    let mut out = Vec::with_capacity(256);
    let _ = plist::to_writer_binary(&mut out, &PlistValue::Dictionary(dict));
    out
}

async fn handle_ask<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    ask: &plist::Dictionary,
    snapshot: identity::Snapshot,
    peer_ip: &str,
    accepted_slot: &mut Option<Arc<Accepted>>,
    settings: &Settings,
    incoming: &Arc<Incoming>,
    stop_rx: &mut watch::Receiver<bool>,
) -> bool {
    // Only replay the acknowledgement on this already-authorized TLS
    // stream, for an identical request with an explicit transaction ID.
    if accepted_slot.as_ref().is_some_and(|p|
        !p.uploading.load(Ordering::Acquire) && !p.cancelled.load(Ordering::Acquire)
        && p.accepted_request.get() == Some(ask))
    {
        let reply = identity_plist(settings, None, snapshot.record);
        return answer(conn, &reply, false).await.is_ok();
    }
    let items_len = ask.get("Items").and_then(|v| v.as_array()).map_or(0, |a| a.len());
    let files_len = ask.get("Files").and_then(|v| v.as_array()).map_or(0, |a| a.len());
    if items_len.saturating_add(files_len) as u64 > MAX_ARCHIVE_MEMBERS {
        let _ = reject(conn, "/Ask", 413, &format!("Ask exceeds {MAX_ARCHIVE_MEMBERS}-item limit")).await;
        return false;
    }

    let mut files: Vec<Announced> = ask
        .get("Files")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| e.as_dictionary())
                .map(|d| {
                    let raw_name = d.get("FileName").and_then(|v| v.as_string()).unwrap_or("");
                    let size = d
                        .get("FileSize")
                        .and_then(|v| v.as_signed_integer())
                        .and_then(|n| u64::try_from(n).ok());
                    let kind = d.get("FileType").and_then(|v| v.as_string()).unwrap_or("").to_string();
                    Announced {
                        name: names::safe_name(raw_name, "file"),
                        size,
                        kind,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let has_upload = !files.is_empty();
    let (urls, text) = shared_items(ask, has_upload);
    if let Some(text) = &text {
        if text.len() as u64 > MAX_METADATA_BYTES {
            let _ = reject(conn, "/Ask", 413, "shared text too large").await;
            return false;
        }
        files.push(Announced {
            name: SHARED_TEXT.into(),
            size: Some(text.len() as u64),
            kind: "public.plain-text".into(),
        });
    }
    let contact = snapshot.proven_contact;
    let account = snapshot.account;
    let tid = match ask.get("TransferID") {
        Some(PlistValue::Dictionary(d)) => d.get("id").and_then(|v| v.as_string()).map(str::to_string),
        Some(PlistValue::String(s)) => Some(s.clone()),
        _ => None,
    }
    .unwrap_or_else(|| hex::encode(rand::random::<[u8; 4]>()));
    let icon = if let Some(icon) = ask.get("FileIcon").and_then(|v| v.as_data()).filter(|i| i.len() <= MAX_PREVIEW_BYTES) {
        let mut thumb = plist::Dictionary::new();
        thumb.insert("FileIcon".into(), PlistValue::Data(icon.to_vec()));
        tokio::task::spawn_blocking(move || save_preview_icon(&thumb, &tid)).await.unwrap_or_default()
    } else { String::new() };

    let sender_val = ask
        .get("SenderComputerName")
        .and_then(|v| v.as_string())
        .map(|s| serde_json::Value::String(s.to_string()))
        .unwrap_or(serde_json::Value::Null);
    let model_val = ask
        .get("SenderModelName")
        .and_then(|v| v.as_string())
        .map(|s| serde_json::Value::String(s.to_string()))
        .unwrap_or(serde_json::Value::Null);

    if let Some(previous) = accepted_slot.take() {
        if !previous.links_stored.load(Ordering::Acquire) {
            incoming.ask_abandoned(&previous);
        }
    }
    let waits = settings.lock().unwrap_or_else(|e| e.into_inner()).ask;
    let (acc, rx_opt) = incoming.open(
        sender_val,
        model_val,
        &files,
        &urls,
        waits,
        contact,
        account,
        icon,
        Some(peer_ip.to_string()),
    );

    if let Some(mut rx) = rx_opt {
        let deadline = tokio::time::sleep(ASK_LONGEST);
        tokio::pin!(deadline);
        let mut can_poll_eof = !conn.eof;
        let how = loop {
            tokio::select! {
                res = &mut rx => {
                    break match res {
                        Ok(true) => "accepted",
                        _ => "declined",
                    };
                }
                _ = &mut deadline => break "expired",
                _ = stop_rx.changed() => break "left",
                r = conn.fill(), if can_poll_eof => {
                    match r {
                        Ok(0) | Err(_) => break "left",
                        Ok(_) => {
                            // Unexpected pipelined bytes stay in conn.buffered(); stop polling fill.
                            can_poll_eof = false;
                        }
                    }
                }
            }
        };
        incoming.forget(&acc.key);
        incoming.answered(&acc, how);
        if how != "accepted" {
            let _ = reject(conn, "/Ask", DECLINED_STATUS, "declined here").await;
            return false;
        }
    } else {
        incoming.answered(&acc, "accepted");
    }

    if has_upload {
        let (dest, pct) = {
            let s = settings.lock().unwrap_or_else(|e| e.into_inner());
            (s.dest.clone(), s.max_receive_percent)
        };
        let total = *acc.total.lock().unwrap_or_else(|e| e.into_inner());
        let admission = tokio::task::spawn_blocking(move || Lease::acquire(&dest, pct, total)).await;
        let lease = match admission {
            Ok(Ok(lease)) => lease,
            Ok(Err(UploadFail::Http(status, why))) => {
                incoming.failed(&acc, &why);
                let _ = reject(conn, "/Ask", status, &why).await;
                return false;
            }
            _ => {
                incoming.failed(&acc, "could not reserve disk space");
                return false;
            }
        };
        let mut place = acc.lease.lock().unwrap_or_else(|e| e.into_inner());
        if acc.cancelled.load(Ordering::Acquire) { return false; }
        *place = Some(lease);
    }
    let inline_stored = text.is_some() || !urls.is_empty();
    if inline_stored {
        let dest = settings.lock().unwrap_or_else(|e| e.into_inner()).dest.clone();
        if acc.cancelled.load(Ordering::Acquire) { return false; }
        let canceled = acc.clone();
        let job = tokio::task::spawn_blocking(move || {
            let mut stored: Vec<crate::extract::Stored> = Vec::new();
            let results = text.iter().map(|s| store_shared_text(&dest, s))
                .chain(urls.iter().map(|url| store::store_link(url, &dest)));
            for result in results {
                match result {
                    Ok(name) => stored.push(crate::extract::Stored {
                        name, live_photo: None, mtime: None, ctime: None, atime: None,
                    }),
                    Err(e) => {
                        for item in stored { let _ = std::fs::remove_file(dest.join(item.name)); }
                        return Err(e);
                    }
                }
                if canceled.cancelled.load(Ordering::Acquire) {
                    for item in stored { let _ = std::fs::remove_file(dest.join(item.name)); }
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
            }
            Ok(stored)
        }).await;
        let Ok(Ok(stored)) = job else {
            incoming.failed(&acc, "could not save shared item");
            let _ = reject(conn, "/Ask", 500, "could not save shared item").await;
            return false;
        };
        incoming.stored(&acc, &stored);
        acc.links_stored.store(true, Ordering::Release);
    }

    if acc.cancelled.load(Ordering::Acquire) { return false; }
    if ask.contains_key("TransferID") { let _ = acc.accepted_request.set(ask.clone()); }
    let close_after = inline_stored && !has_upload;
    let reply = identity_plist(settings, None, snapshot.record);
    if answer(conn, &reply, close_after).await.is_err() {
        // Not yet in accepted_slot, so the connection's finalizer cannot do it.
        if !inline_stored { incoming.ask_abandoned(&acc); }
        return false;
    }
    if close_after {
        return false;
    }
    if !inline_stored {
        incoming.watch_overdue(acc.clone());
    }
    *accepted_slot = Some(acc);
    true
}

fn announced_bytes(head: &Head) -> Option<u64> {
    head.header("TotalBytes")
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
}

enum UploadFail {
    Cancelled,
    Http(u16, String),
}

impl From<StoreError> for UploadFail {
    fn from(e: StoreError) -> Self {
        match &e {
            StoreError::Limit(s) => UploadFail::Http(413, s.clone()),
            StoreError::Invalid(_) => UploadFail::Http(422, e.to_string()),
            StoreError::Io(_) => UploadFail::Http(507, e.to_string()),
        }
    }
}

impl From<BodyError> for UploadFail {
    fn from(e: BodyError) -> Self {
        UploadFail::Http(e.status, e.message)
    }
}

fn check_rate(started: Instant, transferred: u64, expected: Option<u64>, awaiting: impl FnOnce() -> String, chunks: u64) -> Result<(), UploadFail> {
    // Split the aggregate floor between simultaneous disk owners, not
    // between unbounded connections. Local disk waits are excluded below.
    let owners = (MAX_CONCURRENT_UPLOADS - upload_slots().available_permits()).max(1);
    let minimum = MIN_READ_BYTES_PER_SECOND / owners as f64;
    let allowed = INITIAL_READ + Duration::from_secs_f64(transferred as f64 / minimum);
    let elapsed = started.elapsed();
    if elapsed > allowed {
        let of = expected.map_or_else(String::new, |n| format!(" of {n}"));
        return Err(UploadFail::Http(
            408,
            format!(
                "request body read timed out, slower than {} bytes/s: {}{} bytes in {:.1} s, then waiting for {} after {} chunks",
                minimum as u64,
                transferred,
                of,
                elapsed.as_secs_f64(),
                awaiting(),
                chunks
            ),
        ));
    }
    Ok(())
}

fn stall_report(
    started: Instant,
    idle: Duration,
    transferred: u64,
    expected: Option<u64>,
    awaiting: &str,
    chunks: u64,
) -> String {
    let of = expected.map_or_else(String::new, |n| format!(" of {n}"));
    format!(
        "request body read timed out, nothing arrived for {} s: {}{} bytes in {:.1} s, then waiting for {} after {} chunks",
        idle.as_secs(),
        transferred,
        of,
        started.elapsed().as_secs_f64(),
        awaiting,
        chunks
    )
}

async fn handle_upload<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    head: &Head,
    accepted_slot: &mut Option<Arc<Accepted>>,
    peer_ip: &str,
    settings: &Settings,
    incoming: &Arc<Incoming>,
    stop_rx: &mut watch::Receiver<bool>,
) -> bool {
    let ctype = head
        .header("Content-Type")
        .unwrap_or("")
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let zipped = ctype == zip::CONTENT_TYPE;
    if !zipped && ctype != "application/x-dvzip" && ctype != "application/x-cpio" {
        let _ = reject(conn, "/Upload", 415, &format!("unsupported Content-Type {ctype:?}")).await;
        return false;
    }
    let tid = names::safe_name(head.header("TransferID").unwrap_or(""), "upload");
    let Some(acc) = incoming.upload_started(accepted_slot.take(), announced_bytes(head), Some(peer_ip.to_string())) else {
        let _ = reject(conn, "/Upload", DECLINED_STATUS, &format!("upload {tid} follows no accepted ask")).await;
        return false;
    };

    let (dest, max_pct, preserve_ts) = {
        let s = settings.lock().unwrap_or_else(|e| e.into_inner());
        (s.dest.clone(), s.max_receive_percent, s.preserve_timestamps)
    };
    let reserved = acc.lease.lock().unwrap_or_else(|e| e.into_inner()).take();
    let announced = announced_bytes(head);
    let prepared = tokio::task::spawn_blocking(move || {
        let mut lease = match reserved {
            Some(lease) => lease,
            None => Lease::acquire(&dest, max_pct, announced)?,
        };
        let budget = lease.refresh(max_pct, announced)?;
        Ok::<_, UploadFail>((lease, budget))
    }).await;
    let (lease, budget) = match prepared {
        Ok(Ok(result)) => result,
        Ok(Err(UploadFail::Http(st, msg))) => {
            incoming.failed(&acc, &msg);
            let _ = reject(conn, "/Upload", st, &msg).await;
            return false;
        }
        _ => {
            incoming.failed(&acc, "could not reserve disk space");
            return false;
        }
    };
    let dest = lease.path().to_path_buf();
    *acc.folder.lock().unwrap_or_else(|e| e.into_inner()) = Some(dest.clone());
    let framing = match http::framing(head, budget.byte_limit) {
        Ok(f) => f,
        Err(e) => {
            incoming.failed(&acc, &e.message);
            let _ = reject(conn, "/Upload", e.status, &e.message).await;
            return false;
        }
    };
    log::info!(
        "upload {tid}: sender announces {} bytes; {}% of {} free bytes allows {}",
        head.header("TotalBytes").unwrap_or("no number of"),
        budget.percent,
        budget.free_bytes,
        budget.byte_limit
    );
    if head.header("Expect").is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
        && (conn.write_all(b"HTTP/1.1 100 Continue\r\n\r\n").await.is_err() || conn.flush().await.is_err())
    {
        incoming.failed(&acc, "connection closed before upload");
        return false;
    }

    let archive = if zipped {
        Extractor::new_zip(&dest, budget.byte_limit, preserve_ts)
    } else {
        Extractor::new(&dest, budget.byte_limit, preserve_ts)
    };
    let mut extractor = disk::Sink::new(archive, lease);
    let rx_start = Instant::now();
    let stream_res = stream_upload(conn, framing, budget.byte_limit, &tid, &acc, incoming, &mut extractor, stop_rx).await;

    let ended = match stream_res {
        Ok(e) => e,
        Err(UploadFail::Cancelled) => {
            drop(extractor);
            log::info!("upload {tid}: cancelled locally");
            incoming.failed(&acc, "cancelled");
            return false;
        }
        Err(UploadFail::Http(st, msg)) => {
            drop(extractor);
            incoming.failed(&acc, &msg);
            let _ = reject(conn, "/Upload", st, &msg).await;
            return false;
        }
    };

    let received = rx_start.elapsed();
    let (bytes, stored) = match extractor.finish(incoming, &acc).await {
        Ok(s) => s,
        Err(UploadFail::Cancelled) => {
            incoming.failed(&acc, "cancelled");
            return false;
        }
        Err(UploadFail::Http(st, msg)) => {
            incoming.failed(&acc, &msg);
            let _ = reject(conn, "/Upload", st, &msg).await;
            return false;
        }
    };

    let finished = rx_start.elapsed();
    let mut headers = vec![("Content-Length", "0".into())];
    if !ended {
        headers.push(("Connection", "close".into()));
    }
    // The archive has committed. Don't hold the peer's response behind
    // metadata serialization or a slow UI. Failed ACK != a failed save.
    let acknowledged = tokio::time::timeout(Duration::from_secs(10),
        conn.respond(200, &headers, &[])).await.is_ok_and(|r| r.is_ok());
    let ack_ms = (rx_start.elapsed() - finished).as_millis();
    incoming.stored_upload(&acc, &stored, bytes, received, acknowledged);
    if !acknowledged { return false; }
    log::info!(
        "AirDrop RX bytes={bytes} receive_ms={} finish_ms={} ack_ms={} receive_MiB_s={:.1}",
        received.as_millis(), (finished - received).as_millis(), ack_ms,
        bytes as f64 / 1048576.0 / received.as_secs_f64().max(0.000001)
    );
    ended
}

async fn fill_or_abort<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    idle: Duration,
    acc: &Accepted,
    stop_rx: &mut watch::Receiver<bool>,
) -> Result<usize, io::Error> {
    if acc.cancelled.load(Ordering::Acquire) || *stop_rx.borrow() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    tokio::select! {
        r = conn.fill_timeout(idle) => r,
        _ = acc.abort.notified() => Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
        _ = stop_rx.changed() => Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled")),
    }
}

#[allow(clippy::too_many_arguments)]
async fn stream_upload<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    conn: &mut Conn<S>,
    framing: Framing,
    limit: u64,
    tid: &str,
    acc: &Accepted,
    incoming: &Incoming,
    extractor: &mut disk::Sink,
    stop_rx: &mut watch::Receiver<bool>,
) -> Result<bool, UploadFail> {
    let started = Instant::now();
    let mut transferred: u64 = 0;

    match framing {
        Framing::Length(expected) => {
            let mut left = expected;
            while left > 0 {
                if conn.buffered().is_empty() {
                    let (read, complete, idle) = extractor.boundary(conn, END_MARKER_WAIT, incoming, acc, stop_rx).await?;
                    match read {
                        Ok(0) => {
                            if complete {
                                log::info!("upload {tid}: {transferred} bytes received, a complete archive with no end marker");
                                return Ok(false);
                            }
                            return Err(UploadFail::Http(400, "truncated request body".into()));
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(UploadFail::Cancelled),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                            if complete {
                                log::info!("upload {tid}: {transferred} bytes received, a complete archive with no end marker");
                                return Ok(false);
                            }
                            return Err(UploadFail::Http(
                                408,
                                format!("upload {tid}: {}", stall_report(started, idle, transferred, Some(expected), &format!("the last {left} of {expected} bytes"), 0)),
                            ));
                        }
                        Err(e) => return Err(UploadFail::Http(400, e.to_string())),
                    }
                }
                let take = (left as usize).min(conn.buffered().len());
                transferred += take as u64;
                check_rate(extractor.network_start(started), transferred, Some(expected), || format!("the last {left} of {expected} bytes"), 0)?;
                extractor.feed(&conn.buffered()[..take], incoming, acc).await?;
                conn.consume(take);
                left -= take as u64;
            }
            log::info!("upload {tid}: {transferred} bytes received");
            Ok(true)
        }
        Framing::Chunked => {
            let mut wire_total: u64 = 0;
            let mut chunks: u64 = 0;
            loop {
                let line = loop {
                    if let Some(i) = conn.buffered().iter().position(|&b| b == b'\n') {
                        if i + 1 > MAX_CHUNK_LINE_BYTES {
                            return Err(UploadFail::Http(400, "invalid or overlong chunk-size line".into()));
                        }
                        let line = conn.buffered()[..=i].to_vec();
                        conn.consume(i + 1);
                        break line;
                    }
                    if conn.buffered().len() > MAX_CHUNK_LINE_BYTES {
                        return Err(UploadFail::Http(400, "invalid or overlong chunk-size line".into()));
                    }
                    let (read, complete, hdr_idle) = extractor.boundary(conn, COMPLETE_CHUNK_WAIT, incoming, acc, stop_rx).await?;
                    match read {
                        Ok(0) => {
                            if !conn.buffered().is_empty() {
                                return Err(UploadFail::Http(400, "invalid or overlong chunk-size line".into()));
                            }
                            if wire_total > 0 {
                                log::info!("chunked body ended without its closing chunk after {wire_total} bytes");
                                return Ok(false);
                            }
                            return Err(UploadFail::Http(400, "invalid or overlong chunk-size line".into()));
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(UploadFail::Cancelled),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                            if complete {
                                log::info!("upload {tid}: {transferred} bytes received, a complete archive with no end marker");
                                return Ok(false);
                            }
                            return Err(UploadFail::Http(
                                408,
                                format!("upload {tid}: {}", stall_report(started, hdr_idle, transferred, None, "a chunk header", chunks)),
                            ));
                        }
                        Err(e) => return Err(UploadFail::Http(400, e.to_string())),
                    }
                };
                transferred += line.len() as u64;
                check_rate(extractor.network_start(started), transferred, None, || "a chunk header".into(), chunks)?;
                let size = http::chunk_size(&line)?;
                if size == 0 {
                    tokio::select! {
                        r = conn.skip_trailers(READ_IDLE_TIMEOUT) => {
                            if let Err(e) = r {
                                let st = if e.kind() == io::ErrorKind::TimedOut { 408 } else { 400 };
                                return Err(UploadFail::Http(st, e.to_string()));
                            }
                        }
                        _ = acc.abort.notified() => return Err(UploadFail::Cancelled),
                        _ = stop_rx.changed() => return Err(UploadFail::Cancelled),
                    }
                    log::info!("upload {tid}: {wire_total} bytes received");
                    return Ok(true);
                }
                if size > limit.saturating_sub(wire_total) {
                    return Err(UploadFail::Http(413, format!("request body exceeds {limit}-byte limit")));
                }
                let mut left = size;
                while left > 0 {
                    if conn.buffered().is_empty() {
                        match fill_or_abort(conn, READ_IDLE_TIMEOUT, acc, stop_rx).await {
                            Ok(0) => return Err(UploadFail::Http(400, "truncated chunk data".into())),
                            Ok(_) => {}
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Err(UploadFail::Cancelled),
                            Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                                return Err(UploadFail::Http(
                                    408,
                                    format!("upload {tid}: {}", stall_report(started, READ_IDLE_TIMEOUT, transferred, None, &format!("the last {left} of {size} bytes"), chunks)),
                                ));
                            }
                            Err(e) => return Err(UploadFail::Http(400, e.to_string())),
                        }
                    }
                    let take = (left as usize).min(conn.buffered().len());
                    transferred += take as u64;
                    wire_total += take as u64;
                    check_rate(extractor.network_start(started), transferred, None, || format!("the last {left} of {size} bytes"), chunks)?;
                    extractor.feed(&conn.buffered()[..take], incoming, acc).await?;
                    conn.consume(take);
                    left -= take as u64;
                }
                tokio::select! {
                    r = conn.chunk_end(READ_IDLE_TIMEOUT) => r?,
                    _ = acc.abort.notified() => return Err(UploadFail::Cancelled),
                    _ = stop_rx.changed() => return Err(UploadFail::Cancelled),
                }
                chunks += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_items_distinguish_captions_from_url_batches() {
        let classify = |items| {
            let mut ask = plist::Dictionary::new();
            ask.insert("Items".into(), PlistValue::Array(items));
            shared_items(&ask, false)
        };
        let url = "https://example.org/a(b)";
        let link = PlistValue::String(url.into());
        assert_eq!(classify(vec![link.clone(), link.clone()]), (vec![url.to_string()], None));
        assert_eq!(classify(vec![PlistValue::String("标题".into()), link]),
            (vec![], Some(format!("标题\n{url}"))));
        let mut dict = plist::Dictionary::new();
        dict.insert("type".into(), PlistValue::String("public.text".into()));
        dict.insert("value".into(), PlistValue::String(format!("{url} 说明")));
        assert_eq!(classify(vec![PlistValue::Dictionary(dict)]), (vec![], Some(format!("{url} 说明"))));
    }

    #[tokio::test]
    async fn repeated_ask_on_same_connection_does_not_prompt_again() {
        let (inc, events) = crate::engine::tests::incoming();
        let (_client, server) = tokio::io::duplex(65536);
        let (_tx, mut stop) = watch::channel(false);
        let mut conn = Conn::new(server);
        let mut slot = None;
        let mut ask = plist::Dictionary::new();
        ask.insert("TransferID".into(), PlistValue::String("test".into()));
        for _ in 0..2 {
            assert!(handle_ask(&mut conn, &ask, identity::Snapshot::default(), "::1",
                &mut slot, &inc.settings, &inc, &mut stop).await);
        }
        let a = slot.unwrap();
        assert!(inc.cancel(&a.key));
        let log = String::from_utf8(events.lock().unwrap().clone()).unwrap();
        assert_eq!(log.matches("\"event\":\"asked\"").count(), 1);
        assert!(!inc.busy());
    }

    #[tokio::test]
    async fn camera_jpeg_ask_without_size_then_chunked_dvzip() {
        use tokio::io::AsyncWriteExt;
        // zr-airdrop sends a Finder-shaped Ask without FileSize, then a
        // chunked archive. TotalBytes is not the final JPEG byte count.
        let dir = std::env::temp_dir().join(format!("nd-camera-{}", uuid::Uuid::new_v4()));
        let dest = dir.join("out");
        std::fs::create_dir_all(&dest).unwrap();
        let src = dir.join("DSC_0001.JPG");
        let jpeg = b"\xff\xd8\xff\xe0camera fixture\xff\xd9";
        std::fs::write(&src, jpeg).unwrap();
        let wire = crate::sender::tests::fixture(src.to_string_lossy().into_owned(), 0).await;
        let (inc, events) = crate::engine::tests::incoming();
        inc.settings.lock().unwrap().dest = dest.clone();
        let mut file = plist::Dictionary::new();
        file.insert("FileName".into(), PlistValue::String("DSC_0001.JPG".into()));
        file.insert("FileBomPath".into(), PlistValue::String("./DSC_0001.JPG".into()));
        file.insert("FileType".into(), PlistValue::String("public.jpeg".into()));
        file.insert("FileIsDirectory".into(), PlistValue::Boolean(false));
        let mut ask = plist::Dictionary::new();
        ask.insert("Files".into(), PlistValue::Array(vec![PlistValue::Dictionary(file)]));
        ask.insert("SenderComputerName".into(), PlistValue::String("Nikon ZR".into()));
        ask.insert("SenderModelName".into(), PlistValue::String("MacBookPro18,1".into()));
        let mut tid = plist::Dictionary::new();
        tid.insert("id".into(), PlistValue::String("test-camera".into()));
        ask.insert("TransferID".into(), PlistValue::Dictionary(tid));
        let (mut client, server) = tokio::io::duplex(65536);
        let mut conn = Conn::new(server);
        let (_tx, mut stop) = watch::channel(false);
        let mut slot = None;
        assert!(handle_ask(&mut conn, &ask, identity::Snapshot::default(), "::1",
            &mut slot, &inc.settings, &inc, &mut stop).await);
        assert!(slot.is_some());
        let head = Head { first: "POST".into(), second: "/Upload".into(), headers: vec![
            ("Content-Type".into(), "application/x-dvzip".into()),
            ("Transfer-Encoding".into(), "chunked".into()),
            ("TransferID".into(), "test-camera".into()),
            ("TotalBytes".into(), wire.len().to_string()),
        ] };
        assert!(wire.len() < 65536);
        client.write_all(&wire).await.unwrap();
        assert!(handle_upload(&mut conn, &head, &mut slot, "::1",
            &inc.settings, &inc, &mut stop).await);
        assert_eq!(std::fs::read(dest.join("DSC_0001.JPG")).unwrap(), jpeg);
        let log = String::from_utf8(events.lock().unwrap().clone()).unwrap();
        assert!(log.contains("Nikon ZR"));
        assert_eq!(log.matches("\"event\":\"stored\"").count(), 1);
        assert!(log.contains("\"ack_sent\":true"));
        std::fs::remove_file(dest.join("DSC_0001.JPG")).unwrap();
        std::fs::remove_file(src).unwrap();
        std::fs::remove_dir(dest).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn bounded_pipelines_interoperate_with_a_fragmented_peer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!("nd-pipe-{}", uuid::Uuid::new_v4()));
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let src = dir.join("mixed.bin");
        let mut plain = vec![0u8; 1024 * 1024 + 33];
        let mut seed = 41u32;
        for byte in &mut plain[..800_000] {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *byte = seed as u8;
        }
        std::fs::write(&src, &plain).unwrap();
        for (flags, content, end) in [(0, "application/x-dvzip", true),
                                      (4, "application/zip", true),
                                      (0, "application/x-dvzip", false)] {
            let mut wire = crate::sender::tests::fixture(src.to_string_lossy().into_owned(), flags).await;
            if !end { wire.truncate(wire.len() - 5); }
            let (inc, _) = crate::engine::tests::incoming();
            inc.settings.lock().unwrap().dest = out.clone();
            let head = Head { first: "POST".into(), second: "/Upload".into(), headers: vec![
                ("Content-Type".into(), content.into()),
                ("Transfer-Encoding".into(), "chunked".into()),
                ("TotalBytes".into(), plain.len().to_string()),
            ] };
            let (mut client, server) = tokio::io::duplex(4093);
            let (_tx, mut rx) = watch::channel(false);
            let peer = async move {
                client.write_all(&wire).await.unwrap();
                let mut response = Vec::new();
                client.read_to_end(&mut response).await.unwrap();
                assert!(response.starts_with(b"HTTP/1.1 200"));
            };
            let server = async {
                let mut conn = Conn::new(server);
                let keep = handle_upload(&mut conn, &head, &mut None, "::1", &inc.settings, &inc, &mut rx).await;
                assert_eq!(keep, end);
            };
            tokio::time::timeout(Duration::from_secs(15), async { tokio::join!(peer, server); })
                .await.unwrap();
            assert!(!inc.busy());
            assert_eq!(std::fs::read(out.join("mixed.bin")).unwrap(), plain);
            std::fs::remove_file(out.join("mixed.bin")).unwrap();
        }
        std::fs::remove_file(src).unwrap();
        std::fs::remove_dir(out).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn mixed_text_items_are_saved_verbatim() {
        let (inc, _) = crate::engine::tests::incoming();
        let dir = std::env::temp_dir().join(format!("nd-items-{}", rand::random::<u64>()));
        std::fs::create_dir(&dir).unwrap();
        inc.settings.lock().unwrap().dest = dir.clone();
        let original = "  标题\r\nhttps://example.com/a\r\n后记  ";
        for _ in 0..2 {
            let (_client, server) = tokio::io::duplex(65536);
            let (_tx, mut rx) = watch::channel(false);
            let mut slot = None;
            let mut ask = plist::Dictionary::new();
            ask.insert("Items".into(), PlistValue::Array(vec![PlistValue::String(original.into())]));
            assert!(!handle_ask(&mut Conn::new(server), &ask, identity::Snapshot::default(), "::1", &mut slot,
                &inc.settings, &inc, &mut rx).await);
            assert!(slot.is_none() && !inc.busy());
        }
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        assert_eq!(files.len(), 2);
        for path in files {
            assert_eq!(path.extension().unwrap(), "txt");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[tokio::test]
    async fn failed_inline_write_ends_offer_without_success() {
        let (inc, buf) = crate::engine::tests::incoming();
        inc.settings.lock().unwrap().dest = std::env::temp_dir().join(format!("missing-{}", rand::random::<u64>()));
        let (_client, server) = tokio::io::duplex(65536);
        let (_tx, mut rx) = watch::channel(false);
        let mut slot = None;
        let mut ask = plist::Dictionary::new();
        ask.insert("Items".into(), PlistValue::Array(vec![PlistValue::String("see https://example.org/".into())]));
        assert!(!handle_ask(&mut Conn::new(server), &ask, identity::Snapshot::default(), "::1", &mut slot,
            &inc.settings, &inc, &mut rx).await);
        assert!(slot.is_none() && !inc.busy());
        let events = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        assert!(events.contains("could not save shared item"));
        assert!(!events.contains("\"stored\""));
    }

    #[tokio::test]
    async fn dropped_ask_reply_ends_accepted_request() {
        use crate::engine::tests::{incoming, lost_reasons};
        let (inc, buf) = incoming();
        let (client, server) = tokio::io::duplex(2048);
        drop(client);
        let (_tx, mut rx) = watch::channel(false);
        let mut slot = None;
        let mut conn = Conn::new(server);
        assert!(!handle_ask(&mut conn, &plist::Dictionary::new(), identity::Snapshot::default(), "::1", &mut slot,
            &inc.settings, &inc, &mut rx).await);
        assert!(slot.is_none() && !inc.busy());
        assert_eq!(lost_reasons(&buf), ["connection lost before upload"]);
    }

    #[test]
    fn original_media_capabilities_are_version_3() {
        let v: serde_json::Value = serde_json::from_slice(MEDIA_CAPABILITIES_ORIGINAL).unwrap();
        assert_eq!(v["Version"], 3);
        assert!(v["Codecs"]["CodecSupport"]["VTCodecSupportDict"]["hvc1"].is_object());
        assert!(v["ContainerFormats"]["public.heif-standard"]["HeifSubtypes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "public.heic"));
        let plain: serde_json::Value = serde_json::from_slice(MEDIA_CAPABILITIES).unwrap();
        assert_eq!(plain, serde_json::json!({"Version": 1}));
    }

    #[test]
    fn split_media_capabilities_keeps_hevc_without_heif_or_live_photo() {
        assert_eq!(MediaMode::parse("original"), MediaMode::Original);
        assert_eq!(MediaMode::parse("split"), MediaMode::Split);
        assert_eq!(MediaMode::parse("SPLIT"), MediaMode::Split);
        assert_eq!(MediaMode::parse("compatible"), MediaMode::Compatible);
        assert_eq!(MediaMode::parse(""), MediaMode::Compatible);
        assert_eq!(MediaMode::parse("unknown"), MediaMode::Compatible);

        let split: serde_json::Value = serde_json::from_slice(MediaMode::Split.capabilities()).unwrap();
        assert_eq!(split["Version"], 3);
        assert_eq!(split["SupportsAdjustmentBaseResources"], true);
        assert!(split["Codecs"]["CodecSupport"]["VTCodecSupportDict"]["hvc1"].is_object());
        assert!(split.get("ContainerFormats").is_none());
        assert!(split.get("Vendor").is_none());
    }
}
