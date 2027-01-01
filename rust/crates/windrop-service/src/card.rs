// SPDX-License-Identifier: GPL-2.0-only
//! Windows PnP Wi-Fi adapter discovery, driver binding, serialized bind tracking,
//! vendor INF lookup, and device restart.
//!
//! Ports `app/service/Card.cs` and `app/service/CardBindings.cs`.

use crate::card_catalog::{
    self, builtin_profiles, hardware_id_of, manual_models, manual_profile, match_active,
    parse_pnp_id, AdapterProfile, RadioBusKind,
};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime};
use thiserror::Error;
use uuid::Uuid;

/// Errors raised when binding a driver or restarting a PnP Wi-Fi device.
#[derive(Debug, Clone, Error)]
pub enum CardError {
    #[error("{message}")]
    Bind { message: String, code: Option<u32> },
    #[error("Windows is still binding {pending_inf}; try {requested_inf} again after it finishes")]
    BindContention {
        pending_inf: String,
        requested_inf: String,
    },
    #[error("could not restart the Wi-Fi device: {0}")]
    Restart(String),
}

/// Snapshot of a matched Wi-Fi adapter and its currently bound Windows driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardInfo {
    pub instance_id: String,
    pub hardware_id: String,
    pub service: String,
    pub inf_path: String,
    pub profile: AdapterProfile,
    pub provider: String,
    pub problem: u32,
    pub network_interface_id: Option<Uuid>,
    pub started: bool,
}

/// A PCI or USB device that may be a Wi-Fi card, for manual selection in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardCandidate {
    pub hardware_id: String,
    pub name: String,
    pub recognized: bool,
}

/// User's manual card override (Settings -> "Wi-Fi card"): a PCI/USB hardware ID and a `ManualModels` key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManualCardSelection {
    pub hardware_id: String,
    pub model: String,
}

static MANUAL_SELECTION: OnceLock<RwLock<ManualCardSelection>> = OnceLock::new();
static GLOBAL_BINDINGS: OnceLock<CardBindings> = OnceLock::new();

fn manual_lock() -> &'static RwLock<ManualCardSelection> {
    MANUAL_SELECTION.get_or_init(|| RwLock::new(ManualCardSelection::default()))
}

fn global_bindings() -> &'static CardBindings {
    GLOBAL_BINDINGS.get_or_init(CardBindings::new)
}

/// Sets the user's manual card override used by [`find`] when no catalog card matches.
pub fn set_manual_selection(hardware_id: impl Into<String>, model: impl Into<String>) {
    if let Ok(mut guard) = manual_lock().write() {
        guard.hardware_id = hardware_id.into();
        guard.model = model.into();
    }
}

/// Returns the current manual card override.
pub fn manual_selection() -> ManualCardSelection {
    manual_lock().read().map(|g| g.clone()).unwrap_or_default()
}

/// Device IDs (PCI DEV / USB PID) of all active catalog profiles.
pub fn active_device_ids() -> Vec<String> {
    builtin_profiles()
        .into_iter()
        .filter(|p| p.active)
        .map(|p| p.device_id)
        .collect()
}

/// A composite USB device's interface child (`USB\VID_..&PID_..&MI_00`), not the
/// device node a driver for the whole adapter binds to.
pub fn is_usb_interface_child(instance_id: &str) -> bool {
    contains_ascii_ci(instance_id, "&MI_")
}

/// Whether the card's bound Windows service matches the profile's proxy service.
pub fn taken_by_proxy(card: &CardInfo) -> bool {
    card.service
        .eq_ignore_ascii_case(&card.profile.proxy_service)
}

/// Bound to windrop's proxy, running or not. The INF name says nothing (`oemNN.inf`),
/// so the proxy INF's Provider tells it apart even when the proxy failed to start.
pub fn bound_to_proxy(card: &CardInfo) -> bool {
    taken_by_proxy(card)
        || card
            .provider
            .eq_ignore_ascii_case(&card.profile.proxy_provider)
}

/// Our proxy, or a binding whose provider says so even if its service is not running yet.
/// For USB this still tells libwdi/Zadig's WinUSB (same service name) apart by its provider.
pub fn bound_to_our_proxy(card: &CardInfo) -> bool {
    taken_by_our_proxy(card)
        || card
            .provider
            .eq_ignore_ascii_case(&card.profile.proxy_provider)
}

/// Bound to windrop's own proxy specifically. WinUSB is shared with libwdi/Zadig
/// and other USB devices, so USB cards must also match `proxy_provider`.
pub fn taken_by_our_proxy(card: &CardInfo) -> bool {
    taken_by_proxy(card)
        && (card.profile.bus != RadioBusKind::Usb
            || card
                .provider
                .eq_ignore_ascii_case(&card.profile.proxy_provider))
}

/// Whether this exact instance already has the requested native INF attached.
pub fn vendor_driver_bound(card: Option<&CardInfo>, instance_id: &str, inf: &str) -> bool {
    let Some(card) = card else {
        return false;
    };
    !card.service.is_empty()
        && !card.inf_path.is_empty()
        && card.instance_id.eq_ignore_ascii_case(instance_id)
        && file_name_str(&card.inf_path).eq_ignore_ascii_case(file_name_str(inf))
        && !bound_to_our_proxy(card)
}

/// A bound INF and a successfully started device are separate PnP states.
pub fn vendor_driver_started(card: Option<&CardInfo>, instance_id: &str, inf: &str) -> bool {
    card.is_some_and(|c| c.started && c.problem == 0)
        && vendor_driver_bound(card, instance_id, inf)
}

/// Entry representing a published INF file candidate in `%SystemRoot%\INF`.
#[derive(Debug, Clone)]
pub struct InfCandidate {
    pub path: String,
    pub text: String,
    pub written: SystemTime,
}

/// Of `infs`, returns the newest network (`Class=Net`) INF that names the card's
/// hardware ID and is not windrop's own; returns `""` when none matches.
pub fn pick_vendor_inf(infs: &[InfCandidate], profile: &AdapterProfile) -> String {
    let hardware_id = profile.hardware_id();
    let proxy_stem = profile.proxy_inf_stem();
    let net_re = net_class_regex();

    infs.iter()
        .filter(|item| {
            !item.text.is_empty()
                && contains_hardware_id_boundary(&item.text, &hardware_id)
                && net_re.is_match(&item.text)
                && (proxy_stem.is_empty() || !contains_ascii_ci(&item.text, proxy_stem))
                && (profile.proxy_provider.is_empty()
                    || !contains_ascii_ci(&item.text, &profile.proxy_provider))
                && !contains_ascii_ci(&item.text, "windrop-wlan")
        })
        .max_by_key(|item| item.written)
        .map(|item| item.path.clone())
        .unwrap_or_default()
}

/// Scans `%SystemRoot%\INF\oem*.inf` for the newest vendor network INF matching `profile`.
pub fn find_vendor_inf_in_store(profile: &AdapterProfile) -> String {
    let inf_dir = Path::new(&windows_dir()).join("INF");
    let Ok(entries) = std::fs::read_dir(&inf_dir) else {
        return String::new();
    };
    let mut infs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.to_ascii_lowercase().starts_with("oem")
            || !name_str.to_ascii_lowercase().ends_with(".inf")
        {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_point(&meta) {
            continue;
        }
        let Ok(raw) = std::fs::read(&path) else {
            continue;
        };
        let text = decode_inf_bytes(&raw);
        let written = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        infs.push(InfCandidate {
            path: path.to_string_lossy().into_owned(),
            text,
            written,
        });
    }
    pick_vendor_inf(&infs, profile)
}

