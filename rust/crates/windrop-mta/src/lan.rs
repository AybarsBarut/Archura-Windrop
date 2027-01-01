// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_transfer::{atomic::AtomicTempFile, media::MediaTypes};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    ClientConfig, ClientConnection, DigitallySignedStruct, ServerConfig, ServerConnection,
    SignatureScheme, StreamOwned,
};
use std::io::Seek;
use tungstenite::{Message, WebSocket};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

// Phones use a fresh self-signed certificate. Bind the HTTPS download to
// the same certificate seen on the WSS connection, and verify signatures.
#[derive(Debug, Default)]
struct PeerCert(std::sync::OnceLock<Vec<u8>>);
#[allow(deprecated)] // Same TLS backend as LocalSend.
fn provider() -> rustls::crypto::CryptoProvider {
    ring::default_provider()
}
impl ServerCertVerifier for PeerCert {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if self.0.get_or_init(|| cert.as_ref().to_vec()).as_slice() != cert.as_ref() {
            return Err(rustls::Error::General("MTA certificate changed".into()));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, s, &provider().signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, s, &provider().signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

pub fn mime(paths: &[PathBuf]) -> &'static str {
    if paths.iter().all(MediaTypes::is_image) {
        if paths.len() == 1
            && paths[0]
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("png"))
        {
            "image/png"
        } else {
            "image/jpeg"
        }
    } else if paths.iter().all(MediaTypes::is_motion) {
        "video/mp4"
    } else {
        "*/*"
    }
}

fn send<S: Read + Write>(ws: &mut WebSocket<S>, s: impl Into<String>) -> Result<()> {
    ws.send(Message::Text(s.into().into()))?;
    Ok(())
}
type Wire = (String, u32, String, Value);
fn parse(text: &str) -> Result<Wire> {
    if text.len() > 65536 {
        return Err("control message too large".into());
    }
    let (head, body) = text.split_once('?').unwrap_or((text, ""));
    let mut fields = head.splitn(3, ':');
    let kind = fields.next().ok_or("no command")?;
    let idx = fields.next().ok_or("no index")?.parse()?;
    let act = fields.next().ok_or("no action")?;
    Ok((
        kind.into(),
        idx,
        act.into(),
        if body.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(body)?
        },
    ))
}
fn read<S: Read + Write>(ws: &mut WebSocket<S>) -> Result<Wire> {
    loop {
        let msg = ws.read()?;
        if msg.is_close() {
            return Err("closed".into());
        }
        if msg.is_text() {
            return parse(msg.to_text()?);
        }
    }
}

fn copy(
    job: &Job,
    mut src: impl Read,
    mut dst: impl Write,
    limit: u64,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let mut buf = vec![0u8; windrop_transfer::tuning::size("mta", "archiveCopy")];
    let mut done = 0;
    while done < limit {
        job.check()?;
        let len = (limit - done).min(buf.len() as u64) as usize;
        let n = src.read(&mut buf[..len])?;
        if n == 0 {
            return Err("truncated payload".into());
        }
        dst.write_all(&buf[..n])?;
        done += n as u64;
        progress(done)
    }
    Ok(())
}

