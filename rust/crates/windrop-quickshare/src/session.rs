// SPDX-License-Identifier: GPL-2.0-only
//! One Nearby connection: framing, handshake, the encrypted channel, and moving
//! a Bluetooth transfer to the LAN without losing its place.
use crate::{
    lan::{Expected, Lan},
    nearby::{self, *},
    proto::sharing,
    ukey2::{Client, SecureChannel, Server},
};
use bytes::{Buf, BytesMut};
use prost::Message;
use rand::{rngs::OsRng, Rng, RngCore};
use std::{
    collections::VecDeque,
    io::{self, ErrorKind},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

const MAX_FRAME: usize = 5 << 20;
/// Total of the control messages one transfer may hold in memory.
pub const MAX_CONTROL: usize = 1 << 20;
const MAX_QUEUED: usize = 8 * MAX_CONTROL;
const LAN_CHUNK: usize = 64 * 1024;

const HOST_WAIT: Duration = Duration::from_millis(3500);
const DIAL_WAIT: Duration = Duration::from_millis(2500);
const EXCHANGE_WAIT: Duration = Duration::from_secs(5);

pub fn bad(text: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, text.into())
}
fn closed(text: &str) -> io::Error {
    io::Error::new(ErrorKind::UnexpectedEof, text)
}

/// Length-prefixed frames. Reading can be interrupted at any point: what has
/// arrived stays in the buffer.
pub struct Stream {
    tcp: TcpStream,
    buf: BytesMut,
}

impl Stream {
    pub fn lan(tcp: TcpStream) -> Self {
        let _ = tcp.set_nodelay(true);
        Self {
            tcp,
            buf: BytesMut::new(),
        }
    }

    /// The loopback end of an RFCOMM link. Small buffers keep the progress bar
    /// and a cancel close to what really went over the air.
    pub fn bluetooth(tcp: TcpStream) -> Self {
        let socket = socket2::SockRef::from(&tcp);
        let _ = socket.set_send_buffer_size(windrop_transfer::tuning::size("quickshare", "relaySend"));
        let _ = socket.set_recv_buffer_size(windrop_transfer::tuning::size("quickshare", "relayReceive"));
        Self::lan(tcp)
    }

    pub fn tcp(&mut self) -> &mut TcpStream {
        &mut self.tcp
    }

    fn pop(&mut self) -> io::Result<Option<BytesMut>> {
        if self.buf.len() < 4 {
            return Ok(None);
        }
        let size = u32::from_be_bytes(self.buf[..4].try_into().unwrap()) as usize;
        if size == 0 || size > MAX_FRAME {
            return Err(bad("invalid Quick Share frame length"));
        }
        if self.buf.len() < 4 + size {
            self.buf.reserve(4 + size - self.buf.len());
            return Ok(None);
        }
        self.buf.advance(4);
        Ok(Some(self.buf.split_to(size)))
    }

    async fn fill(&mut self) -> io::Result<()> {
        self.buf.reserve(LAN_CHUNK);
        match self.tcp.read_buf(&mut self.buf).await? {
            0 => Err(closed("Quick Share stream closed")),
            _ => Ok(()),
        }
    }