/// Tracks in-flight PnP driver bind operations per hardware ID so concurrent or
/// timed-out binds never race on the same adapter.
#[derive(Debug, Default)]
pub struct CardBindings {
    pending: Mutex<HashMap<String, PendingBind>>,
}

type BindState = Arc<(Mutex<Option<Result<(), CardError>>>, Condvar)>;

#[derive(Debug, Clone)]
struct PendingBind {
    inf: String,
    state: BindState,
}

impl CardBindings {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the INF path currently being bound for `hardware_id` if still running.
    pub fn pending(&self, hardware_id: &str) -> Option<String> {
        let key = hardware_id.to_ascii_uppercase();
        let map = self.pending.lock().ok()?;
        let entry = map.get(&key)?;
        let done = entry.state.0.lock().ok()?;
        if done.is_none() {
            Some(entry.inf.clone())
        } else {
            None
        }
    }

    /// Serializes a driver bind per `hardware_id`.
    ///
    /// - If a bind for the same `hardware_id` and a *different* `inf` is still running,
    ///   returns [`CardError::BindContention`] immediately.
    /// - If a bind for the *same* `inf` is still running, awaits that in-flight bind up to `timeout`.
    /// - Otherwise starts `bind_fn` on a background thread and waits up to `timeout`.
    ///   If `timeout` elapses while the bind is still running, returns `Ok(())` so the caller
    ///   can inspect which driver owns the card (matching `CardBindings.cs`).
    pub fn run<F>(
        &self,
        hardware_id: &str,
        inf: &str,
        timeout: Duration,
        bind_fn: F,
    ) -> Result<(), CardError>
    where
        F: FnOnce() -> Result<(), CardError> + Send + 'static,
    {
        let key = hardware_id.to_ascii_uppercase();
        let state = {
            let mut map = self.pending.lock().map_err(|_| CardError::Bind {
                message: "card bindings lock poisoned".to_string(),
                code: None,
            })?;

            if let Some(existing) = map.get(&key) {
                let is_running = existing
                    .state
                    .0
                    .lock()
                    .map(|g| g.is_none())
                    .unwrap_or(false);
                if is_running {
                    if !existing.inf.eq_ignore_ascii_case(inf) {
                        return Err(CardError::BindContention {
                            pending_inf: file_name_str(&existing.inf).to_string(),
                            requested_inf: file_name_str(inf).to_string(),
                        });
                    }
                    existing.state.clone()
                } else {
                    Self::spawn_into(&mut map, key, inf, bind_fn)
                }
            } else {
                Self::spawn_into(&mut map, key, inf, bind_fn)
            }
        };

        let (lock, cvar) = &*state;
        let guard = lock.lock().map_err(|_| CardError::Bind {
            message: "card bind state lock poisoned".to_string(),
            code: None,
        })?;
        let (guard, _wait_res) = cvar
            .wait_timeout_while(guard, timeout, |result| result.is_none())
            .map_err(|_| CardError::Bind {
                message: "card bind condvar wait poisoned".to_string(),
                code: None,
            })?;

        match &*guard {
            Some(result) => result.clone(),
            None => Ok(()),
        }
    }

    fn spawn_into<F>(
        map: &mut HashMap<String, PendingBind>,
        key: String,
        inf: &str,
        bind_fn: F,
    ) -> BindState
    where
        F: FnOnce() -> Result<(), CardError> + Send + 'static,
    {
        let state = Arc::new((Mutex::new(None), Condvar::new()));
        map.insert(
            key,
            PendingBind {
                inf: inf.to_string(),
                state: state.clone(),
            },
        );
        let worker_state = state.clone();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(bind_fn))
                .unwrap_or_else(|_| {
                    Err(CardError::Bind {
                        message: "driver bind worker panicked".to_string(),
                        code: None,
                    })
                });
            let (lock, cvar) = &*worker_state;
            if let Ok(mut guard) = lock.lock() {
                *guard = Some(outcome);
            }
            cvar.notify_all();
        });
        state
    }
}

/// Returns the INF currently being bound for `hardware_id` in the global tracker, if any.
pub fn pending_bind(hardware_id: &str) -> Option<String> {
    global_bindings().pending(hardware_id)
}

/// Binds `inf` to `hardware_id` using `UpdateDriverForPlugAndPlayDevicesW(INSTALLFLAG_FORCE)`.
pub fn bind(hardware_id: &str, inf: &str, timeout: Option<Duration>) -> Result<(), CardError> {
    let hw = hardware_id.to_string();
    let inf_owned = inf.to_string();
    let wait = timeout.unwrap_or_else(|| Duration::from_secs(45));
    global_bindings().run(hardware_id, inf, wait, move || {
        bind_driver_platform(&hw, &inf_owned)
    })
}

/// Binds `inf` to a single PnP device instance (`DiInstallDevice` on `SetupDiOpenDeviceInfoW`),
/// leaving any other adapter sharing the same PCI hardware ID untouched and failing closed if
/// the target instance is missing or unplugged.
pub fn bind_instance(
    instance_id: &str,
    inf: &str,
    timeout: Option<Duration>,
) -> Result<(), CardError> {
    let inst = instance_id.to_string();
    let inf_owned = inf.to_string();
    let wait = timeout.unwrap_or_else(|| Duration::from_secs(45));
    global_bindings().run(instance_id, inf, wait, move || {
        bind_driver_instance_platform(&inst, &inf_owned)
    })
}

/// Restarts the card through `pnputil.exe /restart-device <instance_id>`.
pub fn restart(instance_id: &str) -> Result<bool, CardError> {
    restart_platform(instance_id)
}

/// Finds the active card to drive: catalog match first, then user's manual selection.
pub fn find_with_plugins(
    instance_id: Option<&str>,
    plugins: &[AdapterProfile],
) -> Option<CardInfo> {
    platform::find_with_plugins(instance_id, plugins)
}
pub fn find(instance_id: Option<&str>) -> Option<CardInfo> {
    find_platform(instance_id)
}

/// Eject a Realtek USB adapter's driver-CD mode back to its Wi-Fi function so a
/// card power-cycled while taken by WinUSB is found again. False when none.
pub fn switch_realtek_cd_mode() -> bool {
    switch_realtek_cd_mode_platform()
}

/// Enumerates PCI/USB network controller candidates for manual selection in Settings.
pub fn candidates() -> Vec<CardCandidate> {
    candidates_platform()
}

/// Returns the Windows network interface GUID (`NetCfgInstanceId`) of `instance_id`.
pub fn network_interface_id(instance_id: &str) -> Option<Uuid> {
    driver_info_platform(instance_id).2
}

// ---------------------------------------------------------------------------
// Helpers (platform-independent)
// ---------------------------------------------------------------------------

fn net_class_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?im)^\s*Class\s*=\s*"?Net"?\s*(;.*)?$"#).expect("valid Class=Net regex")
    })
}

fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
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

fn contains_hardware_id_boundary(text: &str, hardware_id: &str) -> bool {
    if hardware_id.is_empty() {
        return false;
    }
    let h = text.as_bytes();
    let n = hardware_id.as_bytes();
    if n.len() > h.len() {
        return false;
    }
    for idx in 0..=h.len() - n.len() {
        if h[idx..idx + n.len()].eq_ignore_ascii_case(n) {
            let next = h.get(idx + n.len()).copied();
            if !matches!(next, Some(b) if b.is_ascii_hexdigit()) {
                return true;
            }
        }
    }
    false
}

