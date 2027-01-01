// SPDX-License-Identifier: GPL-2.0-only
//! Multicast DNS on one interface: announcing this receiver with the records
//! Apple senders look for, and browsing for the receivers others announce.
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::{HashMap, HashSet};
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::broadcast;

pub const GROUP: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
pub const PORT: u16 = 5353;
const MAX_PACKET: usize = 9000;
const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_AAAA: u16 = 28;
const TYPE_SRV: u16 = 33;
const TYPE_NSEC: u16 = 47;
const CLASS_IN: u16 = 1;
const CACHE_FLUSH: u16 = 0x8000;
const QU_BIT: u16 = 0x8000;
const FLAG_RESPONSE: u16 = 0x8000;
const RESPONSE_FLAGS: u16 = 0x8400;
const TTL_SERVICE: u32 = 4500;
const TTL_HOST: u32 = 120;
/// AWDL drops multicast sent outside the right slot, so one announcement is
/// not enough for a sender to notice us.
pub const ANNOUNCE_PERIOD: Duration = Duration::from_secs(2);
pub const MIN_REPLY_GAP: Duration = Duration::from_millis(100);
const MAX_RECENT_QU_REPLIES: usize = 64;
const MAX_NAME_STEPS: usize = 128;
/// Synthesized NSEC: window 0, only AAAA exists.
const HOST_TYPES: [u8; 6] = [0, 4, 0, 0, 0, 0x08];
pub const QUERY_PERIOD: Duration = Duration::from_millis(500);

// Keep draining all three sockets and servicing timers every 500 ms. Only
// unsolicited queries slow down during bulk I/O; never delay the first one.
fn next_query(elapsed: Option<Duration>, bulk: bool) -> Duration {
    let period = if bulk { QUERY_PERIOD * 4 } else { QUERY_PERIOD };
    elapsed.map_or(Duration::ZERO, |age| period.saturating_sub(age))
}

pub fn encode_name(name: &str, out: &mut Vec<u8>) {
    for label in name.trim_end_matches('.').split('.') {
        let raw = label.as_bytes();
        let n = raw.len().clamp(1, 63);
        out.push(n as u8);
        out.extend_from_slice(&raw[..n.min(raw.len())]);
        if raw.is_empty() {
            out.push(b'_');
        }
    }
    out.push(0);
}

fn be16(p: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*p.get(o)?, *p.get(o + 1)?]))
}
fn be32(p: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes([*p.get(o)?, *p.get(o + 1)?, *p.get(o + 2)?, *p.get(o + 3)?]))
}

/// The name at `offset` and the offset just past it.
pub fn decode_name(p: &[u8], mut offset: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    for _ in 0..MAX_NAME_STEPS {
        let len = *p.get(offset)? as usize;
        if len & 0xC0 == 0xC0 {
            if end.is_none() {
                end = Some(offset + 2);
            }
            offset = ((len & 0x3F) << 8) | *p.get(offset + 1)? as usize;
        } else if len == 0 {
            return Some((labels.join("."), end.unwrap_or(offset + 1)));
        } else {
            offset += 1;
            labels.push(String::from_utf8_lossy(p.get(offset..offset + len)?).into_owned());
            offset += len;
        }
    }
    None
}

/// ((name, type) set, any QU) from the IN-class questions of a query.
pub fn questions(p: &[u8]) -> (HashSet<(String, u16)>, bool) {
    let parse = || -> Option<(HashSet<(String, u16)>, bool)> {
        let flags = be16(p, 2)?;
        if flags & FLAG_RESPONSE != 0 {
            return Some((HashSet::new(), false));
        }
        let count = be16(p, 4)?;
        let mut found = HashSet::new();
        let mut qu = false;
        let mut off = 12;
        for _ in 0..count {
            let (name, o) = decode_name(p, off)?;
            let rtype = be16(p, o)?;
            let rclass = be16(p, o + 2)?;
            off = o + 4;
            if rclass & !CACHE_FLUSH == CLASS_IN {
                found.insert((name.to_lowercase(), rtype));
                qu |= rclass & CACHE_FLUSH != 0;
            }
        }
        Some((found, qu))
    };
    parse().unwrap_or_default()
}

fn is_response(p: &[u8]) -> bool {
    be16(p, 2).is_some_and(|flags| flags & FLAG_RESPONSE != 0)
}

fn build_query(qs: &[(String, u16)], qclass: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(qs.len() as u16).to_be_bytes());
    out.extend_from_slice(&[0; 6]);
    for (name, rtype) in qs {
        encode_name(name, &mut out);
        out.extend_from_slice(&rtype.to_be_bytes());
        out.extend_from_slice(&qclass.to_be_bytes());
    }
    out
}

pub fn query(qs: &[(String, u16)]) -> Vec<u8> {
    build_query(qs, CLASS_IN)
}

/// RFC 6762 §5.4 unicast-response query (QU bit set). Apple AWDL responders
/// answer QU queries with direct unicast replies while suppressing multicast
/// replies to QM-only queries.
pub fn query_qu(qs: &[(String, u16)]) -> Vec<u8> {
    build_query(qs, CLASS_IN | QU_BIT)
}

type ForwardedResponse = (u32, Ipv6Addr, Vec<u8>);

fn response_bus() -> &'static broadcast::Sender<ForwardedResponse> {
    static BUS: OnceLock<broadcast::Sender<ForwardedResponse>> = OnceLock::new();
    BUS.get_or_init(|| broadcast::channel(128).0)
}

fn forward_response(index: u32, src: Ipv6Addr, packet: &[u8]) {
    let bus = response_bus();
    if bus.receiver_count() > 0 {
        let _ = bus.send((index, src, packet.to_vec()));
    }
}

pub enum Value {
    Ptr(String),
    Srv(String, u16),
    Flags(u32),
    Aaaa(Ipv6Addr),
}

