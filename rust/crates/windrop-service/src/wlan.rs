// SPDX-License-Identifier: GPL-2.0-only
use crate::{storage::*, tap_net::*};
use std::{
    io,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    ptr::null_mut,
    time::*,
};
use uuid::Uuid;
#[derive(Clone, Default)]
pub struct WlanNetwork {
    pub ssid: String,
    pub bssid: String,
    pub channel: i32,
    pub security: String,
    pub windows_gcmp256: bool,
    pub eap_profile: Option<EapProfile>,
    pub wep: Option<StaticWep>,
    pub windows_wpa: Option<WindowsWpa>,
    pub passphrase: Option<String>,
    pub psk_hex: Option<String>,
    pub open: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowsWpa {
    WpaTkip,
    WpaCcmp,
    RsnTkip,
    RsnCcmp,
}

impl WindowsWpa {
    fn current(auth: u32, cipher: u32) -> Option<Self> {
        match (auth, cipher) {
            (4, 2) => Some(Self::WpaTkip),
            (4, 4) => Some(Self::WpaCcmp),
            (7, 2) => Some(Self::RsnTkip),
            (7, 4) => Some(Self::RsnCcmp),
            _ => None,
        }
    }

    fn policy(self) -> &'static str {
        match self {
            Self::WpaTkip => "wpa-tkip",
            Self::WpaCcmp => "wpa-ccmp",
            Self::RsnTkip => "rsn-tkip",
            Self::RsnCcmp => "rsn-ccmp",
        }
    }

    fn matches(self, xml: &str, ssid: &str) -> bool {
        let (auth, cipher) = match self {
            Self::WpaTkip => ("WPAPSK", "TKIP"),
            Self::WpaCcmp => ("WPAPSK", "AES"),
            Self::RsnTkip => ("WPA2PSK", "TKIP"),
            Self::RsnCcmp => ("WPA2PSK", "AES"),
        };
        let Some(auth_enc) = element(xml, "authEncryption") else { return false };
        element(xml, "SSID").and_then(|s| value(s, "name")).as_deref() == Some(ssid)
            && value(auth_enc, "authentication").as_deref() == Some(auth)
            && value(auth_enc, "encryption").as_deref() == Some(cipher)
            && !value(auth_enc, "useOneX").is_some_and(|x| x != "false")
    }
}

/// A manually selected WPA2-PSK network still needs the CCMP-pairwise policy
/// that permits a TKIP broadcast group key on a WPA/WPA2 mixed access point.
pub fn manual_windows_wpa(security: &str) -> Option<WindowsWpa> {
    (security == "wpa2-psk").then_some(WindowsWpa::RsnCcmp)
}

// Do not serialize or remember this as a general-purpose saved password.
#[derive(Clone)]
pub struct StaticWep {
    shared: bool,
    index: u8,
    key: Vec<u8>,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct SavedProfile {
    pub ssid: String,
    pub passphrase: Option<String>,
    pub psk_hex: Option<String>,
    pub open: bool,
    pub auto_connect: bool,
    pub hidden: bool,
    pub name: String,
}
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn decode(mut s: &str) -> Option<String> {
    let mut out = String::new();
    while let Some((before, rest)) = s.split_once('&') {
        out.push_str(before);
        let (entity, after) = rest.split_once(';')?;
        out.push(match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            e if e.starts_with("#x") => char::from_u32(u32::from_str_radix(&e[2..], 16).ok()?)?,
            e if e.starts_with('#') => char::from_u32(e[1..].parse().ok()?)?,
            _ => return None,
        });
        s = after
    }
    out.push_str(s);
    Some(out)
}
// Return inner spans so DPAPI updates leave extensions and namespace declarations intact.
pub fn element<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut stack = vec![];
    let mut found = None;
    let mut pos = 0;
    while let Some(n) = xml[pos..].find('<') {
        let i = pos + n;
        let tail = &xml[i..];
        if tail.starts_with("<!--") {
            pos = i + tail.find("-->")? + 3;
            continue;
        }
        if tail.starts_with("<?") {
            pos = i + tail.find("?>")? + 2;
            continue;
        }
        if tail.starts_with("<![CDATA[") {
            pos = i + tail.find("]]>")? + 3;
            continue;
        }
        if tail.starts_with("<!") {
            return None;
        }
        let mut quote = None;
        let end = tail.char_indices().find_map(|(j, c)| {
            if Some(c) == quote {
                quote = None
            } else if quote.is_none() {
                if matches!(c, '\'' | '"') {
                    quote = Some(c)
                } else if c == '>' {
                    return Some(j);
                }
            }
            None
        })?;
        pos = i + end + 1;
        let tag = tail[1..end].trim();
        if let Some(close) = tag.strip_prefix('/') {
            let (open, start) = stack.pop()?;
            if open != close {
                return None;
            }
            if found.is_none() && close.rsplit(':').next()?.eq_ignore_ascii_case(name) {
                found = Some(&xml[start..i])
            }
        } else if !tag.ends_with('/') {
            stack.push((tag.split_whitespace().next()?, pos))
        }
    }
    if stack.is_empty() {
        found
    } else {
        None
    }
}
pub fn value(xml: &str, key: &str) -> Option<String> {
    let s = element(xml, key)?;
    if let Some(v) = s
        .strip_prefix("<![CDATA[")
        .and_then(|v| v.strip_suffix("]]>"))
    {
        Some(v.into())
    } else {
        decode(s)
    }
}
pub fn extract_shared_key(xml: &str) -> Option<(Option<String>, Option<String>)> {
    let key = element(xml, "sharedKey")?;
    if value(key, "protected").is_some_and(|v| v.trim().eq_ignore_ascii_case("true")) {
        return None;
    }
    let k = value(key, "keyMaterial")?;
    if value(key, "keyType").as_deref() == Some("networkKey") && k.len() == 64 {
        Some((None, Some(k)))
    } else {
        Some((Some(k), None))
    }
}
pub fn parse_profile(xml: &str, name: &str) -> Option<SavedProfile> {
    let ssid = value(element(xml, "SSID")?, "name")?;
    if ssid.is_empty() {
        return None;
    }
    let mut p = SavedProfile {
        ssid,
        name: name.into(),
        auto_connect: value(xml, "connectionMode").as_deref() != Some("manual"),
        hidden: value(xml, "nonBroadcast").as_deref() == Some("true"),
        ..Default::default()
    };
    match value(xml, "authentication")?.as_str() {
        "OWE" => p.open = true,
        "open" if value(xml, "encryption")? == "none" => p.open = true,
        "WPA2PSK" | "WPAPSK" | "WPA3SAE" => {
            let (pass, psk) = extract_shared_key(xml)?;
            p.passphrase = pass;
            p.psk_hex = psk
        }
        _ => return None,
    }
    Some(p)
}
pub fn profile_xml(p: &SavedProfile, auth: &str) -> Option<String> {
    let encryption = match auth {
        "open" => "none",
        "OWE" | "WPA2PSK" | "WPA3SAE" => "AES",
        _ => return None,
    };
    let shared = if matches!(auth, "open" | "OWE") {
        String::new()
    } else {
        let (t, k) = if let Some(k) = &p.psk_hex {
            ("networkKey", k)
        } else {
            ("passPhrase", p.passphrase.as_ref()?)
        };
        format!("<sharedKey><keyType>{t}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",escape(k))
    };
    Some(format!(
        r#"<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{}</name><SSIDConfig><SSID><name>{}</name></SSID><nonBroadcast>{}</nonBroadcast></SSIDConfig><connectionType>ESS</connectionType><connectionMode>{}</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{encryption}</encryption><useOneX>false</useOneX></authEncryption>{shared}</security></MSM></WLANProfile>"#,
        escape(&p.name),
        escape(&p.ssid),
        p.hidden,
        if p.auto_connect { "auto" } else { "manual" }
    ))
}
fn static_wep(xml: &str, ssid: &str, auth: u32, cipher: u32) -> Option<StaticWep> {
    let security = element(xml, "security")?;
    let auth_enc = element(security, "authEncryption")?;
    let key = element(security, "sharedKey")?;
    if value(element(xml, "SSID")?, "name")? != ssid
        || !matches!((auth, value(auth_enc, "authentication")?.as_str()), (1, "open") | (2, "shared"))
        || value(auth_enc, "encryption")? != "WEP"
        || value(auth_enc, "useOneX").is_some_and(|v| v != "false")
        || element(security, "OneX").is_some()
        || value(key, "keyType")? != "networkKey"
        || value(key, "protected")? != "false"
    {
        return None;
    }
    let index: u8 = value(security, "keyIndex").unwrap_or_else(|| "0".into()).parse().ok()?;
    let material = value(key, "keyMaterial")?;
    let key = match material.len() {
        10 | 26 => hex::decode(material).ok()?,
        5 | 13 if material.is_ascii() && !has_line_break_or_null(&material) => material.into_bytes(),
        _ => return None,
    };
    if index > 3 || !matches!((cipher, key.len()), (1, 5) | (5, 13) | (0x101, 5 | 13)) {
        return None;
    }
    Some(StaticWep { shared: auth == 2, index, key })
}

