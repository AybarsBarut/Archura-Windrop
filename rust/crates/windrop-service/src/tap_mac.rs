// SPDX-License-Identifier: GPL-2.0-only
//! Station TAP MAC validation, normalization, firmware MAC parsing, and per-card MAC policy.
//!
//! Ported from `app/service/TapMac.cs`. In Concurrent mode the station transmits
//! from the `windrop` TAP adapter; remembering Windows' Wi-Fi MAC per PCI card
//! instance avoids a new DHCP lease or MAC-filter mismatch on the router.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Scoped per-card MAC configuration evaluated by [`station_mac`] and [`hardware_mac`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StationMacConfig {
    /// Show the router the MAC address Windows' Wi-Fi adapter was using.
    pub keep_windows_mac: bool,
    /// Last MAC address observed on Windows' Wi-Fi adapter (12 hex digits or colon/dash form).
    pub windows_mac: String,
    /// PnP device instance ID that supplied `windows_mac`.
    pub windows_mac_card: String,
    /// Globally assigned factory MAC reported by the radio firmware.
    pub hardware_mac: String,
    /// PnP device instance ID that supplied `hardware_mac`.
    pub hardware_mac_card: String,
}

impl Default for StationMacConfig {
    fn default() -> Self {
        Self {
            keep_windows_mac: true,
            windows_mac: String::new(),
            windows_mac_card: String::new(),
            hardware_mac: String::new(),
            hardware_mac_card: String::new(),
        }
    }
}

/// Validates and normalizes a unicast, non-zero MAC address to 12 uppercase hex digits.
///
/// Accepts bare hex (`AABBCCDDEEFF`), colon-separated (`AA:BB:CC:DD:EE:FF`), or
/// hyphen-separated (`AA-BB-CC-DD-EE-FF`) forms with optional surrounding whitespace.
/// Rejects all-zero addresses, multicast addresses (LSB of first octet set), and malformed input.
pub fn normalize_mac(mac: &str) -> Option<String> {
    let cleaned: String = mac
        .trim()
        .chars()
        .filter(|&c| c != '-' && c != ':')
        .collect::<String>()
        .to_ascii_uppercase();

    if cleaned.len() != 12
        || !cleaned.bytes().all(|b| b.is_ascii_hexdigit())
        || cleaned == "000000000000"
    {
        return None;
    }

    let first_octet = u8::from_str_radix(&cleaned[..2], 16).ok()?;
    if (first_octet & 1) != 0 {
        // Multicast / broadcast bit set.
        return None;
    }
    Some(cleaned)
}

/// Formats a valid unicast MAC address as `"AA:BB:CC:DD:EE:FF"`, or `None` if invalid.
pub fn format_colon_mac(mac: &str) -> Option<String> {
    let v = normalize_mac(mac)?;
    Some(format!(
        "{}:{}:{}:{}:{}:{}",
        &v[0..2],
        &v[2..4],
        &v[4..6],
        &v[6..8],
        &v[8..10],
        &v[10..12],
    ))
}

/// Parses a MediaTek MT7925/MT7927 radio startup line for its globally assigned factory MAC.
///
/// Only accepts lines starting with `"MT7925 firmware "` or `"MT7927 firmware "` ending
/// with `", MAC XX:XX:XX:XX:XX:XX"`, and rejects locally administered addresses (bit 1
/// of the first octet set) so only the card's burned-in factory address is returned
/// (as 12 uppercase hex digits).
pub fn mt7925_firmware_mac(line: &str) -> Option<String> {
    if !line.starts_with("MT7925 firmware ") && !line.starts_with("MT7927 firmware ") {
        return None;
    }
    let at = line.rfind(", MAC ")?;
    if line.len() != at + 6 + 17 {
        return None;
    }
    let mac = normalize_mac(&line[at + 6..])?;
    let first_octet = u8::from_str_radix(&mac[..2], 16).ok()?;
    if (first_octet & 2) != 0 {
        // Locally administered address; not the card's globally assigned factory MAC.
        return None;
    }
    Some(mac)
}

/// Returns the formatted hardware MAC (`"AA:BB:CC:DD:EE:FF"`) when `instance_id`
/// matches the card that supplied `cfg.hardware_mac`.
pub fn hardware_mac(cfg: &StationMacConfig, instance_id: Option<&str>) -> Option<String> {
    let id = instance_id.filter(|s| !s.is_empty())?;
    if cfg.hardware_mac_card.eq_ignore_ascii_case(id) {
        format_colon_mac(&cfg.hardware_mac)
    } else {
        None
    }
}

