// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Windows `wlanapi.dll` Wi-Fi STA client to join a peer's `DIRECT-*` SoftAP temporarily
//! with adaptive WPA2/WPA3/Open security, ACM event-driven retries, and prior-profile restore on [`Drop`].

use std::ffi::CStr;
use std::fmt::{self, Write as _};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SUCCESS, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    dot11_BSS_type_infrastructure, dot11_radio_state_off, dot11_radio_state_on,
    wlan_connection_mode_profile, wlan_interface_state_connected, wlan_interface_state_not_ready,
    wlan_intf_opcode_current_connection, wlan_intf_opcode_radio_state,
    wlan_notification_acm_connection_attempt_fail, wlan_notification_acm_connection_complete,
    wlan_notification_acm_connection_start, wlan_notification_acm_scan_complete,
    wlan_notification_acm_scan_fail, wlan_notification_acm_scan_list_refresh,
    WlanCloseHandle, WlanConnect, WlanDeleteProfile, WlanDisconnect, WlanEnumInterfaces,
    WlanFreeMemory, WlanGetAvailableNetworkList, WlanOpenHandle, WlanQueryInterface,
    WlanRegisterNotification, WlanScan, WlanSetProfile, DOT11_AUTH_ALGORITHM,
    DOT11_AUTH_ALGO_80211_OPEN, DOT11_AUTH_ALGO_RSNA_PSK, DOT11_AUTH_ALGO_WPA3_SAE,
    DOT11_CIPHER_ALGORITHM, DOT11_SSID, L2_NOTIFICATION_DATA, WLAN_AVAILABLE_NETWORK_LIST,
    WLAN_CONNECTION_ATTRIBUTES, WLAN_CONNECTION_NOTIFICATION_DATA, WLAN_CONNECTION_PARAMETERS,
    WLAN_INTERFACE_INFO_LIST, WLAN_INTERFACE_STATE, WLAN_NOTIFICATION_SOURCE_ACM,
    WLAN_NOTIFICATION_SOURCE_NONE, WLAN_PROFILE_USER, WLAN_RADIO_STATE,
    WLAN_REASON_CODE_DRIVER_DISCONNECTED, WLAN_REASON_CODE_KEY_MISMATCH,
    WLAN_REASON_CODE_MSMSEC_AUTH_START_TIMEOUT, WLAN_REASON_CODE_MSMSEC_G1_MISSING_KEY_DATA,
    WLAN_REASON_CODE_MSMSEC_KEY_START_TIMEOUT, WLAN_REASON_CODE_MSMSEC_NO_PAIRWISE_KEY,
    WLAN_REASON_CODE_MSMSEC_PR_IE_MATCHING, WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE,
    WLAN_REASON_CODE_NETWORK_NOT_COMPATIBLE, WLAN_REASON_CODE_ROAMING_FAILURE,
    WLAN_REASON_CODE_SECURITY_TIMEOUT, WLAN_REASON_CODE_SUCCESS, WLAN_REASON_CODE_USER_CANCELLED,
};
use windows_sys::Win32::Foundation::ERROR_BUFFER_OVERFLOW;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetAdaptersAddresses, GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_INCLUDE_PREFIX,
    IP_ADAPTER_ADDRESSES_LH,
};
use windows_sys::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows_sys::Win32::Networking::WinSock::{AF_INET, SOCKADDR, SOCKADDR_IN};

const DEFAULT_WFD_GO_IP: Ipv4Addr = Ipv4Addr::new(192, 168, 49, 1);
const MAX_CONNECT_ATTEMPTS: u32 = 3;
const TOTAL_ASSOC_BUDGET: Duration = Duration::from_secs(28);
const SCAN_WAIT_BUDGET: Duration = Duration::from_secs(3);
const VISIBLE_ATTEMPT_CONNECT_BUDGET: Duration = Duration::from_secs(16);
const HIDDEN_ATTEMPT_CONNECT_BUDGET: Duration = Duration::from_secs(8);
const DHCP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaConnectError {
    pub stage: &'static str,
    pub reason: String,
}

impl StaConnectError {
    fn setup(reason: impl Into<String>) -> Self {
        Self {
            stage: "setup",
            reason: reason.into(),
        }
    }

    fn connect(reason: impl Into<String>) -> Self {
        Self {
            stage: "connect",
            reason: reason.into(),
        }
    }
}

impl fmt::Display for StaConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileSecurity {
    Wpa2Psk,
    Wpa3Sae,
    Open,
}

#[derive(Debug, Clone)]
struct AvailableNetworkSummary {
    ssid: String,
    signal: u32,
    bssids: u32,
    security_enabled: bool,
    auth: DOT11_AUTH_ALGORITHM,
    cipher: DOT11_CIPHER_ALGORITHM,
    connectable: bool,
    not_connectable_reason: u32,
}

fn security_for_network(net: Option<&AvailableNetworkSummary>) -> ProfileSecurity {
    match net {
        Some(n) if !n.security_enabled || n.auth == DOT11_AUTH_ALGO_80211_OPEN => {
            ProfileSecurity::Open
        }
        Some(n) if n.auth == DOT11_AUTH_ALGO_WPA3_SAE => ProfileSecurity::Wpa3Sae,
        Some(_) | None => ProfileSecurity::Wpa2Psk,
    }
}

fn auth_algo_name(auth: DOT11_AUTH_ALGORITHM) -> &'static str {
    if auth == DOT11_AUTH_ALGO_80211_OPEN {
        "Open"
    } else if auth == DOT11_AUTH_ALGO_RSNA_PSK {
        "WPA2PSK"
    } else if auth == DOT11_AUTH_ALGO_WPA3_SAE {
        "WPA3SAE"
    } else {
        "Other"
    }
}

