// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Software update metadata parsing, channel selection, proxy resolution, and
//! SHA-256 verification matching `app/Windrop.Core/Settings/Updater.cs`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const RELEASES_API: &str =
    "https://api.github.com/repos/AybarsBarut/Archura-Windrop/releases?per_page=15";
pub const RELEASES_ATOM: &str = "https://github.com/AybarsBarut/Archura-Windrop/releases.atom";
pub const RELEASES_LATEST: &str = "https://github.com/AybarsBarut/Archura-Windrop/releases/latest";
pub const TAG_URL_PREFIX: &str = "https://github.com/AybarsBarut/Archura-Windrop/releases/tag/";
pub const DOWNLOAD_URL_PREFIX: &str =
    "https://github.com/AybarsBarut/Archura-Windrop/releases/download/";
pub const RELEASES_PAGE: &str = "https://github.com/AybarsBarut/Archura-Windrop/releases";

/// Public GitHub mirrors offered when github.com cannot deliver the installer bytes.
/// The SHA-256 digest always comes from GitHub's release metadata, never from a mirror.
pub const MIRRORS: &[&str] = &["https://gh-proxy.com/", "https://ghfast.top/"];

/// Numeric version (`major.minor.patch[.rev]`) matching C# `System.Version.TryParse`.
/// Intentionally rejects prerelease suffixes like `-alpha` or `-beta` so test builds
/// are never pushed by the in-app updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumericVersion {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub revision: Option<u32>,
}

impl NumericVersion {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return None;
        }
        let parts: Vec<&str> = s.split('.').collect();
        if !(2..=4).contains(&parts.len()) {
            return None;
        }
        let major = parts[0].parse().ok()?;
        let minor = parts[1].parse().ok()?;
        let build = if parts.len() >= 3 {
            parts[2].parse().ok()?
        } else {
            0
        };
        let revision = if parts.len() == 4 {
            Some(parts[3].parse().ok()?)
        } else {
            None
        };
        Some(Self {
            major,
            minor,
            build,
            revision,
        })
    }

    fn key(&self) -> (u32, u32, u32, u32) {
        (self.major, self.minor, self.build, self.revision.unwrap_or(0))
    }
}

impl Ord for NumericVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl PartialOrd for NumericVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for NumericVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.revision {
            Some(r) => write!(f, "{}.{}.{}.{}", self.major, self.minor, self.build, r),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.build),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus {
    UpToDate,
    Available,
    RateLimited,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub version: NumericVersion,
    pub tag: String,
    pub url: String,
    pub sha256: String,
    pub preview: bool,
    pub page: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckResult {
    pub status: CheckStatus,
    pub release: Option<Release>,
    pub newer_tag: Option<String>,
    pub page_url: Option<String>,
    pub detail: Option<String>,
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Parses GitHub `/releases` JSON and returns the newest eligible installer release
/// strictly newer than `current`. Never returns a release without a `sha256:` digest
/// or a valid `github.com/AybarsBarut/Archura-Windrop/releases/download/` asset URL.
pub fn parse_releases(
    json: &str,
    current: NumericVersion,
    include_preview: bool,
) -> Result<Option<Release>, String> {
    let val: Value = serde_json::from_str(json).map_err(|e| format!("invalid releases json: {e}"))?;
    let arr = val
        .as_array()
        .ok_or_else(|| "releases json must be an array".to_string())?;
    let mut best: Option<Release> = None;
    for r in arr {
        if r.get("draft").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let preview = r.get("prerelease").and_then(|v| v.as_bool()) == Some(true);
        if preview && !include_preview {
            continue;
        }
        let tag = r.get("tag_name").and_then(|v| v.as_str()).unwrap_or("");
        let Some(ver) = NumericVersion::parse(tag) else {
            continue;
        };
        if ver <= current {
            continue;
        }
        let page = r
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let Some(assets) = r.get("assets").and_then(|v| v.as_array()) else {
            continue;
        };
        for a in assets {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if !name.starts_with("Archura-Windrop-Setup-v") || !name.ends_with("-win-x64.exe") {
                continue;
            }
            let digest = a.get("digest").and_then(|v| v.as_str()).unwrap_or("");
            let Some(hex_part) = digest.strip_prefix("sha256:") else {
                continue;
            };
            let sha = hex_part.to_ascii_lowercase();
            if !is_sha256_hex(&sha) {
                continue;
            }
            let url = a
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !url.starts_with(DOWNLOAD_URL_PREFIX) {
                continue;
            }
            if best.as_ref().is_none_or(|b| ver > b.version) {
                best = Some(Release {
                    version: ver,
                    tag: tag.to_string(),
                    url: url.to_string(),
                    sha256: sha,
                    preview,
                    page: page.clone(),
                });
            }
        }
    }
    Ok(best)
}

/// Extracts a 64-hex SHA-256 digest from a GitHub release HTML page fallback.
pub fn parse_html_sha256(html: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)SHA-256:\s*(?:<code[^>]*>)?([0-9a-f]{64})").expect("sha256 regex")
    });
    re.captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
}

