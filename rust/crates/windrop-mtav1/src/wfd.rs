// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Windows WinRT Wi-Fi Direct Autonomous GO (Legacy SoftAP) and adapter inspection.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::HSTRING;
use windows::Devices::WiFiDirect::{
    WiFiDirectAdvertisement, WiFiDirectAdvertisementPublisher,
    WiFiDirectAdvertisementPublisherStatus, WiFiDirectAdvertisementPublisherStatusChangedEventArgs,
    WiFiDirectConnectionListener, WiFiDirectConnectionRequestedEventArgs, WiFiDirectDevice,
    WiFiDirectError,
};
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Security::Credentials::PasswordCredential;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_PREFIX, IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR_IN};

#[derive(Debug, Clone)]
pub struct WifiAdapterSnapshot {
    pub if_index: u32,
    pub mac: Option<String>,
    pub ipv4s: Vec<IpAddr>,
    pub is_up: bool,
    pub is_wfd_virtual: bool,
}

#[derive(Debug, Clone, Default)]
pub struct HostWifiDirectInfo {
    pub if_index: Option<u32>,
    pub p2p_mac: Option<String>,
    pub ipv4_addrs: Vec<IpAddr>,
    pub is_up: bool,
}

/// Active WinRT Wi-Fi Direct Autonomous GO + Legacy SoftAP session. Stops on [`Drop`].
pub struct WifiDirectAp {
    publisher: WiFiDirectAdvertisementPublisher,
    status_token: EventRegistrationToken,
    listener: Option<WiFiDirectConnectionListener>,
    conn_token: Option<EventRegistrationToken>,
    accepted_peers: Arc<Mutex<Vec<WiFiDirectDevice>>>,
    joined: Arc<AtomicBool>,
    owned_interface: Option<(u32, String)>,
    pub ssid: String,
    pub psk: String,
}

type StatusSignal = Arc<(Mutex<(bool, Option<WiFiDirectError>)>, Condvar)>;

// Windows can keep the previous GO up briefly after Stop. Keep only its
// interface identity, never credentials, and only for this worker process.
struct RecentGroup {
    index: u32,
    mac: String,
    stopped: Instant,
}

static LAST_GROUP: Mutex<Option<RecentGroup>> = Mutex::new(None);