fn format_wlan_reason_code(code: u32) -> String {
    let label = match code {
        WLAN_REASON_CODE_SUCCESS => "SUCCESS",
        WLAN_REASON_CODE_NETWORK_NOT_COMPATIBLE => "NETWORK_NOT_COMPATIBLE",
        WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE => "NETWORK_NOT_AVAILABLE",
        WLAN_REASON_CODE_KEY_MISMATCH => "KEY_MISMATCH",
        WLAN_REASON_CODE_USER_CANCELLED => "USER_CANCELLED",
        WLAN_REASON_CODE_SECURITY_TIMEOUT => "SECURITY_TIMEOUT",
        WLAN_REASON_CODE_ROAMING_FAILURE => "ROAMING_FAILURE",
        WLAN_REASON_CODE_DRIVER_DISCONNECTED => "DRIVER_DISCONNECTED",
        WLAN_REASON_CODE_MSMSEC_AUTH_START_TIMEOUT => "MSMSEC_AUTH_START_TIMEOUT",
        WLAN_REASON_CODE_MSMSEC_KEY_START_TIMEOUT => "MSMSEC_KEY_START_TIMEOUT",
        WLAN_REASON_CODE_MSMSEC_PR_IE_MATCHING => "MSMSEC_PR_IE_MATCHING",
        WLAN_REASON_CODE_MSMSEC_NO_PAIRWISE_KEY => "MSMSEC_NO_PAIRWISE_KEY",
        WLAN_REASON_CODE_MSMSEC_G1_MISSING_KEY_DATA => "MSMSEC_G1_MISSING_KEY_DATA",
        _ => "WLAN_REASON",
    };
    format!("{label} ({code:#010x})")
}

fn utf16_slice_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn decode_dot11_ssid(ssid: &DOT11_SSID) -> String {
    let len = (ssid.uSSIDLength as usize).min(ssid.ucSSID.len());
    String::from_utf8_lossy(&ssid.ucSSID[..len]).into_owned()
}

struct WlanHandle(HANDLE);

impl WlanHandle {
    fn open() -> Result<Self, StaConnectError> {
        let mut ver = 0u32;
        let mut h = HANDLE::default();
        // SAFETY: Output pointers point to initialized stack locals.
        let rc = unsafe { WlanOpenHandle(2, None, &raw mut ver, &raw mut h) };
        if rc != ERROR_SUCCESS.0 {
            return Err(StaConnectError::setup(format!(
                "WlanOpenHandle failed (win32={rc})"
            )));
        }
        Ok(Self(h))
    }

    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WlanHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was obtained from `WlanOpenHandle`.
            let _ = unsafe { WlanCloseHandle(self.0, None) };
        }
    }
}

#[derive(Default)]
struct AcmEvents {
    scan_seq: u64,
    last_scan_fail: Option<u32>,
    conn_completed_ssid: Option<String>,
    last_conn_fail: Option<(String, u32)>,
}

struct AcmState {
    target_iface: GUID,
    inner: Mutex<AcmEvents>,
    cv: Condvar,
}

struct WlanAcmListener {
    handle: HANDLE,
    state: Arc<AcmState>,
}

impl WlanAcmListener {
    fn register(handle: HANDLE, iface_guid: GUID) -> Option<Self> {
        let state = Arc::new(AcmState {
            target_iface: iface_guid,
            inner: Mutex::new(AcmEvents::default()),
            cv: Condvar::new(),
        });
        let ctx = Arc::as_ptr(&state).cast::<core::ffi::c_void>();
        // SAFETY: `ctx` points to `state`, kept alive until `Drop` unregisters notifications.
        let rc = unsafe {
            WlanRegisterNotification(
                handle,
                WLAN_NOTIFICATION_SOURCE_ACM,
                false,
                Some(wlan_acm_callback),
                Some(ctx),
                None,
                None,
            )
        };
        if rc != ERROR_SUCCESS.0 {
            eprintln!("mtav1: wifi-sta WlanRegisterNotification(ACM) failed (win32={rc})");
            return None;
        }
        Some(Self { handle, state })
    }

    fn scan_seq(&self) -> u64 {
        self.state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .scan_seq
    }

    fn clear_attempt_fail(&self) {
        let mut guard = self
            .state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.last_conn_fail = None;
        guard.conn_completed_ssid = None;
    }

    fn wait_briefly(&self, timeout: Duration) {
        let guard = self
            .state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = self.state.cv.wait_timeout(guard, timeout);
    }

    fn snapshot_attempt_status(&self) -> (Option<String>, Option<(String, u32)>) {
        let guard = self
            .state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (
            guard.conn_completed_ssid.clone(),
            guard.last_conn_fail.clone(),
        )
    }

    fn snapshot_diagnostics(&self) -> (Option<(String, u32)>, Option<u32>) {
        let guard = self
            .state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        (guard.last_conn_fail.clone(), guard.last_scan_fail)
    }
}

impl Drop for WlanAcmListener {
    fn drop(&mut self) {
        // SAFETY: Passing `WLAN_NOTIFICATION_SOURCE_NONE` unregisters and waits for any active
        // callback invocation to complete before `self.state` is dropped.
        let _ = unsafe {
            WlanRegisterNotification(
                self.handle,
                WLAN_NOTIFICATION_SOURCE_NONE,
                false,
                None,
                None,
                None,
                None,
            )
        };
    }
}

