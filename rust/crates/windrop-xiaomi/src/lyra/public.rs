// SPDX-License-Identifier: GPL-2.0-only
//! Public ("everyone") Lyra mode: LAN sharing without a Xiaomi account.
//!
//! Implemented from anDrop 1.4.0's Lyra public-mode protocol flow. The
//! ephemeral P-256 key protects only the session; it does not establish an
//! account or device identity, so the desktop must ask unless auto-accept is
//! explicitly configured for everyone.
use super::express::{self, bytes, frame, int, long, tlv, Frame};
use super::transfer::Job;
use super::*;
use hkdf::Hkdf;
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use windrop_transfer::atomic::{AsyncAtomicTempFile, AtomicTempFile};
use windrop_transfer::names::sanitize_incoming_name;
use p256::{ecdh::EphemeralSecret, elliptic_curve::sec1::ToEncodedPoint, PublicKey};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Read;
use std::sync::{Mutex, OnceLock};
use tokio::io::AsyncReadExt;
use tokio::net::TcpSocket;

const SHARE: &str = "com.miui.mishare.connectivity:miLyraShareTransfer";
pub const APP_ID: &str = "com.windrop.windows";
const TRUST_EVERYONE: u32 = 48;
const LOCAL_ID: u32 = 1;
const CONNECTION: u32 = 0x170002;
const PHYSICAL_ID: u64 = 0x170001;
const SALT: &str = "5ed5a3f836f6b54f7b1efad02714d5177b8a1f0f19e369cc0be8d98ba6297317";
const SETUP: Duration = Duration::from_secs(55);
// The public listener has a single advertised socket. A valid initial
// PhysicalSync is not proof of a responsive peer. Bound the entire inbound
// handshake, including logical sync, rather than just the first read.
const INBOUND_HANDSHAKE: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_secs(10);
const IDLE: Duration = Duration::from_secs(120);
const MAX_FILES: usize = 256;
const PART: usize = 992;
const MAX_PARTS: usize = 128;
// Control packets kept for later while a file is on its way.
const MAX_HELD: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Account,
    Everyone,
}
impl Mode {
    pub fn parse(raw: &str) -> Self {
        if raw.eq_ignore_ascii_case("everyone") {
            Self::Everyone
        } else {
            Self::Account
        }
    }
}

pub struct Pending {
    pub answer: watch::Sender<Option<bool>>,
    pub cancel: watch::Sender<bool>,
    pub incoming: bool,
}

// ---- small raw protobuf helpers (field 8 of the public auth envelope) ----

#[derive(Clone, Debug)]
enum Pb {
    Int(u64),
    Bytes(Vec<u8>),
}

fn varint(mut n: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while n >= 128 {
        out.push((n as u8 & 127) | 128);
        n >>= 7;
    }
    out.push(n as u8);
    out
}
fn pb_int(tag: u32, n: u64) -> Vec<u8> {
    let mut out = varint(u64::from(tag) << 3);
    out.extend(varint(n));
    out
}
fn pb_bytes(tag: u32, b: &[u8]) -> Vec<u8> {
    let mut out = varint(u64::from(tag) << 3 | 2);
    out.extend(varint(b.len() as u64));
    out.extend(b);
    out
}
fn pb_fields(data: &[u8]) -> Result<Vec<(u32, Pb)>> {
    fn take(data: &[u8], pos: &mut usize) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *data.get(*pos).ok_or("truncated protobuf varint")?;
            *pos += 1;
            value |= u64::from(b & 127) << shift;
            if b < 128 {
                return Ok(value);
            }
        }
        Err("invalid protobuf varint".into())
    }
    let mut pos = 0;
    let mut out = Vec::new();
    while pos < data.len() {
        if out.len() >= 1024 {
            return Err("too many protobuf fields".into());
        }
        let key = take(data, &mut pos)?;
        let tag = (key >> 3) as u32;
        ensure(tag > 0 && tag < (1 << 29), "bad protobuf tag")?;
        let value = match key & 7 {
            0 => Pb::Int(take(data, &mut pos)?),
            1 => {
                let end = pos
                    .checked_add(8)
                    .filter(|e| *e <= data.len())
                    .ok_or("truncated field")?;
                let b = data[pos..end].to_vec();
                pos = end;
                Pb::Bytes(b)
            }
            2 => {
                let n = take(data, &mut pos)? as usize;
                let end = pos
                    .checked_add(n)
                    .filter(|e| *e <= data.len())
                    .ok_or("truncated field")?;
                let b = data[pos..end].to_vec();
                pos = end;
                Pb::Bytes(b)
            }
            5 => {
                let end = pos
                    .checked_add(4)
                    .filter(|e| *e <= data.len())
                    .ok_or("truncated field")?;
                let b = data[pos..end].to_vec();
                pos = end;
                Pb::Bytes(b)
            }
            _ => return Err("unsupported protobuf wire type".into()),
        };
        out.push((tag, value));
    }
    Ok(out)
}
fn pb_num(fields: &[(u32, Pb)], tag: u32) -> Option<u64> {
    fields.iter().rev().find_map(|(t, v)| match (t, v) {
        (t, Pb::Int(n)) if *t == tag => Some(*n),
        _ => None,
    })
}
fn pb_data<'a>(fields: &'a [(u32, Pb)], tag: u32) -> Option<&'a [u8]> {
    fields.iter().rev().find_map(|(t, v)| match (t, v) {
        (t, Pb::Bytes(b)) if *t == tag => Some(b.as_slice()),
        _ => None,
    })
}
fn pb_all_data<'a>(fields: &'a [(u32, Pb)], tag: u32) -> Vec<&'a [u8]> {
    fields
        .iter()
        .filter_map(|(t, v)| match (t, v) {
            (t, Pb::Bytes(b)) if *t == tag => Some(b.as_slice()),
            _ => None,
        })
        .collect()
}

fn public_identity(app_id: &str, digest: &[u8; 32]) -> Vec<u8> {
    let colon_hex = digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let profile = hex::decode("0100ffff0000001500030000000000040000ff00000600010000000101")
        .unwrap_or_default();
    let mut out = pb_int(1, 2);
    out.extend(pb_bytes(2, app_id.as_bytes()));
    out.extend(pb_bytes(3, colon_hex.as_bytes()));
    out.extend(pb_bytes(5, &profile));
    out
}
fn response_identity(app_id: &str) -> Vec<u8> {
    let mut out = pb_int(1, 2);
    out.extend(pb_bytes(2, app_id.as_bytes()));
    out.extend(pb_int(6, 1));
    out
}
fn read_executable_digest() -> std::io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(std::env::current_exe()?)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

async fn executable_digest() -> std::io::Result<&'static [u8; 32]> {
    static DIGEST: OnceLock<[u8; 32]> = OnceLock::new();
    if let Some(digest) = DIGEST.get() {
        return Ok(digest);
    }
    let digest = tokio::task::spawn_blocking(read_executable_digest)
        .await
        .map_err(|e| std::io::Error::other(format!("executable digest task failed: {e}")))??;
    Ok(DIGEST.get_or_init(|| digest))
}

fn mesh(kind: u8, body: Vec<u8>) -> Result<Vec<u8>> {
    ensure(matches!(kind, 9 | 17), "invalid mesh kind")?;
    let mut p = vec![kind, 4];
    p.extend(u16::try_from(body.len() + 4)?.to_be_bytes());
    p.extend(body);
    Ok(p)
}
fn mesh_parts(p: &[u8]) -> Result<(u8, Vec<u8>)> {
    let header = p.get(1).map_or(0, |v| usize::from(v & 15));
    ensure(
        p.len() >= 4
            && header >= 4
            && header <= p.len()
            && u16::from_be_bytes([p[2], p[3]]) as usize == p.len(),
        "invalid mesh",
    )?;
    Ok((p[0], p[header..].to_vec()))
}
// Reject stale first segments before handing the single advertised socket to
// a session. A split request is checked again after KCP reassembly (5 s cap).
pub(super) fn starts_physical_sync(p: &[u8], fragmented: bool) -> bool {
    if p.len() < 4 || p[0] != 9 || p[1] & 15 < 4 {
        return false;
    }
    if fragmented {
        return usize::from(u16::from_be_bytes([p[2], p[3]])) > p.len();
    }
    let Ok((_, body)) = mesh_parts(p) else {
        return false;
    };
    PhysicalOuter::decode(&body[..])
        .ok()
        .and_then(|outer| outer.envelope?.frame)
        .filter(|frame| frame.kind() == 1)
        .and_then(|frame| frame.sync_request)
        .is_some_and(|req| matches!(req.medium(), 128 | 256))
}
fn physical_frame(p: &[u8]) -> Option<PhysicalFrameInner> {
    let (kind, body) = mesh_parts(p).ok()?;
    if kind != 9 {
        return None;
    }
    PhysicalOuter::decode(&body[..]).ok()?.envelope?.frame
}
pub(super) fn physical(f: PhysicalFrameInner) -> Result<Vec<u8>> {
    mesh(
        9,
        msg!(PhysicalOuter, envelope: msg!(PhysicalEnvelope, frame: f)).encode_to_vec(),
    )
}
fn logical(f: LogicalFrameMsg) -> Result<Vec<u8>> {
    mesh(
        17,
        msg!(LogicalOuter, envelope: msg!(LogicalEnvelopeMsg, frame: f)).encode_to_vec(),
    )
}
fn wire_name(name: &str) -> String {
    let mut out = String::new();
    for ch in name.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > 15 {
            break;
        }
        out.push(ch);
    }
    let trimmed = out.trim();
    if trimmed.is_empty() {
        "Windrop".to_string()
    } else {
        trimmed.to_string()
    }
}

