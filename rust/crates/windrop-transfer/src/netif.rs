// SPDX-License-Identifier: GPL-2.0-only
//! Windows IPv4 outbound interface pinning (`IP_UNICAST_IF`) so LAN transfers
//! stay on the physical NIC even when a VPN/Tailscale subnet route (`Metric 5`)
//! shadows the local on-link prefix (`Metric 281`).

use std::io;
use std::net::Ipv4Addr;

#[cfg(windows)]
use std::os::windows::io::AsRawSocket;

/// Resolves the Windows IPv4 interface index (`IfIndex`) that owns `local_ip`,
/// or returns `None` for loopback / unspecified addresses or non-Windows hosts.
#[cfg(windows)]
pub fn ipv4_interface_index(local_ip: Ipv4Addr) -> Option<u32> {
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
    use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

    if local_ip.is_unspecified() || local_ip.is_loopback() {
        return None;
    }

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut len: u32 = 16 * 1024;
    for _ in 0..3 {
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        let ptr = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        let rc = unsafe {
            GetAdaptersAddresses(AF_INET as u32, flags, std::ptr::null_mut(), ptr, &mut len)
        };
        if rc == ERROR_BUFFER_OVERFLOW {
            continue;
        }
        if rc != ERROR_SUCCESS {
            return None;
        }

        let mut owner = None;
        let mut cur = ptr as *const IP_ADAPTER_ADDRESSES_LH;
        while let Some(adapter) = unsafe { cur.as_ref() } {
            cur = adapter.Next;
            let if_index = unsafe { adapter.Anonymous1.Anonymous.IfIndex };
            if if_index == 0 {
                continue;
            }
            let mut ua = adapter.FirstUnicastAddress;
            while let Some(u) = unsafe { ua.as_ref() } {
                ua = u.Next;
                let sa = u.Address.lpSockaddr;
                if !sa.is_null() && unsafe { (*sa).sa_family } == AF_INET {
                    let sin = unsafe { &*(sa as *const SOCKADDR_IN) };
                    let addr = Ipv4Addr::from(unsafe { sin.sin_addr.S_un.S_addr.to_ne_bytes() });
                    if addr == local_ip && adapter.OperStatus == IfOperStatusUp {
                        // Two live adapters can have the same private address.
                        // Never pick the first just because it enumerated first.
                        if owner.is_some_and(|idx| idx != if_index) {
                            return None;
                        }
                        owner = Some(if_index);
                    }
                }
            }
        }
        return owner;
    }
    None
}

#[cfg(not(windows))]
pub fn ipv4_interface_index(_local_ip: Ipv4Addr) -> Option<u32> {
    None
}

/// Pins an IPv4 socket (`std::net::UdpSocket`, `tokio::net::UdpSocket`,
/// `tokio::net::TcpSocket`, etc.) to the interface owning `local_ip` via
/// `IP_UNICAST_IF` on Windows.
///
/// On Windows, `IP_UNICAST_IF` requires the 32-bit interface index in
/// **network byte order** (`if_index.to_be()`). Loopback, unspecified, or
/// unmapped addresses are left untouched (`Ok(false)`).
#[cfg(windows)]
pub fn pin_unicast_if_v4<S: AsRawSocket>(sock: &S, local_ip: Ipv4Addr) -> io::Result<bool> {
    use windows_sys::Win32::Networking::WinSock::{
        setsockopt, IPPROTO_IP, IP_UNICAST_IF, SOCKET,
    };

    let Some(if_index) = ipv4_interface_index(local_ip) else {
        return Ok(false);
    };
    let net_order_idx: u32 = if_index.to_be();
    let rc = unsafe {
        setsockopt(
            sock.as_raw_socket() as SOCKET,
            IPPROTO_IP,
            IP_UNICAST_IF,
            (&net_order_idx as *const u32).cast::<u8>(),
            std::mem::size_of::<u32>() as i32,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

#[cfg(not(windows))]
pub fn pin_unicast_if_v4<S>(_sock: &S, _local_ip: Ipv4Addr) -> io::Result<bool> {
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_and_unspecified_do_not_pin() {
        let sock = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert_eq!(ipv4_interface_index(Ipv4Addr::LOCALHOST), None);
        assert_eq!(ipv4_interface_index(Ipv4Addr::UNSPECIFIED), None);
        assert!(!pin_unicast_if_v4(&sock, Ipv4Addr::LOCALHOST).unwrap());
        assert!(!pin_unicast_if_v4(&sock, Ipv4Addr::UNSPECIFIED).unwrap());
    }

    #[cfg(windows)]
    #[test]
    fn active_lan_ipv4_resolves_and_sets_ip_unicast_if() {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            getsockopt, IPPROTO_IP, IP_UNICAST_IF, SOCKET,
        };

        // Discover a real non-loopback IPv4 address if this runner has one.
        let probe = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        if probe.connect(("192.0.2.1", 9)).is_err() {
            return;
        }
        let Ok(std::net::SocketAddr::V4(local)) = probe.local_addr() else {
            return;
        };
        if local.ip().is_loopback() || local.ip().is_unspecified() {
            return;
        }
        let Some(idx) = ipv4_interface_index(*local.ip()) else {
            return;
        };
        assert!(idx > 0);
        let udp = std::net::UdpSocket::bind((*local.ip(), 0)).unwrap();
        assert!(pin_unicast_if_v4(&udp, *local.ip()).unwrap());

        let mut got: u32 = 0;
        let mut optlen = std::mem::size_of::<u32>() as i32;
        let rc = unsafe {
            getsockopt(
                udp.as_raw_socket() as SOCKET,
                IPPROTO_IP,
                IP_UNICAST_IF,
                (&mut got as *mut u32).cast::<u8>(),
                &mut optlen,
            )
        };
        assert_eq!(rc, 0);
        // WinSock asymmetric quirk: IP_UNICAST_IF takes network byte order in setsockopt
        // (`if_index.to_be()`), while getsockopt returns either host or network byte order
        // depending on Windows build (Windows Server 2025 returns host byte order directly).
        assert!(
            got == idx || u32::from_be(got) == idx,
            "unexpected getsockopt(IP_UNICAST_IF) value {got} for ifIndex {idx}"
        );
    }
}
