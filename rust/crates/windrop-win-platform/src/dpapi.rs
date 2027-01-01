// SPDX-License-Identifier: GPL-2.0-only
//! Windows DPAPI encryption and per-module settings store (`ModuleSettings.cs`).
//!
//! Uses `CryptProtectData` / `CryptUnprotectData` with UTF-8 entropy
//! `b"windrop module setting"` and `CRYPTPROTECT_UI_FORBIDDEN`, persisting secrets
//! as `"dpapi:<base64>"` in `%LocalAppData%\windrop\module-settings\<id>.json`.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use windrop_core::modules::ModuleSettingsStore;
use windrop_core::platform_hooks::DpapiCipher;
use std::collections::HashMap;
use std::io;
use std::path::Path;

pub const SECRET_PREFIX: &str = ModuleSettingsStore::SECRET_PREFIX;
pub const ENTROPY: &[u8] = ModuleSettingsStore::ENTROPY;

/// [`DpapiCipher`] implementation backed by Windows `crypt32.dll` DPAPI.
#[derive(Debug, Default, Clone, Copy)]
pub struct WinDpapiCipher;

impl DpapiCipher for WinDpapiCipher {
    fn protect(&self, plain: &str) -> io::Result<String> {
        protect(plain)
    }

    fn unprotect(&self, b64: &str) -> Option<String> {
        unprotect(b64)
    }
}

#[cfg(windows)]
fn run_dpapi(data: &[u8], do_protect: bool) -> io::Result<Vec<u8>> {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut entropy = ENTROPY.to_vec();
    let mut input = data.to_vec();

    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "DPAPI input too large"))?,
        pbData: if input.is_empty() {
            std::ptr::null_mut()
        } else {
            input.as_mut_ptr()
        },
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: entropy.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };

    let descr: Vec<u16> = "windrop\0".encode_utf16().collect();

    let ok = unsafe {
        if do_protect {
            CryptProtectData(
                &in_blob,
                descr.as_ptr(),
                &entropy_blob,
                std::ptr::null_mut::<c_void>(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        } else {
            CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                &entropy_blob,
                std::ptr::null_mut::<c_void>(),
                std::ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }

    let bytes = if out_blob.cbData > 0 && !out_blob.pbData.is_null() {
        unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec()
    } else {
        Vec::new()
    };
    unsafe {
        if !out_blob.pbData.is_null() {
            LocalFree(out_blob.pbData as HLOCAL);
        }
    }
    Ok(bytes)
}

#[cfg(not(windows))]
fn run_dpapi(_data: &[u8], _do_protect: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "DPAPI is only supported on Windows",
    ))
}

/// Encrypts `plain` with Windows DPAPI (`b"windrop module setting"` entropy) and returns base64.
pub fn protect(plain: &str) -> io::Result<String> {
    let protected = run_dpapi(plain.as_bytes(), true)?;
    Ok(B64.encode(protected))
}

/// Decrypts a base64 DPAPI blob produced by [`protect`] or C# `ModuleSettings.Protect`.
pub fn unprotect(b64: &str) -> Option<String> {
    let raw = B64.decode(b64.trim()).ok()?;
    let plain = run_dpapi(&raw, false).ok()?;
    String::from_utf8(plain).ok()
}

/// Loads all settings for `id` from `%LocalAppData%\windrop\module-settings\<id>.json`,
/// decrypting any `"dpapi:<base64>"` entries.
pub fn load_module_settings(id: &str) -> HashMap<String, String> {
    load_module_settings_in(&ModuleSettingsStore::default_folder(), id)
}

pub fn load_module_settings_in(folder: &Path, id: &str) -> HashMap<String, String> {
    ModuleSettingsStore::new(folder)
        .load(id, &WinDpapiCipher)
        .into_iter()
        .collect()
}

/// Saves a single setting for `id`, encrypting it with DPAPI when `secret == true`.
pub fn save_module_setting(id: &str, key: &str, value: &str, secret: bool) -> io::Result<()> {
    save_module_setting_in(&ModuleSettingsStore::default_folder(), id, key, value, secret)
}

pub fn save_module_setting_in(
    folder: &Path,
    id: &str,
    key: &str,
    value: &str,
    secret: bool,
) -> io::Result<()> {
    ModuleSettingsStore::new(folder).save(id, key, value, secret, &WinDpapiCipher)
}

/// Deletes `%LocalAppData%\windrop\module-settings\<id>.json`.
pub fn delete_module_settings(id: &str) -> io::Result<()> {
    delete_module_settings_in(&ModuleSettingsStore::default_folder(), id)
}

pub fn delete_module_settings_in(folder: &Path, id: &str) -> io::Result<()> {
    ModuleSettingsStore::new(folder).delete(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn dpapi_roundtrip_and_module_settings_secret_format() {
        let dir = tempfile::tempdir().unwrap();
        let id = "org.example.dpapi-test";
        save_module_setting_in(dir.path(), id, "token", "s3cr3t-猫-value", true).unwrap();
        save_module_setting_in(dir.path(), id, "plain", "hello", false).unwrap();

        let raw = fs::read_to_string(dir.path().join(format!("{id}.json"))).unwrap();
        let parsed: HashMap<String, String> = serde_json::from_str(&raw).unwrap();
        let enc = parsed.get("token").expect("token key");
        assert!(enc.starts_with(SECRET_PREFIX), "expected dpapi: prefix, got {enc}");
        assert_eq!(parsed.get("plain").map(String::as_str), Some("hello"));
        assert_eq!(unprotect(&enc[SECRET_PREFIX.len()..]).as_deref(), Some("s3cr3t-猫-value"));

        let loaded = load_module_settings_in(dir.path(), id);
        assert_eq!(loaded.get("token").map(String::as_str), Some("s3cr3t-猫-value"));
        assert_eq!(loaded.get("plain").map(String::as_str), Some("hello"));

        // Tampered ciphertext returns None cleanly instead of failing the load.
        let mut broken = parsed.clone();
        broken.insert("bad".into(), format!("{SECRET_PREFIX}AAAA"));
        fs::write(
            dir.path().join(format!("{id}.json")),
            serde_json::to_string_pretty(&broken).unwrap(),
        )
        .unwrap();
        let loaded2 = load_module_settings_in(dir.path(), id);
        assert!(!loaded2.contains_key("bad"));
        assert_eq!(loaded2.get("token").map(String::as_str), Some("s3cr3t-猫-value"));

        delete_module_settings_in(dir.path(), id).unwrap();
        assert!(!dir.path().join(format!("{id}.json")).exists());
    }
}