// ---- public key agreement ----

struct Agreement {
    secret: EphemeralSecret,
    nonce: [u8; 32],
}
impl Agreement {
    fn new() -> Self {
        Self {
            secret: EphemeralSecret::random(&mut rand::rngs::OsRng),
            nonce: rand::random::<[u8; 32]>(),
        }
    }
    fn point(&self) -> Vec<u8> {
        self.secret
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec()
    }
    fn suite(&self) -> Vec<u8> {
        let key_point = pb_int(1, 1);
        let mut kp = key_point;
        kp.extend(pb_bytes(2, &self.point()));
        let mut out = pb_int(1, 1);
        out.extend(pb_bytes(2, &self.nonce));
        out.extend(pb_int(3, 32));
        out.extend(pb_int(4, 2));
        out.extend(pb_bytes(5, &kp));
        out
    }
    fn offer(&self, responder: bool) -> Vec<u8> {
        let mut proposal = pb_int(1, if responder { 2 } else { 1 });
        let suite = pb_bytes(1, &self.suite());
        proposal.extend(pb_bytes(if responder { 3 } else { 2 }, &suite));
        let mut out = pb_int(1, 5);
        out.extend(pb_int(2, 6));
        out.extend(pb_bytes(8, &proposal));
        out
    }
    fn finish(&self, offer: &[u8], responder: bool) -> Result<[u8; 32]> {
        let outer = pb_fields(offer)?;
        ensure(
            pb_num(&outer, 1) == Some(5) && pb_num(&outer, 2) == Some(6),
            "agreement envelope",
        )?;
        let phase = pb_fields(pb_data(&outer, 8).ok_or("missing proposal")?)?;
        ensure(
            pb_num(&phase, 1) == Some(if responder { 1 } else { 2 }),
            "agreement phase",
        )?;
        let suite_wrapper = pb_fields(
            pb_data(&phase, if responder { 2 } else { 3 }).ok_or("missing suite wrapper")?,
        )?;
        let suite = pb_fields(pb_data(&suite_wrapper, 1).ok_or("missing suite")?)?;
        ensure(
            pb_num(&suite, 1) == Some(1)
                && pb_num(&suite, 3) == Some(32)
                && pb_num(&suite, 4) == Some(2),
            "unsupported suite",
        )?;
        let peer_nonce = pb_data(&suite, 2).ok_or("missing nonce")?;
        ensure(peer_nonce.len() == 32, "invalid nonce")?;
        let key = pb_fields(pb_data(&suite, 5).ok_or("missing public key")?)?;
        ensure(pb_num(&key, 1) == Some(1), "invalid key kind")?;
        let point = pb_data(&key, 2).ok_or("missing point")?;
        ensure(point.len() == 65 && point[0] == 4, "invalid public key")?;
        let peer = PublicKey::from_sec1_bytes(point)?;
        let shared = self
            .secret
            .diffie_hellman(&peer)
            .raw_secret_bytes()
            .to_vec();
        let info = if responder {
            [peer_nonce, self.nonce.as_slice()].concat()
        } else {
            [self.nonce.as_slice(), peer_nonce].concat()
        };
        let mut key = [0u8; 32];
        Hkdf::<Sha256>::new(Some(&hex::decode(SALT)?), &shared)
            .expand(&info, &mut key)
            .map_err(|_| "HKDF failed")?;
        Ok(key)
    }
}

// ---- public Lyra session ----

#[derive(Debug)]
struct RetryablePublicError(String);
impl std::fmt::Display for RetryablePublicError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RetryablePublicError {}

pub struct PublicSession {
    link: Link,
    held: VecDeque<Vec<u8>>,
    local: u32,
    remote: u32,
    full: u32,
    key: Option<[u8; 32]>,
    short: String,
    peer: Ipv4Addr,
    local_ip: Ipv4Addr,
    peer_type: u64,
    channel: Option<u32>,
    service: String,
    inline_port: Option<Vec<u8>>,
}