/// Parses a Windows `Internet Settings\ProxyServer` registry value into a single proxy URL,
/// preferring `https`, then `http`, then `socks`/`socks5`.
pub fn pick_proxy_endpoint(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return Some(if trimmed.contains("://") {
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        });
    }
    let mut https: Option<String> = None;
    let mut http: Option<String> = None;
    let mut socks: Option<String> = None;
    for part in trimmed.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((scheme_raw, host_raw)) = part.split_once('=') else {
            continue;
        };
        let scheme = scheme_raw.trim().to_ascii_lowercase();
        let host = host_raw.trim();
        if host.is_empty() {
            continue;
        }
        match scheme.as_str() {
            "https" if https.is_none() => {
                https = Some(if host.contains("://") {
                    host.to_string()
                } else {
                    format!("http://{host}")
                });
            }
            "http" if http.is_none() => {
                http = Some(if host.contains("://") {
                    host.to_string()
                } else {
                    format!("http://{host}")
                });
            }
            "socks" | "socks5" if socks.is_none() => {
                socks = Some(if host.contains("://") {
                    host.to_string()
                } else {
                    format!("socks5://{host}")
                });
            }
            _ => {}
        }
    }
    https.or(http).or(socks)
}

/// Builds direct + mirror candidate URLs for a GitHub download URL.
pub fn download_candidates(url: &str) -> Vec<String> {
    let mut out = vec![url.to_string()];
    if url.starts_with("https://github.com/")
        || url.starts_with("https://raw.githubusercontent.com/")
    {
        for m in MIRRORS {
            out.push(format!("{}/{}", m.trim_end_matches('/'), url));
        }
    }
    out
}

/// Download progress snapshot emitted while fetching an installer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub percent: u8,
    pub bytes_per_second: u64,
}

/// Overridable endpoint set for [`check_updates_with`] (defaults to production GitHub URLs).
#[derive(Debug, Clone)]
pub struct UpdateEndpoints {
    pub releases_api: String,
    pub releases_atom: String,
    pub releases_latest: String,
    pub tag_url_prefix: String,
    pub download_url_prefix: String,
    pub releases_page: String,
}

impl Default for UpdateEndpoints {
    fn default() -> Self {
        Self {
            releases_api: RELEASES_API.to_string(),
            releases_atom: RELEASES_ATOM.to_string(),
            releases_latest: RELEASES_LATEST.to_string(),
            tag_url_prefix: TAG_URL_PREFIX.to_string(),
            download_url_prefix: DOWNLOAD_URL_PREFIX.to_string(),
            releases_page: RELEASES_PAGE.to_string(),
        }
    }
}