unsafe extern "system" fn wlan_acm_callback(
    data: *mut L2_NOTIFICATION_DATA,
    context: *mut core::ffi::c_void,
) {
    if data.is_null() || context.is_null() {
        return;
    }
    // SAFETY: Win32 guarantees `data` is readable and `context` points to `AcmState`
    // until `WlanRegisterNotification(WLAN_NOTIFICATION_SOURCE_NONE)` returns.
    unsafe {
        let notif = &*data;
        if notif.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM {
            return;
        }
        let state = &*context.cast::<AcmState>();
        if notif.InterfaceGuid != state.target_iface {
            return;
        }
        let code = i32::try_from(notif.NotificationCode).unwrap_or(-1);
        let mut guard = state
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);

        if code == wlan_notification_acm_scan_complete.0
            || code == wlan_notification_acm_scan_list_refresh.0
        {
            guard.scan_seq = guard.scan_seq.saturating_add(1);
            state.cv.notify_all();
        } else if code == wlan_notification_acm_scan_fail.0 {
            let reason = if !notif.pData.is_null() && notif.dwDataSize >= 4 {
                *notif.pData.cast::<u32>()
            } else {
                0
            };
            guard.scan_seq = guard.scan_seq.saturating_add(1);
            guard.last_scan_fail = Some(reason);
            state.cv.notify_all();
        } else if (code == wlan_notification_acm_connection_start.0
            || code == wlan_notification_acm_connection_complete.0
            || code == wlan_notification_acm_connection_attempt_fail.0)
            && !notif.pData.is_null()
            && (notif.dwDataSize as usize)
                >= core::mem::size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>()
        {
            let conn = &*notif.pData.cast::<WLAN_CONNECTION_NOTIFICATION_DATA>();
            let ssid = decode_dot11_ssid(&conn.dot11Ssid);
            let reason = conn.wlanReasonCode;
            if code == wlan_notification_acm_connection_complete.0 {
                if reason == WLAN_REASON_CODE_SUCCESS {
                    guard.conn_completed_ssid = Some(ssid);
                } else {
                    guard.last_conn_fail = Some((ssid, reason));
                }
                state.cv.notify_all();
            } else if code == wlan_notification_acm_connection_attempt_fail.0 {
                guard.last_conn_fail = Some((ssid, reason));
                state.cv.notify_all();
            }
        }
    }
}

/// Active temporary Wi-Fi STA connection to the sender's `DIRECT-*` SoftAP.
/// Disconnects, removes the temporary profile, and restores the prior profile on [`Drop`].
pub struct WifiStaSession {
    iface_guid: GUID,
    temp_profile_name: String,
    previous_profile_name: Option<String>,
    pub gateway_ip: Ipv4Addr,
}

impl WifiStaSession {
    pub fn connect(ssid: &str, psk: &str, cancel: &AtomicBool) -> Result<Self, StaConnectError> {
        if ssid.trim().is_empty() {
            return Err(StaConnectError::setup("sender P2pInfo has empty SSID"));
        }
        let handle = WlanHandle::open()?;
        let (iface_guid, iface_state) = select_wlan_interface(handle.raw())?;
        check_wlan_radio_state(handle.raw(), &iface_guid)?;

        eprintln!(
            "mtav1: wifi-sta selected iface={} state={}",
            format_guid_braced(&iface_guid),
            iface_state.0
        );

        let previous_profile_name = query_current_connection(handle.raw(), &iface_guid)
            .map(|(prof, _)| prof)
            .filter(|p| !p.is_empty());
        // Never install or delete a profile named by the peer.
        let temporary = format!("Windrop-MTA-{}", uuid::Uuid::new_v4());

        let acm = WlanAcmListener::register(handle.raw(), iface_guid);
        let assoc_res = associate_with_retries(
            &temporary,
            handle.raw(),
            &iface_guid,
            ssid,
            psk,
            acm.as_ref(),
            cancel,
        );
        drop(acm);
        if let Err(err) = assoc_res {
            cleanup_wlan(
                handle.raw(),
                &iface_guid,
                &temporary,
                previous_profile_name.as_deref(),
            );
            return Err(err);
        }

        eprintln!("mtav1: wifi-sta associated; waiting for DHCP IPv4");
        let (local_ip, gateway_ip) = match wait_for_dhcp_ip(&iface_guid, ssid, cancel) {
            Ok(pair) => pair,
            Err(err) => {
                cleanup_wlan(
                    handle.raw(),
                    &iface_guid,
                    &temporary,
                    previous_profile_name.as_deref(),
                );
                return Err(err);
            }
        };

        eprintln!("mtav1: wifi-sta ready local_ip={local_ip} gateway_ip={gateway_ip}");
        Ok(Self {
            iface_guid,
            temp_profile_name: temporary,
            previous_profile_name,
            gateway_ip,
        })
    }
}

impl Drop for WifiStaSession {
    fn drop(&mut self) {
        if let Ok(handle) = WlanHandle::open() {
            cleanup_wlan(
                handle.raw(),
                &self.iface_guid,
                &self.temp_profile_name,
                self.previous_profile_name.as_deref(),
            );
        }
    }
}

/// Query only the new GO, never the infrastructure interface (different channel).
/// A virtual miniport may not expose this opcode. In that case omit the hint.
pub fn group_frequency_mhz(index: u32) -> Option<u32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToGuid,
    };
    let handle = WlanHandle::open().ok()?;
    let mut luid = std::mem::MaybeUninit::uninit();
    let mut guid = std::mem::MaybeUninit::uninit();
    // SAFETY: the stack buffers are read only after successful conversions.
    let id = unsafe {
        if ConvertInterfaceIndexToLuid(index, luid.as_mut_ptr()) != 0
            || ConvertInterfaceLuidToGuid(luid.as_ptr(), guid.as_mut_ptr()) != 0
        {
            return None;
        }
        guid.assume_init()
    };
    let iface = GUID { data1: id.data1, data2: id.data2, data3: id.data3, data4: id.data4 };
    let mut size = 0;
    let mut data = std::ptr::null_mut();
    // SAFETY: this opcode returns an allocated ULONG; release it even for short output.
    unsafe {
        let rc = WlanQueryInterface(
            handle.raw(),
            &iface,
            windows::Win32::NetworkManagement::WiFi::wlan_intf_opcode_channel_number,
            None,
            &raw mut size,
            &raw mut data,
            None,
        );
        if rc != ERROR_SUCCESS.0 || data.is_null() {
            return None;
        }
        let channel = (size >= 4).then(|| data.cast::<u32>().read_unaligned());
        WlanFreeMemory(data);
        channel.and_then(group_channel_mhz)
    }
}