#[derive(Clone)]
pub struct EapProfile {
    config: String,
    // None is machine authentication, never a fallback for a missing user.
    logon: Option<u64>,
}

// Only inherit the Windows association. No profile identity, account password,
// opaque user blob or private key is imported into the station config.
pub(crate) fn enterprise_eap(xml: &str, ssid: &str, auth: u32, console: Option<u64>) -> Option<EapProfile> {
    let one_x = element(xml, "OneX")?;
    let config = element(one_x, "EAPConfig")?.trim();
    let method = element(config, "EapMethod")?;
    let method_type = value(method, "Type")?;
    if value(element(xml, "SSID")?, "name")? != ssid
        || !matches!((auth, value(xml, "authentication")?.trim()),
            (6, "WPA2") | (11, "WPA3ENT") | (8, "WPA3ENT192" | "WPA3"))
        || (auth == 8 && (method_type.trim() != "13" || value(xml, "encryption")?.trim() != "GCMP256"))
        || value(xml, "useOneX")? != "true"
        || !matches!(method_type.trim(), "13" | "21" | "25")
        || !matches!(value(method, "AuthorId").as_deref().map(str::trim), None | Some("0" | "311"))
        || value(method, "VendorId").is_some_and(|v| v.trim() != "0")
        || value(method, "VendorType").is_some_and(|v| v.trim() != "0")
        || config.len() > 65536
        || config.contains("<!")
        || element(config, "EapHostConfig").is_none()
        || element(config, "Config").is_none()
        || ["Password", "Credentials", "UserData", "KeyMaterial", "ConfigBlob"]
            .iter().any(|name| element(config, name).is_some())
    {
        return None;
    }
    // OneX defaults to machineOrUser when authMode is omitted. Bind that
    // case to a live console too: lack of a session is not machine consent.
    let mode = value(one_x, "authMode");
    let logon = match mode.as_deref().unwrap_or("machineOrUser").trim() {
        "machine" => None,
        "user" | "machineOrUser" => {
            // For tunneled passwords, only the profile's own Windows sign-in
            // method is permitted. Other credentials require interactive UI.
            if method_type.trim() != "13"
                && !value(config, "UseWinLogonCredentials").is_some_and(|v| v.trim() == "true")
            {
                return None;
            }
            Some(console.filter(|v| *v != 0)?)
        }
        _ => return None,
    };
    // Do not broaden the server trust configured for TLS, PEAP or TTLS.
    let validation = element(config, "ServerValidation")?;
    let names = value(validation, "ServerNames").or_else(|| value(validation, "ServerName"))?;
    let root = value(validation, "TrustedRootCA")
        .or_else(|| value(validation, "TrustedRootCAHashes"))
        .or_else(|| value(validation, "TrustedRootCAHash"))?;
    if names.trim().is_empty() || root.trim().is_empty()
        || ["PerformServerValidation", "AcceptServerName"]
            .iter().any(|k| value(config, k).is_some_and(|v| v.trim() != "true"))
    {
        return None;
    }
    Some(EapProfile { config: config.to_owned(), logon })
}

#[cfg(test)]
fn machine_eap(xml: &str, ssid: &str, auth: u32) -> Option<EapProfile> {
    enterprise_eap(xml, ssid, auth, None)
}

// Check only for a provisioned policy. The radio validates the exact certificate
// pins before using the machine key. Treat inaccessible policies as unavailable,
// not as permission to fall back to a shared password on a mixed AP.
pub fn wapi_method<'a>(security: &'a str, ssid: &str, bssid: &str) -> &'a str {
    use windows_sys::Win32::System::Registry::*;
    if !matches!(security, "wapi-cert" | "wapi-mixed") {
        return security;
    }
    let mac = bssid.replace([':', '-'], "");
    if mac.len() != 12 || !mac.bytes().all(|b| b.is_ascii_hexdigit()) || !(1..=32).contains(&ssid.len()) {
        return "wapi-unsupported";
    }
    let path = format!(r"SOFTWARE\windrop\WAPI\{}\{}", hex::encode_upper(ssid), mac.to_ascii_uppercase());
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut key = std::ptr::null_mut();
    let result = unsafe {
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_QUERY_VALUE | KEY_WOW64_64KEY, &mut key)
    };
    match result {
        0 => {
            unsafe { RegCloseKey(key); }
            "wapi-cert"
        }
        2 | 3 if security == "wapi-mixed" => "wapi-psk",
        _ => "wapi-unsupported",
    }
}

/// A cached rejection from an older station must not hide a newly usable
/// Windows profile. Do not clear unrelated hardware or band restrictions.
pub fn retry_profile(n: &WlanNetwork, reason: &str) -> bool {
    let personal = n.passphrase.is_some() || n.psk_hex.is_some();
    match reason {
        "enterprise" => n.eap_profile.is_some(),
        "wep-or-wpa" => n.wep.is_some() || n.windows_wpa.is_some(),
        "tkip-group" => n.windows_wpa.is_some(),
        "WPA3" => n.security == "WPA3" && n.passphrase.is_some(),
        "OWE" => n.security == "OWE" && n.open,
        "no-ccmp" => n.windows_wpa.is_some() || n.eap_profile.is_some()
            || (personal && matches!(n.security.as_str(), "WPA2-Personal" | "WPA3"))
            || (n.open && n.security == "OWE"),
        _ => false,
    }
}