fn archive(job: &Job, files: &[PathBuf]) -> Result<fs::File> {
    let mut zip = ZipWriter::new(tempfile::tempfile()?);
    let mut names = std::collections::HashSet::new();
    for path in files {
        let name = path
            .file_name()
            .ok_or("missing file name")?
            .to_string_lossy();
        let mut unique = name.to_string();
        let mut i = 1;
        while !names.insert(unique.to_lowercase()) {
            unique = format!("{i}-{name}");
            i += 1;
        }
        let mut f = fs::File::open(path)?;
        let meta = f.metadata()?;
        if !meta.is_file() {
            return Err("not a file".into());
        }
        zip.start_file(
            unique,
            SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(meta.len() >= u32::MAX as u64),
        )?;
        copy(job, &mut f, &mut zip, meta.len(), |_| {})?;
    }
    let mut f = zip.finish()?;
    f.rewind()?;
    Ok(f)
}
/// The announced size and count are only a guide: a phone may convert a photo
/// or drop its location while it packs the archive. This stops a runaway one.
fn limit(size: u64, count: usize) -> u64 {
    size.saturating_mul(2)
        .saturating_add(64 * 1024 * 1024 + count as u64 * 65536)
}
/// Wait for the phone to confirm our status before the connection goes away.
fn settle(ws: &mut WebSocket<StreamOwned<ClientConnection, TcpStream>>) {
    let _ = ws
        .get_ref()
        .sock
        .set_read_timeout(Some(Duration::from_millis(1500)));
    let _ = read(ws);
}
/// Reads an HTTP body. Phones pack the ZIP while they send it, so there is
/// often no Content-Length: the body is chunked, or ends with the connection.
fn download(
    job: &Job,
    head: &[String],
    src: &mut impl Read,
    dst: &mut impl Write,
    max: u64,
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let field = |name: &str| {
        head.iter()
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim().to_ascii_lowercase())
    };
    let check = |len: u64| -> Result<u64> {
        if len > max {
            Err("oversized archive".into())
        } else {
            Ok(len)
        }
    };
    if field("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        let mut done = 0u64;
        loop {
            let line = line(src)?;
            let len = u64::from_str_radix(line.split(';').next().unwrap_or_default().trim(), 16)?;
            if len == 0 {
                return Ok(()); // Trailers, if any, are of no use to us.
            }
            check(done.saturating_add(len))?;
            copy(job, &mut *src, &mut *dst, len, |n| progress(done + n))?;
            done += len;
            if !line_end(src)? {
                return Err("bad chunk".into());
            }
        }
    }
    if let Some(len) = field("content-length") {
        return copy(job, src, dst, check(len.parse()?)?, progress);
    }
    let (mut buf, mut done) = (vec![0u8; windrop_transfer::tuning::size("mta", "download")], 0u64);
    loop {
        job.check()?;
        let n = match src.read(&mut buf) {
            Ok(n) => n,
            // No TLS close_notify. The ZIP directory shows if anything is missing.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => 0,
            Err(e) => return Err(e.into()),
        };
        if n == 0 {
            return Ok(());
        }
        done = check(done + n as u64)?;
        dst.write_all(&buf[..n])?;
        progress(done)
    }
}
fn line(src: &mut impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    while bytes.len() < 1024 {
        let mut b = [0u8; 1];
        src.read_exact(&mut b)?;
        if b[0] == b'\n' {
            return Ok(String::from_utf8(bytes)?.trim().to_owned());
        }
        bytes.push(b[0]);
    }
    Err("bad chunk".into())
}
fn line_end(src: &mut impl Read) -> Result<bool> {
    Ok(line(src)?.is_empty())
}
fn is_olive_archive(name: &str) -> bool {
    const SUFFIX: &str = "@olive.zip";
    name.len() > SUFFIX.len()
        && name[name.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX)
}

fn is_motion_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4") || e.eq_ignore_ascii_case("mov"))
}

