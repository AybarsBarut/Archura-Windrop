// SPDX-License-Identifier: GPL-2.0-only
//! Proxy controller discovery (explicit `controller.json`, FlClash, Clash Verge Rev, and standalone Mihomo/Clash).

use base64::Engine as _;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

const LOCAL_PIPE_PREFIX: &str = r"\\.\pipe\";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyEndpoint {
    Tcp {
        port: u16,
        secret: String,
        core_path: Option<String>,
    },
    Pipe {
        pipe_name: String,
        core_path: Option<String>,
    },
}

impl ProxyEndpoint {
    #[allow(dead_code)]
    pub fn core_path(&self) -> Option<&str> {
        match self {
            ProxyEndpoint::Tcp { core_path, .. } | ProxyEndpoint::Pipe { core_path, .. } => {
                core_path.as_deref()
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControllerSettings {
    pub port: u16,
    pub core_path: String,
    pub protected_secret: String,
}

impl ControllerSettings {
    pub fn load(dir: &Path) -> io::Result<Option<Self>> {
        let file = dir.join("controller.json");
        if !file.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(&file)?;
        let mut settings: Self = serde_json::from_str(&raw)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if settings.port == 0
            || settings.core_path.trim().is_empty()
            || !is_local_abs_path(&settings.core_path)
            || !settings
                .core_path
                .to_ascii_lowercase()
                .ends_with(".exe")
            || settings.protected_secret.is_empty()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid controller port, core path, or secret.",
            ));
        }
        if let Ok(canon) = std::fs::canonicalize(&settings.core_path) {
            let s = canon.to_string_lossy();
            settings.core_path = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
        }
        Ok(Some(settings))
    }

    pub fn lease_file_name(&self) -> String {
        let mut hasher = Sha256::new();
        let key = format!("{}|{}", self.port, self.core_path.to_uppercase());
        hasher.update(key.as_bytes());
        let digest = hex::encode_upper(hasher.finalize());
        format!("lease-{digest}.json")
    }

    pub fn decrypt_secret(&self) -> io::Result<String> {
        let encrypted = base64::engine::general_purpose::STANDARD
            .decode(self.protected_secret.trim())
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        dpapi_unprotect(&encrypted)
    }
}

#[cfg(windows)]
fn dpapi_unprotect(encrypted: &[u8]) -> io::Result<String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    if encrypted.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Empty protected secret",
        ));
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: encrypted.len() as u32,
        pbData: encrypted.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err(io::Error::last_os_error());
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(out_blob.pbData, out_blob.cbData as usize) };
    let res = String::from_utf8(slice.to_vec())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e));
    // Zero plaintext buffer before freeing.
    for b in slice.iter_mut() {
        *b = 0;
    }
    unsafe {
        LocalFree(out_blob.pbData as _);
    }
    res
}

#[cfg(not(windows))]
fn dpapi_unprotect(_encrypted: &[u8]) -> io::Result<String> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "DPAPI is only supported on Windows",
    ))
}

fn is_local_abs_path(p: &str) -> bool {
    let trimmed = p.trim();
    !trimmed.is_empty() && Path::new(trimmed).is_absolute() && !trimmed.starts_with(r"\\")
}

/// Reads FlClash's `shared_preferences.json` to locate an authenticated loopback external-controller.
pub fn discover_flclash() -> Option<ProxyEndpoint> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
    let prefs_path = appdata
        .join("com.follow")
        .join("clash")
        .join("shared_preferences.json");
    discover_flclash_from(&prefs_path)
}