    /// False when nothing is waiting in the socket.
    fn try_fill(&mut self) -> io::Result<bool> {
        self.buf.reserve(LAN_CHUNK);
        match self.tcp.try_read_buf(&mut self.buf) {
            Ok(0) => Err(closed("Quick Share stream closed")),
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub async fn frame(&mut self, limit: Duration) -> io::Result<BytesMut> {
        let read = async {
            loop {
                if let Some(frame) = self.pop()? {
                    return Ok(frame);
                }
                self.fill().await?;
            }
        };
        timeout(limit, read)
            .await
            .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
    }

    pub async fn send(&mut self, frame: &[u8]) -> io::Result<()> {
        let mut out = Vec::with_capacity(4 + frame.len());
        out.extend_from_slice(&(frame.len() as u32).to_be_bytes());
        out.extend_from_slice(frame);
        self.tcp.write_all(&out).await
    }

    /// Ends the connection, leaving the peer time to read what was sent last:
    /// closing with unread input would reset it.
    pub fn finish(mut self) {
        tokio::spawn(async move {
            let _ = self.tcp.shutdown().await;
            let drain = async {
                while self.tcp.read_buf(&mut self.buf).await.is_ok_and(|n| n > 0) {
                    self.buf.clear()
                }
            };
            let _ = timeout(Duration::from_secs(1), drain).await;
        });
    }
}

fn v1(kind: i32) -> V1Frame {
    V1Frame {
        kind: Some(kind),
        ..Default::default()
    }
}

fn accept_connection() -> Vec<u8> {
    wire(V1Frame {
        connection_response: Some(ConnectionResponse {
            status: Some(0),
            response: Some(ACCEPT),
            os_info: Some(OsInfo {
                kind: Some(WINDOWS),
            }),
        }),
        ..v1(CONNECTION_RESPONSE)
    })
}

async fn peer_accepted(stream: &mut Stream, limit: Duration) -> io::Result<()> {
    let frame = parse(&stream.frame(limit).await?).ok_or_else(|| bad("not a Nearby frame"))?;
    let reply = frame
        .connection_response
        .filter(|_| frame.kind == Some(CONNECTION_RESPONSE))
        .ok_or_else(|| bad("expected a Nearby ConnectionResponse"))?;
    // The modern field wins over the deprecated status.
    let accepted = match reply.response {
        Some(response) => response == ACCEPT,
        None => reply.status.unwrap_or(0) == 0,
    };
    accepted
        .then_some(())
        .ok_or_else(|| bad("the peer refused the Nearby connection"))
}

/// Receiver side, after the peer's ConnectionRequest was read.
pub async fn accept(stream: &mut Stream, limit: Duration) -> io::Result<(SecureChannel, String)> {
    let server = Server::new(&stream.frame(limit).await?).map_err(bad)?;
    stream.send(&server.server_init).await?;
    let keys = server.finish(&stream.frame(limit).await?).map_err(bad)?;
    stream.send(&accept_connection()).await?;
    peer_accepted(stream, limit).await?;
    Ok(keys)
}

/// Sender side: introduces this PC and agrees on the keys and the PIN.
pub async fn connect(
    stream: &mut Stream,
    endpoint_id: &str,
    endpoint_info: &[u8],
    mediums: Vec<i32>,
    limit: Duration,
) -> io::Result<(SecureChannel, String)> {
    // Google's encoder repeats the info in the name field, one character a byte.
    let name: String = endpoint_info.iter().map(|b| char::from(*b)).collect();
    let request = wire(V1Frame {
        connection_request: Some(ConnectionRequest {
            endpoint_id: Some(endpoint_id.into()),
            endpoint_name: Some(name.into_bytes()),
            mediums,
            endpoint_info: Some(endpoint_info.to_vec()),
        }),
        ..v1(CONNECTION_REQUEST)
    });
    stream.send(&request).await?;
    let client = Client::default();
    stream.send(&client.client_init).await?;
    let keys = client.finish(&stream.frame(limit).await?).map_err(bad)?;
    stream.send(&client.client_finished).await?;
    stream.send(&accept_connection()).await?;
    peer_accepted(stream, limit).await?;
    Ok(keys)
}

/// What a Bluetooth transfer needs to continue on the LAN.
pub struct Upgrade {
    pub own: String,
    pub peer: String,
    pub lan: Arc<Lan>,
    hosted: bool,
    joined: bool,
}
impl Upgrade {
    pub fn new(own: &str, peer: &str, lan: Arc<Lan>) -> Self {
        Self {
            own: own.into(),
            peer: peer.into(),
            lan,
            hosted: false,
            joined: false,
        }
    }
}

enum UpgradeError {
    /// The transfer goes on over Bluetooth.
    Unavailable(String),
    /// As above, and the peer already knows.
    Rejected(String),
    Fatal(io::Error),
}
impl From<io::Error> for UpgradeError {
    fn from(e: io::Error) -> Self {
        Self::Fatal(e)
    }
}

pub struct Session {
    stream: Stream,
    secure: SecureChannel,
    limit: Duration,
    upgrade: Option<Upgrade>,
    upgraded: bool,
    pending: VecDeque<V1Frame>,
    pending_bytes: usize,
}

impl Session {
    pub fn new(
        stream: Stream,
        secure: SecureChannel,
        limit: Duration,
        upgrade: Option<Upgrade>,
    ) -> Self {
        Self {
            stream,
            secure,
            limit,
            upgrade,
            upgraded: false,
            pending: VecDeque::new(),
            pending_bytes: 0,
        }
    }

    pub fn chunk_size(&self) -> usize {
        if self.upgrade.is_none() || self.upgraded {
            windrop_transfer::tuning::size("quickshare", "lanChunk")
        } else {
            windrop_transfer::tuning::size("quickshare", "bluetoothChunk")
        }
    }

    pub fn medium(&self) -> &'static str {
        match (&self.upgrade, self.upgraded) {
            (None, _) => "LAN",
            (_, true) => "BT->LAN",
            _ => "BT",
        }
    }

    pub fn finish(self) {
        self.stream.finish();
    }

    pub async fn send(&mut self, frame: V1Frame) -> io::Result<()> {
        let sealed = self.secure.seal(wire(frame));
        self.stream.send(&sealed).await
    }

    /// One whole BYTES payload: the data, then an empty last chunk.
    pub async fn send_bytes(&mut self, id: i64, data: &[u8]) -> io::Result<()> {
        let header = PayloadHeader {
            id: Some(id),
            kind: Some(BYTES),
            total_size: Some(data.len() as i64),
            is_sensitive: Some(false),
            file_name: None,
        };
        for (flags, offset, body) in [(0, 0, data), (LAST_CHUNK, data.len(), &[][..])] {
            self.send(chunk(header.clone(), flags, offset as u64, body.to_vec()))
                .await?;
        }
        Ok(())
    }

    pub async fn send_sharing(&mut self, frame: sharing::V1Frame) -> io::Result<()> {
        self.send_bytes(payload_id(), &sharing::wire(frame)).await
    }

    pub async fn send_control(&mut self, id: i64, event: i32, offset: u64) -> io::Result<()> {
        self.send(V1Frame {
            payload_transfer: Some(PayloadTransfer {
                packet_type: Some(CONTROL),
                header: Some(PayloadHeader {
                    id: Some(id),
                    ..Default::default()
                }),
                chunk: None,
                control: Some(PayloadControl {
                    event: Some(event),
                    offset: Some(offset as i64),
                }),
            }),
            ..v1(PAYLOAD_TRANSFER)
        })
        .await
    }

    fn decode(&mut self, raw: &[u8]) -> io::Result<V1Frame> {
        match self.secure.open(raw) {
            Ok(plain) => parse(&plain).ok_or_else(|| bad("not a Nearby frame")),
            // Android sends its last keep-alive and the goodbye unencrypted.
            Err(reason) => parse(raw)
                .filter(|f| matches!(f.kind, Some(KEEP_ALIVE | DISCONNECTION)))
                .ok_or_else(|| bad(reason)),
        }
    }

    fn queue(&mut self, frame: V1Frame) {
        self.pending_bytes += frame.encoded_len();
        self.pending.push_back(frame);
    }

    fn dequeue(&mut self) -> Option<V1Frame> {
        let frame = self.pending.pop_front()?;
        self.pending_bytes -= frame.encoded_len();
        Some(frame)
    }

    /// The next payload frame; keep-alives and upgrades are handled on the way.
    pub async fn next(&mut self) -> io::Result<PayloadTransfer> {
        loop {
            let frame = match self.dequeue() {
                Some(frame) => Some(frame),
                None => {
                    let raw = self.stream.frame(self.limit).await?;
                    let frame = self.decode(&raw)?;
                    self.dispatch(frame).await?
                }
            };
            if let Some(payload) = frame.and_then(|f| f.payload_transfer) {
                return Ok(payload);
            }
        }
    }

    /// A payload frame that has already arrived, if any.
    pub async fn poll(&mut self) -> io::Result<Option<PayloadTransfer>> {
        loop {
            let frame = match self.dequeue() {
                Some(frame) => Some(frame),
                None => match self.stream.pop()? {
                    Some(raw) => {
                        let frame = self.decode(&raw)?;
                        self.dispatch(frame).await?
                    }
                    None if self.stream.try_fill()? => continue,
                    None => return Ok(None),
                },
            };
            if let Some(payload) = frame.and_then(|f| f.payload_transfer) {
                return Ok(Some(payload));
            }
        }
    }

    /// Keeps the connection alive while the user decides; fails once the peer is gone.
    pub async fn tend(&mut self) -> io::Result<()> {
        loop {
            match self.stream.pop()? {
                Some(raw) => {
                    let frame = self.decode(&raw)?;
                    if let Some(frame) = self.dispatch(frame).await? {
                        self.queue(frame);
                        if self.pending_bytes > MAX_QUEUED {
                            return Err(bad("too much data before the offer was answered"));
                        }
                    }
                }
                None if self.stream.try_fill()? => {}
                None => return Ok(()),
            }
        }
    }

    /// One whole sharing message.
    pub async fn sharing(&mut self) -> io::Result<sharing::V1Frame> {
        let mut parts: Vec<(i64, Vec<u8>)> = Vec::new();
        let mut size = 0;
        loop {
            let payload = self.next().await?;
            let (Some(DATA), Some(header), Some(chunk)) =
                (payload.packet_type, payload.header, payload.chunk)
            else {
                continue;
            };
            if header.kind != Some(BYTES) {
                continue;
            }
            let id = header.id.unwrap_or_default();
            let body = chunk.body.unwrap_or_default();
            size += body.len();
            let at = parts.iter().position(|p| p.0 == id).unwrap_or_else(|| {
                parts.push((id, Vec::new()));
                parts.len() - 1
            });
            if size > MAX_CONTROL || parts.len() > 8 {
                return Err(bad("excess Quick Share control data"));
            }
            parts[at].1.extend_from_slice(&body);
            if chunk.flags.unwrap_or(0) & LAST_CHUNK != 0 {
                return sharing::parse(&parts[at].1).ok_or_else(|| bad("not a sharing frame"));
            }
        }
    }

    async fn control(&mut self, frame: &V1Frame, reply: bool) -> io::Result<bool> {
        match frame.kind {
            Some(KEEP_ALIVE) => {
                let seen = frame.keep_alive.clone().unwrap_or_default();
                if reply && seen.ack != Some(true) {
                    self.send(V1Frame {
                        keep_alive: Some(KeepAlive {
                            ack: Some(true),
                            seq_num: seen.seq_num,
                        }),
                        ..v1(KEEP_ALIVE)
                    })
                    .await?;
                }
                Ok(true)
            }
            Some(DISCONNECTION) => Err(closed("the peer left Quick Share")),
            _ => Ok(false),
        }
    }

    async fn dispatch(&mut self, frame: V1Frame) -> io::Result<Option<V1Frame>> {
        if self.control(&frame, true).await? {
            return Ok(None);
        }
        if frame.kind != Some(BANDWIDTH_UPGRADE) {
            return Ok(Some(frame));
        }
        let negotiation = frame.bandwidth_upgrade.unwrap_or_default();
        let path = negotiation.path.unwrap_or_default();
        if self.upgraded {
            return Ok(None);
        }
        match negotiation.event {
            Some(UPGRADE_PATH_AVAILABLE) => {
                if path.medium == Some(WIFI_LAN) && self.upgrade.is_some() {
                    self.join_lan(path).await?;
                } else {
                    self.upgrade_failed(path).await?;
                }
            }
            Some(UPGRADE_PATH_REQUEST) => {
                let asked = path.upgrade_path_request.as_ref();
                let lan = asked.is_some_and(|r| r.mediums.contains(&WIFI_LAN));
                if !(lan && self.offer_lan().await?) {
                    self.upgrade_failed(path).await?;
                }
            }
            _ => {}
        }
        Ok(None)
    }

    async fn upgrade_event(&mut self, body: BandwidthUpgrade) -> io::Result<()> {
        self.send(upgrade_frame(body)).await
    }

    async fn upgrade_failed(&mut self, path: UpgradePathInfo) -> io::Result<()> {
        self.upgrade_event(BandwidthUpgrade {
            event: Some(UPGRADE_FAILURE),
            path: Some(path),
            ..Default::default()
        })
        .await
    }

    /// Offers the phone this PC's LAN address. False when there is nothing to offer.
    pub async fn offer_lan(&mut self) -> io::Result<bool> {
        let Some(upgrade) = self.upgrade.as_mut() else {
            return Ok(false);
        };
        if self.upgraded || upgrade.hosted || upgrade.peer.is_empty() {
            return Ok(false);
        }
        let lan = upgrade.lan.clone();
        let Some(path) = lan.upgrade_path() else {
            return Ok(false);
        };
        upgrade.hosted = true;
        let expected = lan.expect(&upgrade.peer);
        self.upgrade_event(BandwidthUpgrade {
            event: Some(UPGRADE_PATH_AVAILABLE),
            path: Some(path.clone()),
            ..Default::default()
        })
        .await?;
        match self.exchange(&path, Some(expected), None).await {
            Ok(()) => eprintln!("Quick Share moved from Bluetooth to the LAN (host)"),
            Err(UpgradeError::Fatal(e)) => return Err(e),
            Err(UpgradeError::Rejected(why)) => eprintln!("Quick Share stays on Bluetooth: {why}"),
            Err(UpgradeError::Unavailable(why)) => {
                eprintln!("Quick Share stays on Bluetooth: {why}");
                self.upgrade_failed(path).await?;
            }
        }
        Ok(true)
    }

    async fn join_lan(&mut self, path: UpgradePathInfo) -> io::Result<()> {
        let upgrade = self.upgrade.as_mut().expect("only called with an upgrade");
        if std::mem::replace(&mut upgrade.joined, true) {
            return self.upgrade_failed(path).await;
        }
        let lan = upgrade.lan.clone();
        let mut candidate = None;
        for address in lan.candidates(&path) {
            if let Ok(stream) = lan.connect(address, DIAL_WAIT).await {
                candidate = Some(stream);
                break;
            }
        }
        let result = match candidate {
            Some(stream) => self.exchange(&path, None, Some(stream)).await,
            None => Err(UpgradeError::Unavailable(
                "the LAN address is unreachable".into(),
            )),
        };
        match result {
            Ok(()) => eprintln!("Quick Share moved from Bluetooth to the LAN (join)"),
            Err(UpgradeError::Fatal(e)) => return Err(e),
            Err(UpgradeError::Rejected(why)) => eprintln!("Quick Share stays on Bluetooth: {why}"),
            Err(UpgradeError::Unavailable(why)) => {
                eprintln!("Quick Share stays on Bluetooth: {why}");
                self.upgrade_failed(path).await?;
            }
        }
        Ok(())
    }

    /// Both ends introduce themselves in the clear on the new connection, then
    /// drain the old one: LAST_WRITE and SAFE_TO_CLOSE each way. Both channels
    /// share one sequence of encrypted frames, so the order matters.
    async fn exchange(
        &mut self,
        path: &UpgradePathInfo,
        mut expected: Option<Expected<'_>>,
        mut candidate: Option<Stream>,
    ) -> Result<(), UpgradeError> {
        let mut drained = false;
        let result = self
            .negotiate(path, &mut expected, &mut candidate, &mut drained)
            .await;
        match result {
            // The peer may already have closed Bluetooth: there is no way back.
            Err(UpgradeError::Unavailable(why) | UpgradeError::Rejected(why)) if drained => {
                return Err(UpgradeError::Fatal(io::Error::new(
                    ErrorKind::ConnectionAborted,
                    why,
                )))
            }
            other => other?,
        }
        let next = candidate.expect("a finished negotiation has a connection");
        let mut prior = std::mem::replace(&mut self.stream, next);
        self.upgraded = true;
        tokio::spawn(async move {
            // Unencrypted on purpose: it takes no sequence number, so losing it is harmless.
            let goodbye = wire(V1Frame {
                disconnection: Some(Disconnection {
                    request_safe_to_disconnect: Some(false),
                    ack_safe_to_disconnect: Some(false),
                }),
                ..v1(DISCONNECTION)
            });
            let _ = prior.send(&goodbye).await;
            prior.finish();
        });
        Ok(())
    }

    async fn negotiate(
        &mut self,
        path: &UpgradePathInfo,
        expected: &mut Option<Expected<'_>>,
        candidate: &mut Option<Stream>,
        drained: &mut bool,
    ) -> Result<(), UpgradeError> {
        use UpgradeError::*;
        let lost = |_| Unavailable("the new LAN connection was lost".into());
        let (mut introduced, mut local_last, mut remote_last) = (false, false, false);
        let mut deadline = Instant::now() + EXCHANGE_WAIT;
        if expected.is_some() {
            deadline = Instant::now() + HOST_WAIT;
        } else if let Some(stream) = candidate.as_mut() {
            let own = self.upgrade.as_ref().map(|u| u.own.clone());
            let intro = wire(upgrade_frame(BandwidthUpgrade {
                event: Some(CLIENT_INTRODUCTION),
                introduction: Some(ClientIntroduction {
                    endpoint_id: own.clone(),
                    supports_disabling_encryption: Some(false),
                    last_endpoint_id: own,
                }),
                ..Default::default()
            }));
            stream.send(&intro).await.map_err(lost)?;
            introduced = path.supports_client_introduction_ack != Some(true);
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Unavailable("the LAN negotiation timed out".into()));
            }
            while let Some(raw) = self.stream.pop()? {
                let frame = self.decode(&raw)?;
                if frame.kind == Some(BANDWIDTH_UPGRADE) {
                    let seen = frame.bandwidth_upgrade.unwrap_or_default();
                    let offered = seen.path.unwrap_or_default();
                    let same = offered.medium == Some(WIFI_LAN);
                    match seen.event {
                        Some(UPGRADE_FAILURE) if same => {
                            return Err(Rejected("the peer could not use the LAN".into()))
                        }
                        Some(UPGRADE_PATH_AVAILABLE) if !local_last => {
                            self.upgrade_failed(offered).await?;
                            if same {
                                return Err(Rejected("both ends offered the LAN".into()));
                            }
                        }
                        Some(LAST_WRITE) => remote_last = true,
                        Some(SAFE_TO_CLOSE) => {
                            if !local_last || !remote_last {
                                return Err(bad("SAFE_TO_CLOSE came out of order").into());
                            }
                            if !*drained {
                                self.safe_to_close().await?;
                                *drained = true;
                            }
                            return Ok(());
                        }
                        _ => {}
                    }
                } else if !self.control(&frame, !local_last).await? {
                    self.queue(frame);
                    if self.pending_bytes > MAX_QUEUED {
                        return Err(Unavailable("too much data during the negotiation".into()));
                    }
                }
            }
            if !introduced && expected.is_none() {
                let raw = match candidate.as_mut() {
                    Some(stream) => stream.pop().map_err(lost)?,
                    None => None,
                };
                if let Some(raw) = raw {
                    let event = parse(&raw)
                        .and_then(|f| f.bandwidth_upgrade)
                        .and_then(|b| b.event);
                    if event != Some(CLIENT_INTRODUCTION_ACK) {
                        return Err(Unavailable("unexpected answer on the LAN".into()));
                    }
                    introduced = true;
                }
            }
            if introduced && !local_last {
                self.upgrade_event(BandwidthUpgrade {
                    event: Some(LAST_WRITE),
                    ..Default::default()
                })
                .await?;
                local_last = true;
                deadline = Instant::now() + EXCHANGE_WAIT;
            }
            if local_last && remote_last && !*drained {
                self.safe_to_close().await?;
                *drained = true;
            }
            let waiting = candidate.is_none();
            // Early data on the new connection has to wait for the old one to drain.
            let listen = candidate
                .as_ref()
                .is_some_and(|c| !introduced || c.buf.is_empty());
            tokio::select! {
                read = self.stream.fill() => read?,
                read = async { candidate.as_mut().expect("guarded").fill().await }, if listen => read.map_err(lost)?,
                next = async { expected.as_mut().expect("guarded").rx.recv().await }, if waiting && expected.is_some() => {
                    let Some((mut stream, _)) = next else {
                        return Err(Unavailable("no longer expecting a LAN connection".into()));
                    };
                    let ack = wire(upgrade_frame(BandwidthUpgrade {
                        event: Some(CLIENT_INTRODUCTION_ACK),
                        introduction_ack: Some(Empty {}),
                        ..Default::default()
                    }));
                    stream.send(&ack).await.map_err(lost)?;
                    *candidate = Some(stream);
                    introduced = true;
                    deadline = Instant::now() + EXCHANGE_WAIT;
                }
                _ = sleep(left.min(Duration::from_millis(100))) => {}
            }
        }
    }

    async fn safe_to_close(&mut self) -> io::Result<()> {
        self.upgrade_event(BandwidthUpgrade {
            event: Some(SAFE_TO_CLOSE),
            safe_to_close: Some(Empty {}),
            ..Default::default()
        })
        .await
    }
}