#[test]
fn wlan_retry_only_when_a_matching_profile_is_available() {
    let mut n = WlanNetwork { security: "WPA3".into(), ..Default::default() };
    assert!(!retry_profile(&n, "WPA3"));
    n.passphrase = Some("test-password".into());
    assert!(retry_profile(&n, "WPA3") && retry_profile(&n, "no-ccmp"));
    assert!(!retry_profile(&n, "enterprise") && !retry_profile(&n, "24ghz-only"));
    n = WlanNetwork { security: "OWE".into(), open: true, ..Default::default() };
    assert!(retry_profile(&n, "OWE"));
    assert!(!retry_profile(&n, "WPA3"));
    n.security = "open".into();
    assert!(!retry_profile(&n, "OWE"));
}

#[test]
fn manual_wpa2_psk_preserves_the_windows_mixed_group_policy() {
    assert!(manual_windows_wpa("wpa2-psk").is_some_and(|p| p.matches(
        r#"<WLANProfile><SSID><name>Fixture</name></SSID><authEncryption>
           <authentication>WPA2PSK</authentication><encryption>AES</encryption>
           <useOneX>false</useOneX></authEncryption></WLANProfile>"#,
        "Fixture",
    )));
    assert!(manual_windows_wpa("wpa3-sae").is_none());
    assert!(manual_windows_wpa("wpa2/3-psk").is_none());
}