fn file_name_str(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

fn decode_inf_bytes(raw: &[u8]) -> String {
    if raw.len() >= 2 && raw[0] == 0xFF && raw[1] == 0xFE {
        let u16s: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let u16s: Vec<u16> = raw[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    String::from_utf8_lossy(raw).into_owned()
}

fn windows_dir() -> String {
    std::env::var("SystemRoot")
        .or_else(|_| std::env::var("WINDIR"))
        .unwrap_or_else(|_| r"C:\Windows".to_string())
}

#[cfg(windows)]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[cfg(not(windows))]
fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

fn matches_manual_hardware_prefix(instance_id: &str, manual_hw: &str) -> bool {
    if manual_hw.is_empty() {
        return false;
    }
    let id = instance_id.as_bytes();
    let hw = manual_hw.as_bytes();
    if id.len() < hw.len() || !id[..hw.len()].eq_ignore_ascii_case(hw) {
        return false;
    }
    id.len() == hw.len() || matches!(id[hw.len()], b'&' | b'\\')
}

// ---------------------------------------------------------------------------
// Windows PnP / SetupAPI / Registry / pnputil implementation
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_Status, SetupDiBuildDriverInfoList, SetupDiCreateDeviceInfoList,
        SetupDiDestroyDeviceInfoList, SetupDiDestroyDriverInfoList, SetupDiEnumDeviceInfo,
        SetupDiEnumDriverInfoW, SetupDiGetClassDevsW, SetupDiGetDeviceInstallParamsW,
        SetupDiGetDeviceInstanceIdW, SetupDiGetDeviceRegistryPropertyW, SetupDiOpenDeviceInfoW,
        SetupDiSetDeviceInstallParamsW, DIGCF_ALLCLASSES, DIGCF_PRESENT, DI_ENUMSINGLEINF,
        DI_FLAGSEX_ALLOWEXCLUDEDDRVS, DI_QUIETINSTALL, DN_STARTED, HDEVINFO,
        SPDIT_COMPATDRIVER, SPDRP_CLASS, SPDRP_DEVICEDESC, SPDRP_FRIENDLYNAME, SPDRP_SERVICE,
        SP_DEVINFO_DATA, SP_DEVINSTALL_PARAMS_W, SP_DRVINFO_DATA_V2_W,
        CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
    };
    use windows_sys::Win32::Devices::Usb::{
        WinUsb_Free, WinUsb_Initialize, WinUsb_ReadPipe, WinUsb_SetPipePolicy,
        WinUsb_WritePipe, PIPE_TRANSFER_TIMEOUT, WINUSB_INTERFACE_HANDLE,
    };
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
        REG_EXPAND_SZ, REG_SZ,
    };

    const INSTALLFLAG_FORCE: u32 = 0x1;
    const DIIDFLAG_NOFINISHINSTALLUI: u32 = 0x2;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;

    /// `{4d36e972-e325-11ce-bfc1-08002be10318}` — Windows Net device setup class GUID.
    const NET_CLASS_GUID: GUID = GUID {
        data1: 0x4d36_e972,
        data2: 0xe325,
        data3: 0x11ce,
        data4: [0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18],
    };

    const ZERO_GUID: GUID = GUID {
        data1: 0,
        data2: 0,
        data3: 0,
        data4: [0; 8],
    };

    /// `{a5dcbf10-6530-11d2-901f-00c04fb951ed}` — USB device interface GUID.
    const USB_DEVICE_GUID: GUID = GUID {
        data1: 0xa5dc_bf10,
        data2: 0x6530,
        data3: 0x11d2,
        data4: [0x90, 0x1f, 0x00, 0xc0, 0x4f, 0xb9, 0x51, 0xed],
    };

    #[link(name = "newdev")]
    extern "system" {
        fn UpdateDriverForPlugAndPlayDevicesW(
            hwndparent: isize,
            hardwareid: *const u16,
            fullinfpath: *const u16,
            installflags: u32,
            brebootrequired: *mut i32,
        ) -> i32;
        fn DiInstallDevice(
            hwndparent: isize,
            deviceinfoset: HDEVINFO,
            deviceinfodata: *mut SP_DEVINFO_DATA,
            driverinfodata: *mut SP_DRVINFO_DATA_V2_W,
            flags: u32,
            needreboot: *mut i32,
        ) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    /// Eject the Realtek driver-CD volume so a power-cycled USB adapter switches
    /// back to its Wi-Fi function (usb_modeswitch's StandardEject for 0bda:1a2b).
    /// Targets only the RTK Driver Storage CD, identified by its storage device
    /// descriptor, never another CD. Returns true once a supported card appears.
    pub fn switch_realtek_cd_mode() -> bool {
        use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        use windows_sys::Win32::System::IO::DeviceIoControl;

        const GENERIC_READ: u32 = 0x8000_0000;
        const GENERIC_WRITE: u32 = 0x4000_0000;
        const SHARE_RW: u32 = 0x3;
        const OPEN_EXISTING: u32 = 0x3;
        const DRIVE_CDROM: u32 = 0x5;
        const FSCTL_LOCK_VOLUME: u32 = 0x9_0018;
        const FSCTL_DISMOUNT_VOLUME: u32 = 0x9_0020;
        const IOCTL_STORAGE_EJECT_MEDIA: u32 = 0x2D_4808;
        const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x2D_1400;

        // Only switch when a Realtek USB adapter is actually in driver-CD mode
        // (0bda:1a2b); never eject an unrelated Realtek driver CD.
        let Some(instance) = realtek_cd_mode_instance() else {
            return false;
        };
        // When the modified Windrop WinUSB package is already bound to the
        // ZeroCD identity, there is no CD-ROM handle to eject. Drive the same
        // SCSI START STOP UNIT command over WinUSB directly, as usb_modeswitch
        // does for 0bda:1a2b.
        if eject_realtek_winusb(&instance) {
            return wait_for_supported_card(Duration::from_secs(10));
        }
        let drives = unsafe { GetLogicalDrives() };
        for i in 0..26u32 {
            if drives & (1 << i) == 0 {
                continue;
            }
            let letter = (b'A' + i as u8) as char;
            let root = to_wide(&format!("{letter}:\\"));
            if unsafe { GetDriveTypeW(root.as_ptr()) } != DRIVE_CDROM {
                continue;
            }
            let volume = to_wide(&format!("\\\\.\\{letter}:"));
            let h = unsafe {
                CreateFileW(volume.as_ptr(), GENERIC_READ, SHARE_RW, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
            };
            if h == INVALID_HANDLE_VALUE {
                continue;
            }
            let is_rtk = unsafe {
                let query = [0u8; 8]; // StorageDeviceProperty, PropertyStandardQuery
                let mut buf = [0u8; 1024];
                let mut returned = 0u32;
                let ok = DeviceIoControl(
                    h,
                    IOCTL_STORAGE_QUERY_PROPERTY,
                    query.as_ptr() as *const _,
                    query.len() as u32,
                    buf.as_mut_ptr() as *mut _,
                    buf.len() as u32,
                    &mut returned,
                    std::ptr::null_mut(),
                );
                let mut result = false;
                if ok != 0 {
                    let vendor_off = u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]) as usize;
                    let product_off = u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]) as usize;
                    let vendor = descriptor_string(&buf, vendor_off);
                    let product = descriptor_string(&buf, product_off);
                    result = contains_ascii_ci(&vendor, "RTK") && contains_ascii_ci(&product, "Driver Storage");
                }
                CloseHandle(h);
                result
            };
            if !is_rtk {
                continue;
            }
            let h = unsafe {
                CreateFileW(volume.as_ptr(), GENERIC_READ | GENERIC_WRITE, SHARE_RW, std::ptr::null(), OPEN_EXISTING, 0, std::ptr::null_mut())
            };
            if h == INVALID_HANDLE_VALUE {
                return false;
            }
            unsafe {
                let mut returned = 0u32;
                DeviceIoControl(h, FSCTL_LOCK_VOLUME, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
                DeviceIoControl(h, FSCTL_DISMOUNT_VOLUME, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
                DeviceIoControl(h, IOCTL_STORAGE_EJECT_MEDIA, std::ptr::null(), 0, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut());
                CloseHandle(h);
            }
            return wait_for_supported_card(Duration::from_secs(10));
        }
        false
    }

    fn wait_for_supported_card(timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if find(None).is_some() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        find(None).is_some()
    }

    /// The first present USB interface path for `instance`, or empty.
    fn usb_device_interface_path(instance: &str) -> Vec<u16> {
        let device_w = to_wide(instance);
        let mut len = 0u32;
        let cr = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                &USB_DEVICE_GUID,
                device_w.as_ptr(),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != 0 || len <= 1 {
            return Vec::new();
        }
        let mut buf = vec![0u16; len as usize];
        let cr = unsafe {
            CM_Get_Device_Interface_ListW(
                &USB_DEVICE_GUID,
                device_w.as_ptr(),
                buf.as_mut_ptr(),
                len,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != 0 {
            return Vec::new();
        }
        let Some(end) = buf.iter().position(|&c| c == 0) else {
            return Vec::new();
        };
        if end == 0 {
            return Vec::new();
        }
        buf.truncate(end + 1);
        buf
    }

    /// `usb_modeswitch` StandardEject over an already-bound WinUSB interface.
    /// The 0bda:1a2b driver-CD node exposes one bulk mass-storage interface:
    /// OUT 0x05, IN 0x84. True once the command is sent: the adapter may leave the
    /// bus before it answers, so the caller waits for the Wi-Fi card instead.
    fn eject_realtek_winusb(instance: &str) -> bool {
        let path = usb_device_interface_path(instance);
        if path.is_empty() {
            return false;
        }
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut winusb: WINUSB_INTERFACE_HANDLE = std::ptr::null_mut();
        if unsafe { WinUsb_Initialize(handle, &mut winusb) } == 0 {
            unsafe { CloseHandle(handle) };
            return false;
        }
        let out_pipe = 0x05u8;
        let in_pipe = 0x84u8;
        let timeout_ms = 2000u32;
        unsafe {
            WinUsb_SetPipePolicy(
                winusb,
                out_pipe,
                PIPE_TRANSFER_TIMEOUT,
                std::mem::size_of::<u32>() as u32,
                (&timeout_ms as *const u32).cast(),
            );
            WinUsb_SetPipePolicy(
                winusb,
                in_pipe,
                PIPE_TRANSFER_TIMEOUT,
                std::mem::size_of::<u32>() as u32,
                (&timeout_ms as *const u32).cast(),
            );
        }
        let cbw = scsi_start_stop_eject_cbw(0x8851_2a2b);
        let mut sent = 0u32;
        let wrote = unsafe {
            WinUsb_WritePipe(
                winusb,
                out_pipe,
                cbw.as_ptr(),
                cbw.len() as u32,
                &mut sent,
                std::ptr::null(),
            )
        };
        let mut csw = [0u8; 13];
        let mut got = 0u32;
        let issued = wrote != 0 && sent == cbw.len() as u32;
        unsafe {
            if issued {
                WinUsb_ReadPipe(
                    winusb,
                    in_pipe,
                    csw.as_mut_ptr(),
                    csw.len() as u32,
                    &mut got,
                    std::ptr::null(),
                );
            }
            WinUsb_Free(winusb);
            CloseHandle(handle);
        }
        issued
    }

    fn scsi_start_stop_eject_cbw(tag: u32) -> [u8; 31] {
        let mut cbw = [0u8; 31];
        cbw[0..4].copy_from_slice(&0x4342_5355u32.to_le_bytes()); // "USBC"
        cbw[4..8].copy_from_slice(&tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&0u32.to_le_bytes()); // no data
        cbw[12] = 0; // host to device
        cbw[13] = 0; // LUN 0
        cbw[14] = 6; // CDB length
        cbw[15] = 0x1b; // SCSI START STOP UNIT
        cbw[19] = 0x02; // LoEj=1, Start=0: eject
        cbw
    }

    #[cfg(test)]
    #[test]
    fn realtek_zero_cd_cbw_is_scsi_start_stop_eject() {
        let cbw = scsi_start_stop_eject_cbw(0x8851_2a2b);
        assert_eq!(&cbw[0..4], b"USBC");
        assert_eq!(&cbw[4..8], &0x8851_2a2bu32.to_le_bytes());
        assert_eq!(&cbw[8..12], &0u32.to_le_bytes());
        assert_eq!(cbw[12], 0);
        assert_eq!(cbw[13], 0);
        assert_eq!(cbw[14], 6);
        assert_eq!(cbw[15], 0x1b);
        assert_eq!(cbw[19], 0x02);
    }

    fn descriptor_string(buf: &[u8], offset: usize) -> String {
        if offset == 0 || offset >= buf.len() {
            return String::new();
        }
        let end = buf[offset..].iter().position(|&b| b == 0).map(|p| offset + p).unwrap_or(buf.len());
        String::from_utf8_lossy(&buf[offset..end]).into_owned()
    }

    /// True when a Realtek USB adapter sits in driver-CD mode (USB\VID_0BDA&PID_1A2B).
    /// Gates the eject so an unrelated Realtek driver CD is never touched.
    fn realtek_cd_mode_instance() -> Option<String> {
        let bus_w = to_wide("USB");
        let set = unsafe {
            SetupDiGetClassDevsW(
                std::ptr::null(),
                bus_w.as_ptr(),
                std::ptr::null_mut(),
                DIGCF_PRESENT | DIGCF_ALLCLASSES,
            )
        };
        if set == 0 || set == INVALID_HANDLE_VALUE as isize {
            return None;
        }
        let mut found = None;
        let mut idx = 0u32;
        loop {
            let mut data = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ClassGuid: ZERO_GUID,
                DevInst: 0,
                Reserved: 0,
            };
            if unsafe { SetupDiEnumDeviceInfo(set, idx, &mut data) } == 0 {
                break;
            }
            idx += 1;
            let id = dev_instance_id(set, &mut data);
            if id.to_ascii_uppercase().starts_with("USB\\VID_0BDA&PID_1A2B") {
                found = Some(id);
                break;
            }
        }
        unsafe {
            SetupDiDestroyDeviceInfoList(set);
        }
        found
    }

    fn guid_eq(a: GUID, b: GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    fn dev_instance_id(set: HDEVINFO, data: &mut SP_DEVINFO_DATA) -> String {
        let mut buf = [0u16; 512];
        let mut required = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceInstanceIdW(
                set,
                data,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut required,
            )
        };
        if ok == 0 {
            return String::new();
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn registry_property(set: HDEVINFO, data: &mut SP_DEVINFO_DATA, property: u32) -> String {
        let mut buf = [0u8; 1024];
        let mut reg_type = 0u32;
        let mut required = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                set,
                data,
                property,
                &mut reg_type,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut required,
            )
        };
        if ok == 0 || required < 2 {
            return String::new();
        }
        let byte_len = (required as usize).min(buf.len()) & !1;
        let u16s: Vec<u16> = buf[..byte_len]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        String::from_utf16_lossy(&u16s[..end])
    }

    fn read_reg_string(subkey: &str, value_name: &str) -> Option<String> {
        let subkey_w = to_wide(subkey);
        let value_w = to_wide(value_name);
        let mut hkey: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                subkey_w.as_ptr(),
                0,
                KEY_READ,
                &mut hkey,
            )
        };
        if status != 0 {
            return None;
        }
        struct KeyGuard(HKEY);
        impl Drop for KeyGuard {
            fn drop(&mut self) {
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
        let _guard = KeyGuard(hkey);

        let mut reg_type = 0u32;
        let mut size = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != 0 || size == 0 || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_w.as_ptr(),
                std::ptr::null(),
                &mut reg_type,
                buf.as_mut_ptr(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        let byte_len = (size as usize).min(buf.len()) & !1;
        let u16s: Vec<u16> = buf[..byte_len]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        Some(String::from_utf16_lossy(&u16s[..end]))
    }

    pub fn driver_info(instance_id: &str) -> (String, String, Option<Uuid>) {
        let enum_key = format!(r"SYSTEM\CurrentControlSet\Enum\{instance_id}");
        let Some(driver) = read_reg_string(&enum_key, "Driver") else {
            return (String::new(), String::new(), None);
        };
        let class_key = format!(r"SYSTEM\CurrentControlSet\Control\Class\{driver}");
        let inf = read_reg_string(&class_key, "InfPath")
            .filter(|s| !s.is_empty())
            .map(|inf_name| {
                Path::new(&windows_dir())
                    .join("INF")
                    .join(inf_name)
                    .to_string_lossy()
                    .into_owned()
            })
            .unwrap_or_default();
        let provider = read_reg_string(&class_key, "ProviderName").unwrap_or_default();
        let iface = read_reg_string(&class_key, "NetCfgInstanceId")
            .and_then(|s| Uuid::parse_str(s.trim()).ok());
        (inf, provider, iface)
    }

    /// The hardware ID a driver binds to: a USB interface function's own ID
    /// (USB\\VID_0BDA&PID_C820&MI_02), the card's own listed subsystem ID for
    /// WCN7850, otherwise the profile's ID.
    fn binding_hardware_id(instance_id: &str, profile: &AdapterProfile) -> String {
        if instance_id.len() > 4 && instance_id[..4].eq_ignore_ascii_case("USB\\") {
            if let Some(pos) = instance_id[4..].find('\\') {
                return instance_id[..4 + pos].to_ascii_uppercase();
            }
        }
        if profile.chip == card_catalog::ChipKind::QcaWcn7850 {
            if let Some(id) = card_catalog::wcn7850_verified_subsys_id(instance_id) {
                return id.to_string();
            }
        }
        profile.hardware_id()
    }

    /// Composite Realtek Wi-Fi+Bluetooth adapters (C820, B851) put WLAN on
    /// interface MI_02; return that function's instance and devnode.
    fn realtek_usb_wlan_function(
        set: HDEVINFO,
        profile: &AdapterProfile,
    ) -> Option<(String, SP_DEVINFO_DATA)> {
        if profile.bus != RadioBusKind::Usb
            || !profile.vendor_id.eq_ignore_ascii_case("0BDA")
            || !matches!(profile.device_id.to_ascii_uppercase().as_str(), "C820" | "B851")
        {
            return None;
        }
        let prefix = format!("USB\\VID_0BDA&PID_{}&MI_02", profile.device_id.to_ascii_uppercase());
        let mut idx = 0u32;
        loop {
            let mut data = SP_DEVINFO_DATA {
                cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                ClassGuid: ZERO_GUID,
                DevInst: 0,
                Reserved: 0,
            };
            if unsafe { SetupDiEnumDeviceInfo(set, idx, &mut data) } == 0 {
                return None;
            }
            idx += 1;
            let id = dev_instance_id(set, &mut data);
            let upper = id.to_ascii_uppercase();
            if upper == prefix
                || (upper.len() > prefix.len()
                    && upper.starts_with(prefix.as_str())
                    && upper.as_bytes()[prefix.len()] == b'\\')
            {
                return Some((id, data));
            }
        }
    }

    fn describe(
        set: HDEVINFO,
        data: &mut SP_DEVINFO_DATA,
        id: String,
        profile: AdapterProfile,
    ) -> CardInfo {
        let service = registry_property(set, data, SPDRP_SERVICE);
        let (inf_path, provider, network_interface_id) = driver_info(&id);
        let mut status = 0u32;
        let mut problem = 0u32;
        let has_status =
            unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, data.DevInst, 0) } == 0;
        let hardware_id = binding_hardware_id(&id, &profile);
        CardInfo {
            instance_id: id,
            hardware_id,
            service,
            inf_path,
            profile,
            provider,
            problem,
            network_interface_id,
            started: has_status && (status & DN_STARTED) != 0,
        }
    }

    pub fn find(instance_id: Option<&str>) -> Option<CardInfo> {
        find_with_plugins(instance_id, &[])
    }
    pub fn find_with_plugins(
        instance_id: Option<&str>,
        plugins: &[AdapterProfile],
    ) -> Option<CardInfo> {
        let manual_sel = manual_selection();

        // Pass 1: an explicit manual choice wins over automatic matching. Every bus
        // is scanned instead of stopping at the first automatic match, the card may
        // be one a profile (a radio plugin included) matches, and composite USB
        // adapters are redirected to their WLAN function the same way pass 2 does.
        if instance_id.is_none() && !manual_sel.hardware_id.is_empty() {
            if let Some(found) = find_by_manual(&manual_sel, plugins) {
                return Some(found);
            }
        }

        for bus in ["PCI", "USB"] {
            let bus_w = to_wide(bus);
            let set = unsafe {
                SetupDiGetClassDevsW(
                    std::ptr::null(),
                    bus_w.as_ptr(),
                    std::ptr::null_mut(),
                    DIGCF_PRESENT | DIGCF_ALLCLASSES,
                )
            };
            if set == 0 || set == INVALID_HANDLE_VALUE as isize {
                continue;
            }
            let mut idx = 0u32;
            let mut found: Option<CardInfo> = None;
            loop {
                let mut data = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ClassGuid: ZERO_GUID,
                    DevInst: 0,
                    Reserved: 0,
                };
                if unsafe { SetupDiEnumDeviceInfo(set, idx, &mut data) } == 0 {
                    break;
                }
                idx += 1;

                let id = dev_instance_id(set, &mut data);
                if let Some(target) = instance_id {
                    if !id.eq_ignore_ascii_case(target) {
                        continue;
                    }
                }
                // A composite USB adapter's interface child is skipped while
                // enumerating, so the parent is matched and redirected to the
                // Wi-Fi function (RTL8821CU MI_02). With an explicit instance
                // filter, the requested node itself must be considered: the
                // WinUSB package binds the MI_02 function, and Find(Some(MI_02))
                // is how the service waits for that bind to start.
                if instance_id.is_none() && is_usb_interface_child(&id) {
                    continue;
                }
                if let Some(profile) =
                    match_active(&id).or_else(|| card_catalog::match_profile(plugins, &id).cloned())
                {
                    // Drive the WLAN function (MI_02), leaving MI_00 Bluetooth on Windows.
                    let card = match realtek_usb_wlan_function(set, &profile) {
                        Some((cid, mut cdata)) => describe(set, &mut cdata, cid, profile),
                        None => describe(set, &mut data, id, profile),
                    };
                    found = Some(card);
                    break;
                }
            }
            unsafe {
                SetupDiDestroyDeviceInfoList(set);
            }
            if found.is_some() {
                return found;
            }
        }
        None
    }

    /// Pass 1 of [`Self::find_with_plugins`]: the user's manual card choice across
    /// every bus. A card the catalog matches is accepted too (plugins included), so
    /// a radio plugin card can be picked by hand; its declared manual model wins.
    fn find_by_manual(
        sel: &ManualCardSelection,
        plugins: &[AdapterProfile],
    ) -> Option<CardInfo> {
        for bus in ["PCI", "USB"] {
            let bus_w = to_wide(bus);
            let set = unsafe {
                SetupDiGetClassDevsW(
                    std::ptr::null(),
                    bus_w.as_ptr(),
                    std::ptr::null_mut(),
                    DIGCF_PRESENT | DIGCF_ALLCLASSES,
                )
            };
            if set == 0 || set == INVALID_HANDLE_VALUE as isize {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut data = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ClassGuid: ZERO_GUID,
                    DevInst: 0,
                    Reserved: 0,
                };
                if unsafe { SetupDiEnumDeviceInfo(set, idx, &mut data) } == 0 {
                    break;
                }
                idx += 1;

                let id = dev_instance_id(set, &mut data);
                if is_usb_interface_child(&id) {
                    continue;
                }
                if !matches_manual_hardware_prefix(&id, &sel.hardware_id) {
                    continue;
                }
                let profile = manual_profile(&id, &sel.model)
                    .or_else(|| match_active(&id))
                    .or_else(|| card_catalog::match_profile(plugins, &id).cloned());
                if let Some(profile) = profile {
                    let card = match realtek_usb_wlan_function(set, &profile) {
                        Some((cid, mut cdata)) => describe(set, &mut cdata, cid, profile),
                        None => describe(set, &mut data, id, profile),
                    };
                    unsafe {
                        SetupDiDestroyDeviceInfoList(set);
                    }
                    return Some(card);
                }
            }
            unsafe {
                SetupDiDestroyDeviceInfoList(set);
            }
        }
        None
    }

    pub fn candidates() -> Vec<CardCandidate> {
        let models = manual_models();
        let mut list = Vec::new();
        for (bus_name, bus_kind) in [("PCI", RadioBusKind::Pci), ("USB", RadioBusKind::Usb)] {
            let vendors: HashSet<&'static str> = models
                .iter()
                .filter(|m| m.bus == bus_kind)
                .map(|m| m.vendor_id)
                .collect();
            let bus_w = to_wide(bus_name);
            let set = unsafe {
                SetupDiGetClassDevsW(
                    std::ptr::null(),
                    bus_w.as_ptr(),
                    std::ptr::null_mut(),
                    DIGCF_PRESENT | DIGCF_ALLCLASSES,
                )
            };
            if set == 0 || set == INVALID_HANDLE_VALUE as isize {
                continue;
            }
            let mut idx = 0u32;
            loop {
                let mut data = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ClassGuid: ZERO_GUID,
                    DevInst: 0,
                    Reserved: 0,
                };
                if unsafe { SetupDiEnumDeviceInfo(set, idx, &mut data) } == 0 {
                    break;
                }
                idx += 1;

                let id = dev_instance_id(set, &mut data);
                if is_usb_interface_child(&id) {
                    continue;
                }
                let Some((b, v, d)) = parse_pnp_id(&id) else {
                    continue;
                };
                if !vendors.contains(v.as_str()) {
                    continue;
                }
                let recognized = match_active(&id).is_some();
                let class_name = registry_property(set, &mut data, SPDRP_CLASS);
                if !recognized
                    && !guid_eq(data.ClassGuid, NET_CLASS_GUID)
                    && !guid_eq(data.ClassGuid, ZERO_GUID)
                    && !class_name.eq_ignore_ascii_case("WinAwdlRadio")
                {
                    continue;
                }
                let mut name = registry_property(set, &mut data, SPDRP_FRIENDLYNAME);
                if name.is_empty() {
                    name = registry_property(set, &mut data, SPDRP_DEVICEDESC);
                }
                list.push(CardCandidate {
                    hardware_id: hardware_id_of(b, &v, &d),
                    name,
                    recognized,
                });
            }
            unsafe {
                SetupDiDestroyDeviceInfoList(set);
            }
        }
        list
    }

    pub fn bind_driver(hardware_id: &str, inf: &str) -> Result<(), CardError> {
        let hw_w = to_wide(hardware_id);
        let inf_w = to_wide(inf);
        let mut reboot = 0i32;
        let ok = unsafe {
            UpdateDriverForPlugAndPlayDevicesW(
                0,
                hw_w.as_ptr(),
                inf_w.as_ptr(),
                INSTALLFLAG_FORCE,
                &mut reboot,
            )
        };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            let io_err = std::io::Error::from_raw_os_error(err as i32);
            return Err(CardError::Bind {
                message: format!(
                    "binding {} failed: 0x{err:08x} {io_err}",
                    file_name_str(inf)
                ),
                code: Some(err),
            });
        }
        Ok(())
    }

    /// Binds `inf` to a single device instance (`instance_id`) via `DiInstallDevice`,
    /// never touching any sibling adapter sharing the same hardware ID.
    pub fn bind_driver_instance(instance_id: &str, inf: &str) -> Result<(), CardError> {
        struct DevSetGuard(HDEVINFO);
        impl Drop for DevSetGuard {
            fn drop(&mut self) {
                unsafe {
                    SetupDiDestroyDeviceInfoList(self.0);
                }
            }
        }

        let set = unsafe { SetupDiCreateDeviceInfoList(std::ptr::null(), std::ptr::null_mut()) };
        if set == 0 || set == INVALID_HANDLE_VALUE as isize {
            let err = unsafe { GetLastError() };
            return Err(CardError::Bind {
                message: format!("SetupDiCreateDeviceInfoList failed: 0x{err:08x}"),
                code: Some(err),
            });
        }
        let _set_guard = DevSetGuard(set);

        let inst_w = to_wide(instance_id);
        let mut devinfo = SP_DEVINFO_DATA {
            cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
            ClassGuid: ZERO_GUID,
            DevInst: 0,
            Reserved: 0,
        };
        if unsafe {
            SetupDiOpenDeviceInfoW(set, inst_w.as_ptr(), std::ptr::null_mut(), 0, &mut devinfo)
        } == 0
        {
            let err = unsafe { GetLastError() };
            let io_err = std::io::Error::from_raw_os_error(err as i32);
            return Err(CardError::Bind {
                message: format!(
                    "device instance {instance_id} not found for {}: 0x{err:08x} {io_err}",
                    file_name_str(inf)
                ),
                code: Some(err),
            });
        }

        let mut params: SP_DEVINSTALL_PARAMS_W = unsafe { std::mem::zeroed() };
        params.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
        if unsafe { SetupDiGetDeviceInstallParamsW(set, &devinfo, &mut params) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(CardError::Bind {
                message: format!("SetupDiGetDeviceInstallParamsW failed: 0x{err:08x}"),
                code: Some(err),
            });
        }

        let inf_w = to_wide(inf);
        if inf_w.len() > params.DriverPath.len() {
            return Err(CardError::Bind {
                message: format!("INF path too long for SetupAPI: {}", file_name_str(inf)),
                code: None,
            });
        }
        params.DriverPath.fill(0);
        params.DriverPath[..inf_w.len()].copy_from_slice(&inf_w);
        params.Flags |= DI_ENUMSINGLEINF | DI_QUIETINSTALL;
        params.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
        if unsafe { SetupDiSetDeviceInstallParamsW(set, &devinfo, &params) } == 0 {
            let err = unsafe { GetLastError() };
            return Err(CardError::Bind {
                message: format!("SetupDiSetDeviceInstallParamsW failed: 0x{err:08x}"),
                code: Some(err),
            });
        }

        if unsafe { SetupDiBuildDriverInfoList(set, &mut devinfo, SPDIT_COMPATDRIVER) } == 0 {
            let err = unsafe { GetLastError() };
            let io_err = std::io::Error::from_raw_os_error(err as i32);
            return Err(CardError::Bind {
                message: format!(
                    "no matching driver in {} for {instance_id}: 0x{err:08x} {io_err}",
                    file_name_str(inf)
                ),
                code: Some(err),
            });
        }

        let mut drvinfo: SP_DRVINFO_DATA_V2_W = unsafe { std::mem::zeroed() };
        drvinfo.cbSize = std::mem::size_of::<SP_DRVINFO_DATA_V2_W>() as u32;
        let has_drv =
            unsafe { SetupDiEnumDriverInfoW(set, &devinfo, SPDIT_COMPATDRIVER, 0, &mut drvinfo) }
                != 0;
        let result = if !has_drv {
            let err = unsafe { GetLastError() };
            let io_err = std::io::Error::from_raw_os_error(err as i32);
            Err(CardError::Bind {
                message: format!(
                    "INF {} has no compatible entry for {instance_id}: 0x{err:08x} {io_err}",
                    file_name_str(inf)
                ),
                code: Some(err),
            })
        } else {
            let mut reboot = 0i32;
            let ok = unsafe {
                DiInstallDevice(
                    0,
                    set,
                    &mut devinfo,
                    &mut drvinfo,
                    DIIDFLAG_NOFINISHINSTALLUI,
                    &mut reboot,
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                let io_err = std::io::Error::from_raw_os_error(err as i32);
                Err(CardError::Bind {
                    message: format!(
                        "binding {} to {instance_id} failed: 0x{err:08x} {io_err}",
                        file_name_str(inf)
                    ),
                    code: Some(err),
                })
            } else {
                Ok(())
            }
        };
        unsafe {
            SetupDiDestroyDriverInfoList(set, &devinfo, SPDIT_COMPATDRIVER);
        }
        result
    }

    fn run_pnputil(args: &[&str], timeout: Duration) -> Result<std::process::Output, CardError> {
        let pnputil = Path::new(&windows_dir())
            .join("System32")
            .join("pnputil.exe");
        let mut child = Command::new(&pnputil)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| CardError::Restart(e.to_string()))?;

        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(CardError::Restart(format!(
                            "pnputil {} timed out",
                            args.first().copied().unwrap_or("")
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(CardError::Restart(e.to_string())),
            }
        }

        child
            .wait_with_output()
            .map_err(|e| CardError::Restart(e.to_string()))
    }

    pub fn restart(instance_id: &str) -> Result<bool, CardError> {
        let out = run_pnputil(&["/restart-device", instance_id], Duration::from_secs(30))?;
        if out.status.success() {
            return Ok(true);
        }
        let text = format!(
            "{} {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
        .replace(['\r', '\n'], " ");

        // A card wedged in Code 10 (e.g. MT7922/RZ616 after repeated firmware start
        // failures, #598) can reject /restart-device but recover cleanly when the
        // devnode is removed (keeping drivers installed) and re-enumerated.
        let remove = run_pnputil(&["/remove-device", instance_id], Duration::from_secs(30));
        let scan = run_pnputil(&["/scan-devices"], Duration::from_secs(30));
        if remove.is_ok_and(|o| o.status.success()) && scan.is_ok_and(|o| o.status.success()) {
            return Ok(true);
        }

        Err(CardError::Restart(format!(
            "pnputil /restart-device exited {}: {}",
            out.status.code().unwrap_or(-1),
            text.trim()
        )))
    }
}

#[cfg(windows)]
fn driver_info_platform(instance_id: &str) -> (String, String, Option<Uuid>) {
    platform::driver_info(instance_id)
}

#[cfg(windows)]
fn find_platform(instance_id: Option<&str>) -> Option<CardInfo> {
    platform::find(instance_id)
}

#[cfg(windows)]
fn switch_realtek_cd_mode_platform() -> bool {
    platform::switch_realtek_cd_mode()
}

#[cfg(windows)]
fn candidates_platform() -> Vec<CardCandidate> {
    platform::candidates()
}

#[cfg(windows)]
fn bind_driver_platform(hardware_id: &str, inf: &str) -> Result<(), CardError> {
    platform::bind_driver(hardware_id, inf)
}

#[cfg(windows)]
fn bind_driver_instance_platform(instance_id: &str, inf: &str) -> Result<(), CardError> {
    platform::bind_driver_instance(instance_id, inf)
}

#[cfg(windows)]
fn restart_platform(instance_id: &str) -> Result<bool, CardError> {
    platform::restart(instance_id)
}

#[cfg(not(windows))]
fn driver_info_platform(_instance_id: &str) -> (String, String, Option<Uuid>) {
    (String::new(), String::new(), None)
}

#[cfg(not(windows))]
fn find_platform(_instance_id: Option<&str>) -> Option<CardInfo> {
    None
}

#[cfg(not(windows))]
fn switch_realtek_cd_mode_platform() -> bool {
    false
}

#[cfg(not(windows))]
fn candidates_platform() -> Vec<CardCandidate> {
    Vec::new()
}

#[cfg(not(windows))]
fn bind_driver_platform(_hardware_id: &str, _inf: &str) -> Result<(), CardError> {
    Err(CardError::Bind {
        message: "driver binding is only supported on Windows".to_string(),
        code: None,
    })
}

#[cfg(not(windows))]
fn bind_driver_instance_platform(_instance_id: &str, _inf: &str) -> Result<(), CardError> {
    Err(CardError::Bind {
        message: "driver binding is only supported on Windows".to_string(),
        code: None,
    })
}

#[cfg(not(windows))]
fn restart_platform(_instance_id: &str) -> Result<bool, CardError> {
    Err(CardError::Restart(
        "pnputil device restart is only supported on Windows".to_string(),
    ))
}

#[allow(dead_code)]
pub fn is_vendor_driver(card: &CardInfo) -> bool {
    !bound_to_proxy(card) && card_catalog::is_vendor_provider_match(&card.profile, &card.provider)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_catalog::classify_instance_id;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn intel_profile() -> AdapterProfile {
        classify_instance_id(r"PCI\VEN_8086&DEV_2725&SUBSYS_00248086\4&1").unwrap()
    }

    fn usb_profile() -> AdapterProfile {
        classify_instance_id(r"USB\VID_2357&PID_0150\00E04C000001").unwrap()
    }

    #[test]
    fn pick_vendor_inf_selects_newest_matching_net_inf_and_skips_proxies() {
        let profile = intel_profile();
        let t1 = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let t2 = SystemTime::UNIX_EPOCH + Duration::from_secs(200);
        let t3 = SystemTime::UNIX_EPOCH + Duration::from_secs(300);

        let infs = vec![
            InfCandidate {
                path: r"C:\Windows\INF\oem10.inf".into(),
                text: "[Version]\r\nClass=Net\r\n%DEV%=PCI\\VEN_8086&DEV_2725&SUBSYS_00248086"
                    .into(),
                written: t1,
            },
            InfCandidate {
                path: r"C:\Windows\INF\oem11.inf".into(),
                text: "[Version]\nClass = \"Net\" ; wifi\nPCI\\VEN_8086&DEV_2725\n".into(),
                written: t2,
            },
            // Newer, but it is our own proxy INF (mentions winawdl_regproxy)
            InfCandidate {
                path: r"C:\Windows\INF\oem12.inf".into(),
                text: "[Version]\nClass=Net\nProvider=winairdrop project\nwinawdl_regproxy\nPCI\\VEN_8086&DEV_2725"
                    .into(),
                written: t3,
            },
            // Newer, but mentions windrop-wlan
            InfCandidate {
                path: r"C:\Windows\INF\oem13.inf".into(),
                text: "[Version]\nClass=Net\nwindrop-wlan\nPCI\\VEN_8086&DEV_2725".into(),
                written: t3,
            },
            // Newer, but DEV_27250 should NOT match DEV_2725 boundary
            InfCandidate {
                path: r"C:\Windows\INF\oem14.inf".into(),
                text: "[Version]\nClass=Net\nPCI\\VEN_8086&DEV_27250".into(),
                written: t3,
            },
            // Non-Net class
            InfCandidate {
                path: r"C:\Windows\INF\oem15.inf".into(),
                text: "[Version]\nClass=WinAwdlRadio\nPCI\\VEN_8086&DEV_2725".into(),
                written: t3,
            },
        ];

        assert_eq!(
            pick_vendor_inf(&infs, &profile),
            r"C:\Windows\INF\oem11.inf"
        );
    }

    #[test]
    fn taken_by_our_proxy_checks_provider_only_for_usb() {
        let pci_card = CardInfo {
            instance_id: r"PCI\VEN_8086&DEV_2725\1".into(),
            hardware_id: r"PCI\VEN_8086&DEV_2725".into(),
            service: "WUDFRd".into(),
            inf_path: r"C:\Windows\INF\oem5.inf".into(),
            profile: intel_profile(),
            provider: "SomeOtherProvider".into(),
            problem: 0,
            network_interface_id: None,
            started: true,
        };
        assert!(taken_by_proxy(&pci_card));
        assert!(taken_by_our_proxy(&pci_card));

        let mut usb_card = CardInfo {
            instance_id: r"USB\VID_2357&PID_0150\1".into(),
            hardware_id: r"USB\VID_2357&PID_0150".into(),
            service: "WinUSB".into(),
            inf_path: r"C:\Windows\INF\oem6.inf".into(),
            profile: usb_profile(),
            provider: "libwdi".into(),
            problem: 0,
            network_interface_id: None,
            started: true,
        };
        assert!(taken_by_proxy(&usb_card));
        assert!(!taken_by_our_proxy(&usb_card));

        usb_card.provider = "winairdrop project".into();
        assert!(taken_by_our_proxy(&usb_card));
    }

    #[test]
    fn vendor_driver_started_checks_all_invariants() {
        let card = CardInfo {
            instance_id: r"PCI\VEN_8086&DEV_2725\1".into(),
            hardware_id: r"PCI\VEN_8086&DEV_2725".into(),
            service: "Netwtw14".into(),
            inf_path: r"C:\Windows\INF\oem42.inf".into(),
            profile: intel_profile(),
            provider: "Intel".into(),
            problem: 0,
            network_interface_id: None,
            started: true,
        };
        assert!(vendor_driver_started(
            Some(&card),
            r"pci\ven_8086&dev_2725\1",
            r"C:\Windows\INF\OEM42.INF"
        ));
        assert!(!vendor_driver_started(
            Some(&card),
            r"PCI\VEN_8086&DEV_2725\1",
            r"C:\Windows\INF\oem99.inf"
        ));
        let mut broken = card.clone();
        broken.problem = 10;
        assert!(!vendor_driver_started(
            Some(&broken),
            &broken.instance_id,
            &broken.inf_path
        ));
        let mut proxy_provider = card;
        proxy_provider.provider = "winairdrop project".into();
        assert!(!vendor_driver_started(
            Some(&proxy_provider),
            &proxy_provider.instance_id,
            &proxy_provider.inf_path
        ));
        // libwdi/Zadig WinUSB has the same service name as our USB proxy; the provider tells them apart.
        let usb = CardInfo {
            instance_id: r"USB\VID_0BDA&PID_C811\123456".into(),
            hardware_id: r"USB\VID_0BDA&PID_C811".into(),
            service: "WinUSB".into(),
            inf_path: r"C:\Windows\INF\oem34.inf".into(),
            profile: builtin_profiles().into_iter().find(|p| p.device_id == "C811").unwrap(),
            provider: "libwdi".into(),
            problem: 0,
            network_interface_id: None,
            started: true,
        };
        assert!(vendor_driver_started(Some(&usb), &usb.instance_id, &usb.inf_path));
        let mut ours = usb;
        ours.provider = "winairdrop project".into();
        assert!(!vendor_driver_started(Some(&ours), &ours.instance_id, &ours.inf_path));
    }

    #[test]
    fn card_bindings_guards_against_conflicting_in_flight_inf() {
        let bindings = CardBindings::new();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_worker = release.clone();
        let started = Arc::new(AtomicBool::new(false));
        let started_worker = started.clone();

        // Start a slow bind that exceeds the caller timeout of 30ms.
        let res = bindings.run(
            r"PCI\VEN_8086&DEV_2725",
            r"C:\drv\winawdl_regproxy.inf",
            Duration::from_millis(30),
            move || {
                started_worker.store(true, Ordering::SeqCst);
                let (lock, cvar) = &*release_worker;
                let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*g {
                    g = cvar.wait(g).unwrap();
                }
                Ok(())
            },
        );
        assert!(res.is_ok());
        assert!(bindings.pending(r"pci\ven_8086&dev_2725").is_some());

        // Attempting a different INF while the first is still pending must fail fast.
        let err = bindings
            .run(
                r"PCI\VEN_8086&DEV_2725",
                r"C:\Windows\INF\oem42.inf",
                Duration::from_millis(50),
                || Ok(()),
            )
            .unwrap_err();
        assert!(matches!(err, CardError::BindContention { .. }));

        // Release the worker and verify a subsequent wait completes cleanly.
        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cvar.notify_all();
        }
        bindings
            .run(
                r"PCI\VEN_8086&DEV_2725",
                r"C:\drv\winawdl_regproxy.inf",
                Duration::from_secs(2),
                || Ok(()),
            )
            .unwrap();
        assert!(bindings.pending(r"PCI\VEN_8086&DEV_2725").is_none());
    }

    #[test]
    fn usb_interface_child_and_manual_prefix_helpers() {
        assert!(is_usb_interface_child(r"USB\VID_2357&PID_0150&MI_00\6&1"));
        assert!(!is_usb_interface_child(r"USB\VID_2357&PID_0150\00E04C"));
        assert!(matches_manual_hardware_prefix(
            r"PCI\VEN_8086&DEV_2725&SUBSYS_00248086\4&1",
            r"pci\ven_8086&dev_2725"
        ));
        assert!(!matches_manual_hardware_prefix(
            r"PCI\VEN_8086&DEV_27250\4&1",
            r"PCI\VEN_8086&DEV_2725"
        ));
    }
}
