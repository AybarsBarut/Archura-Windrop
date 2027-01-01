// SPDX-License-Identifier: GPL-2.0-only
//! LAN IPv4 address selection and Clash TUN detection, mirroring
//! `app/Windrop.Core/Networking/LanAddress.cs` and
//! `app/Windrop.Core/Networking/ClashTun.cs`.

use std::net::Ipv4Addr;
use std::path::Path;

/// Overlay VPN adapter names/descriptions skipped unless the adapter is windrop's own TAP.
pub const OVERLAY_KEYWORDS: &[&str] = &[
    "ZeroTier",
    "Tailscale",
    "WireGuard",
    "Wintun",
    "OpenVPN",
    "TAP-Windows",
    "TAP-Win32",
    "Hamachi",
    "Radmin",
    "NordLynx",
    "AnyConnect",
    "Fortinet",
    "SoftEther",
    "Npcap",
    "Cloudflare WARP",
    "Meta TUN",
    "Clash",
    "sing-tun",
    "Mihomo",
];

/// Virtual switch adapters skipped when they carry no default gateway (internal / host-only).
pub const VIRTUAL_KEYWORDS: &[&str] = &["Hyper-V", "VMware", "VirtualBox", "WSL", "Default Switch"];

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn has_any_keyword(text: &str, words: &[&str]) -> bool {
    words
        .iter()
        .any(|w| contains_ascii_case_insensitive(text, w))
}

/// True when `ip` is an RFC 1918 private IPv4 address (`10/8`, `172.16/12`, `192.168/16`).
pub fn is_private_ipv4(ip: Ipv4Addr) -> bool {
    let b = ip.octets();
    b[0] == 10 || (b[0] == 172 && (16..=31).contains(&b[1])) || (b[0] == 192 && b[1] == 168)
}

/// Converts a CIDR prefix length (`0..=32`) into an IPv4 subnet mask.
pub fn prefix_to_mask(prefix: u8) -> Ipv4Addr {
    if prefix == 0 {
        Ipv4Addr::from(0u32)
    } else if prefix >= 32 {
        Ipv4Addr::from(u32::MAX)
    } else {
        Ipv4Addr::from(u32::MAX << (32 - prefix))
    }
}

/// Converts a contiguous IPv4 subnet mask into a CIDR prefix length (`0..=32`).
pub fn mask_to_prefix(mask: Ipv4Addr) -> u8 {
    u32::from(mask).leading_ones() as u8
}

/// True when `a` and `b` lie in the same IPv4 subnet under `mask`.
pub fn same_subnet(a: Ipv4Addr, mask: Ipv4Addr, b: Ipv4Addr) -> bool {
    let m = u32::from(mask);
    (u32::from(a) & m) == (u32::from(b) & m)
}

/// One IPv4 address candidate on a network adapter as the LAN ranking sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanCandidate {
    pub interface_name: String,
    pub description: String,
    pub ipv4: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub gateway: Option<Ipv4Addr>,
    /// Set from Windows IF_TYPE_IEEE80211, independent of the localized adapter name.
    pub is_wifi: bool,
}

impl LanCandidate {
    pub fn new(
        interface_name: impl Into<String>,
        description: impl Into<String>,
        ipv4: Ipv4Addr,
        mask: Ipv4Addr,
        gateway: Option<Ipv4Addr>,
    ) -> Self {
        Self {
            interface_name: interface_name.into(),
            description: description.into(),
            ipv4,
            mask,
            gateway,
            is_wifi: false,
        }
    }

    pub fn with_prefix(
        interface_name: impl Into<String>,
        description: impl Into<String>,
        ipv4: Ipv4Addr,
        prefix: u8,
        gateway: Option<Ipv4Addr>,
    ) -> Self {
        Self::new(
            interface_name,
            description,
            ipv4,
            prefix_to_mask(prefix),
            gateway,
        )
    }

    /// Parses `"<ipv4>/<prefix>"` (e.g. `"192.168.1.10/24"`) into a [`LanCandidate`].
    pub fn from_cidr(
        interface_name: impl Into<String>,
        description: impl Into<String>,
        cidr: &str,
        gateway: Option<Ipv4Addr>,
    ) -> Option<Self> {
        let (addr_str, prefix_str) = cidr.split_once('/')?;
        let ipv4: Ipv4Addr = addr_str.trim().parse().ok()?;
        let prefix: u8 = prefix_str.trim().parse().ok()?;
        if prefix > 32 {
            return None;
        }
        Some(Self::with_prefix(
            interface_name,
            description,
            ipv4,
            prefix,
            gateway,
        ))
    }

