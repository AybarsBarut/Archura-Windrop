// SPDX-License-Identifier: GPL-2.0-only
//! Xiaomi Share pairing payload & network hint (`app/Windrop.Core/Protocols/xiaomi/XiaomiShareEngine.cs`).

use crate::l10n::L;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::Ipv4Addr;

pub const PROTOCOL: &str = "xiaomi";
pub const FIRST_PORT: u16 = 38181;
pub const LAST_PORT: u16 = 38200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XiaomiPairingInfo {
    pub address: String,
    pub port: u16,
    pub mac: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XiaomiNetworkHint {
    pub address: String,
    pub ssid: String,
    pub network_key: String,
    pub mac: String,
}

/// View-model helper building Xiaomi Share QR pairing payloads.
#[derive(Debug, Clone)]
pub struct XiaomiSharePairing {
    name: String,
    pairing: Option<XiaomiPairingInfo>,
}

impl Default for XiaomiSharePairing {
    fn default() -> Self {
        Self::new()
    }
}

impl XiaomiSharePairing {
    pub fn new() -> Self {
        let name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".to_string());
        Self {
            name,
            pairing: None,
        }
    }

    pub fn is_request(id: &str) -> bool {
        id.starts_with("mx:")
    }

    pub fn is_peer(id: &str) -> bool {
        id.starts_with("mx:")
    }

    pub fn clear(&mut self) {
        self.pairing = None;
    }

    pub fn use_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
    }

    pub fn pairing(&self) -> Option<&XiaomiPairingInfo> {
        self.pairing.as_ref()
    }

    pub fn ready(&mut self, address: &str, port: u16) {
        let Ok(ip) = address.parse::<Ipv4Addr>() else {
            return;
        };
        if !is_private_or_loopback(ip) || !(FIRST_PORT..=LAST_PORT).contains(&port) {
            return;
        }
        let mac = mac_for_ipv4(ip).unwrap_or_else(|| "02:00:00:00:00:01".to_string());
        self.pairing = Some(XiaomiPairingInfo {
            address: address.to_string(),
            port,
            mac,
        });
    }

    pub fn pairing_payload(&self, ssid: &str, network_key: &str) -> Result<String, String> {
        let p = self
            .pairing
            .as_ref()
            .ok_or_else(|| L::t("mx.err.notReady"))?;
        Ok(Self::build_pairing_payload(
            &self.name,
            &p.address,
            p.port,
            &p.mac,
            ssid,
            network_key,
        ))
    }

    /// Encodes the exact Base64(JSON) Xiaomi Share pairing QR payload.
    pub fn build_pairing_payload(
        device_name: &str,
        address: &str,
        port: u16,
        mac: &str,
        ssid: &str,
        network_key: &str,
    ) -> String {
        let ap_json = serde_json::json!({
            "ss": ssid,
            "pd": network_key,
            "ip": address,
            "pt": port,
        })
        .to_string();
        let ap = B64.encode(ap_json.as_bytes());

        let bt_json = serde_json::json!({
            "ad": mac,
            "5g": 1,
            "p2": 1,
        })
        .to_string();
        let bt = B64.encode(bt_json.as_bytes());

        let id = hex::encode(Sha256::digest(device_name.as_bytes()))[..10].to_string();
        let outer = serde_json::json!({
            "ap": ap,
            "bt": bt,
            "ic": 1,
            "id": id,
            "nm": device_name,
            "rq": 0,
            "sa": 1,
            "vs": 34805,
        })
        .to_string();
        B64.encode(outer.as_bytes())
    }

    /// Reads the preferred private IPv4/MAC and connected Wi-Fi SSID (never reads the password).
    pub fn read_network_hint() -> XiaomiNetworkHint {
        let picked = pick_local_ipv4();
        let ssid = read_wifi_ssid();
        XiaomiNetworkHint {
            address: picked.as_ref().map(|x| x.0.clone()).unwrap_or_default(),
            ssid,
            network_key: String::new(),
            mac: picked.map(|x| x.1).unwrap_or_default(),
        }
    }
}