/// Resolves the colon-formatted MAC address the station TAP should present for `instance_id`.
///
/// Matches `TapMac.StationMac` policy:
/// 1. Returns `None` if `keep_windows_mac` is disabled or `instance_id` is absent/empty.
/// 2. Prefers `windows_mac` when `windows_mac_card` matches `instance_id` (case-insensitively)
///    and `windows_mac` is valid (unscoped legacy addresses are never reused across cards).
/// 3. Falls back to `hardware_mac` only on the matching `hardware_mac_card`.
pub fn station_mac(cfg: &StationMacConfig, instance_id: Option<&str>) -> Option<String> {
    if !cfg.keep_windows_mac {
        return None;
    }
    let id = instance_id.filter(|s| !s.is_empty())?;
    if cfg.windows_mac_card.eq_ignore_ascii_case(id) {
        if let Some(live) = format_colon_mac(&cfg.windows_mac) {
            return Some(live);
        }
    }
    hardware_mac(cfg, Some(id))
}

/// Queries Windows IP Helper (`GetAdaptersAddresses`) for the current physical MAC
/// (12 uppercase hex digits) of the 802.11 Wi-Fi adapter matching `interface_id`.
#[cfg(windows)]
pub fn windows_wifi_mac(interface_id: Uuid) -> Option<String> {
    use std::ffi::CStr;
    use windows_sys::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetAdaptersAddresses, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
        GAA_FLAG_SKIP_MULTICAST, IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
    };
    use windows_sys::Win32::Networking::WinSock::AF_UNSPEC;

    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 32 * 1024;
    let mut buf: Vec<u8> = vec![0u8; size as usize];

    let rc = unsafe {
        let r = GetAdaptersAddresses(
            AF_UNSPEC as u32,
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
            &mut size,
        );
        if r == ERROR_BUFFER_OVERFLOW {
            buf.resize(size as usize, 0);
            GetAdaptersAddresses(
                AF_UNSPEC as u32,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        } else {
            r
        }
    };
    if rc != ERROR_SUCCESS {
        return None;
    }

    let mut cur = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !cur.is_null() {
        unsafe {
            let a = &*cur;
            if a.IfType == IF_TYPE_IEEE80211 && !a.AdapterName.is_null() {
                let adapter_name = CStr::from_ptr(a.AdapterName as *const i8)
                    .to_string_lossy();
                if let Ok(guid) = Uuid::parse_str(adapter_name.trim_matches(&['{', '}'][..])) {
                    if guid == interface_id && a.PhysicalAddressLength == 6 {
                        let raw = format!(
                            "{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
                            a.PhysicalAddress[0],
                            a.PhysicalAddress[1],
                            a.PhysicalAddress[2],
                            a.PhysicalAddress[3],
                            a.PhysicalAddress[4],
                            a.PhysicalAddress[5],
                        );
                        return normalize_mac(&raw);
                    }
                }
            }
            cur = a.Next;
        }
    }
    None
}

/// Stub on non-Windows platforms.
#[cfg(not(windows))]
pub fn windows_wifi_mac(_interface_id: Uuid) -> Option<String> {
    None
}