    pub fn prefix_len(&self) -> u8 {
        mask_to_prefix(self.mask)
    }

    pub fn has_gateway(&self) -> bool {
        self.gateway.is_some()
    }

    /// True when this candidate belongs to windrop's own TAP adapter.
    pub fn is_windrop_tap(&self) -> bool {
        self.interface_name == "windrop"
    }

    fn label(&self) -> String {
        format!("{} {}", self.description, self.interface_name)
    }

    pub fn is_overlay_vpn(&self) -> bool {
        has_any_keyword(&self.label(), OVERLAY_KEYWORDS)
    }

    pub fn is_virtual_adapter(&self) -> bool {
        has_any_keyword(&self.label(), VIRTUAL_KEYWORDS)
    }

    pub fn gateway_on_subnet(&self) -> bool {
        self.gateway
            .is_some_and(|gw| same_subnet(self.ipv4, self.mask, gw))
    }
}

/// A usable LAN IPv4 candidate paired with its computed priority rank (lower is better).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RankedLanCandidate {
    pub addr: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub rank: u8,
    pub interface_name: String,
}

impl RankedLanCandidate {
    pub fn prefix_len(&self) -> u8 {
        mask_to_prefix(self.mask)
    }
}

/// Ranks usable private IPv4 addresses, best first:
/// - Rank 0: default gateway is on the address's subnet (the real LAN)
/// - Rank 1: windrop's own TAP adapter (`interface_name == "windrop"`)
/// - Rank 2: another non-overlay adapter with an off-subnet gateway
/// - Rank 3: any other non-overlay, non-host-only-virtual private adapter
pub fn rank_lan_candidates(candidates: &[LanCandidate]) -> Vec<RankedLanCandidate> {
    let mut ranked = Vec::new();
    for c in candidates {
        let own = c.is_windrop_tap();
        let label = c.label();
        if !own && has_any_keyword(&label, OVERLAY_KEYWORDS) {
            continue;
        }
        let has_gw = c.gateway.is_some();
        if !own && !has_gw && has_any_keyword(&label, VIRTUAL_KEYWORDS) {
            continue;
        }
        if !is_private_ipv4(c.ipv4) {
            continue;
        }
        let gw_on_link = c.gateway.is_some_and(|gw| same_subnet(c.ipv4, c.mask, gw));
        let rank = if gw_on_link {
            0
        } else if own {
            1
        } else if has_gw {
            2
        } else {
            3
        };
        ranked.push(RankedLanCandidate {
            addr: c.ipv4,
            mask: c.mask,
            rank,
            interface_name: c.interface_name.clone(),
        });
    }
    ranked.sort_by_key(|c| c.rank);
    ranked
}

/// Picks the best LAN IPv4 address (and subnet mask) from `candidates`.
/// When `peer_ip` parses as an IPv4 address, the highest-ranked candidate on `peer_ip`'s
/// subnet wins; otherwise the highest-ranked candidate overall is returned.
pub fn select_lan_candidate(
    candidates: &[LanCandidate],
    peer_ip: Option<&str>,
) -> Option<RankedLanCandidate> {
    let ranked = rank_lan_candidates(candidates);
    if let Some(peer) = peer_ip.and_then(|s| s.trim().parse::<Ipv4Addr>().ok()) {
        if let Some(matched) = ranked.iter().find(|c| same_subnet(c.addr, c.mask, peer)) {
            return Some(matched.clone());
        }
    }
    ranked.into_iter().next()
}

/// Picks the best LAN IPv4 address from `candidates`, matching `LanAddress.Choose`.
pub fn select_lan_address(candidates: &[LanCandidate], peer_ip: Option<&str>) -> Option<Ipv4Addr> {
    select_lan_candidate(candidates, peer_ip).map(|c| c.addr)
}

