// SPDX-License-Identifier: GPL-2.0-only
//! The PC's own IPv4 networks: who may connect, which address to dial from, and
//! which Bluetooth transfer a new LAN connection continues.
use crate::{
    nearby::{ClientIntroduction, ServiceAddress, UpgradePathInfo, WifiLanSocket, WIFI_LAN},
    session::Stream,
};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddrV4},
    sync::Mutex,
    time::Duration,
};
use tokio::{net::TcpSocket, sync::mpsc, time::timeout};

/// A LAN connection that introduced itself as the next channel of a Bluetooth transfer.
pub type Upgraded = (Stream, ClientIntroduction);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Net {
    pub address: Ipv4Addr,
    pub prefix: u8,
}

impl Net {
    fn mask(self) -> u32 {
        u32::MAX
            .checked_shl(32 - u32::from(self.prefix))
            .unwrap_or(0)
    }
    fn contains(self, ip: Ipv4Addr) -> bool {
        u32::from(self.address) & self.mask() == u32::from(ip) & self.mask()
    }
    /// A host address of this network, not its network or broadcast address.
    fn admits(self, ip: Ipv4Addr) -> bool {
        let host = u32::from(ip) & !self.mask();
        self.contains(ip) && (self.prefix > 30 || host != 0 && host != !self.mask())
    }
}

/// Parses `192.168.1.20/24,10.0.0.5/16`; a bare address takes `prefix`.
pub fn parse_nets(text: &str, prefix: u8) -> Vec<Net> {
    let mut nets: Vec<Net> = Vec::new();
    for part in text.split(',').map(str::trim) {
        let (address, bits) = part.split_once('/').unwrap_or((part, ""));
        let Ok(address) = address.parse::<Ipv4Addr>() else {
            continue;
        };
        let bits = if bits.is_empty() {
            Ok(prefix)
        } else {
            bits.parse()
        };
        let Some(prefix) = bits.ok().filter(|p| (1..=32).contains(p)) else {
            continue;
        };
        let unusable = address.is_loopback()
            || address.is_unspecified()
            || address.is_multicast()
            || address.is_link_local();
        if !unusable && !nets.iter().any(|n| n.address == address) {
            nets.push(Net { address, prefix });
        }
    }
    nets
}

#[derive(Default)]
pub struct Lan {
    nets: Vec<Net>,
    bound: Mutex<Vec<SocketAddrV4>>,
    waiting: Mutex<HashMap<String, mpsc::Sender<Upgraded>>>,
    /// Only for tests: both ends of a transfer on 127.0.0.1.
    loopback: bool,
}

impl Lan {
    pub fn new(nets: Vec<Net>) -> Self {
        Self {
            nets,
            ..Self::default()
        }
    }

    pub fn loopback() -> Self {
        Self {
            nets: vec![Net {
                address: Ipv4Addr::LOCALHOST,
                prefix: 8,
            }],
            loopback: true,
            ..Self::default()
        }
    }

    pub fn nets(&self) -> &[Net] {
        &self.nets
    }

    /// One address per network: two on the same one would announce the PC twice.
    pub fn advertised(&self) -> Vec<Net> {
        let mut seen = HashSet::new();
        self.nets
            .iter()
            .filter(|n| seen.insert((u32::from(n.address) & n.mask(), n.prefix)))
            .copied()
            .collect()
    }

    pub fn set_bound(&self, bound: Vec<SocketAddrV4>) {
        *self.bound.lock().unwrap() = bound;
    }

    pub fn permitted(&self, ip: Ipv4Addr) -> bool {
        if self.loopback {
            return true;
        }
        self.nets.iter().any(|n| n.admits(ip)) && !local_addresses().contains(&ip)
    }

    pub fn source_for(&self, ip: Ipv4Addr) -> Option<Ipv4Addr> {
        let nets = &self.nets;
        let net = nets.iter().find(|n| n.contains(ip)).or(nets.first())?;
        Some(net.address)
    }

    /// Dials from the address on the peer's own network first, so a VPN's route
    /// does not take the connection.
    pub async fn connect(&self, to: SocketAddrV4, limit: Duration) -> std::io::Result<Stream> {
        let mut last = std::io::Error::from(std::io::ErrorKind::HostUnreachable);
        for source in [self.source_for(*to.ip()), None] {
            let socket = TcpSocket::new_v4()?;
            if let Some(source) = source {
                if let Err(e) = socket.bind(SocketAddrV4::new(source, 0).into()) {
                    last = e;
                    continue;
                }
                let _ = windrop_transfer::netif::pin_unicast_if_v4(&socket, source);
            }
            match timeout(limit, socket.connect(to.into())).await {
                Ok(Ok(tcp)) => return Ok(Stream::lan(tcp)),
                Ok(Err(e)) => last = e,
                Err(_) => last = std::io::ErrorKind::TimedOut.into(),
            }
        }
        Err(last)
    }