/// Reads the current Windows user proxy (`HKCU\...\Internet Settings`) if enabled.
pub fn resolve_system_proxy() -> Option<(String, bool)> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_SUCCESS;
        use windows_sys::Win32::System::Registry::{
            RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
            REG_DWORD, REG_SZ,
        };

        fn wide(s: &str) -> Vec<u16> {
            s.encode_utf16().chain(std::iter::once(0)).collect()
        }

        fn query_dword(hkey: HKEY, name: &str) -> Option<u32> {
            let n = wide(name);
            let mut ty = 0u32;
            let mut val = 0u32;
            let mut sz = 4u32;
            let rc = unsafe {
                RegQueryValueExW(
                    hkey,
                    n.as_ptr(),
                    std::ptr::null(),
                    &mut ty,
                    (&mut val as *mut u32).cast::<u8>(),
                    &mut sz,
                )
            };
            if rc == ERROR_SUCCESS && ty == REG_DWORD && sz == 4 {
                Some(val)
            } else {
                None
            }
        }

        fn query_sz(hkey: HKEY, name: &str) -> Option<String> {
            let n = wide(name);
            let mut ty = 0u32;
            let mut sz = 0u32;
            let rc = unsafe {
                RegQueryValueExW(
                    hkey,
                    n.as_ptr(),
                    std::ptr::null(),
                    &mut ty,
                    std::ptr::null_mut(),
                    &mut sz,
                )
            };
            if rc != ERROR_SUCCESS || ty != REG_SZ || sz < 2 {
                return None;
            }
            let mut buf = vec![0u16; (sz as usize + 1) / 2];
            let rc2 = unsafe {
                RegQueryValueExW(
                    hkey,
                    n.as_ptr(),
                    std::ptr::null(),
                    &mut ty,
                    buf.as_mut_ptr().cast::<u8>(),
                    &mut sz,
                )
            };
            if rc2 != ERROR_SUCCESS {
                return None;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        }

        let sub = wide(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings");
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, sub.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc != ERROR_SUCCESS || hkey.is_null() {
            return None;
        }
        let enabled = query_dword(hkey, "ProxyEnable").unwrap_or(0);
        let res = if enabled != 0 {
            query_sz(hkey, "ProxyServer")
                .and_then(|raw| pick_proxy_endpoint(&raw))
                .map(|picked| {
                    let override_raw = query_sz(hkey, "ProxyOverride").unwrap_or_default();
                    let bypass_local = override_raw.to_ascii_lowercase().contains("<local>");
                    (picked, bypass_local)
                })
        } else {
            None
        };
        unsafe { RegCloseKey(hkey) };
        res
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Builds a fresh `reqwest::Client` using system proxy settings and `user_agent`.
pub fn build_http_client(timeout: Duration, user_agent: &str) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(timeout)
        .user_agent(user_agent);
    if let Some((proxy_url, bypass_local)) = resolve_system_proxy() {
        if let Ok(mut proxy) = reqwest::Proxy::all(&proxy_url) {
            if bypass_local {
                proxy = proxy.no_proxy(reqwest::NoProxy::from_string(
                    "localhost,127.0.0.1,[::1]",
                ));
            }
            builder = builder.proxy(proxy);
        }
    }
    builder
        .build()
        .map_err(|e| format!("http client build failed: {e}"))
}

/// Strips XML-illegal control characters from Atom release feeds (#291).
pub fn strip_invalid_xml_chars(xml: &str) -> String {
    xml.chars()
        .filter(|&c| {
            let code = c as u32;
            code == 0x9
                || code == 0xA
                || code == 0xD
                || (0x20..=0xD7FF).contains(&code)
                || (0xE000..=0xFFFD).contains(&code)
                || (0x10000..=0x10FFFF).contains(&code)
        })
        .collect()
}

/// Extracts a 64-hex SHA-256 digest for `asset_name` from GitHub's `/releases/expanded_assets/<tag>` HTML.
pub fn digest_from_expanded_assets(html: &str, asset_name: &str) -> Option<String> {
    let escaped = regex::escape(asset_name);
    let link_re = Regex::new(&format!(r#"(?i)href="[^"]*/{escaped}""#)).ok()?;
    let li_re = Regex::new(r"(?is)<li\b[\s\S]*?</li>").ok()?;
    let sha_re = Regex::new(r"(?i)sha256:([0-9a-f]{64})").ok()?;

    for m in li_re.find_iter(html) {
        let row = m.as_str();
        if link_re.is_match(row) {
            if let Some(cap) = sha_re.captures(row) {
                return Some(cap[1].to_ascii_lowercase());
            }
        }
    }
    let loose_re = Regex::new(&format!(
        r#"(?is)href="[^"]*/{escaped}"[\s\S]{{0,4000}}?sha256:([0-9a-f]{{64}})"#
    ))
    .ok()?;
    loose_re
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
}

/// Finds the first tag + release URL in a GitHub Atom feed (`releases.atom`).
pub fn parse_atom_latest(atom_xml: &str, tag_url_prefix: &str) -> Option<(String, String)> {
    let clean = strip_invalid_xml_chars(atom_xml);
    let link_re = Regex::new(r#"href="([^"]+/releases/tag/([^"/?#]+))""#).ok()?;
    let caps = link_re.captures(&clean)?;
    let tag = caps[2].to_string();
    let url = format!("{tag_url_prefix}{tag}");
    Some((tag, url))
}

/// Finds the first tag + release URL on the `/releases` HTML listing page.
pub fn parse_releases_page_latest(html: &str, tag_url_prefix: &str) -> Option<(String, String)> {
    let tag_re = Regex::new(r#"/AybarsBarut/Archura-Windrop/releases/tag/(v?\d+(?:\.\d+){1,3})""#).ok()?;
    let caps = tag_re.captures(html)?;
    let tag = caps[1].to_string();
    let url = format!("{tag_url_prefix}{tag}");
    Some((tag, url))
}

/// Returns ordered candidate download URLs for `"auto"`, `"github"`, or an explicit HTTPS mirror prefix.
pub fn download_sources(url: &str, source: &str) -> Vec<String> {
    let mut list = Vec::new();
    if source == "github" {
        list.push(url.to_string());
        return list;
    }
    if !source.is_empty() && source != "auto" && is_mirror_prefix(source) {
        add_mirror(&mut list, source, url);
        return list;
    }
    list.push(url.to_string());
    for m in MIRRORS {
        add_mirror(&mut list, m, url);
    }
    list
}

fn add_mirror(list: &mut Vec<String>, prefix: &str, url: &str) {
    let candidate = format!("{}/{}", prefix.trim().trim_end_matches('/'), url);
    if !list.iter().any(|u| u.eq_ignore_ascii_case(&candidate)) {
        list.push(candidate);
    }
}

pub fn is_mirror_prefix(prefix: &str) -> bool {
    let text = prefix.trim();
    if text.is_empty() || text.contains(' ') {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(text) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.query().is_none()
        && parsed.fragment().is_none()
}

pub fn default_update_cache_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("windrop").join("update-cache.json")
}

fn read_cache(path: &Path) -> (Option<String>, Option<String>) {
    let Ok(text) = fs::read_to_string(path) else {
        return (None, None);
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return (None, None);
    };
    let etag = val
        .get("etag")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    let json = val
        .get("json")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|s| !s.is_empty());
    (etag, json)
}

fn write_cache(path: &Path, etag: Option<&str>, json: &str) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let obj = serde_json::json!({
        "etag": etag.unwrap_or(""),
        "json": json,
    });
    let _ = fs::write(path, obj.to_string());
}

fn parse_releases_with_prefix(
    json: &str,
    current: NumericVersion,
    include_preview: bool,
    download_prefix: &str,
) -> Result<Option<Release>, String> {
    let val: Value = serde_json::from_str(json).map_err(|e| format!("invalid releases json: {e}"))?;
    let arr = val
        .as_array()
        .ok_or_else(|| "releases json must be an array".to_string())?;
    let mut best: Option<Release> = None;
    for r in arr {
        if r.get("draft").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let preview = r.get("prerelease").and_then(|v| v.as_bool()) == Some(true);
        if preview && !include_preview {
            continue;
        }
        let tag = r.get("tag_name").and_then(|v| v.as_str()).unwrap_or("");
        let Some(ver) = NumericVersion::parse(tag) else {
            continue;
        };
        if ver <= current {
            continue;
        }
        let page = r
            .get("html_url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let Some(assets) = r.get("assets").and_then(|v| v.as_array()) else {
            continue;
        };
        for a in assets {
            let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if !name.starts_with("Archura-Windrop-Setup-v") || !name.ends_with("-win-x64.exe") {
                continue;
            }
            let digest = a.get("digest").and_then(|v| v.as_str()).unwrap_or("");
            let Some(hex_part) = digest.strip_prefix("sha256:") else {
                continue;
            };
            let sha = hex_part.to_ascii_lowercase();
            if !is_sha256_hex(&sha) {
                continue;
            }
            let url = a
                .get("browser_download_url")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if !url.starts_with(download_prefix) {
                continue;
            }
            if best.as_ref().is_none_or(|b| ver > b.version) {
                best = Some(Release {
                    version: ver,
                    tag: tag.to_string(),
                    url: url.to_string(),
                    sha256: sha,
                    preview,
                    page: page.clone(),
                });
            }
        }
    }
    Ok(best)
}

// Only installed prereleases can step up to the same numeric release.
// Keep remote tag parsing strictly numeric: never auto-install an Alpha.
fn installed_floor(version: &str) -> NumericVersion {
    let (base, prerelease) = version.split_once('-').unwrap_or((version, ""));
    let mut v = NumericVersion::parse(base).expect("invalid product version");
    if !prerelease.is_empty() {
        // Previous representable numeric version, including four-part tags.
        let (major,minor,patch,revision) = v.key();
        let packed = ((major as u128) << 96) | ((minor as u128) << 64)
            | ((patch as u128) << 32) | revision as u128;
        let floor = packed.saturating_sub(1);
        v = NumericVersion { major: (floor >> 96) as u32, minor: (floor >> 64) as u32,
            build: (floor >> 32) as u32, revision: Some(floor as u32) };
    }
    v
}

/// Checks GitHub for updates against [`crate::APP_VERSION`].
pub async fn check_updates(include_preview: bool, cache_path: &Path) -> CheckResult {
    let current = installed_floor(crate::APP_VERSION);
    check_updates_with(current, include_preview, cache_path, &UpdateEndpoints::default()).await
}

/// Checks for updates using custom `current` version and [`UpdateEndpoints`].
pub async fn check_updates_with(
    current: NumericVersion,
    include_preview: bool,
    cache_path: &Path,
    endpoints: &UpdateEndpoints,
) -> CheckResult {
    let Ok(http) = build_http_client(Duration::from_secs(20), "windrop-updater") else {
        return CheckResult {
            status: CheckStatus::Failed,
            release: None,
            newer_tag: None,
            page_url: Some(endpoints.releases_page.clone()),
            detail: Some("http client init failed".into()),
        };
    };

    let mut rate_limited = false;
    let mut failure_detail: Option<String> = None;

    let (cached_etag, cached_json) = read_cache(cache_path);
    let mut req = http
        .get(&endpoints.releases_api)
        .header("Accept", "application/vnd.github+json");
    if let (Some(etag), Some(_)) = (&cached_etag, &cached_json) {
        req = req.header("If-None-Match", etag);
    }

    let mut api_json: Option<String> = None;
    match req.send().await {
        Ok(resp) => {
            let status = resp.status();
            if status == reqwest::StatusCode::NOT_MODIFIED {
                api_json = cached_json;
            } else if status.is_success() {
                let new_etag = resp
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                if let Ok(body) = resp.text().await {
                    write_cache(cache_path, new_etag.as_deref(), &body);
                    api_json = Some(body);
                }
            } else if status == reqwest::StatusCode::FORBIDDEN
                || status == reqwest::StatusCode::TOO_MANY_REQUESTS
            {
                rate_limited = true;
            } else {
                failure_detail = Some(format!("HTTP {}", status.as_u16()));
            }
        }
        Err(e) => {
            failure_detail = Some(e.to_string());
        }
    }

    if let Some(json) = api_json {
        if let Ok(rel) =
            parse_releases_with_prefix(&json, current, include_preview, &endpoints.download_url_prefix)
        {
            return match rel {
                Some(r) => CheckResult {
                    status: CheckStatus::Available,
                    release: Some(r),
                    newer_tag: None,
                    page_url: None,
                    detail: None,
                },
                None => CheckResult {
                    status: CheckStatus::UpToDate,
                    release: None,
                    newer_tag: None,
                    page_url: None,
                    detail: None,
                },
            };
        }
    }

    // Browser-style HTTPS fallback on github.com when api.github.com fails or is rate-limited.
    let (web_ok, web_rel, web_tag, web_url) =
        find_newer_from_web(&http, current, include_preview, endpoints).await;
    if let Some(rel) = web_rel {
        return CheckResult {
            status: CheckStatus::Available,
            release: Some(rel),
            newer_tag: None,
            page_url: None,
            detail: None,
        };
    }
    if web_ok && web_tag.is_none() {
        return CheckResult {
            status: CheckStatus::UpToDate,
            release: None,
            newer_tag: None,
            page_url: None,
            detail: None,
        };
    }
    if rate_limited {
        CheckResult {
            status: CheckStatus::RateLimited,
            release: None,
            newer_tag: web_tag,
            page_url: Some(web_url.unwrap_or_else(|| endpoints.releases_page.clone())),
            detail: None,
        }
    } else {
        CheckResult {
            status: CheckStatus::Failed,
            release: None,
            newer_tag: web_tag,
            page_url: Some(web_url.unwrap_or_else(|| endpoints.releases_page.clone())),
            detail: failure_detail,
        }
    }
}

async fn find_newer_from_web(
    http: &reqwest::Client,
    current: NumericVersion,
    include_preview: bool,
    endpoints: &UpdateEndpoints,
) -> (bool, Option<Release>, Option<String>, Option<String>) {
    let mut reached = false;
    let mut tag: Option<String> = None;
    let mut page_url: Option<String> = None;
    let mut html: Option<String> = None;

    if !include_preview {
        if let Ok(resp) = http
            .get(&endpoints.releases_latest)
            .header("Accept", "text/html")
            .send()
            .await
        {
            let final_url = resp.url().as_str().to_string();
            if resp.status().is_success() && final_url.starts_with(&endpoints.tag_url_prefix) {
                reached = true;
                let candidate = final_url[endpoints.tag_url_prefix.len()..]
                    .split(['?', '#'])
                    .next()
                    .unwrap_or("")
                    .to_string();
                if let Some(v) = NumericVersion::parse(&candidate) {
                    if v > current {
                        tag = Some(candidate.clone());
                        page_url = Some(format!("{}{candidate}", endpoints.tag_url_prefix));
                        html = resp.text().await.ok();
                    } else {
                        return (true, None, None, None);
                    }
                }
            }
        }
    }

    if tag.is_none() {
        if let Ok(resp) = http.get(&endpoints.releases_atom).send().await {
            if resp.status().is_success() {
                reached = true;
                if let Ok(xml) = resp.text().await {
                    if let Some((t, u)) = parse_atom_latest(&xml, &endpoints.tag_url_prefix) {
                        tag = Some(t);
                        page_url = Some(u);
                    }
                }
            }
        }
    }

    if tag.is_none() && include_preview {
        if let Ok(resp) = http
            .get(&endpoints.releases_page)
            .header("Accept", "text/html")
            .send()
            .await
        {
            if resp.status().is_success() {
                reached = true;
                if let Ok(page_html) = resp.text().await {
                    if let Some((t, u)) =
                        parse_releases_page_latest(&page_html, &endpoints.tag_url_prefix)
                    {
                        tag = Some(t);
                        page_url = Some(u);
                    }
                }
            }
        }
    }

    let (Some(tag), Some(page_url)) = (tag, page_url) else {
        return (reached, None, None, None);
    };
    let Some(ver) = NumericVersion::parse(&tag) else {
        return (reached, None, None, None);
    };
    if ver <= current {
        return (reached, None, None, None);
    }

    if html.is_none() {
        if let Ok(resp) = http
            .get(&page_url)
            .header("Accept", "text/html")
            .send()
            .await
        {
            if resp.status().is_success() {
                html = resp.text().await.ok();
            }
        }
    }

    if let Some(body) = html {
        let is_preview = body.to_ascii_lowercase().contains(">pre-release<");
        if is_preview && !include_preview {
            return (true, None, None, None);
        }
        let mut sha = parse_html_sha256(&body);
        if sha.is_none() {
            let expanded_url = format!("{}/expanded_assets/{tag}", endpoints.releases_page);
            if let Ok(resp) = http
                .get(&expanded_url)
                .header("Accept", "text/html")
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(frag) = resp.text().await {
                        sha = digest_from_expanded_assets(&frag, &format!("Archura-Windrop-Setup-v{ver}-win-x64.exe"));
                    }
                }
            }
        }
        if let Some(sha) = sha {
            let dl_url = format!(
                "{}{tag}/Archura-Windrop-Setup-v{ver}-win-x64.exe",
                endpoints.download_url_prefix
            );
            return (
                true,
                Some(Release {
                    version: ver,
                    tag,
                    url: dl_url,
                    sha256: sha,
                    preview: is_preview,
                    page: page_url,
                }),
                None,
                None,
            );
        }
    }

    (reached, None, Some(tag), Some(page_url))
}

/// Downloads and SHA-256 verifies a [`Release`] installer into `dest_dir`,
/// using 30s response-header timeout, 45s read-stall timeout, and source/mirror fallback.
pub async fn download_verified_installer(
    release: &Release,
    source: &str,
    dest_dir: &Path,
    progress: Option<&(dyn Fn(DownloadProgress) + Send + Sync)>,
) -> Result<PathBuf, String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("create update dir: {e}"))?;
    let path = dest_dir.join(format!("Archura-Windrop-Setup-v{}-win-x64.exe", release.version));
    let http = build_http_client(Duration::from_secs(600), "windrop-updater")?;
    let mut errors = Vec::new();

    for attempt in download_sources(&release.url, source) {
        // A mirror restarts at byte zero; never show the previous source's progress.
        if let Some(cb) = progress {
            cb(DownloadProgress { percent: 0, bytes_per_second: 0 });
        }
        let host = reqwest::Url::parse(&attempt)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| attempt.clone());

        match fetch_to_file_with_timeouts(&http, &attempt, &path, progress).await {
            Ok(()) => {}
            Err(e) => {
                let _ = fs::remove_file(&path);
                errors.push(format!("{host}: {e}"));
                continue;
            }
        }

        match verify_file_sha256(&path, &release.sha256) {
            Ok(true) => return Ok(path),
            Ok(false) => {
                let _ = fs::remove_file(&path);
                errors.push(format!(
                    "{host}: the download does not match the published SHA-256"
                ));
            }
            Err(e) => {
                let _ = fs::remove_file(&path);
                errors.push(format!("{host}: sha256 check failed: {e}"));
            }
        }
    }

    if errors.is_empty() {
        Err("the download failed".into())
    } else {
        Err(errors.join("; "))
    }
}