/// Follow Wi-Fi across Windrop takeover and hand-back, never falling back to Ethernet.
pub fn select_wifi_candidate(candidates: &[LanCandidate]) -> Option<RankedLanCandidate> {
    let ranked = rank_lan_candidates(candidates);
    if let Some(station) = ranked.iter().find(|c| c.interface_name.eq_ignore_ascii_case("windrop")) {
        return Some(station.clone());
    }
    ranked.into_iter().find(|c| candidates.iter().any(|a|
        a.is_wifi && a.interface_name == c.interface_name && a.ipv4 == c.addr))
}

/// Picks the best LAN `(IPv4, prefix_len)` pair from `candidates`.
pub fn select_lan_address_with_prefix(
    candidates: &[LanCandidate],
    peer_ip: Option<&str>,
) -> Option<(Ipv4Addr, u8)> {
    select_lan_candidate(candidates, peer_ip).map(|c| (c.addr, c.prefix_len()))
}

/// Host LAN address enumeration and selection helpers (`LanAddress.cs`).
pub struct LanAddress;

/// Resolve the Xiaomi worker's interface policy against current DHCP addresses.
pub fn select_xiaomi_network(
    candidates: &[LanCandidate],
    interface: &str,
) -> Option<(Ipv4Addr, u8)> {
    let pinned = interface.trim();
    if pinned.is_empty() || pinned.eq_ignore_ascii_case("@wifi") {
        if let Some(wifi) = select_wifi_candidate(candidates) {
            return Some((wifi.addr, wifi.prefix_len()));
        }
        return if pinned.is_empty() {
            select_lan_address_with_prefix(candidates, None)
        } else {
            None
        };
    }
    rank_lan_candidates(candidates)
        .into_iter()
        .find(|c| c.interface_name.eq_ignore_ascii_case(pinned))
        .map(|c| (c.addr, c.prefix_len()))
}

impl LanAddress {
    /// Enumerates live, non-loopback, non-tunnel, non-PPP Windows adapters that are `Up`.
    #[cfg(windows)]
    pub fn live_candidates() -> Vec<LanCandidate> {
        Self::enumerate_ipv4(None)
    }

    /// Match the service's station TAP, never the unrelated default route.
    #[cfg(windows)]
    pub fn station(tap_id: Option<&str>) -> Option<LanCandidate> {
        Self::enumerate_ipv4(Some(tap_id)).into_iter().next()
    }

    #[cfg(windows)]
    fn enumerate_ipv4(station: Option<Option<&str>>) -> Vec<LanCandidate> {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, IP_ADAPTER_ADDRESSES_LH,
        };
        use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
        use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

        const IF_TYPE_PPP: u32 = 23;
        const IF_TYPE_IEEE80211: u32 = 71;
        const IF_TYPE_SOFTWARE_LOOPBACK: u32 = 24;
        const IF_TYPE_TUNNEL: u32 = 131;

