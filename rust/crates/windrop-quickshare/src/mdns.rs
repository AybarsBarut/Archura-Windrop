// SPDX-License-Identifier: GPL-2.0-only
//! Quick Share on mDNS: `WifiLanServiceInfo` in the instance name and
//! `sharing::Advertisement` in the TXT record, as in google/nearby.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
    time::{Duration, Instant},
};

/// `_` + the first six bytes of SHA-256("NearbySharing").
pub const SERVICE_TYPE: &str = "_FC9F5ED42C8A._tcp.local.";
const SERVICE_HASH: [u8; 3] = [0xfc, 0x9f, 0x5e];
/// Version 1, strategy point-to-point.
const VERSION_AND_PCP: u8 = 1 << 5 | 3;

pub const PHONE: u8 = 1;
pub const TABLET: u8 = 2;
pub const LAPTOP: u8 = 3;

fn host_name() -> String {
    gethostname::gethostname().to_string_lossy().into_owned()
}

/// Derived from the host name, so a phone sees the same device after a restart.
pub fn stable_endpoint_id() -> String {
    const ALPHABET: &[u8; 36] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890";
    Sha256::digest(host_name())[..4]
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(*b) % 36]))
        .collect()
}

/// Header, 16 random bytes (salt and certificate key of signed-in devices), name.
pub fn endpoint_info(name: &str, kind: u8) -> Vec<u8> {
    let mut end = name.len().min(255);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = vec![0; 17];
    OsRng.fill_bytes(&mut out[1..]);
    out[0] = (kind & 7) << 1;
    out.push(end as u8);
    out.extend_from_slice(&name.as_bytes()[..end]);
    out
}

/// The device type and, unless the sender hides it, the name.
pub fn parse_endpoint_info(raw: &[u8]) -> Option<(u8, String)> {
    let head = *raw.first()?;
    let kind = head >> 1 & 7;
    if kind == 7 {
        return None;
    }
    let mut name = String::new();
    if head >> 4 & 1 == 0 {
        if let Some((len, rest)) = raw.get(17..).and_then(|r| r.split_first()) {
            let len = usize::from(*len).min(rest.len());
            name = String::from_utf8_lossy(&rest[..len]).into_owned();
        }
    }
    Some((kind, name))
}

fn instance_name(endpoint_id: &str) -> String {
    let mut raw = vec![VERSION_AND_PCP];
    raw.extend_from_slice(endpoint_id.as_bytes());
    raw.extend_from_slice(&SERVICE_HASH);
    // Empty UWB address and WebRTC state: Windows ignores devices without them.
    raw.extend_from_slice(&[0, 0]);
    URL_SAFE_NO_PAD.encode(raw)
}

fn parse_instance(name: &str) -> Option<[u8; 4]> {
    let raw = decode(name)?;
    (raw.len() >= 8 && raw[0] >> 5 == 1).then(|| raw[1..5].try_into().unwrap())
}

fn decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text.trim_end_matches('=')).ok()
}

/// The printable part of a name another device chose.
pub fn peer_name(raw: &str) -> String {
    let shown = raw.chars().take(90).filter(|c| {
        !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
    });
    shown.collect::<String>().trim().to_owned()
}

fn daemon(on: Ipv4Addr) -> mdns_sd::Result<ServiceDaemon> {
    let daemon = ServiceDaemon::new()?;
    daemon.disable_interface(IfKind::All)?;
    daemon.enable_interface(IpAddr::V4(on))?;
    Ok(daemon)
}

/// This PC's entry on one network.
pub struct Advert {
    daemon: ServiceDaemon,
    address: Ipv4Addr,
    port: u16,
    endpoint_id: String,
    name: String,
}

impl Advert {
    pub fn new(
        address: Ipv4Addr,
        port: u16,
        endpoint_id: &str,
        name: &str,
    ) -> mdns_sd::Result<Self> {
        Ok(Self {
            daemon: daemon(address)?,
            address,
            port,
            endpoint_id: endpoint_id.into(),
            name: name.into(),
        })
    }