fn group_channel_mhz(channel: u32) -> Option<u32> {
    match channel {
        1..=13 => Some(2407 + channel * 5),
        14 => Some(2484),
        36..=144 if channel % 4 == 0 => Some(5000 + channel * 5),
        149..=177 if channel % 4 == 1 => Some(5000 + channel * 5),
        _ => None,
    }
}

#[test]
fn reports_only_known_go_channels() {
    assert_eq!(group_channel_mhz(0), None);
    assert_eq!(group_channel_mhz(6), Some(2437));
    assert_eq!(group_channel_mhz(36), Some(5180));
    assert_eq!(group_channel_mhz(149), Some(5745));
    assert_eq!(group_channel_mhz(255), None);
}

fn select_wlan_interface(handle: HANDLE) -> Result<(GUID, WLAN_INTERFACE_STATE), StaConnectError> {
    let mut list_ptr = std::ptr::null_mut::<WLAN_INTERFACE_INFO_LIST>();
    // SAFETY: `list_ptr` receives an OS-allocated list freed below via `WlanFreeMemory`.
    let rc = unsafe { WlanEnumInterfaces(handle, None, &raw mut list_ptr) };
    if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
        return Err(StaConnectError::setup(format!(
            "WlanEnumInterfaces failed (win32={rc})"
        )));
    }
    // SAFETY: `list_ptr` is non-null with `dwNumberOfItems` entries.
    let chosen = unsafe {
        let list = &*list_ptr;
        let entries =
            std::slice::from_raw_parts(list.InterfaceInfo.as_ptr(), list.dwNumberOfItems as usize);
        // Prefer a disconnected, radio-enabled card over disrupting an existing uplink.
        let picked = entries
            .iter()
            .filter(|info| info.isState != wlan_interface_state_not_ready)
            .filter(|info| check_wlan_radio_state(handle, &info.InterfaceGuid).is_ok())
            .min_by_key(|info| {
                use windows::Win32::NetworkManagement::WiFi::wlan_interface_state_disconnected;
                if info.isState == wlan_interface_state_disconnected {
                    0
                } else if info.isState == wlan_interface_state_connected {
                    1
                } else {
                    2
                }
            })
            .map(|info| (info.InterfaceGuid, info.isState));
        WlanFreeMemory(list_ptr.cast());
        picked
    };
    chosen.ok_or_else(|| StaConnectError::setup("no Wi-Fi interface found"))
}

fn check_wlan_radio_state(handle: HANDLE, iface: &GUID) -> Result<(), StaConnectError> {
    let mut data_size = 0u32;
    let mut data_ptr = std::ptr::null_mut();
    // SAFETY: Queries `WLAN_RADIO_STATE` on `iface`; buffer freed below via `WlanFreeMemory`.
    let rc = unsafe {
        WlanQueryInterface(
            handle,
            iface,
            wlan_intf_opcode_radio_state,
            None,
            &raw mut data_size,
            &raw mut data_ptr,
            None,
        )
    };
    if rc != ERROR_SUCCESS.0 || data_ptr.is_null() {
        return Ok(());
    }
    // SAFETY: `data_ptr` holds `WLAN_RADIO_STATE` when `rc == ERROR_SUCCESS`.
    let (hw_off, sw_off) = unsafe {
        let radio = &*data_ptr.cast::<WLAN_RADIO_STATE>();
        let count = (radio.dwNumberOfPhys as usize).min(radio.PhyRadioState.len());
        let states = &radio.PhyRadioState[..count];
        let any_on = states.iter().any(|s| {
            s.dot11HardwareRadioState == dot11_radio_state_on
                && s.dot11SoftwareRadioState == dot11_radio_state_on
        });
        let hw_off = !any_on
            && states
                .iter()
                .any(|s| s.dot11HardwareRadioState == dot11_radio_state_off);
        let sw_off = !any_on
            && states
                .iter()
                .any(|s| s.dot11SoftwareRadioState == dot11_radio_state_off);
        WlanFreeMemory(data_ptr);
        (hw_off, sw_off)
    };
    if hw_off {
        return Err(StaConnectError::setup("Wi-Fi hardware radio is off"));
    }
    if sw_off {
        return Err(StaConnectError::setup("Wi-Fi software radio is off"));
    }
    Ok(())
}

fn query_current_connection(handle: HANDLE, iface: &GUID) -> Option<(String, String)> {
    let mut data_size = 0u32;
    let mut data_ptr = std::ptr::null_mut();
    // SAFETY: Queries `WLAN_CONNECTION_ATTRIBUTES`; freed below via `WlanFreeMemory`.
    let rc = unsafe {
        WlanQueryInterface(
            handle,
            iface,
            wlan_intf_opcode_current_connection,
            None,
            &raw mut data_size,
            &raw mut data_ptr,
            None,
        )
    };
    if rc != ERROR_SUCCESS.0 || data_ptr.is_null() {
        return None;
    }
    // SAFETY: `data_ptr` holds a valid `WLAN_CONNECTION_ATTRIBUTES` when `rc == ERROR_SUCCESS`.
    unsafe {
        let attrs = &*data_ptr.cast::<WLAN_CONNECTION_ATTRIBUTES>();
        let connected = attrs.isState == wlan_interface_state_connected;
        let profile_name = utf16_slice_to_string(&attrs.strProfileName);
        let ssid = decode_dot11_ssid(&attrs.wlanAssociationAttributes.dot11Ssid);
        WlanFreeMemory(data_ptr);
        connected.then_some((profile_name, ssid))
    }
}

