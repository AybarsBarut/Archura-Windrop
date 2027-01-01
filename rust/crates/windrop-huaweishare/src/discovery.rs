// SPDX-License-Identifier: GPL-3.0-only
//! CoAP datagrams on UDP 5684: who is around and on which port they listen.
use crate::wire::{bad, json, random};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{io, net::Ipv4Addr};

pub const PORT: u16 = 5684;
pub const MULTICAST: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 1);
/// DSoftBus capability bit 8: share.
const SHARE: u64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Net {
    pub address: Ipv4Addr,
    pub prefix: u8,
}
impl Net {
    fn mask(&self) -> u32 {
        u32::MAX
            .checked_shl(32 - u32::from(self.prefix))
            .unwrap_or(0)
    }
    /// Another private address on this LAN.
    pub fn admits(&self, ip: Ipv4Addr) -> bool {
        let same = (u32::from(ip) ^ u32::from(self.address)) & self.mask() == 0;
        same && ip != self.address && ip.is_private()
    }
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.address) | !self.mask())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub id: String,
    pub host: Ipv4Addr,
    pub port: u16,
    pub name: String,
    pub brand: &'static str,
    pub kind: &'static str,
}

pub struct Advert {
    pub peer: Peer,
    /// Message ID when the sender wants an acknowledgement.
    pub confirm: Option<[u8; 2]>,
}

fn extended(nibble: u8, data: &mut &[u8]) -> io::Result<usize> {
    let (count, base) = match nibble {
        0..=12 => return Ok(usize::from(nibble)),
        13 => (1, 13),
        14 => (2, 269),
        _ => return Err(bad("invalid CoAP option")),
    };
    let (raw, rest) = data
        .split_at_checked(count)
        .ok_or_else(|| bad("invalid CoAP option"))?;
    *data = rest;
    Ok(raw.iter().fold(0, |n, b| n << 8 | usize::from(*b)) + base)
}

/// Parses one complete datagram. The address in it must be the sender's own.
pub fn parse(data: &[u8], host: Ipv4Addr, net: &Net) -> io::Result<Advert> {
    if !net.admits(host) {
        return Err(bad("source=not-on-this-lan"));
    }
    let shape = || bad("not a CoAP discovery request");
    let (head, mut rest) = data.split_first_chunk::<4>().ok_or_else(shape)?;
    let (kind, token) = (head[0] >> 4 & 3, usize::from(head[0] & 15));
    if head[0] >> 6 != 1 || token > 8 || kind > 1 || head[1] != 2 || data.len() > 8192 {
        return Err(shape());
    }
    rest = rest.get(token..).ok_or_else(shape)?;
    let (mut number, mut options) = (0, Vec::new());
    while let Some((first, after)) = rest.split_first().filter(|(b, _)| **b != 255) {
        rest = after;
        number += extended(first >> 4, &mut rest)?;
        let size = extended(first & 15, &mut rest)?;
        let (value, after) = rest.split_at_checked(size).ok_or_else(shape)?;
        rest = after;
        if options.iter().any(|(n, _)| *n == number) {
            return Err(bad("repeated CoAP option"));
        }
        options.push((number, value));
    }
    let option = |n: usize| options.iter().find(|o| o.0 == n).map(|o| o.1);
    let hosts = [net.address, host, net.broadcast(), MULTICAST].map(|ip| ip.to_string());
    let path = option(11) == Some(b"device_discover");
    let known = options.iter().all(|(n, _)| matches!(n, 3 | 11 | 12));
    let to_us = option(3).is_none_or(|v| hosts.iter().any(|h| h.as_bytes() == v));
    if !path || !known || !to_us || option(12).is_some_and(|v| v != b"2") || rest.len() < 2 {
        return Err(bad(format!(
            "resource path={path} known={known} host={to_us}"
        )));
    }
    let payload = rest[1..].strip_suffix(b"\0").unwrap_or(&rest[1..]);
    let value: Value = serde_json::from_slice(payload)?;
    let peer = peer(&value, host).ok_or_else(|| bad(describe(&value, host)))?;
    let confirm = (kind == 0).then_some([head[2], head[3]]);
    Ok(Advert { peer, confirm })
}