    /// Multicasts the records. Doing so again refreshes what others have cached.
    pub fn announce(&self) -> mdns_sd::Result<()> {
        let txt = URL_SAFE_NO_PAD.encode(endpoint_info(&self.name, LAPTOP));
        let address = self.address.to_string();
        let mut info = ServiceInfo::new(
            SERVICE_TYPE,
            &instance_name(&self.endpoint_id),
            &format!("{}.local.", host_name()),
            address.as_str(),
            self.port,
            &[("n", txt.as_str()), ("IPv4", address.as_str())][..],
        )?;
        // Windows answers for the same host name; a probe would rename ours.
        info.set_requires_probe(false);
        self.daemon.register(info)
    }
}
impl Drop for Advert {
    fn drop(&mut self) {
        let name = format!("{}.{SERVICE_TYPE}", instance_name(&self.endpoint_id));
        if let Ok(done) = self.daemon.unregister(&name) {
            let _ = done.recv_timeout(Duration::from_millis(300));
        }
        let _ = self.daemon.shutdown();
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub endpoint_id: [u8; 4],
    pub name: String,
    pub kind: u8,
    pub address: Ipv4Addr,
    pub port: u16,
}

/// Looks around for `time` on one network. Every call starts with an empty
/// cache, so a device that left is not seen again. Blocks.
pub fn browse(on: Ipv4Addr, time: Duration) -> mdns_sd::Result<Vec<Device>> {
    let daemon = daemon(on)?;
    let events = daemon.browse(SERVICE_TYPE)?;
    let until = Instant::now() + time;
    let mut found = HashMap::new();
    while let Ok(event) = events.recv_deadline(until) {
        let ServiceEvent::ServiceResolved(info) = event else {
            continue;
        };
        let instance = info.get_fullname().split('.').next().unwrap_or_default();
        let txt = info.get_property_val_str("n").and_then(decode);
        let (Some(endpoint_id), Some((kind, name))) = (
            parse_instance(instance),
            txt.and_then(|raw| parse_endpoint_info(&raw)),
        ) else {
            continue;
        };
        let Some(address) = info.get_addresses_v4().into_iter().next() else {
            continue;
        };
        let device = Device {
            endpoint_id,
            name,
            kind,
            address,
            port: info.get_port(),
        };
        found.insert(endpoint_id, device);
    }
    let _ = daemon.shutdown();
    Ok(found.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_types_survive_the_records() {
        for name in ["", "书房的电脑", &"é".repeat(200)] {
            let info = endpoint_info(name, TABLET);
            let (kind, seen) = parse_endpoint_info(&info).unwrap();
            assert_eq!(kind, TABLET);
            assert!(name.starts_with(&seen) && (seen == name || seen.len() >= 254));
        }
        let mut hidden = endpoint_info("secret", PHONE);
        hidden[0] |= 1 << 4;
        assert_eq!(parse_endpoint_info(&hidden), Some((PHONE, String::new())));
        assert_eq!(parse_endpoint_info(&[]), None);
        assert_eq!(parse_endpoint_info(&[7 << 1]), None);
    }

    #[test]
    fn instance_name_is_what_android_and_windows_publish() {
        // quickshare-cli-py: mdns.build_service_instance_name(b"AB12")
        assert_eq!(instance_name("AB12"), "I0FCMTL8n14AAA");
        assert_eq!(parse_instance("I0FCMTL8n14AAA"), Some(*b"AB12"));
        assert_eq!(parse_instance("I0FC"), None);
        let id = stable_endpoint_id();
        assert!(id.len() == 4 && id == stable_endpoint_id());
    }

    #[test]
    fn shown_names_have_no_control_characters() {
        assert_eq!(peer_name(" a\u{202e}b\n\u{0}c "), "abc");
        assert_eq!(peer_name(&"x".repeat(500)).len(), 90);
    }
}