/// (name, type, ttl, value) of the records of a response this module reads.
pub fn response_records(p: &[u8]) -> Vec<(String, u16, u32, Value)> {
    let parse = || -> Option<Vec<(String, u16, u32, Value)>> {
        let flags = be16(p, 2)?;
        if flags & FLAG_RESPONSE == 0 {
            return Some(Vec::new());
        }
        let qd = be16(p, 4)?;
        let rr = be16(p, 6)? as u32 + be16(p, 8)? as u32 + be16(p, 10)? as u32;
        let mut off = 12;
        for _ in 0..qd {
            off = decode_name(p, off)?.1 + 4;
        }
        let mut found = Vec::new();
        for _ in 0..rr {
            let (name, o) = decode_name(p, off)?;
            let rtype = be16(p, o)?;
            let ttl = be32(p, o + 4)?;
            let len = be16(p, o + 8)? as usize;
            let start = o + 10;
            if start + len > p.len() {
                return None;
            }
            if be16(p, o + 2)? & !CACHE_FLUSH != CLASS_IN {
                off = start + len;
                continue;
            }
            let end = start + len;
            let value = match rtype {
                TYPE_PTR => decode_name(p, start).filter(|(_, pos)| *pos <= end)
                    .map(|(n, _)| Value::Ptr(n.to_lowercase())),
                TYPE_TXT => cache::flags(&p[start..end]).map(Value::Flags),
                TYPE_SRV if len >= 7 => {
                    let port = be16(p, start + 4)?;
                    decode_name(p, start + 6).filter(|(_, pos)| *pos <= end)
                        .map(|(n, _)| Value::Srv(n.to_lowercase(), port))
                }
                TYPE_AAAA if len == 16 => {
                    let mut b = [0u8; 16];
                    b.copy_from_slice(&p[start..start + 16]);
                    Some(Value::Aaaa(Ipv6Addr::from(b)))
                }
                _ => None,
            };
            if let Some(v) = value {
                found.push((name.to_lowercase(), rtype, ttl, v));
            }
            off = start + len;
        }
        Some(found)
    };
    parse().unwrap_or_default()
}

mod cache;
pub use cache::Instances;

fn record(out: &mut Vec<u8>, name: &str, rtype: u16, rclass: u16, ttl: u32, rdata: &[u8]) {
    encode_name(name, out);
    out.extend_from_slice(&rtype.to_be_bytes());
    out.extend_from_slice(&rclass.to_be_bytes());
    out.extend_from_slice(&ttl.to_be_bytes());
    out.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    out.extend_from_slice(rdata);
}

fn header(out: &mut Vec<u8>, answers: u16, additional: u16) {
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&RESPONSE_FLAGS.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&answers.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&additional.to_be_bytes());
}

/// The records of one service instance at one address.
#[derive(Clone)]
pub struct Service {
    pub type_name: String,
    pub instance_name: String,
    pub host_name: String,
    pub address: Ipv6Addr,
    pub port: u16,
    pub text: String,
}

// This codec stores DNS names as dot-separated strings. Keep the entire
// display name in one label and never slice through a UTF-8 scalar.
fn instance_label(display: &str, suffix: &str) -> String {
    let mut label = display.trim().replace('.', "-");
    if label.trim_matches('-').is_empty() {
        label = "windrop".into();
    }
    let mut end = label.len().min(63 - suffix.len());
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", label[..end].trim_end())
}

impl Service {
    pub fn new(service_type: &str, instance: &str, host: &str, address: Ipv6Addr, port: u16, text: &str) -> Self {
        let instance = instance_label(instance, "");
        Service {
            type_name: service_type.into(),
            instance_name: format!("{instance}.{service_type}"),
            host_name: host.into(),
            address,
            port,
            text: text.into(),
        }
    }

    // Same display name from a different SRV owner: use our stable
    // service ID, not the peer's data. Ignore echoes and goodbye records.
    fn disambiguate(&mut self, packet: &[u8]) -> bool {
        let owner = self.instance_name.to_lowercase();
        let host = self.host_name.to_lowercase();
        if !response_records(packet).into_iter().any(|(name, _, ttl, value)| {
            name == owner && ttl != 0 && matches!(value, Value::Srv(target, _) if target != host)
        }) {
            return false;
        }
        let id: String = host.chars().take_while(|c| *c != '.')
            .filter(char::is_ascii_alphanumeric).take(12).collect();
        let Some(label) = self.instance_name.split('.').next() else { return false };
        let suffix = format!("-{id}");
        if id.is_empty() || label.ends_with(&suffix) { return false; }
        self.instance_name = format!("{}.{}", instance_label(label, &suffix), self.type_name);
        true
    }

    fn names(&self) -> [String; 3] {
        [self.type_name.to_lowercase(), self.instance_name.to_lowercase(), self.host_name.to_lowercase()]
    }

    fn nsec(&self) -> Vec<u8> {
        let mut r = Vec::new();
        encode_name(&self.host_name, &mut r);
        r.extend_from_slice(&HOST_TYPES);
        r
    }

    pub fn address_response(&self, types: &HashSet<u16>) -> Vec<u8> {
        let unique = CLASS_IN | CACHE_FLUSH;
        let mut aaaa = Vec::new();
        record(&mut aaaa, &self.host_name, TYPE_AAAA, unique, TTL_HOST, &self.address.octets());
        let mut nsec = Vec::new();
        record(&mut nsec, &self.host_name, TYPE_NSEC, unique, TTL_HOST, &self.nsec());
        let mut answers = Vec::new();
        let mut additional = Vec::new();
        if types.contains(&TYPE_AAAA) { answers.push(aaaa) } else { additional.push(aaaa) }
        if types.contains(&TYPE_A) { answers.push(nsec) } else { additional.push(nsec) }
        let mut out = Vec::new();
        header(&mut out, answers.len() as u16, additional.len() as u16);
        for r in answers.into_iter().chain(additional) {
            out.extend(r);
        }
        out
    }

