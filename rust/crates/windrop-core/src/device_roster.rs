// SPDX-License-Identifier: GPL-2.0-only
//! Peer/request attachment and address normalization (`app/client/DeviceRoster.cs`).

use serde::{Deserialize, Serialize};
use std::net::IpAddr;

/// Incoming transfer prompt attached to a device row (or placeholder).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferRequest {
    pub id: String,
    pub sender: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub peer_id: Option<String>,
    #[serde(default)]
    pub peer_address: Option<String>,
}

/// A discovered peer or placeholder row in the radar/list/grid roster.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerDevice {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub model: String,
    pub protocol: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub for_ask: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub busy: bool,
    #[serde(default)]
    pub unsupported: bool,
    #[serde(default)]
    pub ask: Option<TransferRequest>,
}

impl PeerDevice {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        protocol: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            model: String::new(),
            protocol: protocol.into(),
            address: String::new(),
            for_ask: false,
            state: String::new(),
            busy: false,
            unsupported: false,
            ask: None,
        }
    }
}

/// Puts a transfer request on the roster row of the device that sent it.
pub struct DeviceRoster;

impl DeviceRoster {
    /// Returns the canonical protocol identifier for a request id.
    pub fn protocol_of(id: &str) -> &'static str {
        if id.starts_with("mta:") {
            "mta2"
        } else if id.starts_with("mtav1:") || id.starts_with("mv1r:") {
            "mtav1"
        } else if id.starts_with("lsr:") {
            "localsend"
        } else if id.starts_with("qr:") {
            "quickshare"
        } else if id.starts_with("hr:") {
            "huawei"
        } else if id.starts_with("mx:") || id.starts_with("xlyra:") {
            "xiaomi"
        } else {
            "airdrop"
        }
    }

    /// Attaches `request` to its sender's row, or creates a `for_ask` placeholder row.
    /// Any existing attachment for the same `request.id` is detached first.
    pub fn attach(devices: &mut Vec<PeerDevice>, request: TransferRequest) {
        Self::attach_with_protocol(devices, Self::protocol_of(&request.id), request);
    }

    /// Same as [`Self::attach`], allowing an explicit protocol override (e.g. third-party plugin protocol).
    pub fn attach_with_protocol(
        devices: &mut Vec<PeerDevice>,
        protocol: &str,
        request: TransferRequest,
    ) {
        let mut i = 0;
        while i < devices.len() {
            if devices[i]
                .ask
                .as_ref()
                .map_or(false, |a| a.id == request.id)
            {
                devices[i].ask = None;
                if devices[i].for_ask {
                    devices.remove(i);
                    continue;
                }
            }
            i += 1;
        }

        if let Some(idx) = Self::find_index(devices, protocol, &request) {
            devices[idx].ask = Some(request);
            return;
        }

        let placeholder = PeerDevice {
            id: format!("ask:{}", request.id),
            name: request.sender.clone(),
            model: request.model.clone(),
            protocol: protocol.to_string(),
            address: request.peer_address.clone().unwrap_or_default(),
            for_ask: true,
            state: String::new(),
            busy: false,
            unsupported: false,
            ask: Some(request),
        };
        devices.push(placeholder);
    }

    /// When a discovered peer at `peer_idx` arrives, claims a matching placeholder request if unambiguous.
    /// Returns the index of `peer` (adjusted if an earlier placeholder was removed) when adopted.
    pub fn adopt(devices: &mut Vec<PeerDevice>, peer_idx: usize) -> Option<usize> {
        let peer = devices.get(peer_idx)?.clone();
        if peer.for_ask || peer.ask.is_some() {
            return None;
        }

        let mut claim_idx: Option<usize> = None;
        for (idx, d) in devices.iter().enumerate() {
            if idx == peer_idx || !d.for_ask {
                continue;
            }
            let Some(req) = d.ask.as_ref() else {
                continue;
            };
            if Self::same_protocol(&d.protocol, &peer.protocol) && Self::belongs(&peer, req) {
                if claim_idx.is_some() {
                    return None;
                }
                claim_idx = Some(idx);
            }
        }
        let placeholder_idx = claim_idx?;
        let request = devices[placeholder_idx].ask.clone()?;

        if request.peer_id.is_none() && request.peer_address.is_none() {
            let ambiguous = devices.iter().enumerate().any(|(idx, d)| {
                idx != peer_idx
                    && !d.for_ask
                    && Self::same_protocol(&d.protocol, &peer.protocol)
                    && d.name.eq_ignore_ascii_case(&peer.name)
            });
            if ambiguous {
                return None;
            }
        }

        devices[placeholder_idx].ask = None;
        devices[peer_idx].ask = Some(request);
        devices.remove(placeholder_idx);
        let new_peer_idx = if placeholder_idx < peer_idx {
            peer_idx - 1
        } else {
            peer_idx
        };
        Some(new_peer_idx)
    }

    /// True when `id` names this device for a peer event.
    pub fn same_peer(d: &PeerDevice, id: &str) -> bool {
        d.id == id
            || (d.protocol == "airdrop"
                && !id.is_empty()
                && (Self::same_address(&d.id, id) || Self::same_address(&d.address, id)))
    }

    pub fn same_protocol(a: &str, b: &str) -> bool {
        fn family(p: &str) -> &str {
            if p == "xiaomi-lyra" {
                "xiaomi"
            } else {
                p
            }
        }
        family(a) == family(b)
    }

    fn find_index(
        devices: &[PeerDevice],
        protocol: &str,
        request: &TransferRequest,
    ) -> Option<usize> {
        let known = |idx: usize, d: &PeerDevice| {
            let _ = idx;
            !d.for_ask && Self::same_protocol(&d.protocol, protocol) && d.ask.is_none()
        };

        if let Some(address) = request.peer_address.as_deref().filter(|s| !s.is_empty()) {
            return devices.iter().position(|d| {
                known(0, d)
                    && (Self::same_address(&d.address, address)
                        || (protocol == "airdrop" && Self::same_address(&d.id, address)))
            });
        }
        if let Some(peer) = request.peer_id.as_deref().filter(|s| !s.is_empty()) {
            return devices
                .iter()
                .position(|d| known(0, d) && Self::same_peer(d, peer));
        }
        let mut named = devices
            .iter()
            .enumerate()
            .filter(|(i, d)| known(*i, d) && d.name.eq_ignore_ascii_case(&request.sender))
            .map(|(i, _)| i);
        let first = named.next()?;
        if named.next().is_some() {
            return None;
        }
        Some(first)
    }

    fn belongs(peer: &PeerDevice, request: &TransferRequest) -> bool {
        if let Some(address) = request.peer_address.as_deref().filter(|s| !s.is_empty()) {
            return (!peer.address.is_empty() && Self::same_address(&peer.address, address))
                || (peer.protocol == "airdrop" && Self::same_address(&peer.id, address));
        }
        if let Some(id) = request.peer_id.as_deref().filter(|s| !s.is_empty()) {
            return Self::same_peer(peer, id);
        }
        peer.name.eq_ignore_ascii_case(&request.sender)
    }

    /// Compares addresses regardless of scope ID or IPv6 spelling.
    pub fn same_address(a: &str, b: &str) -> bool {
        if a.is_empty() || b.is_empty() {
            return false;
        }
        canonical_address(a) == canonical_address(b)
    }
}

