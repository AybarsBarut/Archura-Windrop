// SPDX-License-Identifier: GPL-2.0-only
use crate::{
    storage::*,
    wifi_selection::WifiProfile,
    wlan::{self, SavedProfile},
};
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
    ptr::null_mut,
    time::*,
};
use windows_sys::Win32::Foundation::{LocalFree, FILETIME, SYSTEMTIME};
#[repr(C)]
struct Blob {
    size: u32,
    data: *mut u8,
}
#[link(name = "crypt32")]
extern "system" {
    fn CryptProtectData(
        input: *const Blob,
        description: usize,
        entropy: usize,
        reserved: usize,
        prompt: usize,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
    fn CryptUnprotectData(
        input: *const Blob,
        description: usize,
        entropy: usize,
        reserved: usize,
        prompt: usize,
        flags: u32,
        out: *mut Blob,
    ) -> i32;
}
pub fn dpapi(data: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    unsafe {
        let input = Blob {
            data: data.as_ptr().cast_mut(),
            size: data.len().try_into().map_err(io::Error::other)?,
        };
        let mut out = Blob {
            size: 0,
            data: null_mut(),
        };
        let ok = if protect {
            CryptProtectData(&input, 0, 0, 0, 0, 5, &mut out)
        } else {
            CryptUnprotectData(&input, 0, 0, 0, 0, 1, &mut out)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let v = if out.size == 0 {
            vec![]
        } else {
            std::slice::from_raw_parts(out.data, out.size as usize).to_vec()
        };
        LocalFree(out.data.cast());
        Ok(v)
    }
}
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
// The C# store uses System.Text.Json UTC DateTime, including MinValue.
#[link(name = "kernel32")]
extern "system" {
    fn FileTimeToSystemTime(f: *const FILETIME, s: *mut SYSTEMTIME) -> i32;
    fn SystemTimeToFileTime(s: *const SYSTEMTIME, f: *mut FILETIME) -> i32;
}
pub fn utc(ms: i64) -> String {
    if ms <= 0 {
        return "0001-01-01T00:00:00".into();
    }
    let t = (ms as u64 + 11644473600000) * 10000;
    unsafe {
        let mut s: SYSTEMTIME = std::mem::zeroed();
        FileTimeToSystemTime(
            &FILETIME {
                dwLowDateTime: t as u32,
                dwHighDateTime: (t >> 32) as u32,
            },
            &mut s,
        );
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            s.wYear, s.wMonth, s.wDay, s.wHour, s.wMinute, s.wSecond, s.wMilliseconds
        )
    }
}
mod date {
    use super::*;
    pub fn serialize<S: serde::Serializer>(ms: &i64, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&utc(*ms))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
        let v = String::deserialize(d)?;
        let mut n = v
            .split(|c: char| !c.is_ascii_digit())
            .map(|s| s.parse::<u16>().unwrap_or(0));
        let mut get = || n.next().unwrap_or(0);
        let s = SYSTEMTIME {
            wYear: get(),
            wMonth: get(),
            wDay: get(),
            wHour: get(),
            wMinute: get(),
            wSecond: get(),
            wDayOfWeek: 0,
            wMilliseconds: v
                .split_once('.')
                .map(|(_, r)| {
                    r.chars()
                        .take_while(char::is_ascii_digit)
                        .chain(std::iter::repeat('0'))
                        .take(3)
                        .collect::<String>()
                        .parse()
                        .unwrap_or(0)
                })
                .unwrap_or(0),
        };
        unsafe {
            let mut f = std::mem::zeroed();
            if SystemTimeToFileTime(&s, &mut f) == 0 {
                return Ok(0);
            }
            Ok(
                (((f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64) / 10000
                    - 11644473600000)
                    .max(0),
            )
        }
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct KnownNetworkEntry {
    #[serde(skip_serializing_if = "crate::network_category::Preference::empty")]
    pub category: crate::network_category::Preference,
    pub ssid: String,
    pub passphrase: Option<String>,
    pub psk_hex: Option<String>,
    // Older clients must never read a WAPI secret as a WPA passphrase.
    #[serde(skip_serializing_if = "Option::is_none")]
    wapi_key: Option<String>,
    pub open: bool,
    pub auto_connect: bool,
    pub hidden: bool,
    #[serde(rename = "LastUsed", with = "date")]
    pub last_used_ms: i64,
    #[serde(rename = "LastSuccess", with = "date")]
    pub last_success_ms: i64,
    #[serde(rename = "LastManualSuccess", with = "date")]
    pub last_manual_success_ms: i64,
}
impl KnownNetworkEntry {
    pub fn has_key(&self) -> bool {
        self.open || self.passphrase.is_some() || self.psk_hex.is_some() || self.wapi_key.is_some()
    }
    pub fn is_wapi(&self) -> bool {
        self.wapi_key.is_some()
    }
    pub fn credentials(&self) -> (Option<&str>, Option<&str>) {
        match self.wapi_key.as_deref() {
            Some(key) if key.len() == 64 => (None, Some(key)),
            Some(key) => (Some(key), None),
            None => (self.passphrase.as_deref(), self.psk_hex.as_deref()),
        }
    }
}
type Protector = fn(&[u8], bool) -> io::Result<Vec<u8>>;
pub struct KnownNetworks {
    entries: Vec<KnownNetworkEntry>,
    path: Option<PathBuf>,
    protect: Protector,
}
impl KnownNetworks {
    pub fn memory() -> Self {
        Self {
            entries: vec![],
            path: None,
            protect: dpapi,
        }
    }
    pub fn load(dir: &Path, protect: Protector) -> Self {
        let p = dir.join("networks.dat");
        let entries = check(dir)
            .and_then(|_| check(&p))
            .and_then(|_| fs::read(&p))
            .and_then(|v| protect(&v, false))
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_default();
        Self {
            entries,
            path: Some(p),
            protect,
        }
    }
    fn save(&self) {
        if let Err(e) = self.persist() {
            tracing::warn!("network save failed: {e}")
        }
    }
    fn persist(&self) -> io::Result<()> {
        if let Some(p) = &self.path {
            let bytes = (self.protect)(&serde_json::to_vec(&self.entries)?, true)?;
            atomic(p, &bytes)?;
        }
        Ok(())
    }
    pub fn learn_windows_category(&mut self, net: &wlan::WlanNetwork, private: bool) -> bool {
        let Some(i) = self.entries.iter().position(|e| e.ssid == net.ssid) else {
            return true;
        };
        let entry = &self.entries[i];
        let mut pref = entry.category.clone();
        pref.learn(net, private && crate::network_category::matches_saved(entry, net));
        if entry.category == pref {
            return true;
        }
        self.entries[i].category = pref;
        if self.persist().is_err() {
            // Never roll back to an obsolete automatic Private observation.
            self.entries[i].category.learn(net, false);
            return false;
        }
        true
    }

    pub fn set_category(&mut self, ssid: &str, category: crate::network_category::Preference) -> bool {
        let Some(i) = self.entries.iter().position(|e| e.ssid == ssid) else { return false };
        let old = std::mem::replace(&mut self.entries[i].category, category);
        if self.persist().is_err() {
            self.entries[i].category = old;
            return false;
        }
        true
    }
    pub fn find(&self, s: &str) -> Option<&KnownNetworkEntry> {
        self.entries.iter().find(|e| e.ssid == s)
    }
    pub fn all(&self) -> Vec<&KnownNetworkEntry> {
        let mut a: Vec<_> = self.entries.iter().collect();
        a.sort_by_key(|e| std::cmp::Reverse(e.last_used_ms));
        a
    }
    fn entry(&mut self, s: &str) -> &mut KnownNetworkEntry {
        let i = self
            .entries
            .iter()
            .position(|e| e.ssid == s)
            .unwrap_or_else(|| {
                self.entries.push(KnownNetworkEntry {
                    ssid: s.into(),
                    auto_connect: true,
                    ..Default::default()
                });
                self.entries.len() - 1
            });
        &mut self.entries[i]
    }
    #[allow(clippy::too_many_arguments)]
    pub fn remember(
        &mut self,
        s: &str,
        pass: Option<String>,
        psk: Option<String>,
        open: bool,
        auto: Option<bool>,
        used: bool,
        hidden: Option<bool>,
    ) {
        self.remember_family(s, pass, psk, open, auto, used, hidden, false)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn remember_family(
        &mut self, s: &str, pass: Option<String>, psk: Option<String>, open: bool,
        auto: Option<bool>, used: bool, hidden: Option<bool>, wapi: bool,
    ) {
        let e = self.entry(s);
        if pass.is_some() || psk.is_some() || open {
            if e.is_wapi() != wapi {
                e.last_success_ms = 0;
                e.last_manual_success_ms = 0;
                e.auto_connect = false;
                e.category.revoke_private();
            }
            if e.open != open || e.credentials() != (pass.as_deref(), psk.as_deref()) {
                e.category.revoke_private();
            }
            if wapi {
                e.wapi_key = pass.or(psk);
                e.passphrase = None;
                e.psk_hex = None;
            } else {
                e.wapi_key = None;
                e.passphrase = pass;
                e.psk_hex = psk;
            }
            e.open = open
        }
        if let Some(v) = auto {
            e.auto_connect = v
        }
        if let Some(v) = hidden {
            e.hidden = v
        }
        if used {
            e.last_used_ms = now_ms()
        }
        self.save()
    }
    pub fn forget(&mut self, s: &str) -> bool {
        let len = self.entries.len();
        self.entries.retain(|e| e.ssid != s);
        if len == self.entries.len() {
            return false;
        }
        self.save();
        true
    }
    pub fn set_auto_connect(&mut self, s: &str, on: bool) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.ssid == s) {
            e.auto_connect = on;
            self.save()
        }
    }
    pub fn confirm_connection(&mut self, s: &str, manual: bool, ms: i64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.ssid == s) {
            e.last_used_ms = ms;
            e.last_success_ms = ms;
            if manual {
                e.last_manual_success_ms = ms
            }
            self.save()
        }
    }
    pub fn selection_profile(&self, s: &str) -> Option<WifiProfile> {
        let e = self.find(s)?;
        let (pass, psk) = e.credentials();
        Some(WifiProfile {
            wapi: e.is_wapi(),
            open: e.open,
            auto_connect: e.auto_connect,
            has_passphrase: pass.is_some(),
            has_psk: psk.is_some(),
            last_success: e.last_success_ms,
            last_manual_success: e.last_manual_success_ms,
        })
    }
    pub fn import_from_windows(&mut self, id: uuid::Uuid) -> usize {
        self.import_profiles(wlan::saved_profiles(id))
    }
    pub fn import_profiles(&mut self, ps: Vec<SavedProfile>) -> usize {
        let mut count = 0;
        let mut dirty = false;
        for p in ps {
            let e = self.entry(&p.ssid);
            if e.has_key() {
                dirty |= p.hidden && !e.hidden;
                e.hidden |= p.hidden;
                continue;
            }
            e.open = p.open;
            e.passphrase = p.passphrase;
            e.psk_hex = p.psk_hex;
            e.auto_connect = p.auto_connect;
            e.hidden = p.hidden;
            count += 1;
            dirty = true
        }
        if dirty {
            self.save()
        }
        count
    }
}
#[cfg_attr(test, test)]
pub fn selftest() {
    let d = Scratch::new();
    let bytes = dpapi(b"roundtrip", true).unwrap();
    assert_ne!(bytes, b"roundtrip");
    assert_eq!(dpapi(&bytes, false).unwrap(), b"roundtrip");
    let mut k = KnownNetworks::load(&d.0, dpapi);
    k.remember("A", Some("abcdefgh".into()), None, false, None, false, None);
    k.remember("B", None, None, true, None, false, None);
    assert_eq!(
        k.import_profiles(vec![SavedProfile {
            ssid: "A".into(),
            hidden: true,
            open: true,
            ..Default::default()
        }]),
        0
    );
    let t = now_ms();
    k.confirm_connection("B", true, t);
    k.confirm_connection("B", false, t + 1);
    k.set_auto_connect("A", false);
    let mut k = KnownNetworks::load(&d.0, dpapi);
    assert!(k.find("A").unwrap().hidden);
    assert!(!k.find("A").unwrap().auto_connect);
    assert!(k.selection_profile("A").unwrap().has_passphrase);
    assert_eq!(k.all()[0].last_manual_success_ms, t);
    assert_eq!(k.all()[0].last_success_ms, t + 1);
    assert!(k.forget("A"));
    assert!(!k.forget("A"));
    let example = "b".repeat(8);
    k.remember_family("B", Some(example.clone()), None, false, Some(true), true, None, true);
    let mut k = KnownNetworks::load(&d.0, dpapi);
    let b = k.find("B").unwrap();
    assert!(b.is_wapi() && b.has_key() && b.passphrase.is_none() && b.psk_hex.is_none());
    assert_eq!(b.credentials(), (Some(example.as_str()), None));
    assert_eq!(b.last_success_ms, 0);
    assert!(k.selection_profile("B").unwrap().wapi);
    k.remember("B", Some("wpa-password".into()), None, false, None, true, None);
    let b = k.find("B").unwrap();
    assert!(!b.is_wapi() && !b.auto_connect);
    assert_eq!(b.credentials(), (Some("wpa-password"), None));
}