    /// One unsolicited response carrying every record; `alive=false` is the goodbye.
    pub fn response(&self, alive: bool) -> Vec<u8> {
        let st = if alive { TTL_SERVICE } else { 0 };
        let ht = if alive { TTL_HOST } else { 0 };
        let unique = CLASS_IN | CACHE_FLUSH;
        let mut out = Vec::with_capacity(256);
        header(&mut out, 5, 0);
        let mut inst = Vec::new();
        encode_name(&self.instance_name, &mut inst);
        record(&mut out, &self.type_name, TYPE_PTR, CLASS_IN, st, &inst);
        let mut srv = vec![0, 0, 0, 0];
        srv.extend_from_slice(&self.port.to_be_bytes());
        encode_name(&self.host_name, &mut srv);
        record(&mut out, &self.instance_name, TYPE_SRV, unique, ht, &srv);
        let mut txt = vec![self.text.len().min(255) as u8];
        txt.extend_from_slice(&self.text.as_bytes()[..self.text.len().min(255)]);
        record(&mut out, &self.instance_name, TYPE_TXT, unique, st, &txt);
        record(&mut out, &self.host_name, TYPE_AAAA, unique, ht, &self.address.octets());
        // Apple devices also ask for an A record; NSEC says there is none.
        record(&mut out, &self.host_name, TYPE_NSEC, unique, ht, &self.nsec());
        out
    }
}

fn bind_socket_addr(index: u32, address: Option<Ipv6Addr>, port: u16) -> std::io::Result<SocketAddr> {
    #[cfg(windows)]
    {
        // On Windows Winsock2, binding to awdl0's link-local IPv6 address receives
        // both ff02::fb multicast and unicast on awdl0 while avoiding a host-wide
        // [::]:5353 wildcard bind that shares port 5353 across all adapters.
        let addr = address
            .filter(|a| !a.is_unspecified())
            .or_else(|| crate::netif::link_local_address(index))
            .ok_or_else(|| std::io::Error::from_raw_os_error(10049))?;
        Ok(SocketAddr::V6(SocketAddrV6::new(addr, port, 0, index)))
    }
    #[cfg(not(windows))]
    {
        let _ = (index, address);
        Ok(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)))
    }
}

pub fn open_socket(index: u32) -> std::io::Result<UdpSocket> {
    open_socket_on(index, None)
}

pub fn open_socket_on(index: u32, address: Option<Ipv6Addr>) -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    // The operating system's own responder holds this port as well.
    s.set_reuse_address(true)?;
    #[cfg(unix)]
    let _ = s.set_reuse_port(true);
    s.set_only_v6(true)?;
    s.bind(&bind_socket_addr(index, address, PORT)?.into())?;
    s.join_multicast_v6(&GROUP, index)?;
    s.set_multicast_if_v6(index)?;
    s.set_multicast_hops_v6(255)?;
    s.set_unicast_hops_v6(255)?;
    s.set_multicast_loop_v6(false)?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s.into())
}

/// Private ephemeral-port IPv6 UDP socket for RFC 6762 §6.7 unicast replies,
/// avoiding SO_REUSEPORT/SO_REUSEADDR hashing collisions with other UDP/5353 sockets.
pub fn open_ephemeral_socket(index: u32) -> std::io::Result<UdpSocket> {
    open_ephemeral_socket_on(index, None)
}

pub fn open_ephemeral_socket_on(index: u32, address: Option<Ipv6Addr>) -> std::io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(true)?;
    s.bind(&bind_socket_addr(index, address, 0)?.into())?;
    s.set_multicast_if_v6(index)?;
    s.set_multicast_hops_v6(255)?;
    s.set_unicast_hops_v6(255)?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s.into())
}

fn group(index: u32) -> SocketAddr {
    SocketAddr::V6(SocketAddrV6::new(GROUP, PORT, 0, index))
}

/// Windows may expose an AWDL address before multicast membership works.
/// Retry the initial join as well as later socket errors. Keep the TCP
/// listener and active transfers intact; never restart the entire worker.
pub(crate) async fn open_when_ready<T>(
    stop: &mut tokio::sync::watch::Receiver<bool>,
    mut open: impl FnMut() -> std::io::Result<T>,
) -> Option<T> {
    let mut delay = Duration::from_millis(250);
    while !*stop.borrow() {
        match open() {
            Ok(value) => return Some(value),
            Err(error) => log::warn!("mdns: initial join failed ({error}); retrying in {delay:?}"),
        }
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            _ = stop.changed() => return None,
        }
        delay = (delay * 2).min(LINK_RETRY_MAX);
    }
    None
}