    /// The path a phone connected over Bluetooth can move the transfer to.
    pub fn upgrade_path(&self) -> Option<UpgradePathInfo> {
        let bound = self.bound.lock().unwrap();
        let candidates: Vec<_> = bound
            .iter()
            .map(|a| ServiceAddress {
                ip_address: Some(a.ip().octets().to_vec()),
                port: Some(a.port().into()),
            })
            .collect();
        let first = candidates.first()?.clone();
        Some(UpgradePathInfo {
            medium: Some(WIFI_LAN),
            wifi_lan_socket: Some(WifiLanSocket {
                ip_address: first.ip_address,
                wifi_port: first.port,
                address_candidates: candidates,
            }),
            supports_disabling_encryption: Some(false),
            supports_client_introduction_ack: Some(true),
            upgrade_path_request: None,
        })
    }

    /// The usable addresses in a path offered by the phone.
    pub fn candidates(&self, path: &UpgradePathInfo) -> Vec<SocketAddrV4> {
        let Some(info) = &path.wifi_lan_socket else {
            return Vec::new();
        };
        let usable = |ip: &Option<Vec<u8>>, port: Option<i32>| {
            let octets: [u8; 4] = ip.as_deref()?.try_into().ok()?;
            let ip = Ipv4Addr::from(octets);
            let port = u16::try_from(port?).ok().filter(|p| *p != 0)?;
            let refused =
                ip.is_link_local() || ip.is_unspecified() || (ip.is_loopback() && !self.loopback);
            (!refused).then_some(SocketAddrV4::new(ip, port))
        };
        let mut out: Vec<_> = info
            .address_candidates
            .iter()
            .filter_map(|c| usable(&c.ip_address, c.port))
            .take(16)
            .collect();
        if out.is_empty() {
            out.extend(usable(&info.ip_address, info.wifi_port));
        }
        out
    }

    /// Routes the connection `peer` opens next to its running Bluetooth transfer.
    pub fn expect(&self, peer: &str) -> Expected<'_> {
        let (tx, rx) = mpsc::channel(2);
        self.waiting.lock().unwrap().insert(peer.into(), tx);
        Expected {
            lan: self,
            peer: peer.into(),
            rx,
        }
    }

    pub fn deliver(&self, stream: Stream, intro: ClientIntroduction) -> bool {
        let waiting = self.waiting.lock().unwrap();
        let ids = [&intro.endpoint_id, &intro.last_endpoint_id];
        let found = ids.into_iter().flatten().find_map(|id| waiting.get(id));
        found.is_some_and(|tx| tx.try_send((stream, intro.clone())).is_ok())
    }
}

/// Stops expecting the connection when dropped.
pub struct Expected<'a> {
    lan: &'a Lan,
    peer: String,
    pub rx: mpsc::Receiver<Upgraded>,
}
impl Drop for Expected<'_> {
    fn drop(&mut self) {
        self.lan.waiting.lock().unwrap().remove(&self.peer);
    }
}

fn local_addresses() -> HashSet<Ipv4Addr> {
    let found = if_addrs::get_if_addrs().unwrap_or_default();
    found
        .iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_hosts_of_the_pcs_own_networks_are_admitted() {
        let nets = parse_nets(
            "203.0.113.7/24, 198.51.100.9,127.0.0.1/8,bad,203.0.113.7/24,1.2.3.4/0",
            30,
        );
        assert_eq!(nets.len(), 2);
        assert_eq!(nets[1].prefix, 30);
        let lan = Lan::new(nets);
        let ok = |text: &str| lan.permitted(text.parse().unwrap());
        assert!(ok("203.0.113.8"));
        assert!(!ok("203.0.113.0") && !ok("203.0.113.255") && !ok("203.0.114.8"));
        assert!(ok("198.51.100.10") && !ok("198.51.100.11"));
        let source = lan.source_for("198.51.100.10".parse().unwrap()).unwrap();
        assert_eq!(source.to_string(), "198.51.100.9");
    }

    #[test]
    fn loopback_and_link_local_upgrade_addresses_are_refused() {
        let lan = Lan::new(parse_nets("203.0.113.7/24", 24));
        let at = |ip: [u8; 4], port| ServiceAddress {
            ip_address: Some(ip.to_vec()),
            port: Some(port),
        };
        let mut path = UpgradePathInfo {
            wifi_lan_socket: Some(WifiLanSocket {
                ip_address: Some(vec![203, 0, 113, 9]),
                wifi_port: Some(4000),
                address_candidates: vec![
                    at([127, 0, 0, 1], 1),
                    at([169, 254, 1, 1], 1),
                    at([203, 0, 113, 8], 70000),
                ],
            }),
            ..Default::default()
        };
        assert_eq!(lan.candidates(&path), ["203.0.113.9:4000".parse().unwrap()]);
        let info = path.wifi_lan_socket.as_mut().unwrap();
        info.address_candidates.push(at([203, 0, 113, 8], 5000));
        assert_eq!(lan.candidates(&path), ["203.0.113.8:5000".parse().unwrap()]);
        assert!(lan.upgrade_path().is_none(), "nothing is listening yet");
    }
}