fn trigger_wlan_scan(handle: HANDLE, iface: &GUID, target_ssid: Option<&str>) -> u32 {
    if let Some(ssid) = target_ssid {
        let mut dot11_ssid = DOT11_SSID::default();
        let bytes = ssid.as_bytes();
        let len = bytes.len().min(dot11_ssid.ucSSID.len());
        dot11_ssid.uSSIDLength = u32::try_from(len).unwrap_or(32);
        dot11_ssid.ucSSID[..len].copy_from_slice(&bytes[..len]);
        // SAFETY: `dot11_ssid` lives across `WlanScan`.
        unsafe { WlanScan(handle, iface, Some(&raw const dot11_ssid), None, None) }
    } else {
        // SAFETY: Triggers wildcard WLAN scan on `iface`.
        unsafe { WlanScan(handle, iface, None, None, None) }
    }
}

fn list_available_networks(handle: HANDLE, iface: &GUID) -> Vec<AvailableNetworkSummary> {
    let mut list_ptr = std::ptr::null_mut::<WLAN_AVAILABLE_NETWORK_LIST>();
    // SAFETY: `dwFlags = 0` queries visible networks; buffer freed below via `WlanFreeMemory`.
    let rc = unsafe { WlanGetAvailableNetworkList(handle, iface, 0, None, &raw mut list_ptr) };
    if rc != ERROR_SUCCESS.0 || list_ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: `list_ptr` is non-null with `dwNumberOfItems` entries.
    unsafe {
        let list = &*list_ptr;
        let entries =
            std::slice::from_raw_parts(list.Network.as_ptr(), list.dwNumberOfItems as usize);
        let out = entries
            .iter()
            .map(|net| AvailableNetworkSummary {
                ssid: decode_dot11_ssid(&net.dot11Ssid),
                signal: net.wlanSignalQuality,
                bssids: net.uNumberOfBssids,
                security_enabled: net.bSecurityEnabled.as_bool(),
                auth: net.dot11DefaultAuthAlgorithm,
                cipher: net.dot11DefaultCipherAlgorithm,
                connectable: net.bNetworkConnectable.as_bool(),
                not_connectable_reason: net.wlanNotConnectableReason,
            })
            .collect();
        WlanFreeMemory(list_ptr.cast());
        out
    }
}

fn scan_for_target_ssid(
    handle: HANDLE,
    iface: &GUID,
    ssid: &str,
    directed: bool,
    acm: Option<&WlanAcmListener>,
    cancel: &AtomicBool,
) -> (Option<AvailableNetworkSummary>, usize) {
    let prev_seq = acm.map_or(0, WlanAcmListener::scan_seq);
    let scan_rc = trigger_wlan_scan(handle, iface, directed.then_some(ssid));
    eprintln!("mtav1: wifi-sta WlanScan directed={directed} rc={scan_rc}");

    let deadline = Instant::now() + SCAN_WAIT_BUDGET;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let networks = list_available_networks(handle, iface);
        if let Some(found) = networks
            .iter()
            .find(|n| n.ssid == ssid && n.bssids > 0)
            .cloned()
        {
            return (Some(found), networks.len());
        }
        if let Some(listener) = acm {
            if listener.scan_seq() > prev_seq {
                let networks = list_available_networks(handle, iface);
                let found = networks
                    .iter()
                    .find(|n| n.ssid == ssid && n.bssids > 0)
                    .cloned();
                return (found, networks.len());
            }
            listener.wait_briefly(Duration::from_millis(200));
        } else {
            thread::sleep(Duration::from_millis(200));
        }
    }

    let networks = list_available_networks(handle, iface);
    let found = networks
        .iter()
        .find(|n| n.ssid == ssid && n.bssids > 0)
        .cloned();
    (found, networks.len())
}

fn set_and_connect_profile(
    handle: HANDLE,
    iface: &GUID,
    profile_name: &str,
    xml: &str,
) -> Result<(), StaConnectError> {
    let xml_w = HSTRING::from(xml);
    let mut reason_code = 0u32;
    let mut scope = "all-user";
    // SAFETY: Installs temporary all-user WLAN profile first; falls back to per-user if denied.
    let mut rc = unsafe {
        WlanSetProfile(
            handle,
            iface,
            0,
            &xml_w,
            PCWSTR::null(),
            true,
            None,
            &raw mut reason_code,
        )
    };
    if rc == ERROR_ACCESS_DENIED.0 {
        scope = "per-user";
        reason_code = 0;
        // SAFETY: Retries `WlanSetProfile` with `WLAN_PROFILE_USER` when running un-elevated.
        rc = unsafe {
            WlanSetProfile(
                handle,
                iface,
                WLAN_PROFILE_USER,
                &xml_w,
                PCWSTR::null(),
                true,
                None,
                &raw mut reason_code,
            )
        };
    }
    if rc != ERROR_SUCCESS.0 {
        return Err(StaConnectError::setup(format!(
            "WlanSetProfile failed (scope={scope}, win32={rc}, reason={})",
            format_wlan_reason_code(reason_code)
        )));
    }
    eprintln!("mtav1: wifi-sta installed profile scope={scope}");

    let profile_w = HSTRING::from(profile_name);
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(profile_w.as_ptr()),
        pDot11Ssid: std::ptr::null_mut(),
        pDesiredBssidList: std::ptr::null_mut(),
        dot11BssType: dot11_BSS_type_infrastructure,
        dwFlags: 0,
    };
    // SAFETY: `profile_w` stays pinned across `WlanConnect`.
    let conn_rc = unsafe { WlanConnect(handle, iface, &raw const params, None) };
    if conn_rc != ERROR_SUCCESS.0 {
        // SAFETY: Remove temporary profile on connect failure.
        let _ = unsafe { WlanDeleteProfile(handle, iface, &profile_w, None) };
        return Err(StaConnectError::connect(format!(
            "WlanConnect failed (win32={conn_rc})"
        )));
    }
    Ok(())
}