async fn fetch_to_file_with_timeouts(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    progress: Option<&(dyn Fn(DownloadProgress) + Send + Sync)>,
) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;

    let mut resp = tokio::time::timeout(Duration::from_secs(30), http.get(url).send())
        .await
        .map_err(|_| "no answer within 30 s".to_string())?
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut dst = tokio::fs::File::create(dest)
        .await
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    let mut done: u64 = 0;
    let mut last_report = Instant::now();
    let mut last_done: u64 = 0;

    loop {
        let chunk = tokio::time::timeout(Duration::from_secs(45), resp.chunk())
            .await
            .map_err(|_| "the download stalled (no data for 45 s)".to_string())?
            .map_err(|e| e.to_string())?;
        let Some(bytes) = chunk else {
            break;
        };
        dst.write_all(&bytes).await.map_err(|e| e.to_string())?;
        done += bytes.len() as u64;

        if let Some(cb) = progress {
            let elapsed_ms = last_report.elapsed().as_millis() as u64;
            if total > 0 && elapsed_ms >= 100 {
                let bps = ((done - last_done) * 1000) / elapsed_ms.max(1);
                let pct = (done.saturating_mul(100) / total).min(99) as u8;
                cb(DownloadProgress {
                    percent: pct,
                    bytes_per_second: bps,
                });
                last_done = done;
                last_report = Instant::now();
            }
        }
    }
    dst.flush().await.map_err(|e| e.to_string())?;

    if let Some(cb) = progress {
        // EOF after flush is definitive even with chunked transfer encoding.
        let ms = start.elapsed().as_millis() as u64;
        cb(DownloadProgress {
            percent: 100,
            bytes_per_second: done.saturating_mul(1000).checked_div(ms).unwrap_or(0),
        });
    }
    Ok(())
}