fn upgrade_frame(body: BandwidthUpgrade) -> V1Frame {
    V1Frame {
        bandwidth_upgrade: Some(body),
        ..v1(nearby::BANDWIDTH_UPGRADE)
    }
}

pub fn chunk(header: PayloadHeader, flags: i32, offset: u64, body: Vec<u8>) -> V1Frame {
    V1Frame {
        payload_transfer: Some(PayloadTransfer {
            packet_type: Some(DATA),
            header: Some(header),
            chunk: Some(PayloadChunk {
                flags: Some(flags),
                offset: Some(offset as i64),
                body: Some(body),
            }),
            control: None,
        }),
        ..v1(PAYLOAD_TRANSFER)
    }
}

/// Random and positive: Windows' Quick Share aborts on -1 and small counters collide.
pub fn payload_id() -> i64 {
    OsRng.gen_range(1..i64::MAX)
}

/// This PC has no contact certificates, so the peer gets random data and "unable".
pub fn pairing_frames() -> [sharing::V1Frame; 2] {
    let random = |n: usize| {
        let mut out = vec![0; n];
        OsRng.fill_bytes(&mut out);
        out
    };
    [
        sharing::V1Frame {
            kind: Some(sharing::PAIRED_KEY_ENCRYPTION),
            paired_key_encryption: Some(sharing::PairedKeyEncryption {
                signed_data: Some(random(72)),
                secret_id_hash: Some(random(6)),
            }),
            ..Default::default()
        },
        sharing::V1Frame {
            kind: Some(sharing::PAIRED_KEY_RESULT),
            paired_key_result: Some(sharing::PairedKeyResult {
                status: Some(sharing::UNABLE),
            }),
            ..Default::default()
        },
    ]
}
