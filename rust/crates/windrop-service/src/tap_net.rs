// SPDX-License-Identifier: GPL-2.0-only
use crate::storage::reg;
use std::{mem::size_of, net::Ipv4Addr, ptr::null_mut};
use uuid::Uuid;
use windows_sys::Win32::{NetworkManagement::IpHelper::*, Networking::WinSock::*};
// Use the SDK's repr(C) definitions, including its flexible array alignment.
type SockaddrInet = SOCKADDR_INET;
type MibUnicastIpAddressRow = MIB_UNICASTIPADDRESS_ROW;
type MibIpForwardRow2 = MIB_IPFORWARD_ROW2;
pub const fn abi_valid() -> bool {
    size_of::<SockaddrInet>() == 28
        && size_of::<MibUnicastIpAddressRow>() == 80
        && size_of::<MibIpForwardRow2>() == 104
}
const _: () = assert!(abi_valid());
fn is_ipv6_link_local(bytes: [u8; 16]) -> bool {
    bytes[0] == 0xfe && bytes[1] & 0xc0 == 0x80
}
pub fn is_ipv4_apipa(ip: Ipv4Addr) -> bool {
    ip.is_link_local()
}
pub fn usable(ip: Ipv4Addr) -> bool {
    !ip.is_loopback() && !ip.is_unspecified() && !is_ipv4_apipa(ip)
}
#[derive(Default, Clone)]
pub struct Adapter {
    pub id: Uuid,
    pub index: u32,
    pub name: String,
    pub desc: String,
    pub kind: u32,
    pub dhcp: bool,
    pub up: bool,
    pub addresses: Vec<(Ipv4Addr, u8)>,
    pub gateways: Vec<Ipv4Addr>,
    pub mac: String,
    pub radio_id: String,
}
impl Adapter {
    pub fn pair(&self) -> Option<(Ipv4Addr, Ipv4Addr)> {
        if !self.up {
            return None;
        }
        Some((
            self.addresses.iter().find(|a| usable(a.0))?.0,
            *self.gateways.iter().find(|a| usable(**a))?,
        ))
    }
}
pub unsafe fn string(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut n = 0;
    while *p.add(n) != 0 {
        n += 1
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}
unsafe fn ip(a: SOCKET_ADDRESS) -> Option<Ipv4Addr> {
    let s = a.lpSockaddr.as_ref()?;
    if s.sa_family != AF_INET {
        return None;
    }
    Some(Ipv4Addr::new(
        s.sa_data[2] as u8,
        s.sa_data[3] as u8,
        s.sa_data[4] as u8,
        s.sa_data[5] as u8,
    ))
}
pub fn adapters() -> Vec<Adapter> {
    unsafe {
        let mut len = 16384;
        let mut result = vec![];
        for _ in 0..3 {
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            let mut p = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
            match GetAdaptersAddresses(0, GAA_FLAG_INCLUDE_GATEWAYS, null_mut(), p, &mut len) {
                111 => continue,
                0 => {}
                _ => break,
            }
            while let Some(a) = p.as_ref() {
                p = a.Next;
                if a.OperStatus == 6 || a.AdapterName.is_null() {
                    continue;
                }
                let Ok(id) = std::ffi::CStr::from_ptr(a.AdapterName.cast())
                    .to_string_lossy()
                    .parse()
                else {
                    continue;
                };
                let mut x = Adapter {
                    id,
                    index: a.Anonymous1.Anonymous.IfIndex,
                    name: string(a.FriendlyName),
                    desc: string(a.Description),
                    kind: a.IfType,
                    dhcp: a.Anonymous2.Flags & 4 != 0,
                    up: a.OperStatus == 1,
                    ..Default::default()
                };
                if x.index == 0 {
                    x.index = a.Ipv6IfIndex
                }
                if a.PhysicalAddressLength == 6 {
                    x.mac = a.PhysicalAddress[..6]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(":")
                }
                let mut u = a.FirstUnicastAddress;
                while let Some(v) = u.as_ref() {
                    if v.DadState == 4 {
                        if let Some(i) = ip(v.Address) {
                            x.addresses.push((i, v.OnLinkPrefixLength))
                        }
                    }
                    u = v.Next
                }
                let mut g = a.FirstGatewayAddress;
                while let Some(v) = g.as_ref() {
                    if let Some(i) = ip(v.Address) {
                        if !i.is_unspecified() {
                            x.gateways.push(i)
                        }
                    }
                    g = v.Next
                }
                result.push(x)
            }
            break;
        }
        result
    }
}
const NAMES: [&str; 3] = ["windrop", "windrop-tap", "windrop-tap-backup"];
pub fn station_tap_is_known_name(n: &str) -> bool {
    NAMES.iter().any(|s| s.eq_ignore_ascii_case(n))
}
pub fn is_awdl_adapter(name: &str, desc: &str, up: bool) -> bool {
    up && (name.eq_ignore_ascii_case("awdl0")
        || name
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("awdl0"))
        || desc.to_ascii_lowercase().contains("winawdl"))
}
pub fn awdl_adapter_name() -> Option<String> {
    let all = adapters();
    all.iter()
        .find(|a| a.up && a.name.eq_ignore_ascii_case("awdl0"))
        .or_else(|| all.iter().find(|a| is_awdl_adapter(&a.name, &a.desc, a.up)))
        .map(|a| a.name.clone())
}
pub fn station_tap_find(id: Option<Uuid>) -> Option<Adapter> {
    let mut all = adapters();
    all.sort_by_key(|a| NAMES.iter().position(|n| n.eq_ignore_ascii_case(&a.name)));
    all.into_iter().find_map(|mut a|{
if !station_tap_is_known_name(&a.name)||id.is_some_and(|v|v!=a.id){return None}
let device=reg(&format!(r"SYSTEM\CurrentControlSet\Control\Network\{{4D36E972-E325-11CE-BFC1-08002BE10318}}\{}\Connection",a.id.braced()),"PnpInstanceID")?;
let driver=reg(&format!(r"SYSTEM\CurrentControlSet\Enum\{device}"),"Driver")?;
let key=format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver}");
a.radio_id=reg(&key,"NetCfgInstanceId")?;
(reg(&key,"ComponentId")?.eq_ignore_ascii_case("tap0901")&&a.radio_id.parse()==Ok(a.id)).then_some(a)})
}
/// Why `station_tap_find` found nothing, for the log: adapters under our names, and TAP
/// adapters under any other name.
pub fn station_tap_missing() -> String {
    let all = adapters();
    let named = all.iter().filter(|a| station_tap_is_known_name(&a.name)).count();
    let other = all
        .iter()
        .filter(|a| !station_tap_is_known_name(&a.name) && a.desc.starts_with("TAP-Windows"))
        .count();
    format!("{} adapters listed, {named} with a windrop name, {other} TAP adapters with another name", all.len())
}
pub fn station_tap_has_ipv4_gateway(id: Uuid) -> bool {
    station_tap_find(Some(id)).and_then(|a| a.pair()).is_some()
}
pub fn release_tap_net(id: Uuid) -> Result<(), String> {
    let Some(a) = station_tap_find(Some(id)) else {
        return Ok(());
    };
    if a.index == 0 {
        return Ok(());
    }
    unsafe {
        let mut routes = null_mut();
        if GetIpForwardTable2(0, &mut routes) == 0 && !routes.is_null() {
            for row in
                std::slice::from_raw_parts((*routes).Table.as_ptr(), (*routes).NumEntries as usize)
            {
                if row.InterfaceIndex == a.index
                    && row.DestinationPrefix.PrefixLength == 0
                    && matches!(row.DestinationPrefix.Prefix.si_family, AF_INET | AF_INET6)
                {
                    DeleteIpForwardEntry2(row);
                }
            }
            FreeMibTable(routes.cast());
        }
        for family in [0, AF_INET] {
            let mut t = null_mut();
            let err = GetUnicastIpAddressTable(family, &mut t);
            if err != 0 || t.is_null() {
                return Err(format!("address table: {err}"));
            }
            let mut left = vec![];
            for r in std::slice::from_raw_parts((*t).Table.as_ptr(), (*t).NumEntries as usize) {
                if r.InterfaceIndex != a.index {
                    continue;
                }
                let addr = &r.Address;
                if family == 0 {
                    if addr.si_family == AF_INET
                        || addr.si_family == AF_INET6
                            && !is_ipv6_link_local(addr.Ipv6.sin6_addr.u.Byte)
                    {
                        DeleteUnicastIpAddressEntry(r);
                    }
                } else if addr.si_family == AF_INET {
                    let ip = Ipv4Addr::from(addr.Ipv4.sin_addr.S_un.S_addr.to_ne_bytes());
                    if !is_ipv4_apipa(ip) {
                        left.push(ip)
                    }
                }
            }
            FreeMibTable(t.cast());
            if !left.is_empty() {
                return Err(format!("TAP still has IPv4: {left:?}"));
            }
        }
    }
    Ok(())
}
#[cfg_attr(test, test)]
pub fn selftest() {
    assert!(abi_valid());
    for (b, expected) in [(0x80, true), (0xbf, true), (0xc0, false)] {
        let mut ip = [0; 16];
        ip[..2].copy_from_slice(&[0xfe, b]);
        assert_eq!(is_ipv6_link_local(ip), expected)
    }
    assert!(is_ipv4_apipa(Ipv4Addr::new(169, 254, 0, 1)));
    assert!(station_tap_is_known_name("Windrop-TAP"));
    assert!(!station_tap_is_known_name("other-tap"));
    assert!(is_awdl_adapter("awdl0", "winawdl Tunnel", true));
    assert!(is_awdl_adapter("awdl0 2", "Wintun Userspace Tunnel", true));
    assert!(is_awdl_adapter("Ethernet", "winawdl Tunnel", true));
    assert!(!is_awdl_adapter("awdl0", "winawdl Tunnel", false));
    assert!(!is_awdl_adapter("windrop", "TAP-Windows Adapter V9", true));
}