/// PowerShell cleanup script run after installer exit when `DeleteInstallerAfterInstall` is enabled.
pub const CLEANUP_SCRIPT_PS1: &str = r#"param([Parameter(Mandatory = $true)][string]$Installer, [switch]$ShowApp)
$ErrorActionPreference = 'SilentlyContinue'
try {
    $setupArgs = @('/SILENT', '/NORESTART')
    if ($ShowApp) { $setupArgs += '/SHOWAPP' }
    $p = Start-Process -FilePath $Installer -ArgumentList $setupArgs -PassThru -ErrorAction Stop
    if ($p.WaitForExit(1800000) -and $p.ExitCode -eq 0) {
        Remove-Item -LiteralPath $Installer -Force
    }
} catch {
}
Remove-Item -LiteralPath $PSCommandPath -Force
"#;

/// Argument list (`powershell.exe ...`) for starting the installer + cleanup helper.
pub fn build_cleanup_powershell_args(
    helper_script: &Path,
    installer_path: &Path,
    show_window: bool,
) -> Vec<String> {
    let mut args = vec![
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-ExecutionPolicy".into(),
        "Bypass".into(),
        "-File".into(),
        helper_script.to_string_lossy().into_owned(),
        "-Installer".into(),
        installer_path.to_string_lossy().into_owned(),
    ];
    if show_window {
        args.push("-ShowApp".into());
    }
    args
}