fn canonical_address(address: &str) -> String {
    let text = address.split('%').next().unwrap_or("").trim();
    match text.parse::<IpAddr>() {
        Ok(ip) => ip.to_string(),
        Err(_) => text.to_ascii_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_address_normalizes_ipv6_scope_and_spelling() {
        assert!(DeviceRoster::same_address(
            "fe80::0001%12",
            "FE80:0:0:0:0:0:0:1%eth0"
        ));
        assert!(!DeviceRoster::same_address("", "192.168.1.2"));
    }

    #[test]
    fn attach_creates_placeholder_and_adopt_merges_unambiguous_peer() {
        let mut devices = vec![];
        let req = TransferRequest {
            id: "lsr:req1".into(),
            sender: "Pixel".into(),
            model: "Pixel 9".into(),
            peer_id: Some("ls:abc".into()),
            peer_address: None,
        };
        DeviceRoster::attach(&mut devices, req);
        assert_eq!(devices.len(), 1);
        assert!(devices[0].for_ask);

        devices.push(PeerDevice::new("ls:abc", "Pixel", "localsend"));
        let adopted = DeviceRoster::adopt(&mut devices, 1);
        assert_eq!(adopted, Some(0));
        assert_eq!(devices.len(), 1);
        assert!(!devices[0].for_ask);
        assert_eq!(devices[0].ask.as_ref().unwrap().id, "lsr:req1");
    }

    #[test]
    fn duplicate_name_without_identity_stays_on_placeholder() {
        let mut devices = vec![
            PeerDevice::new("air1", "iPhone", "airdrop"),
            PeerDevice::new("air2", "iPhone", "airdrop"),
        ];
        let req = TransferRequest {
            id: "ad1".into(),
            sender: "iPhone".into(),
            model: "".into(),
            peer_id: None,
            peer_address: None,
        };
        DeviceRoster::attach(&mut devices, req);
        assert_eq!(devices.len(), 3);
        assert!(devices[2].for_ask);
        assert!(DeviceRoster::adopt(&mut devices, 0).is_none());
    }
}