impl WifiDirectAp {
    pub fn start_with_retry(
        ssid: &str,
        psk: &str,
        cancel: &AtomicBool,
        retry_window: Duration,
    ) -> Result<Self, String> {
        let deadline = Instant::now() + retry_window;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            match Self::start(ssid, psk) {
                Ok(ap) => return Ok(ap),
                Err(err) => {
                    if cancel.load(Ordering::Relaxed) {
                        return Err("cancelled".into());
                    }
                    if err.starts_with("Wi-Fi Direct aborted") && Instant::now() < deadline {
                        eprintln!("mtav1: wfd start retrying after transient abort: {err}");
                        for _ in 0..6 {
                            if cancel.load(Ordering::Relaxed) {
                                return Err("cancelled".into());
                            }
                            thread::sleep(Duration::from_millis(100));
                        }
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }

    pub fn start(ssid: &str, psk: &str) -> Result<Self, String> {
        let accepted_peers: Arc<Mutex<Vec<WiFiDirectDevice>>> = Arc::new(Mutex::new(Vec::new()));
        let joined = Arc::new(AtomicBool::new(false));
        let (listener, conn_token) = create_connection_listener(&accepted_peers, &joined);

        let publisher = WiFiDirectAdvertisementPublisher::new()
            .map_err(|e| format!("WiFiDirectAdvertisementPublisher::new: {e}"))?;
        let adv = publisher
            .Advertisement()
            .map_err(|e| format!("Advertisement(): {e}"))?;
        configure_advertisement(&adv, ssid, psk)?;

        let signal: StatusSignal = Arc::new((Mutex::new((false, None)), Condvar::new()));
        let signal_cb = Arc::clone(&signal);
        let status_token = publisher
            .StatusChanged(&TypedEventHandler::new(move |_sender, args| {
                if let Some(args) =
                    <Option<WiFiDirectAdvertisementPublisherStatusChangedEventArgs>>::as_ref(args)
                {
                        if let Ok(status) = args.Status() {
                            let err = args.Error().ok();
                            eprintln!("mtav1: wfd publisher status={status:?} err={err:?}");
                            let (lock, cv) = &*signal_cb;
                            if let Ok(mut g) = lock.lock() {
                                g.0 = true;
                                if err.is_some() {
                                    g.1 = err;
                                }
                                cv.notify_all();
                            }
                        }
                    }
                    Ok(())
                },
            ))
            .map_err(|e| format!("StatusChanged: {e}"))?;

        publisher.Start().map_err(|e| format!("Start(): {e}"))?;

        let mut ap = Self {
            publisher,
            status_token,
            listener,
            conn_token,
            accepted_peers,
            joined,
            owned_interface: None,
            ssid: ssid.to_owned(),
            psk: psk.to_owned(),
        };
        ap.wait_until_started(&signal)?;
        Ok(ap)
    }

    /// A phone has authenticated to the group with the transfer's password.
    pub fn phone_joined(&self) -> bool {
        self.joined.load(Ordering::Acquire)
    }

    pub fn remember_interface(&mut self, index: u32, mac: &str) {
        self.owned_interface = Some((index, mac.to_owned()));
    }

    fn wait_until_started(&mut self, signal: &StatusSignal) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let status = self
                .publisher
                .Status()
                .unwrap_or(WiFiDirectAdvertisementPublisherStatus::Created);
            match status {
                WiFiDirectAdvertisementPublisherStatus::Started => return Ok(()),
                WiFiDirectAdvertisementPublisherStatus::Aborted => {
                    let last_err = signal.0.lock().ok().and_then(|g| g.1);
                    return Err(format_wfd_abort_error(last_err));
                }
                _ => {}
            }
            if Instant::now() >= deadline {
                return Err(format!("Wi-Fi Direct aborted: publisher still {status:?} after 4s"));
            }
            let (lock, cv) = &**signal;
            if let Ok(mut guard) = lock.lock() {
                if !guard.0 {
                    let wait = deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(300));
                    let (g, _) = cv
                        .wait_timeout(guard, wait)
                        .map_err(|_| "condvar wait poisoned".to_owned())?;
                    guard = g;
                }
                guard.0 = false;
            }
        }
    }
}

impl Drop for WifiDirectAp {
    fn drop(&mut self) {
        if let (Some(listener), Some(token)) = (&self.listener, self.conn_token) {
            let _ = listener.RemoveConnectionRequested(token);
        }
        if let Ok(mut guard) = self.accepted_peers.lock() {
            guard.clear();
        }
        let _ = self.publisher.RemoveStatusChanged(self.status_token);
        if self.publisher.Stop().is_ok() {
            if let Some((index, mac)) = self.owned_interface.take() {
                if let Ok(mut last) = LAST_GROUP.lock() {
                    *last = Some(RecentGroup { index, mac, stopped: Instant::now() });
                }
            }
        }
    }
}

fn configure_advertisement(
    adv: &WiFiDirectAdvertisement,
    ssid: &str,
    psk: &str,
) -> Result<(), String> {
    adv.SetIsAutonomousGroupOwnerEnabled(true)
        .map_err(|e| format!("SetIsAutonomousGroupOwnerEnabled: {e}"))?;
    let legacy = adv
        .LegacySettings()
        .map_err(|e| format!("LegacySettings: {e}"))?;
    // Use the Windows autonomous GO as the equivalent of MTA-rs's WPA2 group.
    // Configure it before Start; the exact same credentials must reach CHAR_P2P.
    legacy.SetIsEnabled(true).map_err(|e| format!("enable legacy clients: {e}"))?;
    legacy.SetSsid(&HSTRING::from(ssid)).map_err(|e| format!("set GO SSID: {e}"))?;
    let pass = PasswordCredential::new().map_err(|e| format!("PasswordCredential: {e}"))?;
    pass.SetPassword(&HSTRING::from(psk)).map_err(|e| format!("set GO password: {e}"))?;
    legacy.SetPassphrase(&pass).map_err(|e| format!("set GO passphrase: {e}"))?;
    Ok(())
}