impl PublicSession {
    fn new(link: Link, peer: Ipv4Addr, local_ip: Ipv4Addr, full: u32) -> Self {
        Self {
            link,
            held: VecDeque::new(),
            local: LOCAL_ID,
            remote: 0,
            full,
            key: None,
            short: hex::encode_upper(rand::random::<[u8; 4]>()),
            peer,
            local_ip,
            peer_type: 0,
            channel: None,
            service: String::new(),
            inline_port: None,
        }
    }
    async fn recv_mesh(&mut self) -> Result<(u8, Vec<u8>)> {
        let p = timeout(Duration::from_secs(150), self.link.recv()).await??;
        mesh_parts(&p)
    }
    async fn handle_physical(&mut self, f: PhysicalFrameInner) -> Result<()> {
        ensure(f.close.is_none(), "phone closed session")?;
        if let Some(h) = f.heartbeat {
            let ack = msg!(PhysicalFrameInner, id: 0, kind: 5,
                heartbeat_ack: msg!(PhysicalHeartbeatAck,
                    uptime_ms: now(), request_status: h.status(),
                    request_uptime_ms: h.uptime_ms(), request_field4: 0));
            self.link.send(physical(ack)?).await?;
        }
        Ok(())
    }
    async fn next_packet(&mut self) -> Result<Vec<u8>> {
        match self.held.pop_front() {
            Some(p) => Ok(p),
            None => self.link.recv().await,
        }
    }
    /// Runs file I/O while answering the phone's heartbeats. A phone that gets no
    /// answer closes the session in the middle of a large file (#761).
    async fn keep_alive<T>(&mut self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tokio::pin!(work);
        loop {
            let packet = tokio::select! {
                biased;
                p = self.link.recv() => p?,
                r = &mut work => return r,
            };
            match physical_frame(&packet) {
                Some(f) => self.handle_physical(f).await?,
                // Express events are read in order once the file is written.
                None => {
                    ensure(self.held.len() < MAX_HELD, "too many control packets")?;
                    self.held.push_back(packet);
                }
            }
        }
    }
    /// Runs a whole receive, the wait for the user's answer included, while answering
    /// heartbeats: without an answer the phone gives up about ten seconds in.
    /// The files come over their own lanes, so the end of this link does not end them.
    async fn keep_alive_receiving<T>(&mut self, work: impl std::future::Future<Output = Result<T>>) -> Result<T> {
        tokio::pin!(work);
        loop {
            let packet = tokio::select! {
                biased;
                p = self.link.recv() => p,
                r = &mut work => return r,
            };
            let Ok(packet) = packet else {
                return work.await;
            };
            if let Some(f) = physical_frame(&packet) {
                if self.handle_physical(f).await.is_err() {
                    return work.await;
                }
            }
        }
    }
    async fn read_logical(&mut self) -> Result<(LogicalFrameMsg, LogicalInner)> {
        loop {
            let (kind, body) = self.recv_mesh().await?;
            if kind == 9 {
                let f = PhysicalOuter::decode(&body[..])?
                    .envelope
                    .and_then(|e| e.frame)
                    .ok_or("missing physical frame")?;
                self.handle_physical(f).await?;
                continue;
            }
            if kind != 17 {
                continue;
            }
            let f = LogicalOuter::decode(&body[..])?
                .envelope
                .and_then(|e| e.frame)
                .ok_or("missing logical frame")?;
            if self.full != 0 && f.full() != self.full {
                continue;
            }
            if self.full == 0 {
                self.full = f.full();
                ensure(self.full != 0, "zero connection id")?;
            }
            self.remote = f.local();
            let clear = if let Some(key) = &self.key {
                ensure(f.encrypted(), "unexpected clear frame")?;
                open(key, f.body())?
            } else {
                ensure(!f.encrypted(), "unexpected encrypted frame")?;
                f.body().to_vec()
            };
            let inner = LogicalInner::decode(&clear[..])?;
            if inner.close.is_some() {
                return Err(Box::new(RetryablePublicError(
                    "peer closed logical channel".into(),
                )));
            }
            return Ok((f, inner));
        }
    }
    async fn send_inner(&mut self, inner: LogicalInner, encrypted: bool) -> Result<()> {
        let mut body = inner.encode_to_vec();
        if encrypted {
            let key = self.key.as_ref().ok_or("missing channel key")?;
            body = seal(key, &body)?;
        }
        let f = msg!(LogicalFrameMsg, local: self.local, remote: self.remote,
            full: self.full, encrypted: encrypted, body: body);
        self.link.send(logical(f)?).await
    }
    async fn send_sync(&mut self, reply: bool, service: &str) -> Result<()> {
        let mut sync = msg!(LogicalSync, timeout_ms: 10000, trust: TRUST_EVERYONE,
            uid_feature: vec![]);
        if !reply {
            sync.service = Some(service.to_string());
        }
        self.send_inner(msg!(LogicalInner, kind: 5, sync: sync), false)
            .await
    }
    pub async fn connect(
        local: Ipv4Addr,
        peer: SocketAddrV4,
        name: &str,
        medium: u16,
    ) -> Result<Self> {
        ensure(matches!(medium, 128 | 256), "unsupported medium")?;
        let link = Link::connect(local, peer).await?;
        let mut s = Self::new(link, *peer.ip(), local, CONNECTION);
        let device = msg!(PhysicalDevice, short_id: s.short.as_bytes().to_vec(),
            device_type: 21, name: wire_name(name));
        let info = msg!(PhysicalSync, timestamp: now(), device: device, medium: u64::from(medium), medium_dup: 128);
        let frame = msg!(PhysicalFrameInner, id: PHYSICAL_ID, kind: 1, sync_request: info);
        s.link.send(physical(frame)?).await?;
        loop {
            let (kind, body) = s.recv_mesh().await?;
            if kind != 9 {
                continue;
            }
            let f = PhysicalOuter::decode(&body[..])?
                .envelope
                .and_then(|e| e.frame)
                .ok_or("missing physical reply")?;
            s.handle_physical(f.clone()).await?;
            if let Some(reply) = &f.sync_reply {
                s.peer_type = reply.device.as_ref().map_or(0, |d| d.device_type());
                break;
            }
        }
        s.send_sync(false, SHARE).await?;
        loop {
            let (_, inner) = s.read_logical().await?;
            if inner.kind() == 5 {
                let sync = inner.sync.as_ref().ok_or("missing sync reply")?;
                ensure(sync.trust() == TRUST_EVERYONE, "trust mode")?;
                break;
            }
        }
        let agreement = Agreement::new();
        s.send_inner(
            msg!(LogicalInner, kind: 6, auth: msg!(AuthExchange, kind: 1, payload: agreement.offer(false))),
            false,
        )
        .await?;
        let key = loop {
            let (_, inner) = s.read_logical().await?;
            if inner.kind() == 6 {
                let auth = inner.auth.as_ref().ok_or("missing auth")?;
                break agreement.finish(auth.payload(), false)?;
            }
        };
        s.key = Some(key);
        s.service = SHARE.to_string();
        Ok(s)
    }
    pub async fn accept(
        link: Link,
        name: &str,
        peer: Ipv4Addr,
        local_ip: Ipv4Addr,
        ident: [u8; 4],
    ) -> Result<Self> {
        let mut s = Self::new(link, peer, local_ip, 0);
        s.short = hex::encode_upper(ident);
        let (kind, body) = s.recv_mesh().await?;
        ensure(kind == 9, "expected physical sync")?;
        let f = PhysicalOuter::decode(&body[..])?
            .envelope
            .and_then(|e| e.frame)
            .ok_or("missing physical sync")?;
        ensure(
            f.kind() == 1 && f.sync_request.is_some(),
            "expected physical sync request",
        )?;
        let req = f.sync_request.as_ref().unwrap();
        ensure(matches!(req.medium(), 128 | 256), "unsupported medium")?;
        s.peer_type = req.device.as_ref().map_or(0, |d| d.device_type());
        let device = msg!(PhysicalDevice, short_id: s.short.as_bytes().to_vec(),
            device_type: 21, name: wire_name(name));
        let reply = msg!(PhysicalSyncReply, timestamp: now(), device: device, medium: req.medium());
        let frame = msg!(PhysicalFrameInner, id: PHYSICAL_ID, kind: 2, sync_reply: reply);
        s.link.send(physical(frame)?).await?;
        let service = loop {
            let (_, inner) = s.read_logical().await?;
            if inner.kind() == 5 {
                let sync = inner.sync.as_ref().ok_or("missing sync")?;
                ensure(sync.trust() == TRUST_EVERYONE, "trust mode")?;
                let service = sync.service().to_string();
                ensure(service.ends_with(":miLyraShareTransfer"), "service")?;
                s.service = service.clone();
                s.send_sync(true, &service).await?;
                break service;
            }
        };
        let _ = service;
        let agreement = Agreement::new();
        let key = loop {
            let (_, inner) = s.read_logical().await?;
            if inner.kind() == 6 {
                let auth = inner.auth.as_ref().ok_or("missing auth")?;
                let key = agreement.finish(auth.payload(), true)?;
                s.send_inner(
                    msg!(LogicalInner, kind: 6, auth: msg!(AuthExchange, kind: 1, payload: agreement.offer(true))),
                    false,
                )
                .await?;
                break key;
            }
        };
        s.key = Some(key);
        loop {
            let (_, inner) = s.read_logical().await?;
            if inner.kind() == 1 {
                let req = inner
                    .service_request
                    .as_ref()
                    .ok_or("missing service request")?;
                ensure(
                    req.service() == s.service && req.trust() == TRUST_EVERYONE,
                    "service mismatch",
                )?;
                if let Ok(user) = pb_fields(req.user_data()) {
                    s.inline_port = pb_data(&user, 10).map(|v| v.to_vec());
                }
                let response = msg!(ServiceResponse, status: 0, user_data: response_identity(APP_ID), version: 1);
                s.send_inner(
                    msg!(LogicalInner, kind: 2, service_response: response),
                    true,
                )
                .await?;
                break;
            }
        }
        loop {
            let (_, inner) = s.read_logical().await?;
            if inner.kind() == 3 {
                let ack = inner.ack.as_ref().ok_or("missing ack")?;
                ensure(ack.status_code() == 0, "ack rejected")?;
                break;
            }
        }
        Ok(s)
    }
    pub async fn open_service(&mut self, app_id: &str, digest: &[u8; 32]) -> Result<()> {
        let request = msg!(ServiceRequest, version: 1, service: SHARE.to_string(),
            user_data: public_identity(app_id, digest), trust: TRUST_EVERYONE,
            timeout_ms: 10000, medium: 128);
        self.send_inner(msg!(LogicalInner, kind: 1, service_request: request), true)
            .await?;
        loop {
            let (_, inner) = self.read_logical().await?;
            if inner.kind() == 2 {
                let response = inner
                    .service_response
                    .as_ref()
                    .ok_or("missing service response")?;
                let status = response.status();
                if status != 0 {
                    return Err(Box::new(RetryablePublicError(format!(
                        "service rejected status={status}"
                    ))));
                }
                return Ok(());
            }
        }
    }
    async fn send_proxy(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        let key = self.key.as_ref().ok_or("missing channel key")?;
        let mut b = vec![16, 0, kind, 16];
        b.extend(u16::try_from(body.len() + 16)?.to_be_bytes());
        b.resize(16, 0);
        b.extend(body);
        let sealed = seal(key, &b)?;
        let mut p = vec![33, 4];
        p.extend(u16::try_from(sealed.len() + 5)?.to_be_bytes());
        p.push(self.remote as u8);
        p.extend(sealed);
        self.link.send(p).await
    }
    async fn read_proxy(&mut self, expected: u8) -> Result<Vec<u8>> {
        let key = self.key.ok_or("missing channel key")?;
        loop {
            let p = self.next_packet().await?;
            if p.len() >= 4 && p[0] == 9 {
                if let Some(f) = physical_frame(&p) {
                    self.handle_physical(f).await?;
                }
                continue;
            }
            if p.len() < 5 || p[0] != 33 || p[1] != 4 {
                continue;
            }
            ensure(
                u16::from_be_bytes([p[2], p[3]]) as usize == p.len(),
                "bad proxy length",
            )?;
            let data = open(&key, &p[5..])?;
            ensure(
                data.len() >= 16
                    && data[0] == 16
                    && data[2] == expected
                    && data[3] == 16
                    && u16::from_be_bytes([data[4], data[5]]) as usize == data.len(),
                "bad proxy frame",
            )?;
            return Ok(data[16..].to_vec());
        }
    }
    async fn send_rtm(&mut self, data: &[u8]) -> Result<()> {
        let channel = self.channel.ok_or("missing express channel")?;
        let mut body = Vec::new();
        body.extend(channel.to_be_bytes());
        body.push(0x82);
        body.push(0x38);
        body.extend(u16::try_from(data.len() + 8)?.to_be_bytes());
        body.extend([0, 0, 0, 1]);
        body.extend(data);
        self.send_proxy(1, &body).await
    }
    async fn post(&mut self, data: &[u8]) -> Result<()> {
        self.send_rtm(data).await
    }
    async fn read_event(&mut self, expected: u16) -> Result<Frame> {
        let body = timeout(IDLE, self.read_proxy(1)).await??;
        ensure(
            body.len() >= 12
                && body[4] == 0x82
                && u16::from_be_bytes([body[6], body[7]]) as usize == body.len() - 4
                && body[8..12] == [0, 0, 0, 1],
            "bad RTM header",
        )?;
        let f = Frame::parse(&body[12..])?;
        ensure(f.kind == expected, "unexpected express event")?;
        Ok(f)
    }
    fn business_part(serial: u32, payload: &[u8], more: bool) -> Vec<u8> {
        frame(
            2,
            &[
                int(0, serial),
                bytes(1, payload),
                tlv(1, 2, &[u8::from(more)]),
            ],
        )
    }
    fn business(serial: u32, kind: u16, data: &[u8]) -> Vec<u8> {
        let body = [pb_int(1, kind as u64), pb_bytes(2, data)].concat();
        Self::business_part(serial, &body, false)
    }
    async fn receipt(&mut self, kind: u16, serial: u32, task: Option<&[u8]>) -> Result<()> {
        let event = timeout(Duration::from_secs(60), self.read_event(2)).await??;
        if task.is_some() {
            ensure(event.num(2)? == 0, "multipart response")?;
        }
        let response = pb_fields(event.get(1)?)?;
        ensure(pb_num(&response, 1) == Some(kind as u64), "business phase")?;
        let result = pb_fields(pb_data(&response, 2).ok_or("missing receipt body")?)?;
        if let Some(task) = task {
            if let Some(found) = pb_data(&result, 2) {
                ensure(found == task, "task id")?;
            }
        }
        ensure(
            pb_num(&result, 1) == Some(serial as u64) && pb_num(&result, 3).unwrap_or(0) == 0,
            "not accepted",
        )?;
        Ok(())
    }
    async fn open_express(&mut self) -> Result<([u8; 16], u16, u8)> {
        self.send_inner(
            msg!(LogicalInner, kind: 3, ack: msg!(LogicalAck, status_code: 0)),
            true,
        )
        .await?;
        let mut req = pb_int(1, 1);
        req.extend(pb_int(2, u64::from(self.full)));
        req.extend(pb_int(3, 128));
        self.send_proxy(5, &req).await?;
        let reply = timeout(Duration::from_secs(10), self.read_proxy(6)).await??;
        let fields = pb_fields(&reply)?;
        let channel = pb_num(&fields, 2).ok_or("missing channel")? as u32;
        ensure(
            channel > 0 && pb_num(&fields, 3).unwrap_or(0) == 0,
            "proxy rejected",
        )?;
        self.channel = Some(channel);
        let hello = timeout(Duration::from_secs(10), self.read_event(1)).await??;
        let port = u16::try_from(hello.num(3)?).map_err(|_| "invalid MiExpress port")?;
        let key = hello.get(4)?;
        let count = u8::try_from(hello.num(5)?).map_err(|_| "invalid MiExpress lane count")?;
        ensure(
            count >= 1 && count <= 8 && port >= 1024 && key.len() == 16,
            "invalid MiExpress hello",
        )?;
        let mut key16 = [0u8; 16];
        key16.copy_from_slice(key);
        Ok((key16, port, count))
    }
    pub async fn send_files(&mut self, job: &Job, paths: Vec<PathBuf>) -> Result<&'static str> {
        ensure(!paths.is_empty() && paths.len() <= MAX_FILES, "file_limit")?;
        let mut files = Vec::new();
        let mut names = HashSet::new();
        let mut total = 0u64;
        for path in &paths {
            let meta = tokio::fs::metadata(path).await?;
            ensure(meta.is_file(), "only regular files are supported")?;
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or("invalid file name")?
                .to_string();
            ensure(
                !name.is_empty() && name.len() <= 240 && names.insert(name.to_ascii_lowercase()),
                "file_limit",
            )?;
            total = total.checked_add(meta.len()).ok_or("file_limit")?;
            files.push((path.clone(), name, meta.len()));
        }
        let (key, port, count) = self
            .open_express()
            .await
            .map_err(|e| public_err("express", e.as_ref()))?;
        eprintln!(
            "Lyra public express: port={port} lanes={count} channel={:?}",
            self.channel
        );
        let mut lanes = Vec::new();
        for lane_no in 0..count {
            let sock = TcpSocket::new_v4()?;
            sock.bind(SocketAddrV4::new(job.local, 0).into())?;
            let _ = windrop_transfer::netif::pin_unicast_if_v4(&sock, job.local);
            match timeout(
                Duration::from_secs(10),
                sock.connect(SocketAddrV4::new(job.peer, port).into()),
            )
            .await
            {
                Ok(Ok(lane)) => {
                    lane.set_nodelay(true)?;
                    lanes.push(lane);
                }
                Ok(Err(e)) => {
                    eprintln!(
                        "Lyra public lane {lane_no}/{count} connect failed: port={port} {}: {e}",
                        io_detail(&e)
                    );
                    return Err(e.into());
                }
                Err(e) => {
                    eprintln!(
                        "Lyra public lane {lane_no}/{count} connect timed out: port={port} {}",
                        io_detail(&e)
                    );
                    return Err(e.into());
                }
            }
        }
        let task = now().to_string().into_bytes();
        if files.len() == 1 {
            let (_, name, size) = &files[0];
            let mut info = pb_bytes(1, name.as_bytes());
            info.extend(pb_int(2, *size));
            info.extend(pb_bytes(3, b"1"));
            info.extend(pb_bytes(5, b"application/octet-stream"));
            let mut invitation = pb_int(1, 1);
            invitation.extend(pb_bytes(2, job.name.as_bytes()));
            invitation.extend(pb_bytes(3, &task));
            invitation.extend(pb_bytes(5, &info));
            invitation.extend(pb_bytes(7, b"android.intent.action.SEND"));
            invitation.extend(pb_bytes(10, APP_ID.as_bytes()));
            let data = Self::business(1, 1, &invitation);
            self.post(&data)
                .await
                .map_err(|e| public_err("invitation", e.as_ref()))?;
            self.receipt(2, 1, None)
                .await
                .map_err(|e| public_err("invitation", e.as_ref()))?;
        } else {
            let mut invitation = pb_int(1, 1);
            invitation.extend(pb_bytes(2, job.name.as_bytes()));
            invitation.extend(pb_bytes(3, &task));
            for (index, (_, name, size)) in files.iter().enumerate() {
                let id = (index + 1).to_string();
                let mut info = pb_bytes(1, name.as_bytes());
                info.extend(pb_int(2, *size));
                info.extend(pb_bytes(3, id.as_bytes()));
                info.extend(pb_bytes(5, b"application/octet-stream"));
                invitation.extend(pb_bytes(5, &info));
            }
            invitation.extend(pb_bytes(7, b"android.intent.action.SEND"));
            invitation.extend(pb_bytes(10, APP_ID.as_bytes()));
            let payload = [pb_int(1, 1), pb_bytes(2, &invitation)].concat();
            let parts = payload.chunks(PART).collect::<Vec<_>>();
            ensure(parts.len() <= MAX_PARTS, "file_limit")?;
            for (index, part) in parts.iter().enumerate() {
                let data = Self::business_part(1, *part, index + 1 < parts.len());
                self.post(&data)
                    .await
                    .map_err(|e| public_err("invitation", e.as_ref()))?;
            }
            self.receipt(2, 1, Some(task.as_slice()))
                .await
                .map_err(|e| public_err("invitation", e.as_ref()))?;
        }
        let mut done = 0u64;
        let mut last = Instant::now();
        for (index, (path, name, size)) in files.iter().enumerate() {
            let stream = (index + 1) as u32;
            let tag = stream.to_string();
            let event = frame(
                3,
                &[
                    int(0, 0),
                    int(1, stream),
                    long(2, *size),
                    bytes(3, b""),
                    bytes(4, name.as_bytes()),
                    bytes(5, tag.as_bytes()),
                ],
            );
            self.post(&event)
                .await
                .map_err(|e| public_err("post stream", e.as_ref()))?;
            let begin = timeout(Duration::from_secs(15), self.read_event(4))
                .await
                .map_err(|e| public_err("stream begin timeout", &e))?
                .map_err(|e| public_err("read stream begin", e.as_ref()))?;
            let mode = begin.num(2)?;
            ensure(
                begin.num(1)? == stream && matches!(mode, 1 | 2),
                "stream mode",
            )?;
            eprintln!(
                "Lyra public stream: stream={stream} size={} mode={mode} lanes={}",
                *size,
                lanes.len()
            );
            let mut file = tokio::fs::File::open(path).await?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut offset = 0u64;
            let mut lane_index = 0usize;
            let mut chunk_index = 0usize;
            let stream_start = Instant::now();
            loop {
                let n = file.read(&mut buf).await?;
                let eof = n == 0;
                if eof {
                    ensure(offset == *size, "file changed while sending")?;
                } else {
                    ensure(offset + n as u64 <= *size, "file grew while sending")?;
                }
                let started = Instant::now();
                let sent = self
                    .keep_alive(express::chunk(
                        &mut lanes[lane_index],
                        &key,
                        stream,
                        offset,
                        &buf[..n],
                    ))
                    .await;
                let chunk_ms = started.elapsed().as_millis();
                let elapsed_ms = stream_start.elapsed().as_millis();
                if let Err(e) = sent {
                    let detail = io_detail(e.as_ref());
                    let msg = format!(
                        "chunk stream={stream} offset={offset} bytes={n} lane={lane_index}/{} chunk_ms={chunk_ms} elapsed_ms={elapsed_ms}{}: {e}",
                        lanes.len(),
                        if detail.is_empty() {
                            String::new()
                        } else {
                            format!(" {detail}")
                        }
                    );
                    eprintln!("Lyra public send failed: {msg}");
                    // Return the original error so callers can still downcast
                    // the underlying std::io::Error and inspect its raw WinSock code.
                    return Err(e);
                }
                if eof {
                    break;
                }
                offset += n as u64;
                done += n as u64;
                if chunk_index < 16 || chunk_index % 8 == 0 {
                    eprintln!(
                        "Lyra public chunk: stream={stream} offset={offset} bytes={n} lane={lane_index}/{} chunk_ms={chunk_ms} elapsed_ms={elapsed_ms} done={done}/{total}",
                        lanes.len()
                    );
                }
                chunk_index += 1;
                if mode == 2 {
                    lane_index = (lane_index + 1) % lanes.len();
                }
                if last.elapsed().as_millis() >= 120 || done == total {
                    emit(
                        json!({"event":"send","id":&job.id,"state":"sending","done":done,"total":total}),
                    );
                    last = Instant::now();
                }
            }
            let end = timeout(Duration::from_secs(60), self.read_event(5))
                .await
                .map_err(|e| public_err("stream end timeout", &e))?
                .map_err(|e| public_err("read stream end", e.as_ref()))?;
            ensure(
                end.num(1)? == stream && end.num(2)? == 1,
                "file not acknowledged",
            )?;
        }
        let mut body = pb_int(1, 2);
        body.extend(pb_bytes(2, &task));
        let data = Self::business(2, 7, &body);
        self.post(&data)
            .await
            .map_err(|e| public_err("complete post", e.as_ref()))?;
        self.receipt(8, 2, Some(task.as_slice()))
            .await
            .map_err(|e| public_err("complete", e.as_ref()))?;
        Ok("sent")
    }
    async fn accept_lane(&mut self) -> Result<express::Media> {
        let key = self.key.ok_or("missing channel key")?;
        let packet = loop {
            let p = timeout(Duration::from_secs(30), self.link.recv()).await??;
            if p.len() >= 4 && p[0] == 41 && p[1] == 4 {
                ensure(
                    u16::from_be_bytes([p[2], p[3]]) as usize == p.len(),
                    "bad proxy length",
                )?;
                break p;
            }
        };
        let data = lane_data(&packet, &key)?;
        let fields = pb_fields(&data[16..])?;
        let request = pb_num(&fields, 1).ok_or("missing lane request id")? as u32;
        ensure(pb_num(&fields, 2).unwrap_or(1) == 1, "lane version")?;
        let connection = pb_num(&fields, 3).ok_or("missing lane connection")? as u32;
        let lane_key: [u8; 32] = pb_data(&fields, 4)
            .ok_or("missing lane key")?
            .try_into()
            .map_err(|_| "bad lane key")?;
        if connection != self.full {
            let inline = self.inline_port.as_deref().ok_or("lane connection")?;
            let announced = pb_fields(inline)?;
            ensure(
                pb_num(&announced, 2).unwrap_or(1) == 1
                    && pb_num(&announced, 3) == Some(u64::from(connection))
                    && pb_num(&announced, 1) == Some(u64::from(request))
                    && pb_data(&announced, 4) == Some(&lane_key[..]),
                "inline lane session",
            )?;
        }
        let socket = UdpSocket::bind((self.local_ip, 0)).await?;
        let port = socket.local_addr()?.port();
        let token = (rand::random::<u32>() & 0x3fff_ffff).max(1);
        let mut reply = pb_int(1, u64::from(request));
        reply.extend(pb_int(2, u64::from(token)));
        reply.extend(pb_int(3, u64::from(port)));
        reply.extend(pb_int(5, 1));
        let mut b = vec![16, 0, 3, 16];
        b.extend(u16::try_from(reply.len() + 16)?.to_be_bytes());
        b.resize(16, 0);
        b.extend(reply);
        let sealed = seal(&key, &b)?;
        let mut packet = vec![41, 4];
        packet.extend(u16::try_from(sealed.len() + 6)?.to_be_bytes());
        packet.push(self.remote as u8);
        packet.push(1);
        packet.extend(sealed);
        self.link.send(packet).await?;
        let link = timeout(Duration::from_secs(30), Link::accept(socket, self.peer)).await??;
        express::Media::lane(link, token, lane_key).await
    }
}