enum AttemptOutcome {
    Connected,
    FailedAttempt(Option<u32>),
    Cancelled,
}

fn wait_for_single_attempt(
    temporary: &str,
    handle: HANDLE,
    iface: &GUID,
    ssid: &str,
    deadline: Instant,
    acm: Option<&WlanAcmListener>,
    cancel: &AtomicBool,
) -> AttemptOutcome {
    let started = Instant::now();
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return AttemptOutcome::Cancelled;
        }
        if let Some((profile, cur_ssid)) = query_current_connection(handle, iface) {
            if profile == temporary && cur_ssid == ssid {
                return AttemptOutcome::Connected;
            }
        }
        if let Some(listener) = acm {
            let (completed_ssid, last_fail) = listener.snapshot_attempt_status();
            if completed_ssid.as_deref() == Some(ssid) {
                if let Some((profile, cur_ssid)) = query_current_connection(handle, iface) {
                    if profile == temporary && cur_ssid == ssid {
                        return AttemptOutcome::Connected;
                    }
                }
            }
            if let Some((fail_ssid, reason)) = last_fail {
                if fail_ssid == ssid || fail_ssid.is_empty() {
                    if reason == WLAN_REASON_CODE_USER_CANCELLED
                        && started.elapsed() < Duration::from_millis(600)
                    {
                        listener.clear_attempt_fail();
                    } else {
                        return AttemptOutcome::FailedAttempt(Some(reason));
                    }
                }
            }
            listener.wait_briefly(Duration::from_millis(200));
        } else {
            thread::sleep(Duration::from_millis(200));
        }
    }
    if let Some((profile, cur_ssid)) = query_current_connection(handle, iface) {
        if profile == temporary && cur_ssid == ssid {
            return AttemptOutcome::Connected;
        }
    }
    AttemptOutcome::FailedAttempt(None)
}

fn associate_with_retries(
    temporary: &str,
    handle: HANDLE,
    iface_guid: &GUID,
    ssid: &str,
    psk: &str,
    acm: Option<&WlanAcmListener>,
    cancel: &AtomicBool,
) -> Result<(), StaConnectError> {
    let total_deadline = Instant::now() + TOTAL_ASSOC_BUDGET;
    let mut target_ever_seen = false;
    let mut last_total_networks = 0usize;

    for attempt in 1..=MAX_CONNECT_ATTEMPTS {
        if Instant::now() >= total_deadline {
            break;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err(StaConnectError::connect("cancelled"));
        }

        let directed = attempt % 2 == 1;
        let (target_net, total_nets) =
            scan_for_target_ssid(handle, iface_guid, ssid, directed, acm, cancel);
        last_total_networks = total_nets;
        if let Some(net) = &target_net {
            target_ever_seen = true;
            eprintln!(
                "mtav1: wifi-sta visible attempt={attempt} sig={} auth={} cipher={} connectable={} reason={}",
                net.signal,
                auth_algo_name(net.auth),
                net.cipher.0,
                net.connectable,
                net.not_connectable_reason
            );
        } else {
            eprintln!(
                "mtav1: wifi-sta hidden attempt={attempt} directed={directed} total_nets={total_nets}"
            );
        }

        let security = security_for_network(target_net.as_ref());
        let non_broadcast = target_net.is_none();
        // Do not silently fall back to an open AP when a passphrase was supplied.
        if security == ProfileSecurity::Open && !psk.is_empty() {
            return Err(StaConnectError::connect("SoftAP security does not match sender"));
        }
        let xml = build_profile_xml(temporary, ssid, psk, security, non_broadcast);
        if let Some(listener) = acm {
            listener.clear_attempt_fail();
        }
        set_and_connect_profile(handle, iface_guid, temporary, &xml)?;

        let budget = if target_net.is_some() {
            VISIBLE_ATTEMPT_CONNECT_BUDGET
        } else {
            HIDDEN_ATTEMPT_CONNECT_BUDGET
        };
        let attempt_deadline = (Instant::now() + budget).min(total_deadline);
        match wait_for_single_attempt(temporary, handle, iface_guid, ssid, attempt_deadline, acm, cancel) {
            AttemptOutcome::Connected => return Ok(()),
            AttemptOutcome::Cancelled => return Err(StaConnectError::connect("cancelled")),
            AttemptOutcome::FailedAttempt(reason) => {
                eprintln!(
                    "mtav1: wifi-sta attempt={attempt} failed reason={}",
                    reason.map_or_else(|| "timeout".to_owned(), format_wlan_reason_code)
                );
                thread::sleep(Duration::from_millis(400));
            }
        }
    }

    let (last_conn_fail, last_scan_fail) = acm.map_or((None, None), WlanAcmListener::snapshot_diagnostics);
    if let Some(scan_rc) = last_scan_fail {
        eprintln!(
            "mtav1: wifi-sta last scan failure: {}",
            format_wlan_reason_code(scan_rc)
        );
    }
    let msg = format_failure_message(ssid, target_ever_seen, last_total_networks, last_conn_fail.as_ref());
    Err(StaConnectError::connect(msg))
}

fn format_failure_message(
    _ssid: &str,
    target_ever_seen: bool,
    total_networks: usize,
    last_conn_fail: Option<&(String, u32)>,
) -> String {
    if let Some((_, reason)) = last_conn_fail {
        return format!(
            "failed joining SoftAP (seen={target_ever_seen}, nets={total_networks}, reason={})",
            format_wlan_reason_code(*reason)
        );
    }
    if !target_ever_seen {
        return format!("SoftAP not visible in scan (nets={total_networks})");
    }
    "timed out joining SoftAP".to_owned()
}