pub fn is_private_or_loopback(ip: Ipv4Addr) -> bool {
    if ip.is_loopback() {
        return true;
    }
    let b = ip.octets();
    b[0] == 10
        || (b[0] == 172 && (16..=31).contains(&b[1]))
        || (b[0] == 192 && b[1] == 168)
        || (b[0] == 100 && (64..=127).contains(&b[1]))
        || (b[0] == 169 && b[1] == 254)
}

fn read_wifi_ssid() -> String {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(out) = std::process::Command::new("netsh")
            .args(["wlan", "show", "interfaces"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        else {
            return String::new();
        };
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let clean = line.trim();
            let lower = clean.to_ascii_lowercase();
            if !lower.contains("ssid") || lower.contains("bssid") {
                continue;
            }
            if let Some((_, rhs)) = clean.split_once(':') {
                return rhs.trim().to_string();
            }
        }
        String::new()
    }
    #[cfg(not(windows))]
    {
        String::new()
    }
}

fn format_mac(bytes: &[u8]) -> String {
    if bytes.len() == 6 {
        format!(
            "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5]
        )
    } else {
        "02:00:00:00:00:01".to_string()
    }
}

fn is_virtual_adapter_text(name: &str, desc: &str) -> bool {
    if name.eq_ignore_ascii_case("windrop") {
        return false;
    }
    let text = format!("{name} {desc}").to_ascii_lowercase();
    [
        "vethernet",
        "hyper-v",
        "wsl",
        "virtualbox",
        "vmware",
        "zerotier",
        "openvpn",
        "wireguard",
        "tailscale",
        "tap-windows",
        "virtual",
    ]
    .iter()
    .any(|tok| text.contains(tok))
}

#[cfg(windows)]
fn enumerate_adapters() -> Vec<(String, String, u32, bool, Ipv4Addr, String)> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, NO_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let mut size: u32 = 32 * 1024;
    let mut buf = vec![0u8; size as usize];
    let flags = GAA_FLAG_INCLUDE_GATEWAYS;

    let status = unsafe {
        GetAdaptersAddresses(
            AF_INET as u32,
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
            &mut size,
        )
    };
    if status == ERROR_BUFFER_OVERFLOW {
        buf.resize(size as usize, 0);
        let st2 = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if st2 != NO_ERROR {
            return Vec::new();
        }
    } else if status != NO_ERROR {
        return Vec::new();
    }

    let mut result = Vec::new();
    let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !cur.is_null() {
        let a = unsafe { &*cur };
        if a.OperStatus == IfOperStatusUp {
            let name = pwstr_to_string(a.FriendlyName);
            let desc = pwstr_to_string(a.Description);
            let mac_len = (a.PhysicalAddressLength as usize).min(a.PhysicalAddress.len());
            let mac = format_mac(&a.PhysicalAddress[..mac_len]);

            let mut has_gw = false;
            let mut gw = a.FirstGatewayAddress;
            while !gw.is_null() {
                let g = unsafe { &*gw };
                if !g.Address.lpSockaddr.is_null() {
                    let sa = unsafe { &*(g.Address.lpSockaddr as *const SOCKADDR_IN) };
                    if sa.sin_family as u32 == AF_INET as u32 {
                        let ip = Ipv4Addr::from(u32::from_be(unsafe { sa.sin_addr.S_un.S_addr }));
                        if !ip.is_unspecified() {
                            has_gw = true;
                        }
                    }
                }
                gw = g.Next;
            }

            let mut ua = a.FirstUnicastAddress;
            while !ua.is_null() {
                let u = unsafe { &*ua };
                if !u.Address.lpSockaddr.is_null() {
                    let sa = unsafe { &*(u.Address.lpSockaddr as *const SOCKADDR_IN) };
                    if sa.sin_family as u32 == AF_INET as u32 {
                        let ip = Ipv4Addr::from(u32::from_be(unsafe { sa.sin_addr.S_un.S_addr }));
                        result.push((name.clone(), desc.clone(), a.IfType, has_gw, ip, mac.clone()));
                    }
                }
                ua = u.Next;
            }
        }
        cur = a.Next;
    }
    result
}