// ---- public sender entry ----

fn lane_data(packet: &[u8], key: &[u8; 32]) -> Result<Vec<u8>> {
    let header = || {
        format!(
            "unexpected lane header hdr={:02x?}",
            packet.get(4..packet.len().min(8)).unwrap_or(&[])
        )
    };
    if packet.len() < 6 || packet[4] == 0 {
        return Err(header().into());
    }
    let data = match packet[5] {
        0 => packet[6..].to_vec(),
        1 => open(key, &packet[6..]).map_err(|_| header())?,
        _ => return Err(header().into()),
    };
    ensure(
        data.len() >= 16
            && data[0] == 16
            && data[2] == 2
            && data[3] == 16
            && u16::from_be_bytes([data[4], data[5]]) as usize == data.len(),
        "bad lane request",
    )?;
    Ok(data)
}

fn public_err(
    stage: &'static str,
    e: &(dyn std::error::Error + Send + Sync + 'static),
) -> Box<dyn std::error::Error + Send + Sync> {
    let detail = io_detail(e);
    if detail.is_empty() {
        format!("Lyra public {stage}: {e}").into()
    } else {
        format!("Lyra public {stage}: {e} ({detail})").into()
    }
}

/// Preserve the underlying WinSock error code in diagnostics: 10053 is
/// WSAECONNABORTED and 10054 is WSAECONNRESET on the Express TCP lanes.
/// Walk the error chain so wrapped failures from post/read_event/connect also
/// keep their raw io code.
fn io_detail(e: &(dyn std::error::Error + Send + Sync + 'static)) -> String {
    if let Some(io) = e.downcast_ref::<std::io::Error>() {
        return format!("io kind={:?} raw={:?}", io.kind(), io.raw_os_error());
    }
    if e.downcast_ref::<tokio::time::error::Elapsed>().is_some() {
        return "timeout".to_string();
    }
    let mut source = e.source();
    while let Some(err) = source {
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            return format!("io kind={:?} raw={:?}", io.kind(), io.raw_os_error());
        }
        if err.downcast_ref::<tokio::time::error::Elapsed>().is_some() {
            return "timeout".to_string();
        }
        source = err.source();
    }
    String::new()
}

async fn open_public_session(
    job: &Job,
    endpoint: SocketAddrV4,
    medium: u16,
) -> Result<PublicSession> {
    let digest = executable_digest().await?;
    let mut last = None;
    for attempt in 0..2 {
        let result = async {
            let mut s = timeout(
                SETUP,
                PublicSession::connect(job.local, endpoint, &job.name, medium),
            )
            .await
            .map_err(|_| "Lyra public connect timeout")??;
            timeout(SETUP, s.open_service(APP_ID, digest))
                .await
                .map_err(|_| "Lyra public service timeout")??;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(s)
        }
        .await;
        match result {
            Ok(session) => return Ok(session),
            Err(error)
                if attempt == 0 && error.downcast_ref::<RetryablePublicError>().is_some() =>
            {
                last = Some(error);
                sleep(Duration::from_millis(500)).await;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| "Lyra public session failed".into()))
}

pub async fn transmit(
    job: Job,
    endpoint: SocketAddrV4,
    paths: Vec<PathBuf>,
    medium: u16,
) -> Result<&'static str> {
    let mut s = open_public_session(&job, endpoint, medium).await?;
    s.send_files(&job, paths)
        .await
        .map_err(|e| public_err("send", e.as_ref()))
}

// ---- receiver / listener ----

pub(super) fn advertisement(ident: [u8; 4], port: u16, name: &str) -> Vec<u8> {
    let label = wire_name(name);
    let mut out = vec![0, 0, 21];
    out.extend(ident);
    out.extend([1, 1, 0x80]);
    out.push(2);
    out.push(label.len() as u8);
    out.extend(label.as_bytes());
    out.extend([10, 3, 1]);
    out.extend(port.to_be_bytes());
    out
}

impl PublicSession {
    async fn accept_inbox(
        &mut self,
        mut media: express::Media,
        local: Ipv4Addr,
        folder: PathBuf,
        jobs: Arc<Mutex<HashMap<String, Pending>>>,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Vec<String>> {
        let id = format!("xlyra:{}", uuid::Uuid::new_v4());
        let (answer, answer_rx) = watch::channel(None);
        let (cancel, mut cancel_rx) = watch::channel(false);
        jobs.lock().unwrap().insert(
            id.clone(),
            Pending {
                answer,
                cancel,
                incoming: true,
            },
        );
        emit(json!({"event":"busy","id":&id,"on":true}));
        let mut cancel_outer = cancel_rx.clone();
        let (peer, kind) = (self.peer, self.peer_kind());
        let result = tokio::select! {
            result = self.keep_alive_receiving(receive_inner(
                &mut media,
                peer,
                kind,
                local,
                &id,
                &folder,
                answer_rx,
                &mut cancel_rx,
            )) => result,
            _ = cancel_outer.wait_for(|cancelled| *cancelled) => Err("cancelled".into()),
            // Stop inside the job so it cannot bypass removal and busy:false.
            _ = stop.wait_for(|stopped| *stopped) => Err("worker stopped".into()),
        };
        jobs.lock().unwrap().remove(&id);
        match &result {
            Ok(names) => emit(json!({"event":"stored","id":&id,"folder":folder,"names":names})),
            Err(e) => emit(json!({"event":"lost","id":&id,"reason":e.to_string()})),
        }
        // Keep busy set until the terminal event is queued, matching the
        // account receiver so a network-change restart cannot drop it.
        emit(json!({"event":"busy","id":&id,"on":false}));
        result
    }
    fn peer_kind(&self) -> u8 {
        match self.peer_type {
            1 => 1,
            2 => 2,
            _ => 0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn receive_inner(
    media: &mut express::Media,
    peer: Ipv4Addr,
    peer_kind: u8,
    local: Ipv4Addr,
    id: &str,
    folder: &Path,
    mut answer: watch::Receiver<Option<bool>>,
    cancel: &mut watch::Receiver<bool>,
) -> Result<Vec<String>> {
    let listener = tokio::net::TcpListener::bind((local, 0)).await?;
    let port = listener.local_addr()?.port() as u32;
    let key = rand::random::<[u8; 16]>();
    media
        .send(
            1,
            &[
                int(1, 1),
                int(2, 0),
                int(3, port),
                bytes(4, &key),
                tlv(1, 5, &[1]),
                tlv(1, 6, &[0]),
            ],
        )
        .await?;
    let offer = inbox_request(media, 1).await?;
    let entries = pb_all_data(&offer, 5);
    ensure(
        !entries.is_empty() && entries.len() <= MAX_FILES,
        "file_limit",
    )?;
    let mut files = Vec::new();
    let mut total = 0u64;
    let mut seen = HashSet::new();
    let mut list = Vec::new();
    for raw in entries {
        let entry = pb_fields(raw)?;
        let raw_name = String::from_utf8(pb_data(&entry, 1).unwrap_or(&[]).to_vec())
            .map_err(|_| "invalid file name")?;
        let name = sanitize_incoming_name(&raw_name);
        let size = pb_num(&entry, 2).unwrap_or(0);
        let file_id = pb_data(&entry, 3).ok_or("missing file id")?.to_vec();
        ensure(
            !file_id.is_empty() && file_id.len() <= 256,
            "invalid file id",
        )?;
        ensure(seen.insert(file_id.clone()), "duplicate file id")?;
        let digest = pb_data(&entry, 4)
            .filter(|d| !d.is_empty())
            .map(|d| String::from_utf8_lossy(d).to_ascii_lowercase());
        if let Some(ref digest) = digest {
            ensure(
                digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()),
                "bad digest",
            )?;
        }
        total = total.checked_add(size).ok_or("invalid size")?;
        list.push(json!({"name":&name,"size":size,"type":"application/octet-stream"}));
        files.push((file_id, name, size, digest));
    }
    let sender = match peer_kind {
        1 => "Xiaomi phone (unverified)",
        2 => "Xiaomi tablet (unverified)",
        _ => "Xiaomi device (unverified)",
    };
    emit(
        json!({"event":"asked","id":id,"sender":sender,"model":"Xiaomi HyperOS",
        "address":peer,"peer":peer,"waits":true,"trusted":false,"public":true,
        "files":list,"total":total}),
    );
    let accepted = tokio::select! {
        r = timeout(IDLE, answer.wait_for(|v| v.is_some())) => matches!(r, Ok(Ok(v)) if *v == Some(true)),
        _ = cancel.changed() => false,
    };
    inbox_respond(media, 2, 1, if accepted { 0 } else { 1 }).await?;
    ensure(accepted, "declined")?;
    let mut socket = timeout(Duration::from_secs(15), async {
        loop {
            let (socket, addr) = listener.accept().await?;
            if addr.ip() == peer {
                return Ok::<_, std::io::Error>(socket);
            }
        }
    })
    .await??;
    socket.set_nodelay(true)?;
    let mut staged = Vec::new();
    let mut remaining: HashMap<Vec<u8>, (String, u64, Option<String>)> = files
        .into_iter()
        .map(|(id, name, size, digest)| (id, (name, size, digest)))
        .collect();
    let mut done = 0u64;
    while !remaining.is_empty() {
        let event = timeout(IDLE, media.recv(3)).await??;
        let stream = event.num(1)?;
        // The stream's file identity is carried in the stream-send field 5
        // (tag), not the display name. The sender sets it to its file id.
        let identity = event.get(5)?.to_vec();
        let (safe_name, size, digest) =
            remaining.remove(&identity).ok_or("unoffered stream")?;
        let stream_size_bytes = event.get(2)?;
        ensure(stream_size_bytes.len() == 8, "stream size")?;
        let stream_size = u64::from_be_bytes(stream_size_bytes.try_into().unwrap());
        ensure(
            stream_size == size || stream_size == u64::MAX,
            "stream size",
        )?;
        media.send(4, &[int(1, stream), int(2, 1)]).await?;
        let temp = receive_stream(
            &mut socket,
            peer,
            &key,
            stream,
            size,
            total,
            folder,
            id,
            &mut done,
        )
        .await?;
        staged.push((temp, safe_name, digest));
        media.send(5, &[int(1, stream), int(2, 1)]).await?;
    }
    let end = inbox_request(media, 7).await?;
    if let Some(task) = pb_data(&end, 2) {
        ensure(pb_data(&offer, 3) == Some(task), "task id")?;
    }
    let serial =
        u32::try_from(pb_num(&end, 1).unwrap_or(0)).map_err(|_| "invalid business serial")?;
    for (temp, _, digest) in &staged {
        if let Some(digest) = digest {
            if !temp
                .sha256()
                .as_deref()
                .is_some_and(|h| h.eq_ignore_ascii_case(digest))
            {
                let _ = inbox_respond(media, 8, serial, 1).await;
                return Err("Xiaomi hash mismatch".into());
            }
        }
    }
    let mut saved = Vec::new();
    let mut committed = Vec::new();
    for (temp, name, _) in staged {
        let path = match temp.commit(&name) {
            Ok(path) => path,
            Err(e) => {
                for path in &committed {
                    let _ = std::fs::remove_file(path);
                }
                let _ = inbox_respond(media, 8, serial, 1).await;
                return Err(e.into());
            }
        };
        let Some(file_name) = path.file_name() else {
            let _ = std::fs::remove_file(&path);
            for path in &committed {
                let _ = std::fs::remove_file(path);
            }
            let _ = inbox_respond(media, 8, serial, 1).await;
            return Err("no file name".into());
        };
        saved.push(file_name.to_string_lossy().into_owned());
        committed.push(path);
    }
    if let Err(e) = inbox_respond(media, 8, serial, 0).await {
        for path in &committed {
            let _ = std::fs::remove_file(path);
        }
        return Err(e);
    }
    Ok(saved)
}
async fn inbox_request(media: &mut express::Media, kind: u16) -> Result<Vec<(u32, Pb)>> {
    let mut parts = Vec::new();
    let mut serial = None;
    let mut size = 0usize;
    let mut complete = false;
    for _ in 0..MAX_PARTS {
        let event = timeout(Duration::from_secs(20), media.recv(2)).await??;
        let current = event.num(0)?;
        if let Some(s) = serial {
            ensure(s == current, "business serial")?;
        } else {
            serial = Some(current);
        }
        let piece = event.get(1)?;
        size += piece.len();
        ensure(size <= 1024 * 1024, "oversize business message")?;
        let more = event.num(2)?;
        ensure(matches!(more, 0 | 1), "business multipart flag")?;
        parts.extend_from_slice(piece);
        if more == 0 {
            complete = true;
            break;
        }
    }
    ensure(complete, "truncated business message")?;
    let envelope = pb_fields(&parts)?;
    ensure(
        pb_num(&envelope, 1) == Some(kind as u64),
        "business request type",
    )?;
    let body = pb_data(&envelope, 2).unwrap_or(&[]);
    pb_fields(body)
}
async fn inbox_respond(
    media: &mut express::Media,
    kind: u16,
    serial: u32,
    result: u32,
) -> Result<()> {
    let mut body = pb_int(1, u64::from(serial));
    body.extend(pb_int(3, u64::from(result)));
    let mut payload = pb_int(1, u64::from(kind));
    payload.extend(pb_bytes(2, &body));
    payload.extend(pb_int(3, 1));
    media.send(2, &[bytes(1, &payload), tlv(1, 2, &[0])]).await
}

#[allow(clippy::too_many_arguments)]
async fn receive_stream(
    socket: &mut tokio::net::TcpStream,
    peer: Ipv4Addr,
    key: &[u8; 16],
    stream: u32,
    size: u64,
    total: u64,
    folder: &Path,
    id: &str,
    done: &mut u64,
) -> Result<AtomicTempFile> {
    let mut tmp = AsyncAtomicTempFile::new(folder, size, true).await?;
    let mut offset = 0u64;
    let mut eof = false;
    while !eof || tmp.bytes_written() < size {
        let chunk = timeout(IDLE, express::read_chunk(socket, key))
            .await??
            .ok_or("lane closed")?;
        ensure(chunk.id == stream, "stream id")?;
        let end = chunk
            .offset
            .checked_add(chunk.data.len() as u64)
            .ok_or("offset overflow")?;
        ensure(
            chunk.offset == offset && end <= size,
            "invalid stream range",
        )?;
        if chunk.data.is_empty() {
            ensure(chunk.offset == size, "premature EOF")?;
            eof = true;
            continue;
        }
        tmp.write_all(&chunk.data).await?;
        offset = end;
        *done += chunk.data.len() as u64;
        emit(
            json!({"event":"incoming","id":id,"done":*done,"total":total,"peer":peer,"address":peer}),
        );
    }
    ensure(offset == size, "file size")?;
    let temp = tmp.finish().await?;
    Ok(temp)
}

pub async fn listen(
    local: Ipv4Addr,
    prefix: u8,
    device_name: String,
    folder: PathBuf,
    jobs: Arc<Mutex<HashMap<String, Pending>>>,
    stop: watch::Receiver<bool>,
) -> Result<()> {
    let mdns = ServiceDaemon::new()?;
    let result = listen_with_daemon(&mdns, local, prefix, device_name, folder, jobs, stop).await;
    let shutdown = mdns.shutdown();
    match (result, shutdown) {
        (Err(e), _) => Err(e),
        (Ok(()), Err(e)) => Err(e.into()),
        (Ok(()), Ok(_)) => Ok(()),
    }
}

fn eligible_peer(failures: &HashMap<Ipv4Addr, Instant>, ip: Ipv4Addr, now: Instant) -> bool {
    failures.get(&ip).is_none_or(|at| now.saturating_duration_since(*at) >= RETRY_DELAY)
}

async fn listen_with_daemon(
    mdns: &ServiceDaemon,
    local: Ipv4Addr,
    prefix: u8,
    device_name: String,
    folder: PathBuf,
    jobs: Arc<Mutex<HashMap<String, Pending>>>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    mdns.disable_interface(IfKind::All)?;
    mdns.enable_interface(std::net::IpAddr::V4(local))?;
    let ident: [u8; 4] = rand::random();
    let instance = hex::encode_upper(ident);
    let host = format!("windrop-{}.local.", instance.to_ascii_lowercase());
    let ip_text = local.to_string();
    let mut advertised_port = None;
    let mut advertised_fullname: Option<String> = None;
    let mut failures: HashMap<Ipv4Addr, Instant> = HashMap::new();
    loop {
        if *stop.borrow() {
            break;
        }
        let socket = if let Some(port) = advertised_port {
            let mut bound = None;
            for attempt in 0..30 {
                match UdpSocket::bind((local, port)).await {
                    Ok(socket) => {
                        bound = Some(socket);
                        break;
                    }
                    Err(e) if attempt == 29 => {
                        eprintln!("Lyra public listener rebind {port}: {e}");
                    }
                    Err(_) => sleep(Duration::from_millis(100)).await,
                }
            }
            match bound {
                Some(socket) => socket,
                None => UdpSocket::bind((local, 0)).await?,
            }
        } else {
            UdpSocket::bind((local, 0)).await?
        };
        let port = socket.local_addr()?.port();
        if advertised_port != Some(port) {
            if let Some(old) = advertised_fullname.take() {
                let _ = mdns.unregister(&old);
            }
            let appdata = B64.encode(advertisement(ident, port, &device_name));
            let properties = [
                ("AppData", appdata.as_str()),
                ("MediumType", "128"),
                ("CH", "0"),
            ];
            let info = ServiceInfo::new(
                "_lyra-mdns._udp.local.",
                &instance,
                &host,
                ip_text.as_str(),
                port,
                &properties[..],
            )?;
            mdns.register(info.clone())?;
            advertised_fullname = Some(info.get_fullname().to_string());
            advertised_port = Some(port);
        }
        failures.retain(|_, at| at.elapsed() < RETRY_DELAY);
        let link = tokio::select! {
            // Check before connecting: a cooling-down peer must not cause a
            // socket teardown and rebind that also interrupts other phones.
            link = Link::accept_lan(socket, local, prefix, |ip| eligible_peer(&failures, ip, Instant::now())) => link,
            _ = stop.wait_for(|stopped| *stopped) => break,
        };
        let (link, peer) = match link {
            Ok(link) => link,
            Err(e) => {
                eprintln!("Lyra public listener: {e}");
                sleep(Duration::from_secs(1)).await;
                continue;
            }
        };
        let setup = tokio::select! {
            setup = timeout(SETUP, async {
                let mut s = timeout(
                    INBOUND_HANDSHAKE,
                    PublicSession::accept(link, &device_name, peer, local, ident),
                ).await.map_err(|_| "Lyra public handshake timeout")??;
                let media = s.accept_lane().await?;
                Ok::<_, Box<dyn std::error::Error + Send + Sync>>((s, media))
            }) => setup,
            _ = stop.wait_for(|stopped| *stopped) => break,
        };
        match setup {
            Ok(Ok((mut s, media))) => {
                failures.remove(&peer);
                if let Err(e) = s.accept_inbox(media, local, folder.clone(), jobs.clone(), &mut stop).await {
                    eprintln!("Lyra public receive: {e}");
                }
            }
            Ok(Err(e)) => {
                failures.insert(peer, Instant::now());
                eprintln!("Lyra public receive: {e}");
            }
            Err(_) => {
                failures.insert(peer, Instant::now());
                eprintln!("Lyra public receive: timed out");
            }
        }
    }
    if let Some(name) = advertised_fullname.take() {
        let _ = mdns.unregister(&name);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_handshake_cooldown_is_per_peer_and_expires_while_listening() {
        let now = Instant::now();
        let phone = Ipv4Addr::new(192, 0, 2, 1);
        let other = Ipv4Addr::new(192, 0, 2, 2);
        let failures = HashMap::from([(phone, now)]);
        assert!(!eligible_peer(&failures, phone, now));
        assert!(eligible_peer(&failures, other, now));
        assert!(!eligible_peer(&failures, phone, now + INBOUND_HANDSHAKE));
        assert!(eligible_peer(&failures, phone, now + RETRY_DELAY));
    }

    #[test]
    fn agreement_keys_match_and_tamper_fails() {
        let a = Agreement::new();
        let b = Agreement::new();
        let ao = a.offer(false);
        let bo = b.offer(true);
        let ak = a.finish(&bo, false).unwrap();
        let bk = b.finish(&ao, true).unwrap();
        assert_eq!(ak, bk);
        let mut bad = bo.clone();
        bad.push(0);
        assert!(a.finish(&bad, false).is_err());
    }

    #[test]
    fn public_advertisement_round_trip() {
        let ad = advertisement([1, 2, 3, 4], 5000, "Neko PC");
        assert_eq!(&ad[..3], &[0, 0, 21]);
        assert_eq!(&ad[3..7], &[1, 2, 3, 4]);
        assert_eq!(&ad[7..10], &[1, 1, 0x80]);
        assert_eq!(ad[10], 2);
        assert_eq!(&ad[12..19], b"Neko PC");
        assert_eq!(&ad[19..], b"\x0a\x03\x01\x13\x88");
        let long = advertisement([1, 2, 3, 4], 5000, "一个非常非常非常长的设备名");
        assert!(long[11] <= 15);
    }

    #[test]
    fn public_chunk_error_reports_winsock_code() {
        let boxed: Box<dyn std::error::Error + Send + Sync> =
            std::io::Error::from_raw_os_error(10053).into();
        assert!(io_detail(boxed.as_ref()).contains("10053"));
        assert!(public_err("send", boxed.as_ref())
            .to_string()
            .contains("10053"));
        // The send path returns the original error so callers can downcast it.
        assert_eq!(
            boxed.downcast_ref::<std::io::Error>()
                .and_then(|e| e.raw_os_error()),
            Some(10053)
        );
    }

    #[derive(Debug)]
    struct WrappedIo(std::io::Error);

    impl std::fmt::Display for WrappedIo {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "wrapped lane failure")
        }
    }

    impl std::error::Error for WrappedIo {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn public_error_chain_preserves_raw_winsock_code() {
        let wrapped = WrappedIo(std::io::Error::from_raw_os_error(10054));
        assert!(io_detail(&wrapped).contains("10054"));
        assert!(public_err("post", &wrapped)
            .to_string()
            .contains("10054"));
    }

    #[test]
    fn public_lane_header_variants_and_key_check() {
        let key = [9u8; 32];
        for (encrypted, flag) in [(true, 1u8), (false, 0u8)] {
            let mut control = vec![16, 0, 2, 16];
            let payload = pb_int(1, 42);
            control.extend(u16::try_from(payload.len() + 16).unwrap().to_be_bytes());
            control.resize(16, 0);
            control.extend(payload);
            let body = if encrypted {
                seal(&key, &control).unwrap()
            } else {
                control.clone()
            };
            let mut packet = vec![41, 4];
            packet.extend(u16::try_from(6 + body.len()).unwrap().to_be_bytes());
            packet.extend([1, flag]);
            packet.extend(body);
            let data = lane_data(&packet, &key).unwrap();
            assert_eq!(&data[..4], &[16, 0, 2, 16]);
            if encrypted {
                assert!(lane_data(&packet, &[8u8; 32]).is_err());
            }
        }
    }

    #[tokio::test]
    async fn heartbeats_are_answered_while_a_file_is_written() {
        let ip = Ipv4Addr::LOCALHOST;
        let socket = tokio::net::UdpSocket::bind((ip, 0)).await.unwrap();
        let to = SocketAddrV4::new(ip, socket.local_addr().unwrap().port());
        let mut phone = Link::connect(ip, to).await.unwrap();
        phone.send(vec![33, 4, 0, 5, 7]).await.unwrap();
        let link = timeout(Duration::from_secs(5), Link::accept(socket, ip)).await.unwrap().unwrap();
        let mut session = PublicSession::new(link, ip, ip, 1);
        let beat = msg!(PhysicalFrameInner, id: 0, kind: 4,
            heartbeat: msg!(PhysicalHeartbeat, uptime_ms: 77));
        phone.send(physical(beat).unwrap()).await.unwrap();
        // The "file" is done only once the phone has its answer.
        let done = session
            .keep_alive(async {
                let answer = timeout(Duration::from_secs(5), phone.recv()).await??;
                Ok(physical_frame(&answer).and_then(|f| f.heartbeat_ack).map(|a| a.request_uptime_ms()))
            })
            .await
            .unwrap();
        assert_eq!(done, Some(77));
        // Anything that is not a heartbeat waits for its reader.
        assert_eq!(session.next_packet().await.unwrap(), vec![33, 4, 0, 5, 7]);
    }

    /// The phone sends the second half of a file only once its heartbeat is answered.
    #[tokio::test]
    async fn heartbeats_are_answered_while_a_file_is_received() {
        async fn pair(ip: Ipv4Addr, first: Vec<u8>) -> (Link, Link) {
            let socket = tokio::net::UdpSocket::bind((ip, 0)).await.unwrap();
            let to = SocketAddrV4::new(ip, socket.local_addr().unwrap().port());
            let phone = Link::connect(ip, to).await.unwrap();
            phone.send(first).await.unwrap();
            let pc = timeout(Duration::from_secs(5), Link::accept(socket, ip)).await.unwrap().unwrap();
            (phone, pc)
        }
        async fn beat(phone: &mut Link, uptime: u64) -> Result<()> {
            let frame = msg!(PhysicalFrameInner, id: 0, kind: 4,
                heartbeat: msg!(PhysicalHeartbeat, uptime_ms: uptime));
            phone.send(physical(frame)?).await?;
            let answer = timeout(Duration::from_secs(5), phone.recv()).await.map_err(|_| "no heartbeat answer")??;
            let ack = physical_frame(&answer).and_then(|f| f.heartbeat_ack).ok_or("not an answer")?;
            ensure(ack.request_uptime_ms() == uptime, "answer to another heartbeat")
        }
        fn business(kind: u64, body: &[u8]) -> [Vec<u8>; 2] {
            let mut payload = pb_int(1, kind);
            payload.extend(pb_bytes(2, body));
            [bytes(1, &payload), tlv(1, 2, &[0])]
        }

        let ip = Ipv4Addr::LOCALHOST;
        let (mut phone, link) = pair(ip, vec![33, 4, 0, 5, 7]).await;
        let mut session = PublicSession::new(link, ip, ip, 1);
        let (lane_key, token) = ([3u8; 32], 7u32);
        let lane = tokio::net::UdpSocket::bind((ip, 0)).await.unwrap();
        let to = SocketAddrV4::new(ip, lane.local_addr().unwrap().port());
        let (phone_media, media) = timeout(Duration::from_secs(10), async {
            tokio::try_join!(
                async { express::Media::client(Link::connect(ip, to).await?, lane_key, token).await },
                async { express::Media::lane(Link::accept(lane, ip).await?, token, lane_key).await },
            )
        })
        .await
        .unwrap()
        .unwrap();

        let data: Vec<u8> = (0..300_001).map(|n| (n % 251) as u8).collect();
        let (first, second) = data.split_at(150_000);
        let dir = tempfile::tempdir().unwrap();
        let jobs: Arc<Mutex<HashMap<String, Pending>>> = Arc::default();
        let (_stop, mut stopped) = watch::channel(false);
        let receive = session.accept_inbox(media, ip, dir.path().to_path_buf(), jobs.clone(), &mut stopped);
        let send = async {
            let mut media = phone_media;
            let hello = media.recv(1).await?;
            let port = u16::try_from(hello.num(3)?)?;
            let key = hello.get(4)?.to_vec();
            let mut entry = pb_bytes(1, b"video.mp4");
            entry.extend(pb_int(2, data.len() as u64));
            entry.extend(pb_bytes(3, b"file-1"));
            let mut offer = pb_bytes(3, b"task");
            offer.extend(pb_bytes(5, &entry));
            media.send(2, &business(1, &offer)).await?;
            // The user has not answered yet.
            beat(&mut phone, 11).await?;
            loop {
                if let Some(job) = jobs.lock().unwrap().values().next() {
                    let _ = job.answer.send(Some(true));
                    break;
                }
                sleep(Duration::from_millis(10)).await;
            }
            media.recv(2).await?;
            let mut lane = tokio::net::TcpStream::connect((ip, port)).await?;
            media
                .send(3, &[int(1, 1), long(2, data.len() as u64), bytes(5, b"file-1")])
                .await?;
            media.recv(4).await?;
            express::chunk(&mut lane, &key, 1, 0, first).await?;
            beat(&mut phone, 22).await?;
            // Closing the control link must not lose the rest of the file.
            phone
                .send(physical(msg!(PhysicalFrameInner, id: 0, kind: 6, close: PhysicalClose::default()))?)
                .await?;
            express::chunk(&mut lane, &key, 1, first.len() as u64, second).await?;
            express::chunk(&mut lane, &key, 1, data.len() as u64, &[]).await?;
            media.recv(5).await?;
            let mut end = pb_int(1, 1);
            end.extend(pb_bytes(2, b"task"));
            media.send(2, &business(7, &end)).await?;
            media.recv(2).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
        };
        let (names, ()) = timeout(Duration::from_secs(30), async { tokio::try_join!(receive, send) })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(names, ["video.mp4"]);
        assert_eq!(std::fs::read(dir.path().join("video.mp4")).unwrap(), data);
    }

    #[test]
    fn public_mesh_wire_header_uses_reference_kinds() {
        let physical = physical(PhysicalFrameInner::default()).unwrap();
        assert_eq!(&physical[..2], &[9, 4]);
        assert_eq!(mesh_parts(&physical).unwrap().0, 9);

        let logical = logical(LogicalFrameMsg::default()).unwrap();
        assert_eq!(&logical[..2], &[17, 4]);
        assert_eq!(mesh_parts(&logical).unwrap().0, 17);

        assert!(mesh(8, Vec::new()).is_err());
        assert!(mesh(1, Vec::new()).is_err());
        assert!(mesh_parts(&[9, 0x0f, 0, 4]).is_err());
        assert!(mesh_parts(&[9, 4, 0, 5]).is_err());
    }
}