fn create_connection_listener(
    accepted_peers: &Arc<Mutex<Vec<WiFiDirectDevice>>>,
    joined: &Arc<AtomicBool>,
) -> (Option<WiFiDirectConnectionListener>, Option<EventRegistrationToken>) {
    let Ok(listener) = WiFiDirectConnectionListener::new() else {
        return (None, None);
    };
    let peers_ref = Arc::clone(accepted_peers);
    let joined = Arc::clone(joined);
    match listener.ConnectionRequested(&TypedEventHandler::new(move |_sender, args| {
        if let Some(args) = <Option<WiFiDirectConnectionRequestedEventArgs>>::as_ref(args) {
                if !joined.swap(true, Ordering::AcqRel) {
                    eprintln!("mtav1: phone joined the Wi-Fi Direct group");
                }
                if let Ok(req) = args.GetConnectionRequest() {
                    if let Ok(dev_info) = req.DeviceInformation() {
                        let peers_clone = Arc::clone(&peers_ref);
                        thread::spawn(move || {
                            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
                            if let Ok(id) = dev_info.Id() {
                                // A legacy client already authenticated with the per-transfer PSK.
                                // Keep the session alive; never change Windows pairing records.
                                if let Ok(dev) = WiFiDirectDevice::FromIdAsync(&id).and_then(|op| op.get()) {
                                    if let Ok(mut peers) = peers_clone.lock() {
                                        peers.push(dev);
                                    }
                                }
                            }
                        });
                    }
                }
            }
            Ok(())
        },
    )) {
        Ok(token) => (Some(listener), Some(token)),
        Err(_) => (None, None),
    }
}

fn format_wfd_abort_error(err: Option<WiFiDirectError>) -> String {
    match err {
        Some(WiFiDirectError::RadioNotAvailable) => {
            "Wi-Fi Direct aborted: RadioNotAvailable (turn on Wi-Fi radio or wait for adapter hand-back)".into()
        }
        Some(WiFiDirectError::ResourceInUse) => {
            "Wi-Fi Direct aborted: ResourceInUse (disable Mobile Hotspot)".into()
        }
        Some(other) => format!("Wi-Fi Direct aborted: {other:?}"),
        None => "Wi-Fi Direct aborted (disable Mobile Hotspot or check Wi-Fi radio)".into(),
    }
}

pub fn is_go_address(adapters: &[WifiAdapterSnapshot], index: u32, local: IpAddr) -> bool {
    !local.is_loopback()
        && !local.is_unspecified()
        && adapters.iter().any(|a| {
            a.if_index == index && a.is_up && a.is_wfd_virtual && a.ipv4s.contains(&local)
        })
}

#[test]
fn go_requires_a_live_matching_virtual_adapter() {
    let ip = "192.168.137.1".parse().unwrap();
    let mut adapters = [WifiAdapterSnapshot {
        if_index: 7,
        mac: None,
        ipv4s: Vec::new(),
        is_up: true,
        is_wfd_virtual: true,
    }];
    assert!(!is_go_address(&adapters, 7, ip));
    adapters[0].ipv4s.push(ip);
    assert!(is_go_address(&adapters, 7, ip));
    assert!(!is_go_address(&adapters, 8, ip));
    assert!(!is_go_address(&adapters, 7, "192.168.1.9".parse().unwrap()));
    adapters[0].is_up = false;
    assert!(!is_go_address(&adapters, 7, ip));
    adapters[0].is_up = true;
    adapters[0].is_wfd_virtual = false;
    assert!(!is_go_address(&adapters, 7, ip));
}

pub fn wait_for_wifi_adapter_present(cancel: &AtomicBool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        if list_wifi_adapters().iter().any(|a| !a.is_wfd_virtual) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(200));
    }
}

pub fn wait_for_wfd_adapters_down(timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let any_up = list_wifi_adapters()
            .into_iter()
            .any(|a| a.is_wfd_virtual && a.is_up);
        if !any_up || Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(150));
    }
}