pub fn discover_flclash_from(prefs_path: &Path) -> Option<ProxyEndpoint> {
    let raw = std::fs::read_to_string(prefs_path).ok()?;
    let prefs: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let flutter_cfg_str = prefs.get("flutter.config")?.as_str()?;
    let user: serde_json::Value = serde_json::from_str(flutter_cfg_str).ok()?;
    let patch = user.get("patchClashConfig")?;
    let endpoint = patch.get("external-controller")?.as_str()?;
    let addr: SocketAddr = endpoint.parse().ok()?;
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return None;
    }
    let secret = patch.get("secret")?.as_str()?.to_string();
    if !is_valid_secret(&secret) {
        return None;
    }
    Some(ProxyEndpoint::Tcp {
        port: addr.port(),
        secret,
        core_path: None,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlEndpointConfig {
    pub pipe: Option<String>,
    pub port: u16,
    pub secret: Option<String>,
}

/// Parses top-level Clash/Mihomo controller fields (`external-controller-pipe`,
/// `external-controller`, `secret`) from a YAML file without requiring a full YAML AST.
pub fn parse_clash_yaml(content: &str) -> YamlEndpointConfig {
    let mut raw_pipe: Option<String> = None;
    let mut raw_ctrl: Option<String> = None;
    let mut raw_secret: Option<String> = None;

    for line in content.lines() {
        // Only inspect top-level keys (column 0, non-comment).
        if line.is_empty()
            || line.starts_with(' ')
            || line.starts_with('\t')
            || line.starts_with('#')
            || line.starts_with('-')
        {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = parse_yaml_scalar(rest);
        match key {
            "external-controller-pipe" => raw_pipe = val,
            "external-controller" => raw_ctrl = val,
            "secret" => raw_secret = val,
            _ => {}
        }
    }

    let pipe = raw_pipe.and_then(|p| {
        let lower = p.to_ascii_lowercase();
        if !lower.starts_with(LOCAL_PIPE_PREFIX) {
            return None;
        }
        let name = p[LOCAL_PIPE_PREFIX.len()..].to_string();
        if name.is_empty()
            || name.len() >= 256
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return None;
        }
        Some(name)
    });

    let secret = raw_secret.filter(|s| is_valid_secret(s));
    let port = raw_ctrl
        .as_deref()
        .and_then(parse_loopback_port)
        .filter(|_| secret.is_some())
        .unwrap_or(0);

    YamlEndpointConfig {
        pipe,
        port,
        secret: if port != 0 { secret } else { None },
    }
}

fn parse_yaml_scalar(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('#') {
        return None;
    }
    if let Some(rest) = s.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => break,
                '\\' => {
                    if let Some(next) = chars.next() {
                        match next {
                            '\\' => out.push('\\'),
                            '"' => out.push('"'),
                            'n' => out.push('\n'),
                            'r' => out.push('\r'),
                            't' => out.push('\t'),
                            other => out.push(other),
                        }
                    }
                }
                other => out.push(other),
            }
        }
        return if out.is_empty() { None } else { Some(out) };
    }
    if let Some(rest) = s.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    break;
                }
            } else {
                out.push(c);
            }
        }
        return if out.is_empty() { None } else { Some(out) };
    }
    // Unquoted scalar: strip trailing inline comment (` #...`).
    let unquoted = match s.find(" #") {
        Some(idx) => s[..idx].trim(),
        None => s,
    };
    if unquoted.is_empty() || unquoted == "null" || unquoted == "~" {
        None
    } else {
        Some(unquoted.to_string())
    }
}

fn parse_loopback_port(endpoint: &str) -> Option<u16> {
    let (host, port_str) = endpoint.rsplit_once(':')?;
    let host_ok = host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false);
    if !host_ok {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    if port == 0 { None } else { Some(port) }
}

fn is_valid_secret(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn read_yaml_config(path: &Path) -> Option<YamlEndpointConfig> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() == 0 || meta.len() > 8_000_000 {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_clash_yaml(&text))
}

/// Discovers Clash Verge Rev's controller (named pipe or loopback TCP).
pub fn discover_verge() -> Option<ProxyEndpoint> {
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from)?;
    let profile = appdata
        .join("io.github.clash-verge-rev.clash-verge-rev")
        .join("clash-verge.yaml");
    let cfg = read_yaml_config(&profile)?;

    if !any_process_running(&["verge-mihomo.exe", "verge-mihomo-alpha.exe"]) {
        return None;
    }

    if let Some(pipe) = cfg.pipe {
        if pipe.to_ascii_lowercase().starts_with("verge-mihomo") {
            let prod = pipe
                .replace("-sidecar-release-", "-production-")
                .replace("-sidecar-alpha-", "-production-");
            if prod != pipe && pipe_ready(&prod) {
                return Some(ProxyEndpoint::Pipe {
                    pipe_name: prod,
                    core_path: None,
                });
            }
            if pipe_ready(&pipe) {
                return Some(ProxyEndpoint::Pipe {
                    pipe_name: pipe,
                    core_path: None,
                });
            }
        }
    }

    if cfg.port != 0 {
        if let Some(secret) = cfg.secret {
            return Some(ProxyEndpoint::Tcp {
                port: cfg.port,
                secret,
                core_path: None,
            });
        }
    }
    None
}