#[cfg(windows)]
fn pwstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

fn mac_for_ipv4(ip: Ipv4Addr) -> Option<String> {
    #[cfg(windows)]
    {
        enumerate_adapters()
            .into_iter()
            .find(|(_, _, _, _, addr, _)| *addr == ip)
            .map(|(_, _, _, _, _, mac)| mac)
    }
    #[cfg(not(windows))]
    {
        let _ = ip;
        None
    }
}

fn pick_local_ipv4() -> Option<(String, String)> {
    #[cfg(windows)]
    {
        // IF_TYPE_ETHERNET_CSMACD = 6, IF_TYPE_IEEE80211 = 71
        let mut candidates: Vec<(u8, String, String)> = Vec::new();
        for (name, desc, if_type, has_gw, ip, mac) in enumerate_adapters() {
            if !has_gw || is_virtual_adapter_text(&name, &desc) || !is_private_or_loopback(ip) {
                continue;
            }
            if !(name == "windrop" || if_type == 6 || if_type == 71) {
                continue;
            }
            let rank = if name == "windrop" {
                2
            } else if if_type == 6 {
                0
            } else {
                1
            };
            candidates.push((rank, ip.to_string(), mac));
        }
        candidates.sort_by_key(|c| c.0);
        candidates.into_iter().next().map(|(_, ip, mac)| (ip, mac))
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_pairing_payload_matches_csharp_schema() {
        let encoded = XiaomiSharePairing::build_pairing_payload(
            "MyPC",
            "192.168.1.50",
            38181,
            "aa:bb:cc:dd:ee:ff",
            "HomeWiFi",
            "secret123",
        );
        let outer_bytes = B64.decode(encoded.as_bytes()).unwrap();
        let outer: serde_json::Value = serde_json::from_slice(&outer_bytes).unwrap();
        assert_eq!(outer["nm"], "MyPC");
        assert_eq!(outer["ic"], 1);
        assert_eq!(outer["vs"], 34805);
        assert_eq!(outer["id"].as_str().unwrap().len(), 10);

        let ap_bytes = B64.decode(outer["ap"].as_str().unwrap()).unwrap();
        let ap: serde_json::Value = serde_json::from_slice(&ap_bytes).unwrap();
        assert_eq!(ap["ss"], "HomeWiFi");
        assert_eq!(ap["pd"], "secret123");
        assert_eq!(ap["ip"], "192.168.1.50");
        assert_eq!(ap["pt"], 38181);

        let bt_bytes = B64.decode(outer["bt"].as_str().unwrap()).unwrap();
        let bt: serde_json::Value = serde_json::from_slice(&bt_bytes).unwrap();
        assert_eq!(bt["ad"], "aa:bb:cc:dd:ee:ff");
        assert_eq!(bt["5g"], 1);
        assert_eq!(bt["p2"], 1);
    }

    #[test]
    fn pairing_ready_validates_private_ip_and_port_range() {
        let mut eng = XiaomiSharePairing::new();
        eng.use_name("Workstation");
        assert!(eng.pairing_payload("S", "").is_err());

        // Public IP rejected
        eng.ready("8.8.8.8", 38181);
        assert!(eng.pairing().is_none());

        // Out-of-range port rejected
        eng.ready("192.168.1.10", 8080);
        assert!(eng.pairing().is_none());

        // Valid loopback/private IP + port accepted
        eng.ready("192.168.1.10", 38181);
        assert!(eng.pairing().is_some());
        assert!(eng.pairing_payload("Office", "").is_ok());
    }
}