fn unpack_entries(
    job: &Job,
    f: &mut fs::File,
    folder: &Path,
    size: u64,
    allow_olive: bool,
    staged: &mut Vec<(AtomicTempFile, String)>,
) -> Result<()> {
    let mut zip = ZipArchive::new(f)?;
    if zip.len() > 20000 {
        return Err("too many ZIP entries".into());
    }
    let mut remaining = size;
    for i in 0..zip.len() {
        job.check()?;
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() {
            return Err("unexpected ZIP entry".into());
        }
        // Not enclosed_name(): since zip 9 it refuses names that Windows forbids,
        // such as "12:30.png". Only the last part is used, and commit() cleans it.
        let path = entry.name()?.replace('\\', "/");
        let drive = matches!(path.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        if drive
            || path.starts_with('/')
            || path.contains('\0')
            || path.split('/').any(|part| part == "..")
        {
            return Err("invalid ZIP path".into());
        }
        let name = path.rsplit('/').next().unwrap_or_default().to_owned();
        if name.is_empty() {
            return Err("invalid ZIP name".into());
        }
        let len = entry.size();
        remaining = remaining.checked_sub(len).ok_or("unexpected ZIP size")?;
        if allow_olive && is_olive_archive(&name) {
            let mut inner = tempfile::tempfile()?;
            copy(job, &mut entry, &mut inner, len, |_| {})?;
            if entry.read(&mut [0u8; 1])? != 0 {
                return Err("unexpected ZIP data".into());
            }
            inner.rewind()?;
            if ZipArchive::new(&mut inner).is_ok() {
                inner.rewind()?;
                let mut inner_staged = Vec::new();
                let inner_limit = len.saturating_mul(4).max(1024 * 1024);
                unpack_entries(job, &mut inner, folder, inner_limit, false, &mut inner_staged)?;
                if !inner_staged.is_empty() {
                    // Place still images before motion clips so history/notifications pick the image first.
                    inner_staged.sort_by_key(|(_, n)| is_motion_file(n));
                    staged.extend(inner_staged);
                    continue;
                }
            }
            inner.rewind()?;
            let mut temp = AtomicTempFile::new(folder, len, false)?;
            copy(job, &mut inner, &mut temp, len, |_| {})?;
            staged.push((temp, name));
            continue;
        }
        let mut temp = AtomicTempFile::new(folder, len, false)?;
        copy(job, &mut entry, &mut temp, len, |_| {})?;
        // Read to EOF to force the ZIP CRC check, including for empty entries.
        if entry.read(&mut [0u8; 1])? != 0 {
            return Err("unexpected ZIP data".into());
        }
        staged.push((temp, name));
    }
    Ok(())
}

fn unpack(job: &Job, mut f: fs::File, folder: &Path, size: u64) -> Result<Vec<String>> {
    fs::create_dir_all(folder)?;
    let mut staged = Vec::new();
    unpack_entries(job, &mut f, folder, size, true, &mut staged)?;
    if staged.is_empty() {
        return Err("empty archive".into());
    }
    job.check()?;
    staged
        .into_iter()
        .map(|(temp, name)| {
            Ok(temp
                .commit(&name)?
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned())
        })
        .collect()
}

fn headers(stream: &mut impl Read) -> Result<Vec<String>> {
    let mut bytes = Vec::new();
    while bytes.len() < 16384 {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b)?;
        bytes.push(b[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            return Ok(String::from_utf8(bytes)?
                .lines()
                .map(String::from)
                .collect());
        }
    }
    Err("HTTP header too large".into())
}
type Tls = StreamOwned<ServerConnection, TcpStream>;

/// How long the phone may take to answer the bandwidth test before we go on.
const BANDWIDTH_WAIT: Duration = Duration::from_millis(3500);

/// One outgoing transfer. The phone opens several connections: the /websocket
/// control channel and, once accepted, /download. Each gets its own thread.
struct Share<'a> {
    job: &'a Job,
    /// Owns the sockets and the archive work; cancelled when the transfer ends.
    work: Job,
    files: &'a [PathBuf],
    task: String,
    request: Value,
    local: std::net::SocketAddr,
    connected: &'a AtomicBool,
    peer: std::sync::OnceLock<std::net::IpAddr>,
    zip: std::sync::OnceLock<std::result::Result<Mutex<fs::File>, String>>,
    state: Mutex<State>,
}
struct State {
    active: Instant,
    downloads: usize,
    downloaded: bool,
    acked: bool,
    closed: Option<(Instant, String)>,
    outcome: Option<std::result::Result<&'static str, String>>,
}