fn wait_for_dhcp_ip(
    iface_guid: &GUID,
    _ssid: &str,
    cancel: &AtomicBool,
) -> Result<(Ipv4Addr, Ipv4Addr), StaConnectError> {
    let deadline = Instant::now() + DHCP_TIMEOUT;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(StaConnectError::connect("cancelled"));
        }
        if let Some(pair) = find_adapter_gateway(iface_guid) {
            return Ok(pair);
        }
        thread::sleep(Duration::from_millis(250));
    }
    eprintln!(
        "mtav1: wifi-sta DHCP IPv4 missing after 10s; falling back to {DEFAULT_WFD_GO_IP}"
    );
    Ok((Ipv4Addr::UNSPECIFIED, DEFAULT_WFD_GO_IP))
}

fn cleanup_wlan(
    handle: HANDLE,
    iface_guid: &GUID,
    temp_profile: &str,
    previous_profile: Option<&str>,
) {
    // SAFETY: Best-effort disconnect/delete/restore on valid handle + GUID.
    unsafe {
        if query_current_connection(handle, iface_guid)
            .is_some_and(|(prof, _)| prof == temp_profile)
        {
            let _ = WlanDisconnect(handle, iface_guid, None);
        }
        let w_temp = HSTRING::from(temp_profile);
        let _ = WlanDeleteProfile(handle, iface_guid, &w_temp, None);
        if let Some(prev) = previous_profile {
            let w_prev = HSTRING::from(prev);
            let params = WLAN_CONNECTION_PARAMETERS {
                wlanConnectionMode: wlan_connection_mode_profile,
                strProfile: PCWSTR(w_prev.as_ptr()),
                pDot11Ssid: std::ptr::null_mut(),
                pDesiredBssidList: std::ptr::null_mut(),
                dot11BssType: dot11_BSS_type_infrastructure,
                dwFlags: 0,
            };
            let _ = WlanConnect(handle, iface_guid, &raw const params, None);
        }
    }
}

fn format_guid_braced(g: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

fn find_adapter_gateway(iface_guid: &GUID) -> Option<(Ipv4Addr, Ipv4Addr)> {
    let target = format_guid_braced(iface_guid);
    let flags = GAA_FLAG_INCLUDE_PREFIX | GAA_FLAG_INCLUDE_GATEWAYS;
    let mut size: u32 = 32 * 1024;
    let mut buf: Vec<u64> = vec![0u64; (size as usize).div_ceil(std::mem::size_of::<u64>())];

    // SAFETY: Aligned buffer holds `IP_ADAPTER_ADDRESSES_LH` list.
    let rc = unsafe {
        GetAdaptersAddresses(
            AF_INET as u32,
            flags,
            std::ptr::null(),
            buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
            &raw mut size,
        )
    };
    let rc = if rc == ERROR_BUFFER_OVERFLOW {
        buf.resize((size as usize).div_ceil(std::mem::size_of::<u64>()), 0);
        // SAFETY: Resized aligned buffer.
        unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null(),
                buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>(),
                &raw mut size,
            )
        }
    } else {
        rc
    };
    if rc != 0 {
        return None;
    }

    let mut cur = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
    while !cur.is_null() {
        // SAFETY: Linked list resides within `buf`.
        let node = unsafe { &*cur };
        if node.OperStatus == IfOperStatusUp && !node.AdapterName.is_null() {
            // SAFETY: `AdapterName` is a valid NUL-terminated ASCII adapter GUID.
            let name = unsafe { CStr::from_ptr(node.AdapterName.cast()) }.to_string_lossy();
            if name.eq_ignore_ascii_case(&target) {
                let mut local = None;
                let mut ua = node.FirstUnicastAddress;
                while !ua.is_null() {
                    // SAFETY: `ua` lives inside `buf`.
                    let u = unsafe { &*ua };
                    // SAFETY: `lpSockaddr` points into `buf`.
                    if let Some(ip) = unsafe { sockaddr_ipv4(u.Address.lpSockaddr) } {
                        if !ip.is_link_local() && !ip.is_loopback() && !ip.is_unspecified() {
                            local = Some(ip);
                            break;
                        }
                    }
                    ua = u.Next;
                }
                if let Some(ip) = local {
                    let mut gw_ip = None;
                    let mut gw = node.FirstGatewayAddress;
                    while !gw.is_null() {
                        // SAFETY: `gw` lives inside `buf`.
                        let g = unsafe { &*gw };
                        // SAFETY: `lpSockaddr` points into `buf`.
                        if let Some(cand) = unsafe { sockaddr_ipv4(g.Address.lpSockaddr) } {
                            if !cand.is_unspecified() {
                                gw_ip = Some(cand);
                                break;
                            }
                        }
                        gw = g.Next;
                    }
                    return Some((ip, gw_ip.unwrap_or(DEFAULT_WFD_GO_IP)));
                }
            }
        }
        cur = node.Next;
    }
    None
}

unsafe fn sockaddr_ipv4(ptr: *const SOCKADDR) -> Option<Ipv4Addr> {
    if ptr.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees `ptr` is valid `SOCKADDR`.
    let family = unsafe { (*ptr).sa_family };
    if family != AF_INET {
        return None;
    }
    // SAFETY: `sa_family == AF_INET` implies `SOCKADDR_IN`.
    let sin = unsafe { ptr.cast::<SOCKADDR_IN>().read_unaligned() };
    // SAFETY: Reading initialized 4-byte IPv4 octets.
    let b = unsafe { sin.sin_addr.S_un.S_un_b };
    Some(Ipv4Addr::new(b.s_b1, b.s_b2, b.s_b3, b.s_b4))
}

fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

fn ssid_hex(ssid: &str) -> String {
    let mut hex = String::with_capacity(ssid.len() * 2);
    for b in ssid.as_bytes() {
        let _ = write!(hex, "{b:02X}");
    }
    hex
}

fn build_profile_xml(
    profile: &str,
    ssid: &str,
    psk: &str,
    security: ProfileSecurity,
    non_broadcast: bool,
) -> String {
    let profile = xml_escape(profile);
    let escaped_name = xml_escape(ssid);
    let escaped_psk = xml_escape(psk);
    let hex = ssid_hex(ssid);
    let security_xml = match security {
        ProfileSecurity::Wpa2Psk => format!(
            r"<authEncryption>
                <authentication>WPA2PSK</authentication>
                <encryption>AES</encryption>
                <useOneX>false</useOneX>
            </authEncryption>
            <sharedKey>
                <keyType>passPhrase</keyType>
                <protected>false</protected>
                <keyMaterial>{escaped_psk}</keyMaterial>
            </sharedKey>"
        ),
        ProfileSecurity::Wpa3Sae => format!(
            r"<authEncryption>
                <authentication>WPA3SAE</authentication>
                <encryption>AES</encryption>
                <useOneX>false</useOneX>
            </authEncryption>
            <sharedKey>
                <keyType>passPhrase</keyType>
                <protected>false</protected>
                <keyMaterial>{escaped_psk}</keyMaterial>
            </sharedKey>"
        ),
        ProfileSecurity::Open => r"<authEncryption>
                <authentication>open</authentication>
                <encryption>none</encryption>
                <useOneX>false</useOneX>
            </authEncryption>"
            .to_owned(),
    };
    format!(
        r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
    <name>{profile}</name>
    <SSIDConfig>
        <SSID>
            <hex>{hex}</hex>
            <name>{escaped_name}</name>
        </SSID>
        <nonBroadcast>{non_broadcast}</nonBroadcast>
    </SSIDConfig>
    <connectionType>ESS</connectionType>
    <connectionMode>manual</connectionMode>
    <MSM>
        <security>
            {security_xml}
        </security>
    </MSM>
</WLANProfile>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_net(security_enabled: bool, auth: DOT11_AUTH_ALGORITHM) -> AvailableNetworkSummary {
        AvailableNetworkSummary {
            ssid: "DIRECT-Test".into(),
            signal: 80,
            bssids: 1,
            security_enabled,
            auth,
            cipher: DOT11_CIPHER_ALGORITHM(0),
            connectable: true,
            not_connectable_reason: 0,
        }
    }

    #[test]
    fn builds_wpa2_wpa3_and_open_profile_xml() {
        let wpa2 = build_profile_xml("Windrop-test", "DIRECT-A&B", "p@ss<1>\"'2", ProfileSecurity::Wpa2Psk, true);
        assert!(wpa2.contains("<name>Windrop-test</name>"));
        assert!(wpa2.contains("<name>DIRECT-A&amp;B</name>"));
        assert!(wpa2.contains("<hex>4449524543542D412642</hex>"));
        assert!(wpa2.contains("<keyMaterial>p@ss&lt;1&gt;&quot;&apos;2</keyMaterial>"));
        assert!(wpa2.contains("<authentication>WPA2PSK</authentication>"));
        assert!(wpa2.contains("<nonBroadcast>true</nonBroadcast>"));

        let wpa3 = build_profile_xml("Windrop-test", "DIRECT-X", "12345678", ProfileSecurity::Wpa3Sae, false);
        assert!(wpa3.contains("<authentication>WPA3SAE</authentication>"));
        assert!(wpa3.contains("<encryption>AES</encryption>"));
        assert!(wpa3.contains("<keyMaterial>12345678</keyMaterial>"));
        assert!(wpa3.contains("<nonBroadcast>false</nonBroadcast>"));

        let open = build_profile_xml("Windrop-test", "DIRECT-Open", "", ProfileSecurity::Open, true);
        assert!(open.contains("<authentication>open</authentication>"));
        assert!(open.contains("<encryption>none</encryption>"));
        assert!(!open.contains("<sharedKey>"));
        assert!(open.contains("<nonBroadcast>true</nonBroadcast>"));
    }

    #[test]
    fn selects_security_from_available_network() {
        assert_eq!(security_for_network(None), ProfileSecurity::Wpa2Psk);
        assert_eq!(
            security_for_network(Some(&sample_net(true, DOT11_AUTH_ALGO_RSNA_PSK))),
            ProfileSecurity::Wpa2Psk
        );
        assert_eq!(
            security_for_network(Some(&sample_net(true, DOT11_AUTH_ALGO_WPA3_SAE))),
            ProfileSecurity::Wpa3Sae
        );
        assert_eq!(
            security_for_network(Some(&sample_net(false, DOT11_AUTH_ALGO_RSNA_PSK))),
            ProfileSecurity::Open
        );
        assert_eq!(
            security_for_network(Some(&sample_net(true, DOT11_AUTH_ALGO_80211_OPEN))),
            ProfileSecurity::Open
        );
    }

    #[test]
    fn formats_known_and_unknown_wlan_reason_codes() {
        let not_avail = format_wlan_reason_code(WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE);
        assert!(not_avail.contains("NETWORK_NOT_AVAILABLE"));
        let key_mismatch = format_wlan_reason_code(WLAN_REASON_CODE_KEY_MISMATCH);
        assert!(key_mismatch.contains("KEY_MISMATCH"));
        let unknown = format_wlan_reason_code(0x1234_5678);
        assert_eq!(unknown, "WLAN_REASON (0x12345678)");
    }
}