/// Preflight only. A shared key lets the radio check the AP for CCMP or GCMP.
pub fn unjoinable(n: &WlanNetwork) -> Option<&'static str> {
    if n.security == "wapi-cert" || n.wep.is_some() || n.open || n.passphrase.is_some() || n.psk_hex.is_some() || n.eap_profile.is_some() {
        return None;
    }
    Some(match n.security.as_str() {
        "WPA2-Enterprise" | "WPA3-Enterprise" | "WPA3-Enterprise-192" | "auth 3" | "auth 11" => "enterprise",
        "WPA2-Personal" => "no-ccmp",
        "open" | "auth 2" | "auth 4" => "wep-or-wpa",
        "WPA3" => "WPA3",
        "OWE" => "OWE",
        _ => "unsupported",
    })
}
pub fn has_line_break_or_null(s: &str) -> bool {
    s.contains(['\r', '\n', '\0'])
}
pub fn write_sta_config(
    dir: &Path,
    n: &WlanNetwork,
    tap: &str,
    accel: bool,
    he: bool,
    mac: &str,
) -> io::Result<PathBuf> {
    let text = sta_text(n, tap, accel, he, mac)?;
    check(dir)?;
    let run = dir.join("run");
    secure_dir(&run)?;
    let file = run.join("sta.conf");
    atomic(&file, text.as_bytes())?;
    Ok(file)
}
fn sta_text(n: &WlanNetwork, tap: &str, accel: bool, he: bool, mac: &str) -> io::Result<String> {
    let pass = n.passphrase.as_deref().unwrap_or_default();
    if [
        &n.ssid,
        &n.bssid,
        tap,
        mac,
        pass,
        n.psk_hex.as_deref().unwrap_or_default(),
    ]
    .into_iter()
    .any(has_line_break_or_null)
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let ba = accel as u8;
    let mut text=format!("ssid={}\r\nbssid={}\r\nchannel={}\r\ntap={tap}\r\nba={ba}\r\ntap_writers={ba}\r\nhe={}\r\n",n.ssid,n.bssid,n.channel,he as u8);
    match n.security.as_str() {
        "wapi-cert" => {
            if n.open || n.wep.is_some() || n.windows_wpa.is_some() || n.eap_profile.is_some()
                || n.windows_gcmp256 || n.passphrase.is_some() || n.psk_hex.is_some()
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            text.push_str("require_wapi=1\r\nwapi_cert=1\r\n");
        }
        "wapi-psk" => {
            if n.open || n.wep.is_some() || n.windows_wpa.is_some() || n.eap_profile.is_some()
                || n.windows_gcmp256 || n.passphrase.is_some() == n.psk_hex.is_some()
                || n.passphrase.as_ref().is_some_and(|p| !(8..=63).contains(&p.len()))
                || n.psk_hex.as_ref().is_some_and(|k| k.len() != 64 || !k.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            text.push_str("require_wapi=1\r\n");
        }
        "WPA3" | "wpa3-sae" => text.push_str("require_sae=1\r\n"),
        "OWE" | "owe" => text.push_str("require_owe=1\r\n"),
        _ => {}
    }
    if let Some(policy) = n.windows_wpa {
        if n.open || n.wep.is_some() || n.eap_profile.is_some() || n.windows_gcmp256
            || (n.passphrase.is_none() && n.psk_hex.is_none())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        text += &format!("windows_wpa={}\r\n", policy.policy());
    }
    if n.windows_gcmp256 {
        text.push_str("windows_gcmp256=1\r\n");
    }
    if !mac.is_empty() {
        text += &format!("mac={mac}\r\n")
    }
    if let Some(wep) = &n.wep {
        if n.security != "WEP" || n.open || n.passphrase.is_some() || n.psk_hex.is_some()
            || n.windows_gcmp256 || n.eap_profile.is_some() || wep.index > 3
            || !matches!(wep.key.len(), 5 | 13)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let auth = if wep.shared { 'S' } else { 'O' };
        text += &format!("wep_static={auth}:{}:{}\r\n", wep.index, hex::encode(&wep.key));
    } else if let Some(profile) = n.eap_profile.as_ref() {
        let config = &profile.config;
        use std::fmt::Write;
        if n.open || n.passphrase.is_some() || n.psk_hex.is_some()
            || !matches!(n.security.as_str(), "WPA2-Enterprise" | "WPA3-Enterprise" | "WPA3-Enterprise-192")
            || config.is_empty() || config.len() > 65536
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if n.security == "WPA3-Enterprise-192" {
            let method = element(config, "EapMethod").and_then(|m| value(m, "Type"));
            if !n.windows_gcmp256 || method.as_deref().map(str::trim) != Some("13") {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            text.push_str("require_suite192=1\r\n");
        } else if n.security == "WPA3-Enterprise" {
            text.push_str("require_eap_sha256=1\r\n");
        }
        match profile.logon {
            Some(0) => return Err(io::ErrorKind::InvalidInput.into()),
            Some(id) => write!(text, "eap_user_hex={id:016x}:").unwrap(),
            None => text.push_str("eap_machine_hex="),
        }
        for byte in config.bytes() {
            write!(text, "{byte:02x}").unwrap();
        }
        text.push_str("\r\n");
    } else if n.open {
        text += "open=1\r\n"
    } else if let Some(k) = &n.psk_hex {
        text += &format!("psk={k}\r\n")
    } else if n.security != "wapi-cert" {
        text += &format!("passphrase={pass}\r\n")
    }
    Ok(text)
}
type Id = [u8; 16];
#[repr(C)]
struct Connect {
    mode: u32,
    name: *const u16,
    ssid: usize,
    bssids: usize,
    bss: u32,
    flags: u32,
}
#[link(name = "wlanapi")]
extern "system" {
    fn WlanOpenHandle(v: u32, r: usize, version: *mut u32, h: *mut usize) -> u32;
    fn WlanCloseHandle(h: usize, r: usize) -> u32;
    fn WlanEnumInterfaces(h: usize, r: usize, p: *mut *mut u8) -> u32;
    fn WlanQueryInterface(
        h: usize,
        id: *const Id,
        op: u32,
        r: usize,
        size: *mut u32,
        p: *mut *mut u8,
        t: *mut u32,
    ) -> u32;
    fn WlanSetInterface(
        h: usize,
        id: *const Id,
        op: u32,
        size: u32,
        p: *const PhyRadioState,
        r: usize,
    ) -> u32;
    fn WlanGetProfileList(h: usize, id: *const Id, r: usize, p: *mut *mut u8) -> u32;
    fn WlanGetProfile(
        h: usize,
        id: *const Id,
        name: *const u16,
        r: usize,
        p: *mut *mut u8,
        flags: *mut u32,
        access: *mut u32,
    ) -> u32;
    fn WlanSetProfile(
        h: usize,
        id: *const Id,
        flags: u32,
        xml: *const u16,
        sd: usize,
        overwrite: i32,
        r: usize,
        reason: *mut u32,
    ) -> u32;
    fn WlanConnect(h: usize, id: *const Id, p: *const Connect, r: usize) -> u32;
    fn WlanDisconnect(h: usize, id: *const Id, r: usize) -> u32;
    fn WlanScan(h: usize, id: *const Id, ssid: usize, ie: usize, r: usize) -> u32;
    fn WlanFreeMemory(p: *mut u8);
}
struct Handle(usize);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WlanCloseHandle(self.0, 0);
        }
    }
}
struct Mem(*mut u8);
impl Drop for Mem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { WlanFreeMemory(self.0) }
        }
    }
}
fn ok(code: u32) -> Result<(), u32> {
    if code == 0 {
        Ok(())
    } else {
        Err(code)
    }
}
fn open() -> Result<Handle, u32> {
    let mut h = 0;
    unsafe { ok(WlanOpenHandle(2, 0, &mut 0, &mut h))? }
    Ok(Handle(h))
}
fn word(b: &[u8]) -> u32 {
    u32::from_le_bytes(b[..4].try_into().unwrap())
}
fn name(b: &[u8]) -> String {
    String::from_utf16_lossy(
        &b.chunks_exact(2)
            .map(|x| u16::from_le_bytes([x[0], x[1]]))
            .take_while(|v| *v != 0)
            .collect::<Vec<_>>(),
    )
}
fn list<T>(id: Option<Uuid>, f: impl Fn(&[u8]) -> T) -> Result<Vec<T>, u32> {
    let h = open()?;
    let mut p = Mem(null_mut());
    unsafe {
        let stride = if let Some(id) = id {
            ok(WlanGetProfileList(h.0, &id.to_bytes_le(), 0, &mut p.0))?;
            516
        } else {
            ok(WlanEnumInterfaces(h.0, 0, &mut p.0))?;
            532
        };
        if p.0.is_null() {
            return Ok(vec![]);
        }
        let count = p.0.cast::<u32>().read() as usize;
        Ok(std::slice::from_raw_parts(p.0.add(8), count * stride)
            .chunks_exact(stride)
            .map(f)
            .collect())
    }
}
pub fn interfaces() -> Vec<(Uuid, u32)> {
    list(None, |b| {
        (
            Uuid::from_bytes_le(b[..16].try_into().unwrap()),
            word(&b[528..]),
        )
    })
    .unwrap_or_default()
}
pub fn is_connected(id: Uuid) -> bool {
    interfaces().contains(&(id, 1))
}
pub fn is_connecting(id: Option<Uuid>) -> bool {
    interfaces()
        .iter()
        .any(|(i, s)| id.is_none_or(|v| v == *i) && matches!(s, 5..=7))
}
pub fn profile_list(id: Uuid) -> Result<Vec<(String, u32)>, u32> {
    list(Some(id), |b| (name(&b[..512]), word(&b[512..])))
}
pub fn profile_names(id: Uuid) -> Vec<String> {
    profile_list(id)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.0)
        .collect()
}
pub fn get_profile(id: Uuid, n: &str, plain: bool) -> Result<String, u32> {
    let h = open()?;
    let mut p = Mem(null_mut());
    unsafe {
        ok(WlanGetProfile(
            h.0,
            &id.to_bytes_le(),
            wide(n).as_ptr(),
            0,
            &mut p.0,
            &mut (if plain { 4 } else { 0 }),
            &mut 0,
        ))?;
        Ok(string(p.0.cast()))
    }
}
pub fn set_profile(id: Uuid, xml: &str) -> Result<(), u32> {
    let h = open()?;
    unsafe {
        ok(WlanSetProfile(
            h.0,
            &id.to_bytes_le(),
            0,
            wide(xml).as_ptr(),
            0,
            0,
            0,
            &mut 0,
        ))
    }
}
pub fn saved_profiles(id: Uuid) -> Vec<SavedProfile> {
    let mut seen = std::collections::HashSet::new();
    profile_names(id)
        .into_iter()
        .filter_map(|n| parse_profile(&get_profile(id, &n, true).ok()?, &n))
        .filter(|p| seen.insert(p.ssid.clone()))
        .collect()
}
fn query(id: Uuid, op: u32) -> Result<Vec<u8>, u32> {
    let h = open()?;
    let mut p = Mem(null_mut());
    let mut len = 0;
    unsafe {
        ok(WlanQueryInterface(
            h.0,
            &id.to_bytes_le(),
            op,
            0,
            &mut len,
            &mut p.0,
            &mut 0,
        ))?;
        if p.0.is_null() {
            return Ok(Vec::new());
        }
        Ok(std::slice::from_raw_parts(p.0, len as usize).to_vec())
    }
}
pub fn current(read_key: bool, id: Option<Uuid>) -> Option<WlanNetwork> {
    current_with_access(read_key, id).0
}

// Windows reports the cipher of its current association, not the full RSN
// suite list. A PSK or SAE network may also offer CCMP-128 to the radio.
fn can_read_personal_key(auth: u32, cipher: u32) -> bool {
    matches!(auth, 7 | 9) && matches!(cipher, 4 | 8 | 9)
}