pub fn wait_for_active_adapter_diff(
    before: &[WifiAdapterSnapshot],
    cancel: &AtomicBool,
    timeout: Duration,
) -> HostWifiDirectInfo {
    let before_up: BTreeSet<u32> = before
        .iter()
        .filter(|a| a.is_wfd_virtual && a.is_up)
        .map(|a| a.if_index)
        .collect();
    let start = Instant::now();
    let deadline = start + timeout;
    let previous = LAST_GROUP.lock().ok().and_then(|mut last| last.take());
    loop {
        let snapshots = list_wifi_adapters();
        let info = resolve_wfd_info(&snapshots, &before_up);
        // Some drivers defer IPv4 configuration until the phone associates.
        // Never infer the GO from a different (possibly idle) adapter number.
        if info.is_up || cancel.load(Ordering::Relaxed) {
            return info;
        }
        if start.elapsed() >= Duration::from_secs(1) {
            if let Some(prev) = &previous {
                if let Some(reused) = reused_group(&snapshots, &before_up, prev) {
                    return reused;
                }
            }
        }
        if Instant::now() >= deadline {
            return HostWifiDirectInfo::default();
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn reused_group(
    snapshots: &[WifiAdapterSnapshot],
    before_up: &BTreeSet<u32>,
    previous: &RecentGroup,
) -> Option<HostWifiDirectInfo> {
    if previous.stopped.elapsed() > Duration::from_secs(30) || !before_up.contains(&previous.index) {
        return None;
    }
    // With an empty exclusion set, resolve_wfd_info requires exactly one
    // active virtual adapter across the machine. An index alone is not proof.
    let active = resolve_wfd_info(snapshots, &BTreeSet::new());
    (active.if_index == Some(previous.index)
        && active.p2p_mac.as_deref() == Some(previous.mac.as_str()))
        .then_some(active)
}

fn resolve_wfd_info(
    snapshots: &[WifiAdapterSnapshot],
    before_up: &BTreeSet<u32>,
) -> HostWifiDirectInfo {
    let mut candidates = snapshots.iter().filter(|a| {
        a.is_up && a.is_wfd_virtual && !before_up.contains(&a.if_index)
    });
    let Some(go) = candidates.next() else {
        return HostWifiDirectInfo::default();
    };
    if candidates.next().is_some() || go.mac.is_none() {
        return HostWifiDirectInfo::default();
    }
    HostWifiDirectInfo {
        if_index: Some(go.if_index),
        p2p_mac: go.mac.clone(),
        ipv4_addrs: go.ipv4s.clone(),
        is_up: true,
    }
}

#[must_use]
pub fn list_wifi_adapters() -> Vec<WifiAdapterSnapshot> {
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64> = vec![0u64; (size as usize).div_ceil(std::mem::size_of::<u64>())];

    // SAFETY: `buf` is 8-byte aligned and sized by `size`.
    let rc = unsafe {
        GetAdaptersAddresses(
            AF_INET as u32,
            GAA_FLAG_INCLUDE_PREFIX,
            std::ptr::null(),
            buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
            &raw mut size,
        )
    };
    if rc == ERROR_BUFFER_OVERFLOW {
        buf.resize((size as usize).div_ceil(std::mem::size_of::<u64>()), 0);
        // SAFETY: resized 8-byte-aligned buffer matches `size` returned by Windows.
        let rc2 = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                GAA_FLAG_INCLUDE_PREFIX,
                std::ptr::null(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &raw mut size,
            )
        };
        if rc2 != 0 {
            return Vec::new();
        }
    } else if rc != 0 {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut ptr = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !ptr.is_null() {
        // SAFETY: linked list nodes live within `buf`.
        let node = unsafe { &*ptr };
        let desc = pwstr_to_string(node.Description);
        let lower = desc.to_ascii_lowercase();
        let is_wfd_virtual = lower.contains("wi-fi direct virtual adapter");
        let is_wifi = node.IfType == 71
            || is_wfd_virtual
            || lower.contains("wi-fi")
            || lower.contains("wireless")
            || lower.contains("wlan");

        if is_wifi {
            // SAFETY: `Anonymous1.Anonymous.IfIndex` holds the IPv4 interface index.
            let if_index = unsafe { node.Anonymous1.Anonymous.IfIndex };
            let mac = if node.PhysicalAddressLength == 6 {
                Some(format!(
                    "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                    node.PhysicalAddress[0],
                    node.PhysicalAddress[1],
                    node.PhysicalAddress[2],
                    node.PhysicalAddress[3],
                    node.PhysicalAddress[4],
                    node.PhysicalAddress[5]
                ))
            } else {
                None
            };

            let mut ipv4s = Vec::new();
            let mut uni = node.FirstUnicastAddress;
            while !uni.is_null() {
                // SAFETY: unicast nodes live inside `buf`.
                let ua = unsafe { &*uni };
                let sa = ua.Address.lpSockaddr;
                if !sa.is_null() {
                    // SAFETY: `sa_family` is the first field of `SOCKADDR`.
                    let family = unsafe { (*sa).sa_family };
                    if family == AF_INET {
                        // SAFETY: `sa_family == AF_INET` guarantees `SOCKADDR_IN`.
                        let sin = unsafe { sa.cast::<SOCKADDR_IN>().read_unaligned() };
                        // SAFETY: `sin_addr.S_un.S_un_b` holds the 4 IPv4 octets.
                        let octets = unsafe { sin.sin_addr.S_un.S_un_b };
                        ipv4s.push(IpAddr::V4(Ipv4Addr::new(
                            octets.s_b1,
                            octets.s_b2,
                            octets.s_b3,
                            octets.s_b4,
                        )));
                    }
                }
                uni = ua.Next;
            }

            out.push(WifiAdapterSnapshot {
                if_index,
                mac,
                ipv4s,
                is_up: node.OperStatus == IfOperStatusUp,
                is_wfd_virtual,
            });
        }

        ptr = node.Next;
    }

    out
}

fn pwstr_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0usize;
    // SAFETY: Windows PWSTR pointers are NUL-terminated.
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    // SAFETY: `ptr` spans `len` UTF-16 code units.
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_wfd_abort_errors_with_specific_reason() {
        assert_eq!(
            format_wfd_abort_error(Some(WiFiDirectError::RadioNotAvailable)),
            "Wi-Fi Direct aborted: RadioNotAvailable (turn on Wi-Fi radio or wait for adapter hand-back)"
        );
        assert_eq!(
            format_wfd_abort_error(Some(WiFiDirectError::ResourceInUse)),
            "Wi-Fi Direct aborted: ResourceInUse (disable Mobile Hotspot)"
        );
        assert_eq!(
            format_wfd_abort_error(None),
            "Wi-Fi Direct aborted (disable Mobile Hotspot or check Wi-Fi radio)"
        );
    }

    #[test]
    fn go_must_be_new_active_and_unambiguous() {
        let mut snapshots = vec![
            WifiAdapterSnapshot {
                if_index: 102,
                mac: Some("b2:a4:60:33:6d:dc".to_owned()),
                ipv4s: vec![IpAddr::V4(Ipv4Addr::new(192, 168, 137, 1))],
                is_up: true,
                is_wfd_virtual: true,
            },
            WifiAdapterSnapshot {
                if_index: 92,
                mac: Some("b0:a4:60:33:6d:dd".to_owned()),
                ipv4s: vec![IpAddr::V4(Ipv4Addr::new(169, 254, 102, 83))],
                is_up: false,
                is_wfd_virtual: true,
            },
            WifiAdapterSnapshot {
                if_index: 110,
                mac: Some("b2:a4:60:33:6d:dd".to_owned()),
                ipv4s: Vec::new(),
                is_up: false,
                is_wfd_virtual: true,
            },
        ];
        let info = resolve_wfd_info(&snapshots, &BTreeSet::new());
        assert_eq!(info.if_index, Some(102));
        assert_eq!(info.p2p_mac.as_deref(), Some("b2:a4:60:33:6d:dc"));
        assert!(resolve_wfd_info(&snapshots, &BTreeSet::from([102])).if_index.is_none());
        let mut prev = RecentGroup {
            index: 102, mac: info.p2p_mac.unwrap(), stopped: Instant::now(),
        };
        let before = BTreeSet::from([102]);
        assert!(reused_group(&snapshots, &before, &prev).is_some());
        prev.stopped = Instant::now() - Duration::from_secs(31);
        assert!(reused_group(&snapshots, &before, &prev).is_none());
        prev.stopped = Instant::now();
        prev.mac = "02:00:00:00:00:02".into();
        assert!(reused_group(&snapshots, &before, &prev).is_none());
        prev.mac = snapshots[0].mac.clone().unwrap();
        snapshots[1].is_up = true;
        assert!(resolve_wfd_info(&snapshots, &BTreeSet::new()).if_index.is_none());
        assert_eq!(resolve_wfd_info(&snapshots, &BTreeSet::from([92])).if_index, Some(102));
        assert!(reused_group(&snapshots, &before, &prev).is_none());
    }
}