fn peer(value: &Value, host: Ipv4Addr) -> Option<Peer> {
    if value["wlanIp"].as_str()? != host.to_string() || value["bType"] != 5 {
        return None;
    }
    let kind = match value["type"].as_u64() {
        Some(12) => "computer",
        Some(14) => "phone",
        Some(17) => "tablet",
        _ => "",
    };
    // An idle HarmonyOS phone answers without the share bit and still receives.
    let capabilities = value["capabilityBitmap"].as_array()?;
    let first = capabilities.first()?.as_u64()?;
    let shares = first & SHARE != 0 || matches!(kind, "phone" | "tablet");
    if !shares || !matches!(value["mode"].as_u64()?, 0 | 1 | 2 | 10) {
        return None;
    }
    let service = value["serviceData"].as_str()?;
    let mut ports = service.split(',').filter_map(|s| s.strip_prefix("port:"));
    let port = ports.next()?.parse().ok().filter(|p| *p != 0)?;
    let identity = value["deviceId"].as_str()?;
    let name = value["devicename"].as_str().unwrap_or("Huawei");
    let sane = (1..=512).contains(&identity.len())
        && (1..=100).contains(&name.chars().count())
        && !name.chars().any(char::is_control);
    if ports.next().is_some() || !sane {
        return None;
    }
    // Apple's compatibility record, also sent by other computers; only a label.
    let extension = value["extendServiceData"].as_str().unwrap_or_default();
    let apple = kind == "computer" && extension.split(',').any(|s| s == "osType:2");
    let digest = Sha256::digest(format!("{host}\0{identity}"));
    Some(Peer {
        id: format!("huawei:{}", hex::encode(digest)),
        host,
        port,
        name: name.into(),
        brand: if apple { "Apple" } else { "Huawei" },
        kind,
    })
}

/// Why a record was refused: field names and numbers, never addresses or names.
fn describe(value: &Value, host: Ipv4Addr) -> String {
    let same = value["wlanIp"] == host.to_string();
    let keys = value.as_object().into_iter().flatten().map(|(key, _)| key);
    let safe =
        |k: &&String| k.len() <= 32 && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let keys: Vec<_> = keys.filter(safe).take(40).map(String::as_str).collect();
    let number = |key: &str| value[key].as_i64().map_or("?".into(), |n| n.to_string());
    format!(
        "record bType={} type={} mode={} own-address={same} keys={}",
        number("bType"),
        number("type"),
        number("mode"),
        keys.join(",")
    )
}

/// This PC's record. Phones do not list a mode 1 searcher, so answers always
/// use mode 10.
pub fn advertise(address: Ipv4Addr, port: u16, udid: &str, name: &str, looking: bool) -> Vec<u8> {
    let mut value = json!({
        "deviceId": json!({"UDID": udid}).to_string(),
        "devicename": name.chars().take(60).collect::<String>(),
        "type": 12, "hicomversion": "", "mode": if looking { 1 } else { 10 }, "deviceHash": "",
        "serviceData": format!("port:{port},"),
        "extendServiceData": "osType:2,nbVer:9,rssi:-58,abl:8",
        "wlanIp": address.to_string(), "capabilityBitmap": [SHARE], "bType": 5,
        "seqNo": rand::random::<u16>(),
    });
    if looking {
        value["coapUri"] = format!("coap://{address}:{PORT}/device_discover").into();
    }
    let mut out = vec![0x42, 0x02];
    out.extend(random::<4>());
    out.extend(b"\xbd\x02device_discover\x11\x32\xff");
    out.extend(json(&value));
    out
}

pub fn acknowledge(id: [u8; 2]) -> [u8; 4] {
    [0x60, 0, id[0], id[1]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_are_bound_to_their_sender() {
        let net = Net {
            address: Ipv4Addr::new(192, 168, 50, 10),
            prefix: 24,
        };
        let phone = Ipv4Addr::new(192, 168, 50, 20);
        let mut data = advertise(phone, 38790, "0123456789AB", "我的 PC", true);
        let found = parse(&data, phone, &net).unwrap();
        assert_eq!(
            (found.peer.port, found.peer.name.as_str()),
            (38790, "我的 PC")
        );
        assert_eq!(
            (found.peer.brand, found.confirm),
            ("Apple", Some([data[2], data[3]]))
        );
        data.push(0);
        assert!(
            parse(&data, phone, &net).is_ok(),
            "SoftBus ends it with a NUL"
        );
        assert!(parse(&data, Ipv4Addr::new(192, 168, 50, 21), &net).is_err());
        assert!(parse(&data, Ipv4Addr::new(192, 168, 51, 20), &net).is_err());
        assert!(parse(&data[..40], phone, &net).is_err());
        assert_eq!(net.broadcast(), Ipv4Addr::new(192, 168, 50, 255));
    }
}
