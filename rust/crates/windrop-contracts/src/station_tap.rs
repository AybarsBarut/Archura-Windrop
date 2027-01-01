// SPDX-License-Identifier: GPL-2.0-only
//! Locates and validates windrop's dedicated TAP-Windows station adapter (`tap0901`).
//! Shared between `windrop-service` and `windrop-flclash-link`.

use std::net::{IpAddr, Ipv4Addr};
use uuid::Uuid;

/// Canonical friendly names checked in priority order (kept in sync with `installer/setup-tap.ps1`).
pub const STATION_TAP_NAMES: &[&str] = &["windrop", "windrop-tap", "windrop-tap-backup"];

/// Summary of an active network adapter discovered via Win32 IP Helper API.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StationTapAdapter {
    pub guid: Uuid,
    pub friendly_name: String,
    pub adapter_name: String,
    pub ipv4_addresses: Vec<Ipv4Addr>,
    pub ipv4_gateways: Vec<Ipv4Addr>,
    pub is_up: bool,
}

impl StationTapAdapter {
    pub fn has_routable_ipv4_gateway(&self) -> bool {
        self.is_up
            && self.ipv4_addresses.iter().copied().any(is_routable_ipv4)
            && self.ipv4_gateways.iter().copied().any(is_routable_ipv4)
    }
}

/// True when `addr` is a non-unspecified, non-loopback, non-link-local IPv4 address.
pub fn is_routable_ipv4(addr: Ipv4Addr) -> bool {
    let o = addr.octets();
    !(addr.is_unspecified() || addr.is_loopback() || (o[0] == 169 && o[1] == 254))
}

pub fn is_routable_ip(addr: IpAddr) -> bool {
    match addr {
        IpAddr::V4(v4) => is_routable_ipv4(v4),
        IpAddr::V6(_) => false,
    }
}

/// Enumerates Windows IPv4 adapters via `GetAdaptersAddresses`.
#[cfg(windows)]
pub fn list_adapters() -> Vec<StationTapAdapter> {
    use std::ffi::{CStr, OsString};
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    let mut size: u32 = 32 * 1024;
    let mut buf: Vec<u8> = vec![0u8; size as usize];

    let rc = unsafe {
        let r = GetAdaptersAddresses(
            AF_INET as u32,
            GAA_FLAG_INCLUDE_GATEWAYS,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
            &mut size,
        );
        if r == ERROR_BUFFER_OVERFLOW {
            buf.resize(size as usize, 0);
            GetAdaptersAddresses(
                AF_INET as u32,
                GAA_FLAG_INCLUDE_GATEWAYS,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        } else {
            r
        }
    };
    if rc != ERROR_SUCCESS {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !cur.is_null() {
        unsafe {
            let a = &*cur;
            let adapter_name = if a.AdapterName.is_null() {
                String::new()
            } else {
                CStr::from_ptr(a.AdapterName as *const i8)
                    .to_string_lossy()
                    .into_owned()
            };
            let friendly_name = if a.FriendlyName.is_null() {
                String::new()
            } else {
                let mut len = 0usize;
                while *a.FriendlyName.add(len) != 0 {
                    len += 1;
                }
                OsString::from_wide(std::slice::from_raw_parts(a.FriendlyName, len))
                    .to_string_lossy()
                    .into_owned()
            };

            if let Ok(guid) = Uuid::parse_str(adapter_name.trim_matches(&['{', '}'][..])) {
                let mut ipv4_addresses = Vec::new();
                let mut ua = a.FirstUnicastAddress;
                while !ua.is_null() {
                    let sa = (*ua).Address.lpSockaddr;
                    if !sa.is_null() && (*sa).sa_family == AF_INET {
                        let sin = &*(sa as *const SOCKADDR_IN);
                        let octets = sin.sin_addr.S_un.S_addr.to_ne_bytes();
                        ipv4_addresses.push(Ipv4Addr::from(octets));
                    }
                    ua = (*ua).Next;
                }

                let mut ipv4_gateways = Vec::new();
                let mut gw = a.FirstGatewayAddress;
                while !gw.is_null() {
                    let sa = (*gw).Address.lpSockaddr;
                    if !sa.is_null() && (*sa).sa_family == AF_INET {
                        let sin = &*(sa as *const SOCKADDR_IN);
                        let octets = sin.sin_addr.S_un.S_addr.to_ne_bytes();
                        ipv4_gateways.push(Ipv4Addr::from(octets));
                    }
                    gw = (*gw).Next;
                }

                out.push(StationTapAdapter {
                    guid,
                    friendly_name,
                    adapter_name,
                    ipv4_addresses,
                    ipv4_gateways,
                    is_up: a.OperStatus == IfOperStatusUp,
                });
            }
            cur = a.Next;
        }
    }
    out
}

#[cfg(not(windows))]
pub fn list_adapters() -> Vec<StationTapAdapter> {
    Vec::new()
}

/// Finds the station TAP adapter by GUID when it is Up with a routable IPv4 address & gateway.
pub fn find_with_ipv4_gateway(id: Uuid) -> Option<StationTapAdapter> {
    list_adapters().into_iter().find(|nic| {
        nic.guid == id
            && STATION_TAP_NAMES
                .iter()
                .any(|n| n.eq_ignore_ascii_case(&nic.friendly_name))
            && nic.has_routable_ipv4_gateway()
    })
}

pub fn has_ipv4_gateway(id: Uuid) -> bool {
    find_with_ipv4_gateway(id).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routable_ipv4_filters_non_routable() {
        assert!(!is_routable_ipv4(Ipv4Addr::UNSPECIFIED));
        assert!(!is_routable_ipv4(Ipv4Addr::LOCALHOST));
        assert!(!is_routable_ipv4(Ipv4Addr::new(169, 254, 1, 10)));
        assert!(is_routable_ipv4(Ipv4Addr::new(192, 168, 1, 5)));
        assert!(is_routable_ipv4(Ipv4Addr::new(10, 0, 0, 1)));
    }

    #[test]
    fn adapter_gateway_check() {
        let nic = StationTapAdapter {
            guid: Uuid::new_v4(),
            friendly_name: "windrop".into(),
            adapter_name: "{test}".into(),
            ipv4_addresses: vec![Ipv4Addr::new(10, 1, 0, 5)],
            ipv4_gateways: vec![Ipv4Addr::new(10, 1, 0, 1)],
            is_up: true,
        };
        assert!(nic.has_routable_ipv4_gateway());
    }
}