/// Discovers standalone Mihomo / Clash core configs when a matching process is running.
pub fn discover_standalone() -> Option<ProxyEndpoint> {
    let matching_exes = find_standalone_process_paths();
    if matching_exes.is_empty() {
        return None;
    }

    let mut candidates = Vec::new();
    for exe in &matching_exes {
        if let Some(dir) = exe.parent() {
            candidates.push((Some(exe.to_string_lossy().into_owned()), dir.join("config.yaml")));
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        candidates.push((None, home.join(".config").join("mihomo").join("config.yaml")));
        candidates.push((None, home.join(".config").join("clash").join("config.yaml")));
    }
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        candidates.push((None, appdata.join("clash").join("config.yaml")));
    }

    for (core_path, cfg_path) in candidates {
        let Some(cfg) = read_yaml_config(&cfg_path) else {
            continue;
        };
        if let Some(pipe) = cfg.pipe {
            if pipe_ready(&pipe) {
                return Some(ProxyEndpoint::Pipe {
                    pipe_name: pipe,
                    core_path,
                });
            }
        }
        if cfg.port != 0 {
            if let Some(secret) = cfg.secret {
                return Some(ProxyEndpoint::Tcp {
                    port: cfg.port,
                    secret,
                    core_path,
                });
            }
        }
    }
    None
}

#[cfg(windows)]
fn pipe_ready(name: &str) -> bool {
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;

    if name.is_empty() || name.len() >= 256 {
        return false;
    }
    let full = format!("{LOCAL_PIPE_PREFIX}{name}");
    let wide: Vec<u16> = full.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { WaitNamedPipeW(wide.as_ptr(), 1) != 0 }
}

#[cfg(not(windows))]
fn pipe_ready(_name: &str) -> bool {
    false
}

#[cfg(windows)]
fn any_process_running(targets: &[&str]) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return false;
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut found = false;
    if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                found = true;
                break;
            }
            if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snap);
    }
    found
}

#[cfg(not(windows))]
fn any_process_running(_targets: &[&str]) -> bool {
    false
}

#[cfg(windows)]
fn find_standalone_process_paths() -> Vec<PathBuf> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return Vec::new();
    }
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    let mut out = Vec::new();
    if unsafe { Process32FirstW(snap, &mut entry) } != 0 {
        loop {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            let stem = name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(&name);
            let lower = stem.to_ascii_lowercase();
            let is_match = lower == "mihomo"
                || lower.starts_with("mihomo-windows-")
                || lower == "clash"
                || lower.starts_with("clash-win")
                || lower == "clash-meta";
            if is_match {
                let proc_h =
                    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID) };
                if !proc_h.is_null() {
                    let mut buf = vec![0u16; 1024];
                    let mut size = buf.len() as u32;
                    if unsafe { QueryFullProcessImageNameW(proc_h, 0, buf.as_mut_ptr(), &mut size) }
                        != 0
                    {
                        out.push(PathBuf::from(String::from_utf16_lossy(&buf[..size as usize])));
                    }
                    unsafe {
                        CloseHandle(proc_h);
                    }
                }
            }
            if unsafe { Process32NextW(snap, &mut entry) } == 0 {
                break;
            }
        }
    }
    unsafe {
        CloseHandle(snap);
    }
    out
}

#[cfg(not(windows))]
fn find_standalone_process_paths() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clash_yaml_tcp_and_pipe() {
        let yaml = r#"
# Clash Verge generated config
mixed-port: 7897
external-controller-pipe: "\\\\.\\pipe\\verge-mihomo-sidecar-release-123"
external-controller: 127.0.0.1:9097 # comment
secret: 'my-secret-token'
proxies:
  - name: demo
    secret: nested-should-be-ignored
"#;
        let parsed = parse_clash_yaml(yaml);
        assert_eq!(
            parsed.pipe.as_deref(),
            Some("verge-mihomo-sidecar-release-123")
        );
        assert_eq!(parsed.port, 9097);
        assert_eq!(parsed.secret.as_deref(), Some("my-secret-token"));

        let unquoted = "external-controller-pipe: \\\\.\\pipe\\verge-mihomo-production-1\n";
        assert_eq!(
            parse_clash_yaml(unquoted).pipe.as_deref(),
            Some("verge-mihomo-production-1")
        );
    }

    #[test]
    fn rejects_non_loopback_controller() {
        let yaml = "external-controller: 0.0.0.0:9090\nsecret: abc\n";
        let parsed = parse_clash_yaml(yaml);
        assert_eq!(parsed.port, 0);
        assert_eq!(parsed.secret, None);
    }

    #[test]
    fn lease_file_name_matches_csharp_sha256_format() {
        let cfg = ControllerSettings {
            port: 9090,
            core_path: r"C:\Clash\mihomo.exe".into(),
            protected_secret: "dummy".into(),
        };
        let name = cfg.lease_file_name();
        assert!(name.starts_with("lease-"));
        assert!(name.ends_with(".json"));
        assert_eq!(name.len(), "lease-".len() + 64 + ".json".len());
    }
}