#[test]
fn wlan_legacy_policy_is_bound_to_the_active_association() {
    for (auth, cipher, name, suite, policy) in [
        (4, 2, "WPAPSK", "TKIP", "wpa-tkip"),
        (4, 4, "WPAPSK", "AES", "wpa-ccmp"),
        (7, 2, "WPA2PSK", "TKIP", "rsn-tkip"),
        (7, 4, "WPA2PSK", "AES", "rsn-ccmp"),
    ] {
        let p = WindowsWpa::current(auth, cipher).unwrap();
        let xml = format!("<WLANProfile><SSID><name>Fixture</name></SSID><authEncryption>
            <authentication>{name}</authentication><encryption>{suite}</encryption>
            <useOneX>false</useOneX></authEncryption></WLANProfile>");
        assert!(p.matches(&xml, "Fixture"));
        assert!(!p.matches(&xml, "Other"));
        assert!(!p.matches(&xml.replace(name, "WPA3SAE"), "Fixture"));
        assert!(!p.matches(&xml.replace("false", "true"), "Fixture"));
        let mut net = WlanNetwork {
            windows_wpa: Some(p),
            passphrase: Some("fixture-value".into()),
            ..Default::default()
        };
        assert!(sta_text(&net, "tap", false, false, "").unwrap()
            .contains(&format!("windows_wpa={policy}\r\n")));
        net.open = true;
        assert!(sta_text(&net, "tap", false, false, "").is_err());
    }
    for auth in [1, 2, 3, 6, 8, 9, 10, 11] {
        assert!(WindowsWpa::current(auth, 2).is_none());
        assert!(WindowsWpa::current(auth, 4).is_none());
    }
}

#[test]
fn wlan_wep_requires_explicit_matching_static_profile() {
    let xml = "<WLANProfile><SSID><name>Fixture</name></SSID><security><authEncryption>
        <authentication>open</authentication><encryption>WEP</encryption><useOneX>false</useOneX>
        </authEncryption><sharedKey><keyType>networkKey</keyType><protected>false</protected>
        <keyMaterial>abcde</keyMaterial></sharedKey><keyIndex>2</keyIndex></security></WLANProfile>";
    let mut n = WlanNetwork {
        ssid: "Fixture".into(),
        security: "WEP".into(),
        wep: Some(static_wep(xml, "Fixture", 1, 1).unwrap()),
        ..Default::default()
    };
    assert!(unjoinable(&n).is_none());
    let conf = sta_text(&n, "tap", false, false, "").unwrap();
    assert!(conf.ends_with("wep_static=O:2:6162636465\r\n"));
    assert!(!conf.contains("open=1") && !conf.contains("passphrase="));
    assert!(static_wep(xml, "Fixture", 1, 5).is_none());
    assert!(static_wep(xml, "Fixture", 1, 4).is_none());
    assert!(static_wep(xml, "Fixture", 2, 1).is_none());
    assert!(static_wep(xml, "Other", 1, 1).is_none());
    for (from, to) in [("abcde", "xyz"), ("open", "WPA2PSK"), ("WEP", "AES"),
        (">2<", ">4<"), ("false", "true"), ("abcde", "not-a-key!")] {
        assert!(static_wep(&xml.replace(from, to), "Fixture", 1, 0x101).is_none());
    }
    let shared = xml.replace("open", "shared").replace("abcde", "000102030405060708090a0b0c");
    n.wep = Some(static_wep(&shared, "Fixture", 2, 5).unwrap());
    assert!(sta_text(&n, "tap", false, false, "").unwrap().contains("wep_static=S:2:"));
    n.open = true;
    assert!(sta_text(&n, "tap", false, false, "").is_err());
}

#[test]
fn wlan_machine_eap_requires_matching_windows_policy() {
    let xml = "<WLANProfile><SSID><name>Office</name></SSID><authentication>WPA2</authentication>
        <useOneX>true</useOneX><OneX><authMode>machine</authMode><EAPConfig>
        <EapHostConfig><EapMethod><Type>13</Type><AuthorId>311</AuthorId></EapMethod>
        <Config><ServerValidation><ServerNames>radius.example</ServerNames>
        <TrustedRootCA>aa bb</TrustedRootCA></ServerValidation></Config></EapHostConfig>
        </EAPConfig></OneX></WLANProfile>";
    for ty in ["13", "21", "25"] {
        let mut machine = xml.replace(">13<", &format!(">{ty}<"));
        if ty == "21" {
            machine = machine.replace("TrustedRootCA", "TrustedRootCAHashes");
        }
        let n = WlanNetwork {
            ssid: "Office".into(),
            security: "WPA2-Enterprise".into(),
            eap_profile: Some(machine_eap(&machine, "Office", 6).unwrap()),
            ..Default::default()
        };
        assert_eq!(unjoinable(&n), None);
        let text = sta_text(&n, "tap", false, false, "").unwrap();
        assert_eq!(text.lines().filter(|line| line.starts_with("eap_machine_hex=")).count(), 1);
        assert!(!text.contains("passphrase=") && !text.contains("open=1"));
    }
    let ent = xml.replace(">WPA2<", ">WPA3ENT<");
    let n = WlanNetwork {
        security: "WPA3-Enterprise".into(),
        eap_profile: Some(machine_eap(&ent, "Office", 11).unwrap()),
        ..Default::default()
    };
    assert!(sta_text(&n, "tap", false, false, "").unwrap().contains("require_eap_sha256=1"));
    assert!(machine_eap(xml, "Other", 6).is_none());
    assert!(machine_eap(xml, "Office", 11).is_none());
    assert!(machine_eap(xml, "Office", 8).is_none());
    let strong = xml.replace(">WPA2</authentication>", ">WPA3ENT192</authentication><encryption>GCMP256</encryption>");
    let mut network = WlanNetwork {
        security: "WPA3-Enterprise-192".into(),
        eap_profile: Some(machine_eap(&strong, "Office", 8).unwrap()),
        windows_gcmp256: true,
        ..Default::default()
    };
    let sta = sta_text(&network, "tap", false, false, "").unwrap();
    assert!(sta.contains("require_suite192=1") && sta.contains("windows_gcmp256=1"));
    assert!(!sta.contains("require_eap_sha256"));
    network.windows_gcmp256 = false;
    assert!(sta_text(&network, "tap", false, false, "").is_err());
    for (from, to) in [("GCMP256", "AES"), (">13<", ">25<"), (">13<", ">21<"), ("WPA3ENT192", "WPA3ENT")] {
        assert!(machine_eap(&strong.replace(from, to), "Office", 8).is_none());
    }
    for (from, to) in [("machine", "user"), ("13", "26"), ("aa bb", ""),
        ("radius.example", ""), ("<Config>", "<Config><Password>test</Password>")] {
        assert!(machine_eap(&xml.replace(from, to), "Office", 6).is_none());
    }
}

#[test]
fn wlan_user_eap_keeps_the_explicit_windows_logon_policy() {
    let xml = "<WLANProfile><SSID><name>Campus</name></SSID><authentication>WPA2</authentication>
        <useOneX>true</useOneX><OneX><authMode>user</authMode><EAPConfig>
        <EapHostConfig><EapMethod><Type>13</Type><AuthorId>0</AuthorId></EapMethod>
        <Config><ServerValidation><ServerNames>radius.example</ServerNames>
        <TrustedRootCA>0011223344556677889900112233445566778899</TrustedRootCA>
        </ServerValidation></Config></EapHostConfig></EAPConfig></OneX></WLANProfile>";
    let parse = |x: &str, id: Option<u64>| enterprise_eap(x, "Campus", 6, id);
    for mode in ["user", "machineOrUser"] {
        let xml = xml.replace(">user<", &format!(">{mode}<"));
        assert!(parse(&xml, None).is_none());
        assert!(parse(&xml, Some(0)).is_none());
        for method in ["13", "21", "25"] {
            let mut profile = xml.replace(">13<", &format!(">{method}<"));
            if method != "13" {
                assert!(parse(&profile, Some(7)).is_none());
                profile = profile.replace("</Config>", "<UseWinLogonCredentials>true</UseWinLogonCredentials></Config>");
            }
            let eap = parse(&profile, Some(7)).unwrap();
            let network = WlanNetwork {
                security: "WPA2-Enterprise".into(), eap_profile: Some(eap), ..Default::default()
            };
            let text = sta_text(&network, "tap", false, false, "").unwrap();
            assert!(text.contains("eap_user_hex=0000000000000007:"));
            assert!(!text.contains("eap_machine_hex") && !text.contains("passphrase="));
            assert!(parse(&profile.replace("radius.example", ""), Some(7)).is_none());
            assert!(parse(&profile.replace("</Config>", "<UserData>ignored</UserData></Config>"), Some(7)).is_none());
        }
    }
    let default_mode = xml.replace("<authMode>user</authMode>", "");
    assert!(parse(&default_mode, None).is_none());
    assert_eq!(parse(&default_mode, Some(7)).unwrap().logon, Some(7));
    assert!(parse(&xml.replace(">user<", ">guest<"), Some(7)).is_none());
    let ttls = default_mode.replace(">13<", ">21<");
    assert!(parse(&ttls, Some(7)).is_none());
    let ttls = ttls.replace("</Config>", "<UseWinlogonCredentials>true</UseWinlogonCredentials></Config>");
    assert_eq!(parse(&ttls, Some(7)).unwrap().logon, Some(7));
    let machine = xml.replace(">user<", ">machine<");
    assert!(parse(&machine, Some(7)).unwrap().logon.is_none());
}

#[test]
fn windows_gcmp256_does_not_rule_out_a_ccmp_association() {
    for auth in [7, 9] {
        assert!(can_read_personal_key(auth, 8));
        assert!(can_read_personal_key(auth, 9));
        assert!(can_read_personal_key(auth, 4));
        assert!(!can_read_personal_key(auth, 2));
    }
    // WPA3 Enterprise 192-bit (8) is distinct from SAE (9).
    for auth in [1, 6, 8, 10, 11] {
        assert!(!can_read_personal_key(auth, 4));
        assert!(!can_read_personal_key(auth, 8));
        assert!(!can_read_personal_key(auth, 9));
    }
}

pub fn current_with_access(read_key: bool, id: Option<Uuid>) -> (Option<WlanNetwork>, bool) {
    let mut denied = false;
    let network = interfaces()
        .into_iter()
        .filter(|(i, s)| *s == 1 && id.is_none_or(|v| v == *i))
        .find_map(|(i, _)| {
            let b = query(i, 7)
                .inspect_err(|&code| denied |= code == 5)
                .ok()?;
            if b.len() < 604 || word(&b) != 1 {
                return None;
            }
            let auth = word(&b[596..]);
            let cipher = word(&b[600..]);
            let mut n = WlanNetwork {
                ssid: String::from_utf8_lossy(&b[524..524 + word(&b[520..]).min(32) as usize])
                    .into_owned(),
                bssid: b[560..566]
                    .iter()
                    .map(|x| format!("{x:02x}"))
                    .collect::<Vec<_>>()
                    .join(":"),
                channel: query(i, 8)
                    .ok()
                    .filter(|b| b.len() >= 4)
                    .map_or(0, |b| word(&b) as i32),
                security: match auth {
                    1 => "open".into(),
                    7 => "WPA2-Personal".into(),
                    6 => "WPA2-Enterprise".into(),
                    8 => "WPA3-Enterprise-192".into(),
                    11 => "WPA3-Enterprise".into(),
                    9 => "WPA3".into(),
                    10 => "OWE".into(),
                    _ => format!("auth {auth}"),
                },
                windows_gcmp256: cipher == 9,
                open: matches!((auth, cipher), (1, 0) | (10, 4 | 8 | 9)),
                ..Default::default()
            };
            if read_key && matches!(auth, 1 | 2) && matches!(cipher, 1 | 5 | 0x101) {
                n.wep = get_profile(i, &name(&b[8..520]), true)
                    .ok()
                    .and_then(|xml| static_wep(&xml, &n.ssid, auth, cipher));
                if n.wep.is_some() {
                    n.security = "WEP".into();
                }
            }
            if read_key && matches!((auth, cipher), (6 | 11, 4 | 8 | 9) | (8, 9)) {
                let before = crate::wlan_user_data::console_logon();
                n.eap_profile = get_profile(i, &name(&b[8..520]), false).ok().and_then(|xml| {
                    let profile = enterprise_eap(&xml, &n.ssid, auth, before)?;
                    if profile.logon.is_some() {
                        // A fast user switch, roam or profile change must not authorize
                        // this association in a different user's session.
                        let active = query(i, 7).ok()?;
                        if active.len() < 604 || word(&active) != 1 || active[8..566] != b[8..566]
                            || active[596..604] != b[596..604]
                            || crate::wlan_user_data::console_logon() != before
                        {
                            return None;
                        }
                    }
                    Some(profile)
                });
            }
            let wpa = WindowsWpa::current(auth, cipher);
            if read_key && (can_read_personal_key(auth, cipher) || wpa.is_some()) {
                if let Some((pass, psk)) = get_profile(i, &name(&b[8..520]), true)
                    .ok()
                    .and_then(|xml| {
                        n.windows_wpa = wpa.filter(|policy| policy.matches(&xml, &n.ssid));
                        if !can_read_personal_key(auth, cipher) && n.windows_wpa.is_none() {
                            return None;
                        }
                        extract_shared_key(&xml)
                    })
                {
                    if auth == 4 {
                        n.security = "WPA-Personal".into();
                    } else if cipher == 2 {
                        n.security = "WPA2-TKIP".into();
                    }
                    n.passphrase = pass;
                    n.psk_hex = psk
                }
            }
            Some(n)
        });
    (network, denied)
}
pub fn disconnect(id: Uuid) -> Result<(), u32> {
    let h = open()?;
    unsafe { ok(WlanDisconnect(h.0, &id.to_bytes_le(), 0)) }
}
pub fn scan(id: Uuid) -> Result<(), u32> {
    let h = open()?;
    unsafe { ok(WlanScan(h.0, &id.to_bytes_le(), 0, 0, 0)) }
}
/// The Windows profile to connect: `preferred` when Windows has it. `saved` holds only the
/// personal and open ones, so an 802.1X network is found by its profile name (#473).
fn default_profile(saved: &[SavedProfile], names: Vec<String>, preferred: &str) -> Option<String> {
    saved
        .iter()
        .find(|p| p.ssid == preferred)
        .map(|p| p.name.clone())
        .or_else(|| names.iter().find(|n| *n == preferred).cloned())
        .or_else(|| {
            saved
                .iter()
                .min_by_key(|p| (!p.auto_connect, p.hidden))
                .map(|p| p.name.clone())
        })
        .or_else(|| names.into_iter().next())
}
pub fn connect_default(id: Uuid, preferred: &str, cancel: &dyn Fn() -> bool) -> bool {
    let Some(n) = default_profile(&saved_profiles(id), profile_names(id), preferred) else {
        return false;
    };
    let w = wide(&n);
    let p = Connect {
        mode: 0,
        name: w.as_ptr(),
        ssid: 0,
        bssids: 0,
        bss: 1,
        flags: 0,
    };
    let start = Instant::now();
    let mut attempts = 0;
    while start.elapsed().as_secs() < 20 && !cancel() {
        if is_connected(id) {
            if ipv4_ready(id) || current(false, Some(id)).is_some() {
                return true;
            }
        } else if attempts < 2
            && start.elapsed().as_secs() >= 5 * attempts
            && !is_connecting(Some(id))
        {
            if let Ok(h) = open() {
                unsafe {
                    WlanConnect(h.0, &id.to_bytes_le(), &p, 0);
                }
            }
            attempts += 1
        }
        std::thread::sleep(Duration::from_secs(1))
    }
    false
}
#[repr(u32)]
#[derive(PartialEq, Clone, Copy)]
pub enum Dot11RadioState {
    Unknown,
    On,
    Off,
}
#[repr(C)]
pub struct PhyRadioState {
    index: u32,
    software: Dot11RadioState,
    hardware: Dot11RadioState,
}
fn phys(id: Uuid) -> Option<Vec<PhyRadioState>> {
    let b = query(id, 4).ok()?;
    let count = word(b.get(..4)?) as usize;
    if !(1..=64).contains(&count) {
        return None;
    }
    let state = |x| match x {
        1 => Dot11RadioState::On,
        2 => Dot11RadioState::Off,
        _ => Dot11RadioState::Unknown,
    };
    Some(
        b.get(4..4 + 12 * count)?
            .chunks_exact(12)
            .map(|p| PhyRadioState {
                index: word(p),
                software: state(word(&p[4..])),
                hardware: state(word(&p[8..])),
            })
            .collect(),
    )
}
fn unanimous(p: &[PhyRadioState]) -> Option<bool> {
    let s = p.first()?.software;
    (s != Dot11RadioState::Unknown && p.iter().all(|v| v.software == s))
        .then_some(s == Dot11RadioState::On)
}
pub fn software_radio_enabled(id: Uuid) -> Option<bool> {
    unanimous(&phys(id)?)
}
pub fn try_restore_software_radio(id: Uuid, on: bool) -> bool {
    let (Ok(h), Some(states)) = (open(), phys(id)) else {
        return false;
    };
    let software = if on {
        Dot11RadioState::On
    } else {
        Dot11RadioState::Off
    };
    for p in states {
        if p.software != software
            && unsafe {
                WlanSetInterface(
                    h.0,
                    &id.to_bytes_le(),
                    4,
                    12,
                    &PhyRadioState {
                        index: p.index,
                        software,
                        hardware: Dot11RadioState::Unknown,
                    },
                    0,
                )
            } != 0
        {
            return false;
        }
    }
    software_radio_enabled(id) == Some(on)
}
pub fn is_apipa(ip: Ipv4Addr) -> bool {
    is_ipv4_apipa(ip)
}
pub fn ipv4_ready(id: Uuid) -> bool {
    adapters()
        .iter()
        .any(|a| a.id == id && a.kind == 71 && a.pair().is_some())
}
pub fn wait_for_ipv4(id: Uuid, timeout: Duration, cancel: &dyn Fn() -> bool) -> bool {
    let start = Instant::now();
    while !cancel() {
        if ipv4_ready(id) {
            return true;
        }
        if start.elapsed() >= timeout {
            break;
        }
        std::thread::sleep(Duration::from_millis(250))
    }
    false
}
// VPN adapters may expose an Ethernet interface and a default gateway without
// providing the wired uplink that should suppress automatic Wi-Fi connection.
fn is_wired_uplink(a: &Adapter) -> bool {
    let desc = a.desc.to_ascii_lowercase();
    let name = a.name.to_ascii_lowercase();
    a.up
        && matches!(a.kind, 6 | 62 | 69 | 117)
        && !station_tap_is_known_name(&a.name)
        && !a.gateways.is_empty()
        // Hyper-V's Default Switch exposes an "Ethernet" adapter with a gateway but is
        // not the wired uplink that should suppress automatic Wi-Fi. Do not ignore every
        // "vEthernet (name)" adapter: an external virtual switch can be the host's real
        // wired uplink and should still count as wired.
        && !(desc.contains("hyper-v virtual") && name.contains("default switch"))
        && ![
            "tap-windows",
            "wintun",
            "wireguard",
            "remote ndis",
            "apple mobile device",
            "bluetooth",
            "radmin vpn",
        ]
        .iter()
        .any(|d| desc.contains(d))
}

pub fn wired_up() -> bool {
    adapters().iter().any(is_wired_uplink)
}

#[cfg(test)]
#[test]
fn wired_uplink_ignores_radmin_vpn() {
    let ethernet = Adapter {
        kind: 6,
        up: true,
        desc: "Realtek PCIe GbE Family Controller".into(),
        gateways: vec![Ipv4Addr::new(192, 0, 2, 1)],
        ..Default::default()
    };
    assert!(is_wired_uplink(&ethernet));
    let radmin = Adapter {
        desc: "Famatech Radmin VPN Ethernet Adapter".into(),
        ..ethernet.clone()
    };
    assert!(!is_wired_uplink(&radmin));
    assert!(!is_wired_uplink(&Adapter {
        desc: "FAMATECH RADMIN VPN ETHERNET ADAPTER".into(),
        ..radmin.clone()
    }));
    assert!(!is_wired_uplink(&Adapter {
        desc: "TAP-Windows Adapter V9".into(),
        ..ethernet.clone()
    }));
    assert!(!is_wired_uplink(&Adapter {
        name: "windrop".into(),
        ..ethernet.clone()
    }));
    assert!(!is_wired_uplink(&Adapter {
        up: false,
        ..ethernet.clone()
    }));
    let hyperv_switch = Adapter {
        name: "vEthernet (Default Switch)".into(),
        desc: "Hyper-V Virtual Ethernet Adapter".into(),
        ..ethernet.clone()
    };
    assert!(!is_wired_uplink(&hyperv_switch));
    // An external vSwitch adapter can be the host's actual wired uplink.
    let hyperv_external = Adapter {
        name: "vEthernet (Corp Switch)".into(),
        desc: "Hyper-V Virtual Ethernet Adapter".into(),
        ..ethernet.clone()
    };
    assert!(is_wired_uplink(&hyperv_external));
    assert!(!is_wired_uplink(&Adapter {
        gateways: vec![],
        ..ethernet.clone()
    }));
    assert!(!is_wired_uplink(&Adapter {
        kind: 71,
        ..ethernet.clone()
    }));
    let disconnected_ethernet = Adapter {
        up: false,
        ..ethernet.clone()
    };
    assert!(![radmin.clone(), disconnected_ethernet]
        .iter()
        .any(is_wired_uplink));
    assert!([radmin, ethernet].iter().any(is_wired_uplink));
}

#[cfg_attr(test, test)]
pub fn selftest() {
    let saved = |ssid: &str, auto_connect| SavedProfile {
        ssid: ssid.into(),
        name: format!("{ssid} profile"),
        auto_connect,
        ..Default::default()
    };
    let home = [saved("Cafe", false), saved("Home", true)];
    let names = || {
        vec![
            "Cafe profile".into(),
            "Campus".into(),
            "Home profile".into(),
        ]
    };
    for (preferred, want) in [
        ("Cafe", "Cafe profile"),
        ("Campus", "Campus"),
        ("gone", "Home profile"),
        ("", "Home profile"),
    ] {
        assert_eq!(
            default_profile(&home, names(), preferred).as_deref(),
            Some(want)
        );
    }
    assert_eq!(default_profile(&[], vec![], "Home"), None);
    for auth in ["open", "OWE", "WPA2PSK", "WPA3SAE"] {
        let open = matches!(auth, "open" | "OWE");
        let p = SavedProfile {
            name: "other".into(),
            ssid: "A&<'\"☃>".into(),
            passphrase: (!open).then(|| "password&<>".into()),
            open,
            hidden: true,
            ..Default::default()
        };
        let xml = profile_xml(&p, auth).unwrap();
        assert_eq!(parse_profile(&xml, "other"), Some(p));
    }
    assert_eq!(value("<x:name>&#x41;&#66;</x:name>", "name").unwrap(), "AB");
    for s in ["MyWiFi-5G", "pass!@# 123"] {
        assert!(!has_line_break_or_null(s))
    }
    for s in ["a\nbssid=x", "a\rb", "a\0b"] {
        assert!(has_line_break_or_null(s))
    }
    let mut n = WlanNetwork {
        passphrase: Some("pass\ntap=evil".into()),
        ..Default::default()
    };
    assert_eq!(
        write_sta_config(Path::new(""), &n, "tap", false, false, "")
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(unjoinable(&n), None);
    n.passphrase = None;
    for (s, why) in [
        ("WPA2-Enterprise", "enterprise"),
        ("WPA3-Enterprise", "enterprise"),
        ("open", "wep-or-wpa"),
        ("WPA2-Personal", "no-ccmp"),
    ] {
        n.security = s.into();
        assert_eq!(unjoinable(&n), Some(why))
    }
    n.open = true;
    assert_eq!(unjoinable(&n), None);
    let p = SavedProfile {
        ssid: "hidden".into(),
        psk_hex: Some("00".repeat(32)),
        name: "raw".into(),
        auto_connect: true,
        ..Default::default()
    };
    let xml = profile_xml(&p, "WPA2PSK").unwrap();
    assert_eq!(parse_profile(&xml, "raw"), Some(p));
    assert!(parse_profile(
        &xml.replace(">false</protected>", ">true</protected>"),
        "raw"
    )
    .is_none());
    assert!(parse_profile(&xml.replace("WPA2PSK", "WPA2"), "raw").is_none());
    let wpa3_xml = profile_xml(
        &SavedProfile {
            ssid: "Wpa3Net".into(),
            passphrase: Some("wpa3secret".into()),
            name: "Wpa3Net".into(),
            ..Default::default()
        },
        "WPA3SAE",
    )
    .unwrap()
    .replace("<authentication>WPA3SAE</authentication>", "<authentication>WPA3</authentication>");
    assert!(parse_profile(&wpa3_xml, "enterprise").is_none());
    assert_eq!(
        extract_shared_key(&wpa3_xml),
        Some((Some("wpa3secret".into()), None))
    );
    assert_eq!(
        extract_shared_key(&wpa3_xml.replace(">false</protected>", ">true</protected>")),
        None
    );
    let station = WlanNetwork {
        ssid: "Test".into(),
        bssid: "00:11:22:33:44:55".into(),
        channel: 36,
        passphrase: Some("pass1234".into()),
        ..Default::default()
    };
    assert_eq!(sta_text(&station,"{TAP}",true,false,"AA").unwrap(),"ssid=Test\r\nbssid=00:11:22:33:44:55\r\nchannel=36\r\ntap={TAP}\r\nba=1\r\ntap_writers=1\r\nhe=0\r\nmac=AA\r\npassphrase=pass1234\r\n");
    for (security, flag) in [
        ("WPA3", "require_sae=1"),
        ("wpa3-sae", "require_sae=1"),
        ("wapi-psk", "require_wapi=1"),
        ("OWE", "require_owe=1"),
        ("owe", "require_owe=1"),
    ] {
        let open = flag.starts_with("require_owe");
        let network = WlanNetwork {
            security: security.into(),
            open,
            passphrase: if open { None } else { station.passphrase.clone() },
            ..station.clone()
        };
        let text = sta_text(&network, "tap", false, false, "").unwrap();
        assert!(text.lines().any(|line| line == flag));
        assert_eq!(text.contains("open=1"), open);
        assert_eq!(text.contains("passphrase="), !open);
    }
    let mut cert = WlanNetwork { security: "wapi-cert".into(), ..station.clone() };
    assert!(sta_text(&cert, "tap", false, false, "").is_err());
    cert.passphrase = None;
    assert_eq!(unjoinable(&cert), None);
    let text = sta_text(&cert, "tap", false, false, "").unwrap();
    assert!(text.contains("require_wapi=1\r\nwapi_cert=1\r\n"));
    assert!(!text.contains("passphrase=") && !text.contains("open=") && !text.contains("psk="));
    assert_eq!(wapi_method("wapi-mixed", "a", "invalid"), "wapi-unsupported");
    let mixed = WlanNetwork { windows_gcmp256: true, ..station.clone() };
    assert_eq!(unjoinable(&mixed), None);
    assert!(sta_text(&mixed, "tap", false, false, "").unwrap().contains("windows_gcmp256=1\r\n"));
    assert!(sta_text(&station, "bad\0", false, false, "").is_err());
    assert!(sta_text(&station, "tap", false, false, "bad\r").is_err());
    assert!(sta_text(
        &WlanNetwork {
            open: true,
            ..station.clone()
        },
        "tap",
        false,
        true,
        ""
    )
    .unwrap()
    .ends_with("he=1\r\nopen=1\r\n"));
    assert!(sta_text(
        &WlanNetwork {
            psk_hex: Some("abcd".into()),
            ..station
        },
        "tap",
        false,
        false,
        ""
    )
    .unwrap()
    .ends_with("psk=abcd\r\n"));
    let phy = |software| PhyRadioState {
        index: 0,
        software,
        hardware: Dot11RadioState::Unknown,
    };
    use Dot11RadioState::*;
    assert_eq!(unanimous(&[phy(On), phy(Off)]), None);
    assert_eq!(unanimous(&[phy(On)]), Some(true));
    assert_eq!(unanimous(&[]), None);
}