/// Waits briefly for a previous process ID (`--after <pid>` relaunch flow) before continuing.
pub fn wait_for_pid_after_update(pid: u32, max_wait: Duration) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !handle.is_null() {
                let ms = max_wait.as_millis().min(u32::MAX as u128) as u32;
                let _ = WaitForSingleObject(handle, ms) == WAIT_OBJECT_0;
                CloseHandle(handle);
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = max_wait;
    }
}

/// Computes the lowercase hex SHA-256 digest of a file and compares it against `expected_hex`.
pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> io::Result<bool> {
    let expected = expected_hex.trim().to_ascii_lowercase();
    if !is_sha256_hex(&expected) {
        return Ok(false);
    }
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = hex::encode(hasher.finalize());
    Ok(actual == expected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_version_rejects_alpha_and_compares_correctly() {
        assert!(NumericVersion::parse("v3.0.2-alpha").is_none());
        assert!(NumericVersion::parse("v3.0.1-beta.1").is_none());
        let alpha=installed_floor("3.2.4-alpha");
        assert!(alpha > NumericVersion::parse("3.2.3").unwrap());
        assert!(alpha < installed_floor("3.2.4"));
        assert_eq!(installed_floor("3.2.4"),NumericVersion::parse("3.2.4").unwrap());
        let v1 = NumericVersion::parse("v3.0.1").unwrap();
        let v2 = NumericVersion::parse("3.0.2").unwrap();
        assert!(v2 > v1);
        assert_eq!(v1.to_string(), "3.0.1");
    }

    #[test]
    fn parse_releases_filters_channel_and_requires_digest() {
        let sha = "a".repeat(64);
        let json = serde_json::json!([
            {
                "tag_name": "v3.0.2-alpha",
                "draft": false,
                "prerelease": true,
                "html_url": "https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.0.2-alpha",
                "assets": [{
                    "name": "Archura-Windrop-Setup-v3.0.2-alpha-win-x64.exe",
                    "digest": format!("sha256:{sha}"),
                    "browser_download_url": "https://github.com/AybarsBarut/Archura-Windrop/releases/download/v3.0.2-alpha/Archura-Windrop-Setup-v3.0.2-alpha-win-x64.exe"
                }]
            },
            {
                "tag_name": "v3.0.3",
                "draft": false,
                "prerelease": true,
                "html_url": "https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.0.3",
                "assets": [{
                    "name": "Archura-Windrop-Setup-v3.0.3-win-x64.exe",
                    "digest": format!("sha256:{sha}"),
                    "browser_download_url": "https://github.com/AybarsBarut/Archura-Windrop/releases/download/v3.0.3/Archura-Windrop-Setup-v3.0.3-win-x64.exe"
                }]
            },
            {
                "tag_name": "v3.0.2",
                "draft": false,
                "prerelease": false,
                "html_url": "https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.0.2",
                "assets": [{
                    "name": "Archura-Windrop-Setup-v3.0.2-win-x64.exe",
                    "digest": format!("sha256:{sha}"),
                    "browser_download_url": "https://github.com/AybarsBarut/Archura-Windrop/releases/download/v3.0.2/Archura-Windrop-Setup-v3.0.2-win-x64.exe"
                }]
            }
        ])
        .to_string();

        let cur = NumericVersion::parse("3.0.1").unwrap();
        let stable = parse_releases(&json, cur, false).unwrap().unwrap();
        assert_eq!(stable.tag, "v3.0.2");
        assert!(!stable.preview);

        let preview = parse_releases(&json, cur, true).unwrap().unwrap();
        assert_eq!(preview.tag, "v3.0.3");
        assert!(preview.preview);
    }

    #[test]
    fn proxy_endpoint_and_sha256_verification() {
        assert_eq!(
            pick_proxy_endpoint("http=127.0.0.1:7890;https=127.0.0.1:7891"),
            Some("http://127.0.0.1:7891".into())
        );
        assert_eq!(
            pick_proxy_endpoint("127.0.0.1:7890"),
            Some("http://127.0.0.1:7890".into())
        );
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("pkg.exe");
        std::fs::write(&p, b"windrop-installer").unwrap();
        let expected = hex::encode(Sha256::digest(b"windrop-installer"));
        assert!(verify_file_sha256(&p, &expected).unwrap());
        assert!(!verify_file_sha256(&p, &"0".repeat(64)).unwrap());
    }

    #[test]
    fn strip_xml_control_chars_and_expanded_assets_digest() {
        let dirty = "<feed>\u{0001}<link href=\"https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.2.4\"/></feed>";
        let clean = strip_invalid_xml_chars(dirty);
        assert!(!clean.contains('\u{0001}'));
        assert_eq!(
            parse_atom_latest(dirty, TAG_URL_PREFIX),
            Some((
                "v3.2.4".into(),
                "https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.2.4".into()
            ))
        );

        let sha = "b".repeat(64);
        let html = format!(
            r#"<ul><li><a href="/AybarsBarut/Archura-Windrop/releases/download/v3.2.4/Archura-Windrop-Setup-v3.2.4-win-x64.exe">setup</a><span>sha256:{sha}</span></li></ul>"#
        );
        assert_eq!(
            digest_from_expanded_assets(&html, "Archura-Windrop-Setup-v3.2.4-win-x64.exe"),
            Some(sha)
        );
    }

    #[tokio::test]
    async fn check_updates_and_download_verified_installer_local_http() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let installer_bytes = b"MZ-fake-setup-exe-payload".to_vec();
        let sha = hex::encode(Sha256::digest(&installer_bytes));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://127.0.0.1:{}", addr.port());
        let releases_json = serde_json::json!([{
            "tag_name": "v3.9.9",
            "draft": false,
            "prerelease": false,
            "html_url": format!("{base}/releases/tag/v3.9.9"),
            "assets": [{
                "name": "Archura-Windrop-Setup-v3.9.9-win-x64.exe",
                "digest": format!("sha256:{sha}"),
                "browser_download_url": format!("{base}/releases/download/v3.9.9/Archura-Windrop-Setup-v3.9.9-win-x64.exe")
            }]
        }])
        .to_string();

        let srv_bytes = installer_bytes.clone();
        let srv_json = releases_json.clone();
        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                if first.contains("/releases.json") {
                    if req.contains("If-None-Match: \"v1\"") {
                        let resp = "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\n\r\n";
                        let _ = sock.write_all(resp.as_bytes()).await;
                    } else {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                            srv_json.len(),
                            srv_json
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    }
                } else if first.contains("Archura-Windrop-Setup-v3.9.9-win-x64.exe") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        srv_bytes.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&srv_bytes).await;
                }
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("update-cache.json");
        let endpoints = UpdateEndpoints {
            releases_api: format!("{base}/releases.json"),
            releases_atom: format!("{base}/releases.atom"),
            releases_latest: format!("{base}/releases/latest"),
            tag_url_prefix: format!("{base}/releases/tag/"),
            download_url_prefix: format!("{base}/releases/download/"),
            releases_page: format!("{base}/releases"),
        };
        let cur = NumericVersion::parse("3.2.3").unwrap();

        let res1 = check_updates_with(cur, false, &cache, &endpoints).await;
        assert_eq!(res1.status, CheckStatus::Available);
        let rel = res1.release.expect("release");
        assert_eq!(rel.tag, "v3.9.9");

        // Second check hits ETag 304 and still parses cached JSON.
        let res2 = check_updates_with(cur, false, &cache, &endpoints).await;
        assert_eq!(res2.status, CheckStatus::Available);

        let reports = std::sync::Mutex::new(Vec::new());
        let report = |p: DownloadProgress| reports.lock().unwrap().push(p.percent);
        let dl_path = download_verified_installer(&rel, "github", dir.path(), Some(&report))
            .await
            .expect("verified installer");
        assert_eq!(std::fs::read(&dl_path).unwrap(), installer_bytes);
        let reports = reports.into_inner().unwrap();
        assert_eq!(reports.first(), Some(&0));
        assert_eq!(reports.last(), Some(&100));
        assert!(reports.windows(2).all(|p| p[0] <= p[1] && p[0] < 100));
        server.abort();
    }
}
