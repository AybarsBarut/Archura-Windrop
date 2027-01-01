// SPDX-License-Identifier: GPL-2.0-only
//! Finding the AWDL adapter (awdl0) and its link-local address.
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};

/// The index of the adapter with this name (Windows: its alias, as shown).
#[cfg(windows)]
pub fn interface_index(alias: &str) -> Option<u32> {
    use windows::core::PCWSTR;
    use windows::Win32::NetworkManagement::IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToIndex};
    use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
    let wide: Vec<u16> = alias.encode_utf16().chain(Some(0)).collect();
    let mut luid = NET_LUID_LH::default();
    let mut index = 0u32;
    unsafe {
        if ConvertInterfaceAliasToLuid(PCWSTR(wide.as_ptr()), &mut luid).is_err() {
            return None;
        }
        if ConvertInterfaceLuidToIndex(&luid, &mut index).is_err() {
            return None;
        }
    }
    (index != 0).then_some(index)
}

#[cfg(unix)]
pub fn interface_index(alias: &str) -> Option<u32> {
    let c = std::ffi::CString::new(alias).ok()?;
    let i = unsafe { libc::if_nametoindex(c.as_ptr()) };
    (i != 0).then_some(i)
}

/// The address the system sends from on this interface. Connecting a datagram
/// socket picks the source address and sends nothing.
pub fn link_local_address(index: u32) -> Option<Ipv6Addr> {
    let s = UdpSocket::bind(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))).ok()?;
    s.connect(SocketAddrV6::new(crate::mdns::GROUP, crate::mdns::PORT, 0, index)).ok()?;
    match s.local_addr().ok()? {
        SocketAddr::V6(a) if !a.ip().is_unspecified() => Some(*a.ip()),
        _ => None,
    }
}

// Windows can queue changes during teardown. No borrowed task or row is
// passed through FFI. The normal link loop re-reads the selected adapter.
static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub(crate) async fn changed() { CHANGED.notified().await }

#[cfg(windows)]
mod notify {
    use std::ffi::c_void;
    type Callback = unsafe extern "system" fn(*mut c_void, *const c_void, u32);
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn NotifyUnicastIpAddressChange(family: u16, cb: Callback, context: *mut c_void,
            initial: u8, handle: *mut *mut c_void) -> u32;
        fn CancelMibChangeNotify2(handle: *mut c_void) -> u32;
    }

    unsafe extern "system" fn changed(_: *mut c_void, _: *const c_void, _: u32) {
        super::CHANGED.notify_one();
    }

    pub(crate) struct Registration(usize);
    impl Drop for Registration {
        fn drop(&mut self) {
            // SAFETY: only one cancellation for a successful registration.
            unsafe { CancelMibChangeNotify2(self.0 as *mut c_void); }
        }
    }

    pub(crate) fn subscribe() -> Option<Registration> {
        let mut handle = std::ptr::null_mut();
        // SAFETY: static callback, no context, valid out pointer. AF_INET6.
        let status = unsafe { NotifyUnicastIpAddressChange(23, changed,
            std::ptr::null_mut(), 0, &mut handle) };
        (status == 0).then(|| Registration(handle as usize))
    }
}
#[cfg(windows)]
pub(crate) use notify::subscribe;
#[cfg(not(windows))]
pub(crate) fn subscribe() -> Option<()> { None }