/// Reads the optional `NetworkAddress` registry override for a network adapter class entry
/// matching `interface_id` under `HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e972-...}`.
#[cfg(windows)]
pub fn registry_network_address(interface_id: Uuid) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_SZ,
    };

    const CLASS_KEY: &str =
        r"SYSTEM\CurrentControlSet\Control\Class\{4d36e972-e325-11ce-bfc1-08002be10318}";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn read_reg_sz(hkey: HKEY, name: &str) -> Option<String> {
        let wide_name = to_wide(name);
        let mut value_type: u32 = 0;
        let mut byte_len: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut byte_len,
            )
        };
        if rc != ERROR_SUCCESS || value_type != REG_SZ || byte_len < 2 {
            return None;
        }
        let mut buf: Vec<u16> = vec![0u16; (byte_len as usize).div_ceil(2)];
        let mut actual_len = byte_len;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                wide_name.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                buf.as_mut_ptr() as *mut u8,
                &mut actual_len,
            )
        };
        if rc != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    let mut root: HKEY = std::ptr::null_mut();
    let root_path = to_wide(CLASS_KEY);
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            root_path.as_ptr(),
            0,
            KEY_READ,
            &mut root,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }

    let mut found = None;
    let mut index: u32 = 0;
    loop {
        let mut name_buf = [0u16; 256];
        let mut name_len = name_buf.len() as u32;
        let rc = unsafe {
            RegEnumKeyExW(
                root,
                index,
                name_buf.as_mut_ptr(),
                &mut name_len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if rc == ERROR_NO_MORE_ITEMS {
            break;
        }
        index += 1;
        if rc != ERROR_SUCCESS {
            continue;
        }

        let mut subkey: HKEY = std::ptr::null_mut();
        let open_rc = unsafe {
            RegOpenKeyExW(root, name_buf.as_ptr(), 0, KEY_READ, &mut subkey)
        };
        if open_rc != ERROR_SUCCESS {
            continue;
        }

        if let Some(cfg_id) = read_reg_sz(subkey, "NetCfgInstanceId") {
            if let Ok(parsed) = Uuid::parse_str(cfg_id.trim_matches(&['{', '}'][..])) {
                if parsed == interface_id {
                    found = read_reg_sz(subkey, "NetworkAddress")
                        .and_then(|raw| normalize_mac(&raw));
                    unsafe {
                        RegCloseKey(subkey);
                    }
                    break;
                }
            }
        }
        unsafe {
            RegCloseKey(subkey);
        }
    }

    unsafe {
        RegCloseKey(root);
    }
    found
}

/// Stub on non-Windows platforms.
#[cfg(not(windows))]
pub fn registry_network_address(_interface_id: Uuid) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_and_format_mac_rules() {
        assert_eq!(normalize_mac("02:11:22:33:44:55"), Some("021122334455".into()));
        assert_eq!(normalize_mac("c4-13-75-01-02-03"), Some("C41375010203".into()));
        assert_eq!(normalize_mac("  c41375010203  "), Some("C41375010203".into()));
        assert_eq!(
            format_colon_mac("021122334455"),
            Some("02:11:22:33:44:55".into())
        );

        // Rejects all-zero, multicast, broadcast, short, long, or non-hex inputs.
        assert_eq!(normalize_mac("00:00:00:00:00:00"), None);
        assert_eq!(normalize_mac("000000000000"), None);
        assert_eq!(normalize_mac("01:00:5e:00:00:01"), None); // multicast bit
        assert_eq!(normalize_mac("FF:FF:FF:FF:FF:FF"), None); // broadcast
        assert_eq!(normalize_mac("02:11:22:33:44"), None);
        assert_eq!(normalize_mac("02:11:22:33:44:55:66"), None);
        assert_eq!(normalize_mac("GG:11:22:33:44:55"), None);
        assert_eq!(format_colon_mac(""), None);
    }

    #[test]
    fn mt7925_and_mt7927_firmware_mac_parser() {
        let firmware = "MT7925 firmware WM2, MAC C4:13:75:01:02:03";
        assert_eq!(mt7925_firmware_mac(firmware), Some("C41375010203".into()));
        assert_eq!(
            mt7925_firmware_mac("MT7927 firmware WM2, MAC C4:13:75:01:02:03"),
            Some("C41375010203".into())
        );

        // Prefix must match verbatim; zero, multicast, and locally-administered addresses rejected.
        assert_eq!(mt7925_firmware_mac(&format!("station: {firmware}")), None);
        assert_eq!(
            mt7925_firmware_mac("MT7925 firmware WM2, MAC 00:00:00:00:00:00"),
            None
        );
        assert_eq!(
            mt7925_firmware_mac("MT7925 firmware WM2, MAC 02:11:22:33:44:55"),
            None
        );
        assert_eq!(
            mt7925_firmware_mac("MT7925 firmware WM2, MAC C5:13:75:01:02:03"),
            None
        );
        assert_eq!(
            mt7925_firmware_mac("MT7925 firmware WM2, MAC C4:13:75:01:02:03 trailing"),
            None
        );
    }

    #[test]
    fn station_mac_policy_matches_csharp_selftest() {
        const PCI: &str = r"PCI\test\1";
        let mut cfg = StationMacConfig {
            windows_mac: "021122334455".into(),
            ..StationMacConfig::default()
        };

        // Unscoped legacy MAC must not be used.
        assert_eq!(station_mac(&cfg, Some(PCI)), None);

        // MAC belongs to a single card instance (case-insensitive match).
        cfg.windows_mac_card = PCI.into();
        assert_eq!(station_mac(&cfg, Some(r"PCI\test\2")), None);
        assert_eq!(station_mac(&cfg, None), None);
        assert_eq!(station_mac(&cfg, Some("")), None);
        assert_eq!(
            station_mac(&cfg, Some(&PCI.to_ascii_uppercase())),
            Some("02:11:22:33:44:55".into())
        );

        // Windows' per-network MAC takes precedence over hardware MAC.
        cfg.hardware_mac_card = PCI.into();
        cfg.hardware_mac = "C41375010203".into();
        assert_eq!(
            station_mac(&cfg, Some(PCI)),
            Some("02:11:22:33:44:55".into())
        );

        // Zero native address falls back to hardware MAC only on the matching device.
        cfg.windows_mac = "000000000000".into();
        assert_eq!(
            station_mac(&cfg, Some(PCI)),
            Some("C4:13:75:01:02:03".into())
        );
        assert_eq!(station_mac(&cfg, Some(r"PCI\test\2")), None);

        // Keep-Windows-MAC setting is respected.
        cfg.keep_windows_mac = false;
        assert_eq!(station_mac(&cfg, Some(PCI)), None);
    }

    #[test]
    fn windows_queries_return_none_for_unknown_guid() {
        let random_id = Uuid::new_v4();
        assert_eq!(windows_wifi_mac(random_id), None);
        assert_eq!(registry_network_address(random_id), None);
    }
}
