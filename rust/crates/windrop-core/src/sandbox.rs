// SPDX-License-Identifier: GPL-2.0-only
//! Windows AppContainer sandbox helpers for third-party plugins, matching
//! `app/Windrop.Core/Modules/ModuleSandbox.cs`.

use windrop_contracts::plugin_manifest::{permissions as PluginPermissions, PluginManifest};
use sha2::{Digest, Sha256};

/// Well-known Windows AppContainer capability SIDs.
pub const INTERNET_CLIENT: &str = "S-1-15-3-1";
pub const INTERNET_CLIENT_SERVER: &str = "S-1-15-3-2";
pub const PRIVATE_NETWORK_CLIENT_SERVER: &str = "S-1-15-3-3";
/// `DeriveCapabilitySidsFromName("wiFiControl")`: `Windows.Devices.WiFi`.
pub const WIFI_CONTROL: &str =
    "S-1-15-3-1024-1435741670-739137367-1743980217-3651543328-1944853929-2879019864-2752253861-3176136090";

/// Stable Windows AppContainer name for a module (at most 64 characters).
/// Mirrors `ModuleSandbox.ContainerName` byte-for-byte.
pub fn container_name(module_id: &str) -> String {
    let prefix = "windrop.module.";
    let full = format!("{prefix}{module_id}");
    if full.len() <= 64 {
        return full;
    }
    let digest = hex::encode(Sha256::digest(module_id.as_bytes()));
    let short_hash = &digest[..16];
    let keep = 64 - 17 - short_hash.len();
    format!("{prefix}{}.{short_hash}", &module_id[..keep])
}

/// Computes the Windows AppContainer capability SIDs granted to a plugin manifest.
pub fn capabilities_for_manifest(manifest: &PluginManifest, kept_to_lan: bool) -> Vec<&'static str> {
    capabilities_for(|p| manifest.has_permission(p), kept_to_lan)
}

/// Computes capability SIDs from a permission predicate, matching `ModuleSandbox.Capabilities`.
pub fn capabilities_for<F>(has: F, kept_to_lan: bool) -> Vec<&'static str>
where
    F: Fn(&str) -> bool,
{
    let mut caps = Vec::new();
    let lan = has(PluginPermissions::LAN)
        || has(PluginPermissions::SEND_FILES)
        || has(PluginPermissions::SEND_URLS)
        || has(PluginPermissions::RECEIVE_FILES);
    if lan {
        caps.push(PRIVATE_NETWORK_CLIENT_SERVER);
    }
    if has(PluginPermissions::INTERNET) {
        caps.push(INTERNET_CLIENT);
    }
    if lan && (has(PluginPermissions::INTERNET) || kept_to_lan) {
        caps.push(INTERNET_CLIENT_SERVER);
    }
    if has(PluginPermissions::WIFI) {
        caps.push(WIFI_CONTROL);
    }
    caps
}

/// Quotes one Windows command-line argument following Win32 `CommandLineToArgvW` rules.
pub fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.bytes().any(|b| matches!(b, b' ' | b'\t' | b'"')) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Derives the stable Windows AppContainer SID (`S-1-15-2-...`) for `module_id`.
#[cfg(windows)]
pub fn derive_container_sid(module_id: &str) -> Result<String, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{FreeSid, PSID};

    #[link(name = "userenv")]
    extern "system" {
        fn DeriveAppContainerSidFromAppContainerName(
            psz_app_container_name: *const u16,
            ppsid_app_container_sid: *mut PSID,
        ) -> i32;
    }

    let name = container_name(module_id);
    let wide: Vec<u16> = OsStr::new(&name)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut sid: PSID = std::ptr::null_mut();
    let hr = unsafe { DeriveAppContainerSidFromAppContainerName(wide.as_ptr(), &mut sid) };
    if hr != 0 || sid.is_null() {
        return Err(format!(
            "DeriveAppContainerSidFromAppContainerName failed: 0x{:08x}",
            hr as u32
        ));
    }

    let mut sid_str_ptr: *mut u16 = std::ptr::null_mut();
    let ok = unsafe { ConvertSidToStringSidW(sid, &mut sid_str_ptr) };
    unsafe {
        FreeSid(sid);
    }
    if ok == 0 || sid_str_ptr.is_null() {
        return Err("ConvertSidToStringSidW failed".into());
    }
    let mut len = 0usize;
    unsafe {
        while *sid_str_ptr.add(len) != 0 {
            len += 1;
        }
    }
    let slice = unsafe { std::slice::from_raw_parts(sid_str_ptr, len) };
    let text = String::from_utf16_lossy(slice);
    unsafe {
        LocalFree(sid_str_ptr as HLOCAL);
    }
    Ok(text)
}

#[cfg(not(windows))]
pub fn derive_container_sid(_module_id: &str) -> Result<String, String> {
    Err("AppContainer SID derivation is only supported on Windows".into())
}

/// Enables or disables 127.0.0.1 loopback exemption for a module's AppContainer via `CheckNetIsolation.exe`.
#[cfg(windows)]
pub fn set_loopback_exempt(module_id: &str, on: bool) -> Result<bool, String> {
    let sid = derive_container_sid(module_id)?;
    let sys_dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let exe = std::path::Path::new(&sys_dir)
        .join("System32")
        .join("CheckNetIsolation.exe");
    let status = std::process::Command::new(exe)
        .args([
            "LoopbackExempt",
            if on { "-a" } else { "-d" },
            &format!("-p={sid}"),
        ])
        .status()
        .map_err(|e| e.to_string())?;
    Ok(status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn container_name_respects_64_char_limit() {
        assert_eq!(container_name("org.example.demo"), "windrop.module.org.example.demo");
        let long_id = "org.windrop.very.long.module.identifier.that.exceeds.sixty.four.chars";
        let cname = container_name(long_id);
        assert_eq!(cname.len(), 64);
        assert!(cname.starts_with("windrop.module."));
    }

    #[test]
    fn capabilities_mapping_matches_csharp() {
        let caps = capabilities_for(|p| p == PluginPermissions::SEND_FILES, false);
        assert_eq!(caps, vec![PRIVATE_NETWORK_CLIENT_SERVER]);

        let caps_lan_fw = capabilities_for(|p| p == PluginPermissions::SEND_FILES, true);
        assert_eq!(
            caps_lan_fw,
            vec![PRIVATE_NETWORK_CLIENT_SERVER, INTERNET_CLIENT_SERVER]
        );

        let caps_all = capabilities_for(
            |p| matches!(p, PluginPermissions::LAN | PluginPermissions::INTERNET | PluginPermissions::WIFI),
            false,
        );
        assert_eq!(
            caps_all,
            vec![
                PRIVATE_NETWORK_CLIENT_SERVER,
                INTERNET_CLIENT,
                INTERNET_CLIENT_SERVER,
                WIFI_CONTROL
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn derives_deterministic_windows_appcontainer_sid() {
        let sid1 = derive_container_sid("org.windrop.sample.folder-drop").unwrap();
        let sid2 = derive_container_sid("org.windrop.sample.folder-drop").unwrap();
        assert_eq!(sid1, sid2);
        assert!(sid1.starts_with("S-1-15-2-"), "unexpected SID: {sid1}");
    }
}