/// Keeps a Service announced on one interface until the stop signal.
/// `address` carries the local address when it rotates on the same interface:
/// the new AAAA goes out at once, with the cache-flush bit, and the port and
/// instance stay as they are (#440).
pub async fn announce(
    mut service: Service,
    index: u32,
    mut stop: tokio::sync::watch::Receiver<bool>,
    mut address: tokio::sync::watch::Receiver<Ipv6Addr>,
) {
    let Some((mut sock, initial_addr)) = open_when_ready(&mut stop, || {
        let addr = *address.borrow_and_update();
        open_socket_on(index, Some(addr)).map(|sock| (sock, addr))
    }).await else { return };
    service.address = initial_addr;
    let mut address = Some(address);
    let mut announcement = service.response(true);
    let mut names = service.names();
    let mut renamed = false;
    let host = service.host_name.to_lowercase();
    let mut last_announce: Option<Instant> = None;
    let mut repeat_at: Option<Instant> = None;
    let mut last_reply: Option<Instant> = None;
    let mut recent: HashMap<(SocketAddr, bool), Instant> = HashMap::new();
    let mut link = LinkRetry::default();
    let mut buf = vec![0u8; MAX_PACKET];
    loop {
        if *stop.borrow() {
            break;
        }
        if let Some(wait) = link.retry_socket(&mut sock, index, Some(service.address), ANNOUNCE_PERIOD) {
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = stop.changed() => break,
            }
            continue;
        }
        let repeat = repeat_at.is_some_and(|at| Instant::now() >= at);
        if repeat || last_announce.is_none_or(|t| t.elapsed() >= ANNOUNCE_PERIOD) {
            repeat_at = None;
            send(&mut sock, &announcement, group(index), index, &mut link).await;
            last_announce = Some(Instant::now());
            if link.paused() {
                continue;
            }
        }
        // Do not sleep inside the listener: address changes, replies and stop
        // may all race the second announcement.
        let remaining = last_announce.map_or(ANNOUNCE_PERIOD, |t| ANNOUNCE_PERIOD.saturating_sub(t.elapsed()));
        let wait = repeat_at.map_or(remaining, |at| remaining.min(at.saturating_duration_since(Instant::now())));
        let got = tokio::select! {
            r = tokio::time::timeout(wait, sock.recv_from(&mut buf)) => r,
            _ = stop.changed() => break,
            r = async {
                match address.as_mut() {
                    Some(a) => a.changed().await,
                    None => std::future::pending().await,
                }
            } => {
                let new = address.as_mut().map_or(service.address, |a| *a.borrow_and_update());
                if r.is_ok() && new != service.address {
                    log::info!("mdns: announcing the new address {new} (was {})", service.address);
                    service.address = new;
                    announcement = service.response(true);
                    #[cfg(windows)]
                    match open_socket_on(index, Some(new)) {
                        Ok(fresh) => {
                            sock = fresh;
                            link.works(index);
                        }
                        Err(e) => {
                            log::warn!("mdns: rebind on rotated address {new} failed: {e}");
                            link.failure(&e, index, false);
                            continue;
                        }
                    }
                    send(&mut sock, &announcement, group(index), index, &mut link).await;
                    let now = Instant::now();
                    repeat_at = Some(now + Duration::from_millis(150));
                    last_announce = Some(now);
                }
                if r.is_err() {
                    // Nobody will tell of another address: keep this one.
                    address = None;
                }
                continue;
            }
        };
        let (n, from) = match got {
            Err(_) => continue,
            Ok(Err(e)) => {
                if !*stop.borrow() && !link.failure(&e, index, false) {
                    log::warn!("mdns: receive failed: {e}");
                    tokio::select! {
                        _ = tokio::time::sleep(MIN_REPLY_GAP) => {}
                        _ = stop.changed() => break,
                    }
                }
                continue;
            }
            Ok(Ok(x)) => x,
        };
        let SocketAddr::V6(src) = from else { continue };
        if src.scope_id() != index || *src.ip() == service.address {
            continue;
        }
        if is_response(&buf[..n]) {
            // When multiple UDP/5353 sockets share the port, unicast mDNS replies
            // to port 5353 can land on the announcer socket; forward them so any
            // in-process Browser does not miss peers answering QU queries.
            link.works(index);
            forward_response(index, *src.ip(), &buf[..n]);
            if !renamed && service.disambiguate(&buf[..n]) {
                renamed = true;
                names = service.names();
                announcement = service.response(true);
                last_announce = None;
                recent.clear();
                // No goodbye for the old shared name: that would evict
                // the other receiver from the camera's cache as well.
            }
            continue;
        }
        let (raw, any_qu) = questions(&buf[..n]);
        let asked: HashSet<(String, u16)> = raw.into_iter().filter(|(n, _)| names.contains(n)).collect();
        if asked.is_empty() {
            continue;
        }
        link.works(index);
        log::debug!(
            "mdns: {} asked for {}{}",
            src.ip(),
            asked.iter().map(|(n, t)| format!("{n} (type {t})")).collect::<Vec<_>>().join(", "),
            if any_qu { " (QU)" } else { "" }
        );
        let address_only = asked.iter().all(|(n, t)| *n == host && (*t == TYPE_A || *t == TYPE_AAAA));
        let address_packet;
        let reply: &[u8] = if address_only {
            address_packet = service.address_response(&asked.iter().map(|(_, t)| *t).collect());
            &address_packet
        } else {
            &announcement
        };
        let now = Instant::now();
        if any_qu {
            let target = SocketAddr::V6(SocketAddrV6::new(*src.ip(), src.port(), 0, index));
            let key = (target, address_only);
            if recent.get(&key).is_none_or(|t| now.duration_since(*t) >= MIN_REPLY_GAP) {
                if recent.len() >= MAX_RECENT_QU_REPLIES {
                    recent.retain(|_, t| now.duration_since(*t) < MIN_REPLY_GAP);
                }
                if recent.len() < MAX_RECENT_QU_REPLIES {
                    send(&mut sock, reply, target, index, &mut link).await;
                    recent.insert(key, now);
                }
            }
        }
        // Older peers still need a multicast copy. A full announcement
        // just sent already serves that purpose, but not an address-only reply.
        let covered = any_qu && !address_only && last_announce.is_some_and(|t| now.duration_since(t) < MIN_REPLY_GAP);
        if !covered && last_reply.is_none_or(|t| now.duration_since(t) >= MIN_REPLY_GAP) {
            send(&mut sock, reply, group(index), index, &mut link).await;
            last_reply = Some(now);
            if !address_only {
                last_announce = Some(now);
            }
        }
    }
    let _ = sock.send_to(&service.response(false), group(index)).await;
}

async fn send(sock: &mut UdpSocket, packet: &[u8], to: SocketAddr, index: u32, link: &mut LinkRetry) {
    if link.paused() {
        return;
    }
    match sock.send_to(packet, to).await {
        Ok(_) => link.works(index),
        Err(e) => {
            if !link.failure(&e, index, false) {
                log::warn!("mdns: send failed: {e}");
            }
        }
    }
}

