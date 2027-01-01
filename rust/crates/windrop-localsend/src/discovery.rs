// SPDX-License-Identifier: GPL-2.0-only
//! Multicast presence and immutable snapshots of registered endpoints.
use crate::{http::Endpoint, Engine, DEFAULT_PORT, MULTICAST_GROUP, PEER_PREFIX, PROTOCOL_NAME};
use serde_json::{json, Value};
use socket2::{Domain, SockRef, Socket, Type};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};
use tokio::{
    net::UdpSocket,
    time::{interval, timeout},
};

pub fn announces(info: &Value) -> bool {
    info["announce"] == true || info["announcement"] == true
}
pub(crate) struct Peer {
    pub endpoint: Endpoint,
    pub name: String,
    pub model: String,
    pub id: String,
    pub seen: Instant,
}
fn label(v: &Value, default: &str) -> String {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default)
        .chars()
        .take(64)
        .collect()
}

#[cfg(windows)]
fn interfaces() -> Vec<Ipv4Addr> {
    use windrop_contracts::station_tap::{is_routable_ipv4, list_adapters};
    list_adapters()
        .into_iter()
        .filter(|a| a.is_up)
        .flat_map(|a| a.ipv4_addresses)
        .filter(|a| is_routable_ipv4(*a))
        .collect()
}
#[cfg(not(windows))]
fn interfaces() -> Vec<Ipv4Addr> {
    vec![Ipv4Addr::UNSPECIFIED]
}

impl Engine {
    pub fn remember(&self, info: &Value, from: IpAddr) -> Option<Endpoint> {
        self.register(info, from).map(|p| p.endpoint.clone())
    }
    pub(crate) fn register(&self, info: &Value, from: IpAddr) -> Option<Arc<Peer>> {
        let fp = info["fingerprint"].as_str()?;
        if fp.trim().is_empty()
            || fp.len() > 256
            || fp.eq_ignore_ascii_case(&self.identity.fingerprint)
        {
            return None;
        }
        let key = fp.to_ascii_lowercase();
        let mut table = self.peers.lock().unwrap_or_else(|e| e.into_inner());
        let old = table.get(&key);
        let https = if info["protocol"].is_null() {
            old.is_none_or(|p| p.endpoint.https)
        } else {
            !info["protocol"].as_str()?.eq_ignore_ascii_case("http")
        };
        if !https && old.is_some_and(|p| p.endpoint.https) {
            return None;
        }
        let port = info["port"]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .filter(|n| *n != 0)
            .unwrap_or_else(|| old.map_or(DEFAULT_PORT, |p| p.endpoint.addr.port()));
        let name = label(&info["alias"], "LocalSend");
        let kind = match info["deviceType"].as_str() {
            Some("mobile") => "Phone",
            Some("web") => "Browser",
            Some("headless" | "server") => "Server",
            _ => "Computer",
        };
        let model = format!("LocalSend · {}", label(&info["deviceModel"], kind));
        let id = old.map_or_else(|| format!("{PEER_PREFIX}{fp}"), |p| p.id.clone());
        let endpoint = Endpoint {
            https,
            addr: SocketAddr::new(from.to_canonical(), port),
            fingerprint: fp.into(),
        };
        if old.is_none_or(|p| p.model != model || p.name != name || p.endpoint.https != https) {
            self.emit(
                json!({"event":"peer","id":id,"name":name,"model":model,"protocol":PROTOCOL_NAME,"pinnedTls":https}),
            );
        }
        let peer = Arc::new(Peer {
            endpoint,
            name,
            model,
            id,
            seen: Instant::now(),
        });
        table.insert(key, peer.clone());
        Some(peer)
    }
    pub fn look(&self, on: bool) {
        if self.looking.swap(on, Ordering::Relaxed) != on && on {
            self.announce.notify_one()
        }
    }
    fn multicast(&self, socket: &UdpSocket, announce: bool) {
        let mut data = self.info(true);
        data["announce"] = json!(announce);
        let bytes = data.to_string();
        let udp = SockRef::from(socket);
        for ip in interfaces() {
            let _ = socket.join_multicast_v4(MULTICAST_GROUP, ip);
            if udp.set_multicast_if_v4(&ip).is_ok() {
                let _ = udp.send_to(
                    bytes.as_bytes(),
                    &SocketAddr::from((MULTICAST_GROUP, self.port)).into(),
                );
            }
        }
    }
    pub fn discover(self: &Arc<Self>) -> io::Result<()> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
        socket.set_reuse_address(true)?;
        socket.set_nonblocking(true)?;
        socket.set_multicast_loop_v4(false)?;
        socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, self.port)).into())?;
        let udp = Arc::new(UdpSocket::from_std(socket.into())?);
        let engine = self.clone();
        tokio::spawn(async move {
            let mut buf = [0; 8192];
            let mut tick = interval(Duration::from_secs(10));
            let mut replies = tokio::task::JoinSet::new();
            tick.tick().await;
            engine.multicast(&udp, true);
            loop {
                tokio::select! {
                    _ = engine.stop.cancelled() => break,
                    _ = engine.announce.notified() => engine.multicast(&udp, true),
                    _ = tick.tick() => {
                        if engine.looking.load(Ordering::Relaxed) {
                            engine.multicast(&udp, true)
                        }
                    }
                    Some(_) = replies.join_next() => {},
                    result = udp.recv_from(&mut buf) => {
                        let Ok((n, remote)) = result else { continue };
                        let Ok(info) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
                        let Some(peer) = engine.remember(&info, remote.ip()) else { continue };
                        if announces(&info) && replies.len() < 32 {
                            let engine = engine.clone();
                            let udp = udp.clone();
                            replies.spawn(async move {
                                let data = engine.info(true).to_string();
                                let post = peer.post(&engine.identity, "register", data.as_bytes());
                                if !matches!(timeout(Duration::from_secs(5), post).await, Ok(Ok((200..=299, _)))) {
                                    engine.multicast(&udp, false)
                                }
                            });
                        }
                    }
                }
            }
        });
        Ok(())
    }
}