        unsafe fn wide_to_string(ptr: *const u16) -> String {
            if ptr.is_null() {
                return String::new();
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            OsString::from_wide(std::slice::from_raw_parts(ptr, len))
                .to_string_lossy()
                .into_owned()
        }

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
                if a.OperStatus == IfOperStatusUp
                    && !matches!(
                        a.IfType,
                        IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL | IF_TYPE_PPP
                    )
                {
                    let interface_name = wide_to_string(a.FriendlyName);
                    if let Some(id) = station {
                        let matches = match id {
                            Some(id) if !a.AdapterName.is_null() && !id.is_empty() => {
                                let actual = std::ffi::CStr::from_ptr(a.AdapterName.cast())
                                    .to_string_lossy();
                                actual
                                    .trim_matches(['{', '}'])
                                    .eq_ignore_ascii_case(id.trim_matches(['{', '}']))
                            }
                            None => interface_name.eq_ignore_ascii_case("windrop"),
                            _ => false,
                        };
                        if !matches {
                            cur = a.Next;
                            continue;
                        }
                    }
                    let description = wide_to_string(a.Description);

                    let mut gateway = None;
                    let mut gw = a.FirstGatewayAddress;
                    while !gw.is_null() {
                        let sa = (*gw).Address.lpSockaddr;
                        if !sa.is_null() && (*sa).sa_family == AF_INET {
                            let sin = &*(sa as *const SOCKADDR_IN);
                            let ip = Ipv4Addr::from(sin.sin_addr.S_un.S_addr.to_ne_bytes());
                            if !ip.is_unspecified() {
                                gateway = Some(ip);
                                break;
                            }
                        }
                        gw = (*gw).Next;
                    }

                    let mut ua = a.FirstUnicastAddress;
                    while !ua.is_null() {
                        let sa = (*ua).Address.lpSockaddr;
                        if !sa.is_null() && (*sa).sa_family == AF_INET {
                            let sin = &*(sa as *const SOCKADDR_IN);
                            let ipv4 = Ipv4Addr::from(sin.sin_addr.S_un.S_addr.to_ne_bytes());
                            let prefix = (*ua).OnLinkPrefixLength;
                            let mut candidate = LanCandidate::with_prefix(
                                interface_name.clone(),
                                description.clone(),
                                ipv4,
                                prefix,
                                gateway,
                            );
                            candidate.is_wifi = a.IfType == IF_TYPE_IEEE80211;
                            out.push(candidate);
                        }
                        ua = (*ua).Next;
                    }
                }
                cur = a.Next;
            }
        }
        out
    }

    #[cfg(not(windows))]
    pub fn live_candidates() -> Vec<LanCandidate> {
        Vec::new()
    }

    /// Picks the live host's best LAN IPv4 address as a string.
    pub fn pick_ipv4(peer_hint: Option<&str>) -> Option<String> {
        select_lan_address(&Self::live_candidates(), peer_hint).map(|ip| ip.to_string())
    }

    /// Picks the live host's best LAN `(IPv4, prefix_len)` pair.
    pub fn pick_ipv4_with_prefix(peer_hint: Option<&str>) -> Option<(Ipv4Addr, u8)> {
        select_lan_address_with_prefix(&Self::live_candidates(), peer_hint)
    }
}

/// Detects Clash/mihomo TUN adapters and gates automatic Clash link activation (`ClashTun.cs`).
pub struct ClashTun;

impl ClashTun {
    pub const AUTO: &'static str = "auto";
    pub const OFF: &'static str = "off";
    pub const RUN_KEY: &'static str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    pub const RUN_NAME: &'static str = "windrop-clash-egress";
    pub const WATCHER_EXE: &'static str = "windrop-flclash-link.exe";

    /// True when the adapter is up and described by mihomo/Clash as `"Meta Tunnel"`
    /// (case-insensitive) or `"Meta Tunnel #<n>"`.
    pub fn is_tun(description: &str, is_up: bool) -> bool {
        if !is_up {
            return false;
        }
        const EXACT: &str = "Meta Tunnel";
        const PREFIX: &str = "Meta Tunnel #";
        description.eq_ignore_ascii_case(EXACT)
            || description
                .get(..PREFIX.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(PREFIX))
    }

    /// True while windrop may still turn the Clash module on automatically:
    /// the Clash module is currently off, and the user has not explicitly set `ClashLink` to `"off"`.
    pub fn may_turn_on(clash_module_enabled: bool, clash_link: &str) -> bool {
        !clash_module_enabled && clash_link != Self::OFF
    }

    /// Checks whether a live `"Meta Tunnel"` adapter is currently up on Windows.
    #[cfg(windows)]
    pub fn present() -> bool {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            GetAdaptersAddresses, IP_ADAPTER_ADDRESSES_LH,
        };
        use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
        use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

        let mut size: u32 = 32 * 1024;
        let mut buf: Vec<u8> = vec![0u8; size as usize];

        let rc = unsafe {
            let r = GetAdaptersAddresses(
                AF_UNSPEC as u32,
                0,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            );
            if r == ERROR_BUFFER_OVERFLOW {
                buf.resize(size as usize, 0);
                GetAdaptersAddresses(
                    AF_UNSPEC as u32,
                    0,
                    std::ptr::null_mut(),
                    buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                    &mut size,
                )
            } else {
                r
            }
        };
        if rc != ERROR_SUCCESS {
            return false;
        }