/// Errors that mean the interface itself is unusable (#431): its address went
/// away, the network is down or unreachable. They can come before any
/// link-down notification does.
fn link_error(e: &std::io::Error) -> bool {
    let code = e.raw_os_error().unwrap_or(0);
    matches!(code, 10049 | 10050 | 10051 | 10065)
        || (cfg!(unix) && matches!(code, libc::ENETUNREACH | libc::EADDRNOTAVAIL | libc::ENETDOWN))
}

const LINK_RETRY_MAX: Duration = Duration::from_secs(8);

/// Backs a socket off an interface that stopped working (patch-engine.py,
/// #431): sending, answering and asking all pause, the socket is reopened
/// after 1, 2, 4, then every 8 s, and the backoff only clears once the socket
/// sends or receives again; merely reopening it does not prove a route.
#[derive(Default)]
struct LinkRetry {
    delay: Option<Duration>,
    at: Option<Instant>,
}

impl LinkRetry {
    /// Starts or extends the backoff if `e` is a link error (or any error
    /// while already retrying). Returns whether it did.
    fn failure(&mut self, e: &std::io::Error, index: u32, already_retrying: bool) -> bool {
        if !already_retrying && !link_error(e) {
            return false;
        }
        let delay = self.delay.map_or(Duration::from_secs(1), |d| (d * 2).min(LINK_RETRY_MAX));
        if self.delay.is_none() {
            log::warn!("mdns: interface {index} unavailable; pausing discovery: {e}");
        }
        self.delay = Some(delay);
        self.at = Some(Instant::now() + delay);
        true
    }

    fn works(&mut self, index: u32) {
        if self.delay.take().is_some() {
            log::info!("mdns: interface {index} is responding again");
            self.at = None;
        }
    }

    /// The interface failed and has not answered since.
    fn faulted(&self) -> bool {
        self.delay.is_some()
    }

    /// Waiting to reopen the socket: nothing goes out until then.
    fn paused(&self) -> bool {
        self.at.is_some()
    }