impl Share<'_> {
    fn log(&self, text: &str) {
        if !self.job.quiet {
            eprintln!("MTA send: {text}")
        }
    }
    fn zip(&self) -> Result<std::sync::MutexGuard<'_, fs::File>> {
        self.zip
            .get_or_init(|| {
                archive(&self.work, self.files)
                    .map(Mutex::new)
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map(|f| f.lock().unwrap())
            .map_err(|e| e.clone().into())
    }
    fn end(&self, outcome: std::result::Result<&'static str, String>) {
        self.state.lock().unwrap().outcome.get_or_insert(outcome);
    }
    /// The result once there is one. Called by the accept loop.
    fn poll(&self) -> Option<Result<&'static str>> {
        let mut s = self.state.lock().unwrap();
        if let Some(outcome) = s.outcome.take() {
            return Some(outcome.map_err(Into::into));
        }
        if s.downloads > 0 {
            return None;
        }
        // Some phones close the control channel instead of sending a status.
        if s.downloaded && (s.acked || s.closed.is_some()) {
            return Some(Ok("sent"));
        }
        if let Some((at, why)) = &s.closed {
            if at.elapsed() > Duration::from_secs(5) {
                return Some(Err(why.clone().into()));
            }
        }
        let limit = if self.connected.load(Ordering::Acquire) {
            120
        } else {
            75
        };
        (s.active.elapsed() > Duration::from_secs(limit)).then(|| Err("connection timeout".into()))
    }
    fn connection(&self, mut tls: Tls) -> Result<()> {
        let ip = tls.sock.peer_addr()?.ip();
        let head = headers(&mut tls)?;
        let target = head
            .first()
            .and_then(|l| l.strip_prefix("GET "))
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let key = head
            .iter()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case("sec-websocket-key"))
            .map(|(_, v)| v.trim());
        match (path, key) {
            ("/websocket", Some(key)) if *self.peer.get_or_init(|| ip) == ip => {
                let accept = tungstenite::handshake::derive_accept_key(key.as_bytes());
                write!(tls,"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n")?;
                tls.flush()?;
                self.connected.store(true, Ordering::Release);
                {
                    let mut s = self.state.lock().unwrap();
                    s.active = Instant::now();
                    s.closed = None;
                }
                let result = self.control(tls, ip);
                let why = match result {
                    Ok(()) => return Ok(()),
                    Err(e) => e.to_string(),
                };
                self.state.lock().unwrap().closed = Some((Instant::now(), why.clone()));
                Err(why.into())
            }
            ("/download", _) if self.peer.get() == Some(&ip) => {
                if !query
                    .split('&')
                    .any(|q| q.strip_prefix("taskId=") == Some(self.task.as_str()))
                {
                    tls.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")?;
                    return Err("wrong download task".into());
                }
                self.state.lock().unwrap().downloads += 1;
                self.log("download started");
                let result = self.download(&mut tls);
                let mut s = self.state.lock().unwrap();
                s.downloads -= 1;
                s.active = Instant::now();
                s.downloaded |= result.is_ok();
                result
            }
            _ => {
                tls.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")?;
                Err("unknown request".into())
            }
        }
    }
    fn download(&self, tls: &mut Tls) -> Result<()> {
        let mut file = self.zip()?;
        file.rewind()?;
        let len = file.metadata()?.len();
        write!(tls,"HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Length: {len}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")?;
        let mut shown: Option<Instant> = None;
        copy(&self.work, &mut *file, &mut *tls, len, |done| {
            if done == len || shown.is_none_or(|t| t.elapsed() > Duration::from_millis(120)) {
                shown = Some(Instant::now());
                self.job
                    .event(json!({"event":"send","state":"sending","done":done,"total":len}))
            }
        })?;
        tls.flush()?;
        tls.conn.send_close_notify();
        let _ = tls.flush();
        Ok(())
    }
    /// The phone measures this burst on our port + 1 and only then answers
    /// wlanBandwidth. Without it ColorOS stays on "connecting".
    fn burst(&self, ip: std::net::IpAddr) -> Result<()> {
        thread::sleep(Duration::from_millis(120));
        let udp = std::net::UdpSocket::bind((self.local.ip(), 0))?;
        if let std::net::IpAddr::V4(local_v4) = self.local.ip() {
            let _ = windrop_transfer::netif::pin_unicast_if_v4(&udp, local_v4);
        }
        let port = self.local.port().checked_add(1).ok_or("no UDP port")?;
        for i in 0..360 {
            self.work.check()?;
            udp.send_to(&[0u8; 1400], (ip, port))?;
            if i & 7 == 7 {
                thread::sleep(Duration::from_millis(1))
            }
        }
        Ok(())
    }
    fn control(&self, tls: Tls, ip: std::net::IpAddr) -> Result<()> {
        self.log("phone connected");
        let mut ws = WebSocket::from_raw_socket(tls, tungstenite::protocol::Role::Server, None);
        send(&mut ws, "action:0:wlanBandwidth?{}")?;
        thread::scope(|scope| {
            scope.spawn(|| {
                if let Err(e) = self.burst(ip) {
                    self.log(&format!("bandwidth test: {e}"))
                }
            });
            self.negotiate(&mut ws)
        })
    }
    fn negotiate(&self, ws: &mut WebSocket<Tls>) -> Result<()> {
        const VERSION: &str = r#"action:1:versionNegotiation?{"versions":[1],"version":1}"#;
        let opened = Instant::now();
        let (mut version, mut asked) = (false, false);
        loop {
            self.work.check()?;
            if !version && opened.elapsed() > BANDWIDTH_WAIT {
                self.log("no bandwidth result, going on without it");
                version = true;
                send(ws, VERSION)?;
            }
            // Poll, so a phone that says nothing cannot hold this thread.
            ws.get_ref().sock.set_nonblocking(true)?;
            let msg = ws.read();
            ws.get_ref().sock.set_nonblocking(false)?;
            let msg = match msg {
                Ok(m) => m,
                Err(tungstenite::Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if msg.is_close() {
                return Err("phone closed the connection".into());
            }
            if !msg.is_text() {
                continue;
            }
            let Ok((kind, i, act, body)) = parse(msg.to_text()?) else {
                self.log("ignored an unreadable message");
                continue;
            };
            self.state.lock().unwrap().active = Instant::now();
            match (kind.as_str(), act.as_str()) {
                ("ack", "wlanBandwidth") if !version => {
                    version = true;
                    send(ws, VERSION)?;
                }
                ("ack", "versionNegotiation") if !asked => {
                    asked = true;
                    send(ws, format!("action:2:sendRequest?{}", self.request))?;
                    self.log("request sent, waiting for the user");
                }
                ("action", _) => {
                    let tail = if body.is_null() {
                        String::new()
                    } else {
                        format!("?{body}")
                    };
                    send(ws, format!("ack:{i}:{act}{tail}"))?;
                    if act == "cancel" {
                        self.end(Ok("cancelled"));
                    } else if act == "status" {
                        if body["taskId"].as_str().is_some_and(|v| v != self.task) {
                            return Err("wrong status task".into());
                        }
                        match body["type"].as_i64() {
                            Some(1) => self.state.lock().unwrap().acked = true,
                            Some(3) => self.end(Ok("declined")),
                            _ => self.end(Err("transfer failed".into())),
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

pub fn serve(
    listener: TcpListener,
    job: &Job,
    name: &str,
    files: &[PathBuf],
    connected: &AtomicBool,
) -> Result<&'static str> {
    if files.is_empty() || files.len() > 10000 {
        return Err("invalid file count".into());
    }
    listener.set_nonblocking(true)?;
    let c = rcgen::generate_simple_self_signed(vec!["windrop.local".into()])?;
    let tls = Arc::new(
        ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![c.cert.der().clone()],
                PrivatePkcs8KeyDer::from(c.key_pair.serialize_der()).into(),
            )?,
    );
    let task = uuid::Uuid::new_v4().simple().to_string();
    let mut size = 0u64;
    for f in files {
        size = size
            .checked_add(f.metadata()?.len())
            .ok_or("size overflow")?;
    }
    let request = json!({"id":task,"senderId":&task[..12],"senderName":name,"fileName":files[0].file_name().ok_or("no file")?.to_string_lossy(),"fileCount":files.len(),"number":files.len().to_string(),"totalSize":size,"mimeType":mime(files),"wlan":true});
    let share = Share {
        job,
        work: Job {
            quiet: true,
            ..Default::default()
        },
        files,
        task,
        request,
        local: listener.local_addr()?,
        connected,
        peer: Default::default(),
        zip: Default::default(),
        state: Mutex::new(State {
            active: Instant::now(),
            downloads: 0,
            downloaded: false,
            acked: false,
            closed: None,
            outcome: None,
        }),
    };
    thread::scope(|scope| {
        let share = &share;
        // Ready by the time the user accepts, so a large file starts at once.
        scope.spawn(move || {
            drop(share.zip());
        });
        let result = loop {
            if let Err(e) = job.check() {
                break Err(e);
            }
            if let Some(result) = share.poll() {
                break result;
            }
            match listener.accept() {
                Ok((socket, _)) => {
                    share.state.lock().unwrap().active = Instant::now();
                    let tls = tls.clone();
                    scope.spawn(move || {
                        let result = (|| {
                            socket.set_nonblocking(false)?;
                            let socket = share.work.socket(socket)?;
                            share.connection(StreamOwned::new(ServerConnection::new(tls)?, socket))
                        })();
                        if let Err(e) = result {
                            if share.work.check().is_ok() {
                                share.log(&format!("connection ended: {e}"))
                            }
                        }
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(20))
                }
                Err(e) => break Err(e.into()),
            }
        };
        share.work.cancel();
        result
    })
}
pub fn receive(addr: SocketAddrV4, job: &Job, sender: &str, folder: &Path) -> Result<bool> {
    job.receiving("setup");
    let cfg = Arc::new(
        ClientConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PeerCert::default()))
            .with_no_client_auth(),
    );
    let connect = || -> Result<_> {
        let tcp = TcpStream::connect_timeout(&addr.into(), Duration::from_secs(5))?;
        Ok(StreamOwned::new(
            ClientConnection::new(cfg.clone(), ServerName::IpAddress((*addr.ip()).into()))?,
            job.socket(tcp)?,
        ))
    };
    job.receiving("connect");
    let socket = connect()?;
    job.receiving("handshake");
    let (mut ws, _) = tungstenite::client(format!("wss://{addr}/websocket"), socket)
        .map_err(|_| "websocket unavailable")?;
    job.receiving("negotiation");
    send(&mut ws, r#"ack:0:wlanBandwidth?{"speed":"10.00"}"#)?;
    for _ in 0..32 {
        let (kind, idx, act, body) = read(&mut ws)?;
        if kind != "action" {
            continue;
        }
        let ack = format!("ack:{idx}:{act}");
        match act.as_str() {
            "wlanBandwidth" => send(&mut ws, format!(r#"{ack}?{{"speed":"10.00"}}"#))?,
            "versionNegotiation" => {
                send(&mut ws, format!(r#"{ack}?{{"version":1,"threadLimit":1}}"#))?
            }
            "cancel" => return Err("cancelled".into()),
            "sendRequest" => {
                job.receiving("offer");
                let task = body["id"]
                    .as_str()
                    .or_else(|| body["taskId"].as_str())
                    .filter(|s| {
                        !s.is_empty()
                            && s.len() <= 256
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    })
                    .ok_or("invalid task")?;
                let count = body["fileCount"]
                    .as_u64()
                    .filter(|v| (1..=10000).contains(v))
                    .ok_or("bad file count")? as usize;
                let size = body["totalSize"].as_u64().ok_or("missing size")?;
                let files:Vec<_>=(0..count).map(|i|json!({"name":if i==0{body["fileName"].as_str().unwrap_or("file").to_owned()}else{format!("file_{i}")},"type":body["mimeType"].as_str().unwrap_or("*/*")})).collect();
                job.event(json!({"event":"asked","sender":sender,"model":"Android","files":files,"total":size,"waits":true,"contact":false}));
                job.receiving("consent");
                let until = Instant::now() + Duration::from_secs(45);
                while job.answer.lock().unwrap().is_none() && Instant::now() < until {
                    job.check()?;
                    thread::sleep(Duration::from_millis(40))
                }
                if *job.answer.lock().unwrap() != Some(true) {
                    let response = json!({"taskId":task,"id":task,"type":3,"reason":"user refuse"});
                    send(&mut ws, format!("action:101:status?{response}"))?;
                    settle(&mut ws);
                    return Ok(false);
                }
                job.receiving("download");
                send(&mut ws, ack)?;
                let mut http = connect()?;
                write!(http,"GET /download?taskId={task} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")?;
                http.flush()?;
                let h = headers(&mut http)?;
                if h[0].split_whitespace().nth(1) != Some("200") {
                    return Err("download refused".into());
                }
                let mut tmp = tempfile::tempfile()?;
                let mut shown: Option<Instant> = None;
                download(job, &h, &mut http, &mut tmp, limit(size, count), |done| {
                    if shown.is_none_or(|t| t.elapsed() > Duration::from_millis(120)) {
                        shown = Some(Instant::now());
                        job.event(json!({"event":"incoming","done":done,"total":size.max(done)}))
                    }
                })?;
                job.receiving("unpack");
                tmp.rewind()?;
                let names = unpack(job, tmp, folder, limit(size, count))?;
                job.event(json!({"event":"stored","folder":folder,"names":names}));
                let response = json!({"id":task,"taskId":task,"type":1,"reason":"ok"});
                let _ = send(&mut ws, format!("action:100:status?{response}"));
                settle(&mut ws);
                return Ok(true);
            }
            _ => send(&mut ws, ack)?,
        }
    }
    Err("no transfer request".into())
}

#[cfg(test)]
#[test]
fn download_bodies() {
    let get = |head: &str, mut body: &[u8], max| {
        let mut out = Vec::new();
        let head = [head.to_owned()];
        download(&Job::default(), &head, &mut body, &mut out, max, |_| {}).map(|_| out)
    };
    let chunked = b"4\r\nnek\x0a\r\n3;x=1\r\nodr\r\n0\r\n\r\n";
    assert_eq!(get("Transfer-Encoding: chunked", chunked, 9).unwrap(), b"nek\nodr");
    assert!(get("Transfer-Encoding: chunked", chunked, 5).is_err());
    assert!(get("Transfer-Encoding: chunked", &chunked[..12], 9).is_err());
    assert_eq!(get("Content-Length: 3", b"neko", 9).unwrap(), b"nek");
    assert!(get("Content-Length: 5", b"neko", 9).is_err());
    assert_eq!(get("Connection: close", b"neko", 9).unwrap(), b"neko");
    assert!(get("Connection: close", b"neko", 3).is_err());
}

#[cfg(test)]
#[test]
fn unpack_olive_live_photo_archive() {
    let mut inner_buf = std::io::Cursor::new(Vec::new());
    {
        let mut inner = ZipWriter::new(&mut inner_buf);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        inner.start_file("IMG20261128113341.mp4", opts).unwrap();
        inner.write_all(b"fake-mp4-data").unwrap();
        inner.start_file("IMG20261128113341.jpg", opts).unwrap();
        inner.write_all(b"fake-jpg-data").unwrap();
        inner.finish().unwrap();
    }
    let inner_bytes = inner_buf.into_inner();

    let mut outer_file = tempfile::tempfile().unwrap();
    {
        let mut outer = ZipWriter::new(&mut outer_file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        outer
            .start_file("314b5e7c-78b3-40fb-8720-9e924ae21ec4@olive.zip", opts)
            .unwrap();
        outer.write_all(&inner_bytes).unwrap();
        outer.finish().unwrap();
    }
    outer_file.rewind().unwrap();

    let dest = tempfile::tempdir().unwrap();
    let names = unpack(
        &Job::default(),
        outer_file,
        dest.path(),
        inner_bytes.len() as u64 + 1024,
    )
    .unwrap();
    assert_eq!(
        names,
        vec![
            "IMG20261128113341.jpg".to_string(),
            "IMG20261128113341.mp4".to_string()
        ]
    );
    assert_eq!(
        fs::read(dest.path().join("IMG20261128113341.jpg")).unwrap(),
        b"fake-jpg-data"
    );
    assert_eq!(
        fs::read(dest.path().join("IMG20261128113341.mp4")).unwrap(),
        b"fake-mp4-data"
    );
    assert!(!dest
        .path()
        .join("314b5e7c-78b3-40fb-8720-9e924ae21ec4@olive.zip")
        .exists());
}

#[cfg(test)]
fn zip_with(entries: &[(&str, &[u8])]) -> fs::File {
    let mut file = tempfile::tempfile().unwrap();
    let mut zip = ZipWriter::new(&mut file);
    for (name, data) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
    file.rewind().unwrap();
    file
}

#[cfg(test)]
#[test]
fn unpack_never_writes_outside_the_folder() {
    for name in ["../evil.txt", "a/../../evil.txt", "..\\evil.txt", "/evil.txt", "C:\\evil.txt"] {
        let dest = tempfile::tempdir().unwrap();
        let result = unpack(&Job::default(), zip_with(&[(name, b"x")]), dest.path(), 1024);
        assert!(result.is_err(), "{name}: {result:?}");
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0, "{name}");
    }
}

// Android allows names that Windows does not. One such name must not stop the
// whole transfer: the file is saved under a cleaned name.
#[cfg(test)]
#[test]
fn unpack_keeps_files_whose_names_windows_forbids() {
    for name in ["Screenshot 12:30.png", "what?.png", "aux.txt", "trailing. "] {
        let dest = tempfile::tempdir().unwrap();
        let file = zip_with(&[(name, b"x"), ("plain.txt", b"y")]);
        let saved = unpack(&Job::default(), file, dest.path(), 1024)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(saved.len(), 2, "{name}");
        assert_eq!(fs::read(dest.path().join(&saved[0])).unwrap(), b"x", "{name}");
        assert_eq!(saved[1], "plain.txt");
    }
}

#[cfg(test)]
#[test]
fn unpack_refuses_symlinks_and_keeps_nothing() {
    let mut file = tempfile::tempfile().unwrap();
    let mut zip = ZipWriter::new(&mut file);
    zip.start_file("first.txt", SimpleFileOptions::default()).unwrap();
    zip.write_all(b"x").unwrap();
    zip.add_symlink("link", "../outside", SimpleFileOptions::default()).unwrap();
    zip.finish().unwrap();
    file.rewind().unwrap();
    let dest = tempfile::tempdir().unwrap();
    assert!(unpack(&Job::default(), file, dest.path(), 1024).is_err());
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
}

#[cfg(test)]
#[test]
fn unpack_refuses_more_data_than_announced() {
    let dest = tempfile::tempdir().unwrap();
    let big = vec![0u8; 4096];
    assert!(unpack(&Job::default(), zip_with(&[("big.bin", &big)]), dest.path(), 1024).is_err());
    assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 0);
}