        let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !cur.is_null() {
            unsafe {
                let a = &*cur;
                if !a.Description.is_null() {
                    let mut len = 0usize;
                    while *a.Description.add(len) != 0 {
                        len += 1;
                    }
                    let desc = OsString::from_wide(std::slice::from_raw_parts(a.Description, len))
                        .to_string_lossy()
                        .into_owned();
                    if Self::is_tun(&desc, a.OperStatus == IfOperStatusUp) {
                        return true;
                    }
                }
                cur = a.Next;
            }
        }
        false
    }

    #[cfg(not(windows))]
    pub fn present() -> bool {
        false
    }

    /// Returns the expected path of `windrop-flclash-link.exe` inside `app_dir`.
    pub fn watcher_path(app_dir: &Path) -> std::path::PathBuf {
        app_dir.join(Self::WATCHER_EXE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(name: &str, desc: &str, gw: Option<&str>, cidr: &str) -> LanCandidate {
        LanCandidate::from_cidr(name, desc, cidr, gw.map(|s| s.parse().unwrap()))
            .expect("valid test CIDR")
    }

    fn choose(candidates: &[LanCandidate], peer: Option<&str>) -> Option<String> {
        select_lan_address(candidates, peer).map(|ip| ip.to_string())
    }

    #[test]
    fn hyperv_external_switch_beats_zerotier_and_excludes_wsl() {
        let hyperv = vec![
            cand(
                "ZeroTier One [abc]",
                "ZeroTier Virtual Port",
                Some("10.147.0.1"),
                "10.147.17.5/24",
            ),
            cand(
                "vEthernet (External)",
                "Hyper-V Virtual Ethernet Adapter",
                Some("192.168.1.1"),
                "192.168.1.10/24",
            ),
            cand(
                "vEthernet (WSL)",
                "Hyper-V Virtual Ethernet Adapter #2",
                None,
                "172.20.0.1/20",
            ),
        ];
        assert_eq!(choose(&hyperv, None).as_deref(), Some("192.168.1.10"));
        assert_eq!(
            choose(&hyperv, Some("172.20.3.4")).as_deref(),
            Some("192.168.1.10"),
            "host-only WSL switch is never offered"
        );
    }

    #[test]
    fn gateway_on_subnet_ranks_first() {
        let off_link = vec![
            cand(
                "Ethernet 3",
                "Some VPN adapter",
                Some("10.0.0.1"),
                "10.8.0.2/24",
            ),
            cand(
                "Wi-Fi",
                "Intel(R) Wi-Fi 6 AX201",
                Some("192.168.31.1"),
                "192.168.31.20/24",
            ),
        ];
        assert_eq!(choose(&off_link, None).as_deref(), Some("192.168.31.20"));
    }

    #[test]
    fn windrop_tap_adapter_is_kept_despite_tap_windows_description() {
        let own = vec![
            cand(
                "windrop",
                "TAP-Windows Adapter V9 #3",
                Some("192.168.0.1"),
                "192.168.0.50/24",
            ),
            cand(
                "Ethernet",
                "Realtek PCIe GbE Family Controller",
                None,
                "10.10.10.2/24",
            ),
        ];
        assert_eq!(choose(&own, None).as_deref(), Some("192.168.0.50"));

        // Even without an on-link gateway, windrop TAP ranks 1 (ahead of off-link gw rank 2 and plain rank 3).
        let own_no_gw = vec![
            cand(
                "Ethernet",
                "Realtek PCIe GbE Family Controller",
                Some("10.0.0.1"),
                "10.8.0.2/24",
            ),
            cand(
                "windrop",
                "TAP-Windows Adapter V9",
                None,
                "192.168.0.50/24",
            ),
        ];
        let ranked = rank_lan_candidates(&own_no_gw);
        assert_eq!(ranked[0].interface_name, "windrop");
        assert_eq!(ranked[0].rank, 1);
        assert_eq!(ranked[1].rank, 2);
    }

    #[test]
    fn peer_subnet_match_and_fallback_to_lan() {
        let hotspot = vec![
            cand(
                "Ethernet",
                "Realtek PCIe GbE Family Controller",
                Some("192.168.1.1"),
                "192.168.1.10/24",
            ),
            cand("Wi-Fi", "Intel(R) Wi-Fi 6 AX201", None, "10.42.0.7/24"),
        ];
        assert_eq!(
            choose(&hotspot, Some("10.42.0.1")).as_deref(),
            Some("10.42.0.7"),
            "address on the phone's subnet"
        );
        assert_eq!(
            choose(&hotspot, Some("8.8.8.8")).as_deref(),
            Some("192.168.1.10"),
            "unknown peer subnet falls back to the LAN"
        );
        assert_eq!(
            choose(&hotspot, Some("fe80::1")).as_deref(),
            Some("192.168.1.10"),
            "IPv6 peer hint falls back to the LAN"
        );
    }

    #[test]
    fn no_private_lan_returns_none() {
        let tailscale = vec![cand(
            "Tailscale",
            "Tailscale Tunnel",
            Some("100.100.100.100"),
            "100.64.0.3/10",
        )];
        assert_eq!(choose(&tailscale, None), None);

        let public_only = vec![cand(
            "Ethernet",
            "Realtek PCIe GbE",
            Some("198.51.100.1"),
            "198.51.100.20/24",
        )];
        assert_eq!(choose(&public_only, None), None);
    }

    #[test]
    fn overlay_and_virtual_heuristics_and_private_ranges() {
        assert!(is_private_ipv4(Ipv4Addr::new(10, 0, 0, 1)));
        assert!(is_private_ipv4(Ipv4Addr::new(172, 16, 0, 1)));
        assert!(is_private_ipv4(Ipv4Addr::new(172, 31, 255, 254)));
        assert!(!is_private_ipv4(Ipv4Addr::new(172, 15, 0, 1)));
        assert!(!is_private_ipv4(Ipv4Addr::new(172, 32, 0, 1)));
        assert!(is_private_ipv4(Ipv4Addr::new(192, 168, 0, 1)));
        assert!(!is_private_ipv4(Ipv4Addr::new(100, 64, 0, 1)));

        assert_eq!(prefix_to_mask(0), Ipv4Addr::new(0, 0, 0, 0));
        assert_eq!(prefix_to_mask(24), Ipv4Addr::new(255, 255, 255, 0));
        assert_eq!(prefix_to_mask(20), Ipv4Addr::new(255, 255, 240, 0));
        assert_eq!(prefix_to_mask(32), Ipv4Addr::new(255, 255, 255, 255));
        assert_eq!(mask_to_prefix(Ipv4Addr::new(255, 255, 240, 0)), 20);

        let wireguard = cand(
            "wg0",
            "WireGuard Tunnel",
            Some("10.200.0.1"),
            "10.200.0.2/24",
        );
        assert!(wireguard.is_overlay_vpn());
        assert_eq!(select_lan_address(&[wireguard], None), None);

        let vmware_host_only = cand(
            "VMware Network Adapter VMnet1",
            "VMware Virtual Ethernet Adapter",
            None,
            "192.168.137.1/24",
        );
        assert!(vmware_host_only.is_virtual_adapter());
        assert_eq!(select_lan_address(&[vmware_host_only], None), None);
    }

    #[test]
    fn select_with_prefix_preserves_cidr_prefix() {
        let list = vec![cand(
            "Wi-Fi",
            "Intel Wi-Fi",
            Some("172.16.0.1"),
            "172.16.5.9/20",
        )];
        assert_eq!(
            select_lan_address_with_prefix(&list, None),
            Some((Ipv4Addr::new(172, 16, 5, 9), 20))
        );
    }

    #[test]
    fn clash_tun_detection_and_auto_activation_gate() {
        assert!(ClashTun::is_tun("Meta Tunnel", true));
        assert!(ClashTun::is_tun("meta tunnel", true));
        assert!(ClashTun::is_tun("Meta Tunnel #2", true));
        assert!(ClashTun::is_tun("META TUNNEL #14", true));
        assert!(!ClashTun::is_tun("Meta Tunnel", false));
        assert!(!ClashTun::is_tun("Meta Tunnel #2", false));
        assert!(!ClashTun::is_tun("Meta Tunneling", true));
        assert!(!ClashTun::is_tun("Tailscale Tunnel", true));
        assert!(!ClashTun::is_tun("中文适配器", true));

        assert!(ClashTun::may_turn_on(false, ""));
        assert!(ClashTun::may_turn_on(false, ClashTun::AUTO));
        assert!(!ClashTun::may_turn_on(false, ClashTun::OFF));
        assert!(!ClashTun::may_turn_on(true, ""));
        assert!(!ClashTun::may_turn_on(true, ClashTun::AUTO));
        assert!(!ClashTun::may_turn_on(true, ClashTun::OFF));
    }
}