    /// None once the socket may be used; otherwise how long to wait before
    /// asking again. Reopens the socket when the wait is over.
    fn retry_socket(&mut self, sock: &mut UdpSocket, index: u32, address: Option<Ipv6Addr>, period: Duration) -> Option<Duration> {
        let at = self.at?;
        let now = Instant::now();
        if at > now {
            return Some((at - now).min(period));
        }
        let bind_ip = crate::netif::link_local_address(index).or(address);
        match open_socket_on(index, bind_ip) {
            Ok(fresh) => {
                *sock = fresh;
                self.at = None;
                None
            }
            Err(e) => {
                self.failure(&e, index, true);
                Some(Duration::ZERO)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueryMode {
    Qu5353,
    QuEphemeral,
    Qm5353,
}

fn query_mode_for_step(step: u64, has_ephemeral: bool) -> QueryMode {
    match step % 4 {
        0 | 2 => QueryMode::Qu5353,
        1 if has_ephemeral => QueryMode::QuEphemeral,
        1 => QueryMode::Qu5353,
        _ => QueryMode::Qm5353,
    }
}

/// Keep Windows' 5353, ephemeral and multicast fallbacks. Only the second
/// 5353 slot may be borrowed, and only after replies on the private socket.
#[derive(Default)]
struct QueryPacing {
    misses: u8,
    replies: bool,
    private_hits: u8,
}

impl QueryPacing {
    fn note(&mut self, relevant: bool, private: bool) {
        if relevant {
            self.replies = true;
            self.misses = 0;
            if private { self.private_hits = self.private_hits.saturating_add(1).min(3); }
        }
    }

    fn mode(&self, step: u64, private: bool) -> QueryMode {
        if private && self.private_hits >= 2 && step % 4 == 2 {
            QueryMode::QuEphemeral
        } else {
            query_mode_for_step(step, private)
        }
    }

    fn sent(&mut self) {
        if !std::mem::take(&mut self.replies) {
            self.misses = self.misses.saturating_add(1);
            if self.misses >= 4 { self.private_hits = 0; }
        }
    }

    fn wait(&self, age: Option<Duration>, bulk: bool) -> Duration {
        // Never delay a first question or the initial 8 s wake window.
        if self.misses < 16 || bulk || age.is_none() {
            next_query(age, bulk)
        } else {
            let scale = if self.misses < 24 { 2 } else { 4 };
            (QUERY_PERIOD * scale).saturating_sub(age.unwrap_or_default())
        }
    }
}

/// Asks one interface for a service type and keeps what answers.
pub struct Browser {
    pub instances: Instances,
    index: u32,
    own: Option<Ipv6Addr>,
    sock: UdpSocket,
    eph_sock: Option<UdpSocket>,
    forwarded: broadcast::Receiver<ForwardedResponse>,
    last_asked: Option<Instant>,
    query_step: u64,
    pacing: QueryPacing,
    link: LinkRetry,
    buf: Vec<u8>,
    eph_buf: Vec<u8>,
    pub heard: u64,
}

fn direct_question(peer: SocketAddrV6, index: u32, own: Option<Ipv6Addr>) -> Option<SocketAddrV6> {
    if index == 0 || peer.scope_id() != index || !peer.ip().is_unicast_link_local()
        || Some(*peer.ip()) == own
    {
        return None;
    }
    Some(SocketAddrV6::new(*peer.ip(), PORT, 0, index))
}

#[test]
fn reverse_discovery_uses_only_the_same_link_and_mdns_port() {
    let ip = "fe80::123".parse::<Ipv6Addr>().unwrap();
    let peer = SocketAddrV6::new(ip, 61405, 3, 4);
    assert_eq!(direct_question(peer, 4, None), Some(SocketAddrV6::new(ip, PORT, 0, 4)));
    assert_eq!(direct_question(peer, 5, None), None);
    assert_eq!(direct_question(peer, 4, Some(ip)), None);
    for bad in [GROUP, Ipv6Addr::LOCALHOST, Ipv6Addr::UNSPECIFIED, "2001:db8::1".parse().unwrap()] {
        assert_eq!(direct_question(SocketAddrV6::new(bad, 443, 0, 4), 4, None), None);
    }
}

impl Browser {
    pub fn new(service_type: &str, index: u32, own: Option<Ipv6Addr>) -> std::io::Result<Self> {
        let own = own.or_else(|| crate::netif::link_local_address(index));
        Ok(Browser {
            instances: Instances::new(service_type),
            index,
            own,
            sock: open_socket_on(index, own)?,
            eph_sock: open_ephemeral_socket_on(index, own).ok(),
            forwarded: response_bus().subscribe(),
            last_asked: None,
            query_step: 0,
            pacing: QueryPacing::default(),
            link: LinkRetry::default(),
            buf: vec![0; MAX_PACKET],
            eph_buf: vec![0; MAX_PACKET],
            heard: 0,
        })
    }

    /// The local address rotated on this interface: filter the new one out and
    /// forget the old one.
    pub fn set_own(&mut self, own: Ipv6Addr, old: Option<Ipv6Addr>) {
        self.own = Some(own);
        self.reset_pacing();
        self.instances.drop_address(own);
        if let Some(o) = old {
            self.instances.drop_address(o);
        }
        #[cfg(windows)]
        if old != Some(own) {
            match open_socket_on(self.index, Some(own)) {
                Ok(fresh) => {
                    self.sock = fresh;
                    self.link.works(self.index);
                }
                Err(e) => {
                    self.link.failure(&e, self.index, false);
                }
            }
            self.eph_sock = open_ephemeral_socket_on(self.index, Some(own)).ok();
        }
    }

    pub(crate) async fn ask_recent_sender(&self, peer: SocketAddrV6) {
        let Some(to) = direct_question(peer, self.index, self.own) else { return };
        let packet = query_qu(&[(crate::receiver::SERVICE_TYPE.to_owned(), TYPE_PTR)]);
        let socket = self.eph_sock.as_ref().unwrap_or(&self.sock);
        // This optional question must not fault the multicast socket or
        // stall the normal browse loop on a missing neighbour.
        let _ = tokio::time::timeout(MIN_REPLY_GAP, socket.send_to(&packet, to)).await;
    }

    pub(crate) fn reset_pacing(&mut self) {
        self.query_step = 0;
        self.last_asked = None;
        self.pacing = QueryPacing::default();
    }

    pub fn own(&self) -> Option<Ipv6Addr> {
        self.own
    }

    /// Ask if it is time to, then wait up to a query period for one packet.
    /// The interface stopped working and has not answered since: what was
    /// heard before is stale.
    pub fn link_faulted(&self) -> bool {
        self.link.faulted()
    }

    pub async fn poll(&mut self) {
        self.poll_during_transfer(false).await;
    }

    pub(crate) async fn poll_during_transfer(&mut self, bulk: bool) {
        let was_paused = self.link.paused();
        if let Some(wait) = self.link.retry_socket(&mut self.sock, self.index, self.own, QUERY_PERIOD) {
            tokio::time::sleep(wait).await;
            return;
        }
        if was_paused {
            self.reset_pacing();
            let live_own = crate::netif::link_local_address(self.index).or(self.own);
            self.eph_sock = open_ephemeral_socket_on(self.index, live_own).ok();
        }
        if self.pacing.wait(self.last_asked.map(|t| t.elapsed()), bulk).is_zero() {
            let now = Instant::now();
            self.last_asked = Some(now);
            let qs = self.instances.questions_at(now, self.query_step as usize);
            let mode = self.pacing.mode(self.query_step, self.eph_sock.is_some());
            self.pacing.sent();
            self.query_step = self.query_step.wrapping_add(1);
            let (packet, use_eph) = match mode {
                QueryMode::Qu5353 => (query_qu(&qs), false),
                QueryMode::QuEphemeral => (query_qu(&qs), true),
                QueryMode::Qm5353 => (query(&qs), false),
            };
            log::debug!("mdns: send query step={} mode={:?} qs={} use_eph={} len={}", self.query_step, mode, qs.len(), use_eph, packet.len());
            // A failure on the optional port must not fault the shared
            // browser and evict all the devices it can still reach on 5353.
            let mut sent = false;
            if let Some(eph) = self.eph_sock.as_ref().filter(|_| use_eph) {
                match eph.send_to(&packet, group(self.index)).await {
                    Ok(_) => sent = true,
                    Err(e) => {
                        log::warn!("mdns: optional query socket unavailable: {e}; using 5353");
                        self.eph_sock = None;
                    }
                }
            }
            if !sent {
                match self.sock.send_to(&packet, group(self.index)).await {
                    Ok(_) => self.link.works(self.index),
                    Err(e) => {
                        if self.link.failure(&e, self.index, false) {
                            return;
                        }
                        log::warn!("mdns: query failed: {e}");
                    }
                }
            }
        }
        let wait = self.pacing.wait(self.last_asked.map(|t| t.elapsed()), bulk).min(QUERY_PERIOD);
        enum RecvEvent {
            Timeout,
            Sock(std::io::Result<(usize, SocketAddr)>),
            Eph(std::io::Result<(usize, SocketAddr)>),
            Forwarded(Result<ForwardedResponse, broadcast::error::RecvError>),
        }
        let event = {
            let sock = &self.sock;
            let buf = &mut self.buf;
            let eph_sock = self.eph_sock.as_ref();
            let eph_buf = &mut self.eph_buf;
            let forwarded = &mut self.forwarded;
            tokio::select! {
                _ = tokio::time::sleep(wait) => RecvEvent::Timeout,
                res = sock.recv_from(buf) => RecvEvent::Sock(res),
                res = async {
                    match eph_sock {
                        Some(s) => s.recv_from(eph_buf).await,
                        None => std::future::pending().await,
                    }
                } => RecvEvent::Eph(res),
                res = forwarded.recv() => RecvEvent::Forwarded(res),
            }
        };
        match event {
            RecvEvent::Timeout => {}
            RecvEvent::Sock(Err(e)) => {
                if !self.link.failure(&e, self.index, false) {
                    log::warn!("mdns: receive failed: {e}");
                    tokio::time::sleep(MIN_REPLY_GAP).await;
                }
            }
            RecvEvent::Sock(Ok((n, SocketAddr::V6(src)))) => {
                self.link.works(self.index);
                if src.scope_id() == self.index && Some(*src.ip()) != self.own {
                    let any = self.instances.feed(&self.buf[..n], *src.ip());
                    self.pacing.note(any, false);
                    self.heard += any as u64;
                    log::debug!("mdns: rx {n}B from {} scope {} -> relevant={any}", src.ip(), src.scope_id());
                } else {
                    log::debug!("mdns: ignored {n}B from {} scope {} (index {} own {:?})", src.ip(), src.scope_id(), self.index, self.own);
                }
            }
            RecvEvent::Sock(Ok(_)) => {}
            RecvEvent::Eph(Err(e)) => {
                log::warn!("mdns: optional response socket unavailable: {e}; using 5353");
                self.eph_sock = None;
            }
            RecvEvent::Eph(Ok((n, SocketAddr::V6(src)))) => {
                self.link.works(self.index);
                if src.scope_id() == self.index && Some(*src.ip()) != self.own {
                    let any = self.instances.feed(&self.eph_buf[..n], *src.ip());
                    self.pacing.note(any, true);
                    self.heard += any as u64;
                    log::debug!("mdns: eph rx {n}B from {} scope {} -> relevant={any}", src.ip(), src.scope_id());
                } else {
                    log::debug!("mdns: eph ignored {n}B from {} scope {} (index {})", src.ip(), src.scope_id(), self.index);
                }
            }
            RecvEvent::Eph(Ok(_)) => {}
            RecvEvent::Forwarded(Ok((fwd_index, src_ip, packet))) => {
                if fwd_index == self.index && Some(src_ip) != self.own {
                    self.link.works(self.index);
                    let any = self.instances.feed(&packet, src_ip);
                    self.pacing.note(any, false);
                    self.heard += any as u64;
                    log::debug!("mdns: forwarded rx {}B from {} -> relevant={any}", packet.len(), src_ip);
                }
            }
            RecvEvent::Forwarded(Err(broadcast::error::RecvError::Lagged(_)))
            | RecvEvent::Forwarded(Err(broadcast::error::RecvError::Closed)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pacing_retains_all_fallbacks_and_recovers_after_silence() {
        let mut p = QueryPacing::default();
        for _ in 0..24 { p.sent(); }
        assert_eq!(p.wait(None, false), Duration::ZERO);
        assert_eq!(p.wait(Some(Duration::ZERO), false), Duration::from_secs(2));
        p.note(true, true);
        assert_eq!(p.wait(Some(Duration::ZERO), false), QUERY_PERIOD);
        p.note(true, true);
        assert_eq!(p.mode(2, true), QueryMode::QuEphemeral);
        assert_eq!(p.mode(2, false), QueryMode::Qu5353);
        assert_eq!(p.mode(0, true), QueryMode::Qu5353);
        assert_eq!(p.mode(3, true), QueryMode::Qm5353);
    }

    #[test]
    fn drop_address_forgets_own_old_address() {
        let me: Ipv6Addr = "fe80::1".parse().unwrap();
        let other: Ipv6Addr = "fe80::2".parse().unwrap();
        let svc = |inst: &str, host: &str, a| Service::new("_airdrop._tcp.local", inst, host, a, 8770, "flags=1").response(true);
        let mut i = Instances::new("_airdrop._tcp.local");
        i.feed(&svc("aaa", "aaa.local", me), me);
        i.feed(&svc("bbb", "bbb.local", other), other);
        assert_eq!(i.devices(Duration::from_secs(60)).len(), 2);
        i.drop_address(me);
        let left = i.devices(Duration::from_secs(60));
        assert_eq!(left.len(), 1);
        assert!(left.contains_key(&other));
    }

    #[tokio::test]
    async fn initial_join_recovers_and_shutdown_cancels_backoff() {
        let (tx, mut stop) = tokio::sync::watch::channel(false);
        let mut tries = 0;
        let result = open_when_ready(&mut stop, || {
            tries += 1;
            if tries == 1 { Err(std::io::Error::from_raw_os_error(10049)) } else { Ok(42) }
        }).await;
        assert_eq!(result, Some(42));
        assert_eq!(tries, 2);
        let cancelled = open_when_ready::<()>(&mut stop, || {
            tx.send(true).unwrap();
            Err(std::io::Error::from_raw_os_error(10049))
        }).await;
        assert!(cancelled.is_none());
    }

    #[test]
    fn link_backoff() {
        let down = std::io::Error::from_raw_os_error(10065);
        let other = std::io::Error::from_raw_os_error(10054);
        let mut l = LinkRetry::default();
        assert!(!l.failure(&other, 1, false));
        assert!(!l.faulted());
        for want in [1, 2, 4, 8, 8] {
            assert!(l.failure(&down, 1, false));
            assert_eq!(l.delay, Some(Duration::from_secs(want)));
        }
        assert!(l.faulted() && l.paused());
        l.works(1);
        assert!(!l.faulted() && !l.paused());
    }
    #[test]
    fn camera_fallback_names_round_trip_and_resolve_conflicts() {
        let ty = "_airdrop._tcp.local";
        let a: Ipv6Addr = "fe80::10".parse().unwrap();
        let b: Ipv6Addr = "fe80::11".parse().unwrap();
        for display in ["haoPC".to_owned(), "A.B".into(), "长📷".repeat(32)] {
            let mut local = Service::new(ty, &display, "001122334455.local", a, 8771, "flags=1019");
            let other = Service::new(ty, &display, "556677889900.local", b, 8772, "flags=1019");
            let label = local.instance_name.strip_suffix(&format!(".{ty}")).unwrap();
            assert!(!label.contains('.') && label.len() <= 63);
            if display == "haoPC" { assert_eq!(label, "haoPC"); }
            if display == "A.B" { assert_eq!(label, "A-B"); }
            let own = local.response(true);
            assert!(!local.disambiguate(&own));
            assert!(!local.disambiguate(&other.response(false)));
            assert!(local.disambiguate(&other.response(true)));
            assert!(!local.disambiguate(&other.response(true)));
            assert!(local.instance_name.contains("-001122334455."));
            let key = local.names()[1].clone();
            let q = query(&[(local.instance_name.clone(), TYPE_SRV)]);
            assert!(questions(&q).0.contains(&(key.clone(), TYPE_SRV)));
            let wire = local.response(true);
            assert!(response_records(&wire).iter().any(|(n, _, _, v)|
                n == &key && matches!(v, Value::Srv(_, 8771))));
            let mut cache = Instances::new(ty);
            cache.feed(&other.response(true), b);
            cache.feed(&wire, a);
            let devices = cache.devices(Duration::from_secs(20));
            assert_eq!(devices.get(&a), Some(&8771));
            assert_eq!(devices.get(&b), Some(&8772));
        }
    }

    #[test]
    fn service_round_trip() {
        let a: Ipv6Addr = "fe80::1234".parse().unwrap();
        let s = Service::new("_airdrop._tcp.local", "abcdef123456", "abcdef123456.local", a, 8771, "flags=1019");
        let mut inst = Instances::new("_airdrop._tcp.local");
        assert!(inst.feed(&s.response(true), "fe80::9".parse().unwrap()));
        let d = inst.devices(Duration::from_secs(20));
        assert_eq!(d.get(&a), Some(&8771));
        let q = query(&inst.questions());
        let (qs, qu) = questions(&q);
        assert!(!qu && qs.contains(&("_airdrop._tcp.local".to_string(), TYPE_PTR)));
    }

    #[test]
    fn bulk_queries_are_paced_without_delaying_initial_or_resumed_discovery() {
        assert_eq!(next_query(None, true), Duration::ZERO);
        assert_eq!(next_query(Some(QUERY_PERIOD), false), Duration::ZERO);
        assert_eq!(next_query(Some(QUERY_PERIOD), true), Duration::from_millis(1500));
        assert_eq!(next_query(Some(Duration::from_secs(2)), true), Duration::ZERO);
    }

    #[test]
    fn qu_query_sets_unicast_bit_and_rotates_modes() {
        let q = query_qu(&[("_airdrop._tcp.local".to_string(), TYPE_PTR)]);
        assert!(!is_response(&q));
        let (qs, qu) = questions(&q);
        assert!(qu);
        assert!(qs.contains(&("_airdrop._tcp.local".to_string(), TYPE_PTR)));

        assert_eq!(query_mode_for_step(0, true), QueryMode::Qu5353);
        assert_eq!(query_mode_for_step(1, true), QueryMode::QuEphemeral);
        assert_eq!(query_mode_for_step(2, true), QueryMode::Qu5353);
        assert_eq!(query_mode_for_step(3, true), QueryMode::Qm5353);
        assert_eq!(query_mode_for_step(1, false), QueryMode::Qu5353);
    }

    #[test]
    fn response_bus_forwards_unicast_response_and_legacy_qdcount_parses() {
        let peer: Ipv6Addr = "fe80::200:5eff:fe00:5301".parse().unwrap();
        let svc = Service::new("_airdrop._tcp.local", "abcdef123456", "peer.local", peer, 8770, "flags=1019");
        let resp = svc.response(true);
        assert!(is_response(&resp));

        // Build an RFC 6762 §6.7 legacy unicast response containing qdcount=1.
        let mut legacy = Vec::new();
        legacy.extend_from_slice(&[0, 0]);
        legacy.extend_from_slice(&RESPONSE_FLAGS.to_be_bytes());
        legacy.extend_from_slice(&1u16.to_be_bytes()); // qdcount = 1
        legacy.extend_from_slice(&resp[6..12]); // an/ns/ar counts
        encode_name("_airdrop._tcp.local", &mut legacy);
        legacy.extend_from_slice(&TYPE_PTR.to_be_bytes());
        legacy.extend_from_slice(&(CLASS_IN | QU_BIT).to_be_bytes());
        legacy.extend_from_slice(&resp[12..]);

        let mut rx = response_bus().subscribe();
        forward_response(42, peer, &legacy);
        let (idx, src, pkt) = rx.try_recv().expect("forwarded response");
        assert_eq!(idx, 42);
        assert_eq!(src, peer);
        let mut inst = Instances::new("_airdrop._tcp.local");
        assert!(inst.feed(&pkt, src));
        assert_eq!(inst.devices(Duration::from_secs(20)).get(&peer), Some(&8770));
    }

    #[test]
    fn scoped_bind_address_avoids_wildcard_on_windows() {
        let ll: Ipv6Addr = "fe80::7a:1cff:fe4e:7dcf".parse().unwrap();
        let bound = bind_socket_addr(9, Some(ll), PORT).unwrap();
        #[cfg(windows)]
        {
            assert_eq!(bound, SocketAddr::V6(SocketAddrV6::new(ll, PORT, 0, 9)));
            let err = bind_socket_addr(u32::MAX, None, PORT).unwrap_err();
            assert_eq!(err.raw_os_error(), Some(10049));
            assert!(link_error(&err));
            let eph = bind_socket_addr(9, Some(ll), 0).unwrap();
            assert_eq!(eph, SocketAddr::V6(SocketAddrV6::new(ll, 0, 0, 9)));
        }
        #[cfg(not(windows))]
        {
            assert_eq!(bound, SocketAddr::from((Ipv6Addr::UNSPECIFIED, PORT)));
        }
    }
}
