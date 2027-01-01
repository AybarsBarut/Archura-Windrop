// SPDX-License-Identifier: GPL-2.0-only
//! Online plugin & theme store catalog verification and parsing matching
//! `app/Windrop.Core/Modules/StoreCatalog.cs`.

use crate::l10n::L;
use crate::updater;
use windrop_contracts::plugin_manifest::PluginManifest;
use windrop_contracts::service_protocol::{
    sha256_file, sha256_hex, verify_ecdsa_p256, OFFICIAL_STORE_PUBLIC_KEYS,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, sync::OnceLock};
use thiserror::Error;

/// A module offered online: its manifest (`plugin.json`), download metadata, and provenance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreEntry {
    pub manifest: PluginManifest,
    pub download: String,
    pub sha256: String,
    pub size: u64,
    /// `"official"` for the reviewed store, else `"owner/repo"`.
    pub source: String,
    /// True only for entries from the official index whose ECDSA P-256 signature verified.
    pub reviewed: bool,
    /// The module's own repository (`"owner/repo"`), or empty.
    pub repo: String,
}

/// A theme offered online (an entry of the index's `"themes"` list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeEntry {
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    pub preview: String,
    pub download: String,
    pub sha256: String,
    pub size: u64,
    pub source: String,
    pub reviewed: bool,
}

/// Combined result of verifying and parsing an online catalog index.
#[derive(Debug, Clone, Default)]
pub struct ParsedCatalog {
    pub entries: Vec<StoreEntry>,
    pub themes: Vec<ThemeEntry>,
    pub problems: Vec<String>,
}

#[derive(Debug, Error)]
pub enum StoreCatalogError {
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid catalog signature")]
    BadSignature,
    #[error("catalog UTF-8 error: {0}")]
    Utf8(#[from] std::str::Utf8Error),
    #[error("{0}")]
    Format(String),
}

fn repo_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})/[A-Za-z0-9._-]{1,100}$")
            .expect("valid repo regex")
    })
}

fn hex64_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-f]{64}$").expect("valid sha256 regex"))
}

fn theme_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9_-]{0,47}$").expect("valid theme id regex"))
}

fn is_https_url(url: &str) -> bool {
    let Some(rest) = url.get(.."https://".len()).and_then(|scheme| {
        scheme
            .eq_ignore_ascii_case("https://")
            .then(|| &url["https://".len()..])
    }) else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !host.is_empty() && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn parse_bounded_size(val: Option<&Value>, max: u64) -> Option<u64> {
    match val {
        None | Some(Value::Null) => Some(0),
        Some(v) => v.as_u64().filter(|&n| n <= max),
    }
}

fn strip_ascii_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len()
        && s.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
    {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn strip_ascii_suffix_ignore_case<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() >= suffix.len()
        && s.get(s.len() - suffix.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
    {
        Some(&s[..s.len() - suffix.len()])
    } else {
        None
    }
}

/// Online plugin/theme store index parser, verifier, and package validator (`StoreCatalog.cs`).
pub struct StoreCatalog;

impl StoreCatalog {
    pub const OFFICIAL_REPO: &'static str = "AybarsBarut/Archura-Windrop";
    pub const OFFICIAL: &'static str = "official";
    /// Maximum `.windropplugin` package size (`PluginInstaller.MaxPackageBytes`, 512 MiB).
    pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
    /// Maximum `.windroptheme` package size (`ThemeFormat.MaxZipPackBytes`, 16 MiB).
    pub const MAX_THEME_PACK_BYTES: u64 = 16 * 1024 * 1024;

    /// Trusted ECDSA P-256 SubjectPublicKeyInfo (base64) keys for the official store index.
    pub fn public_keys() -> &'static [&'static str] {
        OFFICIAL_STORE_PUBLIC_KEYS
    }

    /// Normalizes a user-supplied GitHub repository name or URL to `"owner/repo"`, or `None`.
    pub fn normalize_repo(text: &str) -> Option<String> {
        let mut t = text.trim().trim_end_matches('/');
        for prefix in ["https://github.com/", "http://github.com/", "github.com/"] {
            if let Some(stripped) = strip_ascii_prefix_ignore_case(t, prefix) {
                t = stripped;
                break;
            }
        }
        if let Some(stripped) = strip_ascii_suffix_ignore_case(t, ".git") {
            t = stripped;
        }
        if repo_regex().is_match(t) && !t.contains("..") {
            Some(t.to_string())
        } else {
            None
        }
    }

    /// Verifies that `signatures` (one base64 DER ECDSA-SHA256 signature per line)
    /// contains a valid signature over `data` from at least one trusted P-256 public key.
    pub fn verify(data: &[u8], signatures: &str, public_keys: Option<&[&str]>) -> bool {
        verify_ecdsa_p256(data, signatures, public_keys)
    }

    /// Verifies an official store `index.json` payload against `signatures` and parses
    /// both its plugin entries and theme entries.
    pub fn verify_official_index(
        index_bytes: &[u8],
        signatures: &str,
        public_keys: Option<&[&str]>,
    ) -> Result<ParsedCatalog, StoreCatalogError> {
        if !Self::verify(index_bytes, signatures, public_keys) {
            return Err(StoreCatalogError::BadSignature);
        }
        let text = std::str::from_utf8(index_bytes)?;
        let mut problems = Vec::new();
        let entries = Self::parse_index(text, Self::OFFICIAL, true, &mut problems)?;
        let themes = Self::parse_themes(text, Self::OFFICIAL, true, &mut problems)?;
        Ok(ParsedCatalog {
            entries,
            themes,
            problems,
        })
    }

    /// Parses an `index.json`'s `"plugins"` array. Invalid entries are recorded in `problems`
    /// and skipped; entries with unknown `"type"` values (future kinds) are skipped quietly.
    pub fn parse_index(
        json: &str,
        source: &str,
        reviewed: bool,
        problems: &mut Vec<String>,
    ) -> Result<Vec<StoreEntry>, StoreCatalogError> {
        let root: Value = serde_json::from_str(json)?;
        let Some(obj) = root.as_object() else {
            return Err(StoreCatalogError::Format(
                "index.json has no plugins list".into(),
            ));
        };
        let has_plugins = obj.get("plugins").is_some_and(Value::is_array);
        let has_themes = obj.get("themes").is_some_and(Value::is_array);
        if !has_plugins && !has_themes && !obj.get("experiments").is_some_and(Value::is_array) {
            return Err(StoreCatalogError::Format(
                "index.json has no plugins list".into(),
            ));
        }

        let mut list: Vec<StoreEntry> = Vec::new();
        let Some(plugins) = obj.get("plugins").and_then(Value::as_array) else {
            return Ok(list);
        };

        for node in plugins {
            let Some(o) = node.as_object() else {
                problems.push("an entry has no manifest".into());
                continue;
            };
            if let Some(kind) = o.get("type").and_then(Value::as_str) {
                if kind != "plugin" {
                    continue;
                }
            }
            let Some(manifest_val) = o.get("manifest").filter(|v| v.is_object()) else {
                problems.push("an entry has no manifest".into());
                continue;
            };
            let manifest = match PluginManifest::parse(&manifest_val.to_string(), false) {
                Ok(m) => m,
                Err(e) => {
                    problems.push(e.to_string());
                    continue;
                }
            };
            let download = o.get("download").and_then(Value::as_str).unwrap_or("");
            let sha = o
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let size = match parse_bounded_size(o.get("size"), Self::MAX_PACKAGE_BYTES) {
                Some(n) => n,
                None => {
                    problems.push(format!("{}: size", manifest.id));
                    continue;
                }
            };
            let repo = o
                .get("repo")
                .and_then(Value::as_str)
                .and_then(Self::normalize_repo)
                .unwrap_or_default();

            if !is_https_url(download) {
                problems.push(format!(
                    "{}: the download must be an https link",
                    manifest.id
                ));
                continue;
            }
            if !Self::is_valid_sha256(&sha) {
                problems.push(format!("{}: no SHA-256", manifest.id));
                continue;
            }
            if list.iter().any(|e| e.manifest.id == manifest.id) {
                continue;
            }
            list.push(StoreEntry {
                manifest,
                download: download.to_string(),
                sha256: sha,
                size,
                source: source.to_string(),
                reviewed,
                repo,
            });
        }

        Ok(list)
    }

    /// Parses an `index.json`'s `"themes"` array. Bad entries are reported to `problems` and
    /// skipped; entries with `"type"` != `"theme"` are skipped quietly.
    pub fn parse_themes(
        json: &str,
        source: &str,
        reviewed: bool,
        problems: &mut Vec<String>,
    ) -> Result<Vec<ThemeEntry>, StoreCatalogError> {
        let root: Value = serde_json::from_str(json)?;
        let Some(themes) = root
            .as_object()
            .and_then(|o| o.get("themes"))
            .and_then(Value::as_array)
        else {
            return Ok(Vec::new());
        };

        let mut list: Vec<ThemeEntry> = Vec::new();
        for node in themes {
            let Some(o) = node.as_object() else {
                problems.push("a theme entry is not an object".into());
                continue;
            };
            let kind = o.get("type").and_then(Value::as_str).unwrap_or("theme");
            if kind != "theme" {
                continue;
            }
            let id = o.get("id").and_then(Value::as_str).unwrap_or("");
            if !theme_id_regex().is_match(id) {
                problems.push(format!("theme '{id}': bad id"));
                continue;
            }
            let name = o.get("name").and_then(Value::as_str).unwrap_or("").trim();
            if name.is_empty() || name.chars().count() > 80 {
                problems.push(format!("theme {id}: name"));
                continue;
            }
            let author = o.get("author").and_then(Value::as_str).unwrap_or("").trim();
            let version = o
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let download = o.get("download").and_then(Value::as_str).unwrap_or("");
            let preview = o.get("preview").and_then(Value::as_str).unwrap_or("");
            let sha = o
                .get("sha256")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let size = match parse_bounded_size(o.get("size"), Self::MAX_THEME_PACK_BYTES) {
                Some(n) => n,
                None => {
                    problems.push(format!("theme {id}: size"));
                    continue;
                }
            };

            if !is_https_url(download) {
                problems.push(format!("theme {id}: the download must be an https link"));
                continue;
            }
            if !preview.is_empty() && !is_https_url(preview) {
                problems.push(format!("theme {id}: the preview must be an https link"));
                continue;
            }
            if !Self::is_valid_sha256(&sha) {
                problems.push(format!("theme {id}: no SHA-256"));
                continue;
            }
            if list.iter().any(|e| e.id == id) {
                continue;
            }
            list.push(ThemeEntry {
                id: id.to_string(),
                name: name.to_string(),
                author: author.to_string(),
                version: version.to_string(),
                preview: preview.to_string(),
                download: download.to_string(),
                sha256: sha,
                size,
                source: source.to_string(),
                reviewed,
            });
        }
        Ok(list)
    }

    /// Parses a third-party module GitHub repository (`plugin.json` + latest GitHub release JSON).
    pub fn parse_module_repo(
        repo: &str,
        plugin_json: &str,
        release_json: &str,
    ) -> Result<StoreEntry, StoreCatalogError> {
        let manifest = PluginManifest::parse(plugin_json, false)
            .map_err(|e| StoreCatalogError::Format(e.to_string()))?;
        let release: Value = serde_json::from_str(release_json)?;
        let Some(assets) = release
            .as_object()
            .and_then(|o| o.get("assets"))
            .and_then(Value::as_array)
        else {
            return Err(StoreCatalogError::Format(format!("{repo}: no release")));
        };

        for asset in assets.iter().filter_map(Value::as_object) {
            let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
            if strip_ascii_suffix_ignore_case(name, ".windropplugin").is_none() {
                continue;
            }
            let digest = asset.get("digest").and_then(Value::as_str).unwrap_or("");
            let Some(raw_hex) = strip_ascii_prefix_ignore_case(digest, "sha256:") else {
                return Err(StoreCatalogError::Format(format!(
                    "{repo}: the release gives no SHA-256 for {name}"
                )));
            };
            let sha = raw_hex.to_ascii_lowercase();
            if !Self::is_valid_sha256(&sha) {
                return Err(StoreCatalogError::Format(format!(
                    "{repo}: the release gives no SHA-256 for {name}"
                )));
            }
            let url = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .unwrap_or("");
            if strip_ascii_prefix_ignore_case(url, "https://github.com/").is_none() {
                return Err(StoreCatalogError::Format(format!("{repo}: download link")));
            }
            let Some(size) = parse_bounded_size(asset.get("size"), Self::MAX_PACKAGE_BYTES) else {
                return Err(StoreCatalogError::Format(format!("{repo}: size")));
            };
            return Ok(StoreEntry {
                manifest,
                download: url.to_string(),
                sha256: sha,
                size,
                source: repo.to_string(),
                reviewed: false,
                repo: repo.to_string(),
            });
        }

        Err(StoreCatalogError::Format(format!(
            "{repo}: the latest release has no .windropplugin"
        )))
    }

    /// Finds a plugin package entry by plugin ID.
    pub fn find_package<'a>(entries: &'a [StoreEntry], id: &str) -> Option<&'a StoreEntry> {
        entries.iter().find(|e| e.manifest.id == id)
    }

    /// Finds a theme package entry by theme ID.
    pub fn find_theme<'a>(themes: &'a [ThemeEntry], id: &str) -> Option<&'a ThemeEntry> {
        themes.iter().find(|t| t.id == id)
    }

    /// True when `hex` is a valid 64-character hexadecimal SHA-256 string (case-insensitive).
    pub fn is_valid_sha256(hex: &str) -> bool {
        hex64_regex().is_match(&hex.to_ascii_lowercase())
    }

    /// Verifies that `data`'s SHA-256 matches `expected_hex` (case-insensitive 64-char hex).
    pub fn verify_bytes_sha256(data: &[u8], expected_hex: &str) -> bool {
        let expected = expected_hex.trim().to_ascii_lowercase();
        Self::is_valid_sha256(&expected) && sha256_hex(data) == expected
    }

    /// Verifies that a file on disk matches `expected_hex` (case-insensitive 64-char hex).
    pub fn verify_file_sha256(path: &Path, expected_hex: &str) -> io::Result<bool> {
        let expected = expected_hex.trim().to_ascii_lowercase();
        if !Self::is_valid_sha256(&expected) {
            return Ok(false);
        }
        Ok(sha256_file(path)? == expected)
    }

    /// Builds the official store submission issue URL for `manifest` and its package `sha256`.
    pub fn submit_url(manifest: &PluginManifest, sha256: &str) -> String {
        fn percent_encode(s: &str) -> String {
            let mut out = String::with_capacity(s.len());
            for &b in s.as_bytes() {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                    out.push(b as char);
                } else {
                    out.push_str(&format!("%{b:02X}"));
                }
            }
            out
        }
        let title = format!("Submit {} {}", manifest.id, manifest.version);
        format!(
            "https://github.com/{}/issues/new?template=submit.yml&title={}&id={}&version={}&sha256={}",
            Self::OFFICIAL_REPO,
            percent_encode(&title),
            percent_encode(&manifest.id),
            percent_encode(&manifest.version),
            sha256,
        )
    }

    /// Loads the signed official catalog and all user-configured `sources` repositories.
    pub async fn load(sources: &[String]) -> (Vec<StoreEntry>, Vec<ThemeEntry>, Vec<String>) {
        Self::load_with_base(sources, "https://raw.githubusercontent.com/", "https://api.github.com/").await
    }

    pub fn experiment_entries(text:&str,source:&str,out:&mut Vec<Value>){
        let Ok(index)=serde_json::from_str::<Value>(text) else{return};
        for v in index["experiments"].as_array().into_iter().flatten().take(128){
            if out.len()>=128 {break}
            if !["name","id","version","author"].iter().all(|k|v[*k].as_str().is_some_and(|s|!s.is_empty()&&s.len()<=128&&!s.chars().any(char::is_control)))
                || !v["hardware"].as_array().is_some_and(|a|!a.is_empty()&&a.len()<=64&&a.iter().all(|v|v.as_str().is_some_and(|s|s.len()<=32)))
                || !v["sha256"].as_str().is_some_and(Self::is_valid_sha256)
                || !v["download"].as_str().is_some_and(is_https_url)
                || out.iter().any(|e|e["id"]==v["id"]){continue}
            let mut entry=v.clone();
            entry["source"]=Value::String(source.to_owned());
            out.push(entry);
        }
    }
    pub async fn download_experiment(v:&Value)->Option<Vec<u8>>{
        let url=v["download"].as_str()?;
        if !is_https_url(url){return None}
        let http=updater::build_http_client(Duration::from_secs(20),"windrop-store").ok()?;
        let data=fetch_bounded_bytes(&http,url,true,32768).await?;
        Self::verify_bytes_sha256(&data,v["sha256"].as_str()?).then_some(data)
    }
    /// Testable variant of [`Self::load`] allowing custom base URLs.
    pub async fn load_with_base(
        sources: &[String],
        raw_base: &str,
        api_base: &str,
    ) -> (Vec<StoreEntry>, Vec<ThemeEntry>, Vec<String>) {
        Self::load_collect(sources,raw_base,api_base,&mut vec![]).await
    }
    pub async fn load_collect(sources:&[String],raw_base:&str,api_base:&str,experiments:&mut Vec<Value>)->(Vec<StoreEntry>,Vec<ThemeEntry>,Vec<String>){
        let mut seen_repos = HashSet::new();
        let mut repos = Vec::new();
        for s in sources {
            if let Some(norm) = Self::normalize_repo(s) {
                if seen_repos.insert(norm.to_ascii_lowercase()) {
                    repos.push(norm);
                }
            }
        }

        let mut entries = Vec::new();
        let mut themes = Vec::new();
        let mut problems = Vec::new();
        let Ok(http) = updater::build_http_client(Duration::from_secs(20), "windrop-store") else {
            problems.push(L::t("store.online.unreachable"));
            return (entries, themes, problems);
        };

        let raw_prefix = raw_base.trim_end_matches('/');
        let api_prefix = api_base.trim_end_matches('/');

        let index_url = format!("{raw_prefix}/{}/main/index.json", Self::OFFICIAL_REPO);
        let sig_url = format!("{raw_prefix}/{}/main/index.json.sig", Self::OFFICIAL_REPO);
        let index = fetch_small_bytes(&http, &index_url, true).await;
        let sig = fetch_small_bytes(&http, &sig_url, true).await;

        match (index, sig) {
            (None, _) => problems.push(L::t("store.online.unreachable")),
            (Some(_), None) => problems.push(L::t("store.online.badSignature")),
            (Some(idx), Some(sig_bytes)) => {
                let sig_text = String::from_utf8_lossy(&sig_bytes);
                if !Self::verify(&idx, &sig_text, None) {
                    problems.push(L::t("store.online.badSignature"));
                } else {
                    let text = String::from_utf8_lossy(&idx);
                    Self::experiment_entries(&text, Self::OFFICIAL,experiments);
                    match Self::parse_index(&text, Self::OFFICIAL, true, &mut problems) {
                        Ok(parsed) => entries.extend(parsed),
                        Err(e) => problems.push(e.to_string()),
                    }
                    match Self::parse_themes(&text, Self::OFFICIAL, true, &mut problems) {
                        Ok(parsed) => themes.extend(parsed),
                        Err(e) => problems.push(e.to_string()),
                    }
                }
            }
        }

        for repo in repos {
            let catalog_url = format!("{raw_prefix}/{repo}/HEAD/index.json");
            if let Some(catalog) = fetch_small_bytes(&http, &catalog_url, true).await {
                let text = String::from_utf8_lossy(&catalog);
                Self::experiment_entries(&text,&repo,experiments);
                match Self::parse_index(&text, &repo, false, &mut problems) {
                    Ok(parsed) => {
                        for e in parsed {
                            if !entries.iter().any(|x| x.manifest.id == e.manifest.id) {
                                entries.push(e);
                            }
                        }
                    }
                    Err(e) => {
                        problems.push(format!("{repo}: {e}"));
                        continue;
                    }
                }
                if let Ok(parsed_themes) = Self::parse_themes(&text, &repo, false, &mut problems) {
                    for t in parsed_themes {
                        if !themes.iter().any(|x| x.id == t.id) {
                            themes.push(t);
                        }
                    }
                }
                continue;
            }

            let plugin_url = format!("{raw_prefix}/{repo}/HEAD/plugin.json");
            let Some(plugin_bytes) = fetch_small_bytes(&http, &plugin_url, true).await else {
                problems.push(L::f("store.online.notModule", &[&repo]));
                continue;
            };
            let release_url = format!("{api_prefix}/repos/{repo}/releases/latest");
            let Some(release_bytes) = fetch_small_bytes(&http, &release_url, false).await else {
                problems.push(L::f("store.online.noRelease", &[&repo]));
                continue;
            };
            let plugin_text = String::from_utf8_lossy(&plugin_bytes);
            let release_text = String::from_utf8_lossy(&release_bytes);
            match Self::parse_module_repo(&repo, &plugin_text, &release_text) {
                Ok(entry) => {
                    if !entries.iter().any(|x| x.manifest.id == entry.manifest.id) {
                        entries.push(entry);
                    }
                }
                Err(e) => problems.push(e.to_string()),
            }
        }

        (entries, themes, problems)
    }

    /// Downloads a plugin package into `folder`, verifies size and SHA-256, and returns its path.
    pub async fn download_entry(
        entry: &StoreEntry,
        folder: &Path,
        progress: Option<&(dyn Fn(u8) + Send + Sync)>,
    ) -> Option<PathBuf> {
        let dest = folder.join(format!("{}-{}.windropplugin", entry.manifest.id, entry.manifest.version));
        download_verified_package(
            &entry.download,
            &dest,
            &entry.sha256,
            entry.size,
            Self::MAX_PACKAGE_BYTES,
            progress,
        )
        .await
    }

    /// Downloads a theme package into `folder`, verifies size and SHA-256, and returns its path.
    pub async fn download_theme(
        entry: &ThemeEntry,
        folder: &Path,
        progress: Option<&(dyn Fn(u8) + Send + Sync)>,
    ) -> Option<PathBuf> {
        let dest = folder.join(format!("{}.windroptheme", entry.id));
        download_verified_package(
            &entry.download,
            &dest,
            &entry.sha256,
            entry.size,
            Self::MAX_THEME_PACK_BYTES,
            progress,
        )
        .await
    }

    /// Fetches a theme's preview image (bounded strictly to <= 2 MiB).
    pub async fn fetch_theme_preview(entry: &ThemeEntry) -> Option<Vec<u8>> {
        if entry.preview.is_empty() {
            return None;
        }
        let http = updater::build_http_client(Duration::from_secs(20), "windrop-store").ok()?;
        let bytes = fetch_bounded_bytes(&http, &entry.preview, true, 2 * 1024 * 1024).await?;
        if bytes.is_empty() {
            None
        } else {
            Some(bytes)
        }
    }
}

async fn fetch_small_bytes(http: &reqwest::Client, url: &str, mirrors: bool) -> Option<Vec<u8>> {
    fetch_bounded_bytes(http, url, mirrors, 4 * 1024 * 1024).await
}

async fn fetch_bounded_bytes(
    http: &reqwest::Client,
    url: &str,
    mirrors: bool,
    limit: usize,
) -> Option<Vec<u8>> {
    let candidates = if mirrors {
        updater::download_candidates(url)
    } else {
        vec![url.to_string()]
    };
    for candidate in candidates {
        let Ok(mut resp) = http.get(&candidate).send().await else {
            continue;
        };
        if resp.status() == reqwest::StatusCode::NOT_FOUND && candidate == url {
            return None;
        }
        if !resp.status().is_success() {
            continue;
        }
        if let Some(len) = resp.content_length() {
            if len > limit as u64 {
                return None;
            }
        }
        let mut out = Vec::new();
        let mut overflow = false;
        while let Ok(Some(chunk)) = resp.chunk().await {
            if out.len().saturating_add(chunk.len()) > limit {
                overflow = true;
                break;
            }
            out.extend_from_slice(&chunk);
        }
        if !overflow {
            return Some(out);
        }
        return None;
    }
    None
}

async fn download_verified_package(
    url: &str,
    dest: &Path,
    expected_sha256: &str,
    expected_size: u64,
    max_limit: u64,
    progress: Option<&(dyn Fn(u8) + Send + Sync)>,
) -> Option<PathBuf> {
    if expected_size > max_limit || !StoreCatalog::is_valid_sha256(expected_sha256) {
        return None;
    }
    let parent = dest.parent()?;
    fs::create_dir_all(parent).ok()?;
    let http = updater::build_http_client(Duration::from_secs(1800), "windrop-store").ok()?;

    for candidate in updater::download_candidates(url) {
        if stream_bounded_to_file(&http, &candidate, dest, max_limit, expected_size, progress).await
        {
            if matches!(StoreCatalog::verify_file_sha256(dest, expected_sha256), Ok(true)) {
                return Some(dest.to_path_buf());
            }
        }
        let _ = fs::remove_file(dest);
    }
    None
}

async fn stream_bounded_to_file(
    http: &reqwest::Client,
    url: &str,
    dest: &Path,
    max_limit: u64,
    expected_size: u64,
    progress: Option<&(dyn Fn(u8) + Send + Sync)>,
) -> bool {
    use tokio::io::AsyncWriteExt;

    let Ok(mut resp) = http.get(url).send().await else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    if let Some(len) = resp.content_length() {
        if len > max_limit {
            return false;
        }
    }
    let Ok(mut file) = tokio::fs::File::create(dest).await else {
        return false;
    };
    let total = resp.content_length().unwrap_or(expected_size);
    let mut written: u64 = 0;
    let mut last_pct: i16 = -1;

    while let Ok(Some(chunk)) = resp.chunk().await {
        written = written.saturating_add(chunk.len() as u64);
        if written > max_limit {
            return false;
        }
        if file.write_all(&chunk).await.is_err() {
            return false;
        }
        if let Some(cb) = progress {
            if total > 0 {
                let pct = ((written * 100) / total).min(100) as u8;
                if i16::from(pct) != last_pct {
                    last_pct = i16::from(pct);
                    cb(pct);
                }
            }
        }
    }
    file.flush().await.is_ok()
}

// Compatibility API for CLI, daemon and existing library callers.
pub const OFFICIAL_REPO: &str = StoreCatalog::OFFICIAL_REPO;
pub const OFFICIAL_SOURCE: &str = StoreCatalog::OFFICIAL;
pub const MAX_PACKAGE_BYTES: u64 = StoreCatalog::MAX_PACKAGE_BYTES;
pub const MAX_THEME_ZIP_BYTES: u64 = StoreCatalog::MAX_THEME_PACK_BYTES;

pub fn normalize_repo(text: &str) -> Option<String> {
    StoreCatalog::normalize_repo(text)
}
/// signature per line) using the official two-key trust root (or custom `public_keys`).
pub fn verify_index_signature(data: &[u8], signatures: &str, public_keys: Option<&[&str]>) -> bool {
    StoreCatalog::verify(data, signatures, public_keys)
}

/// Parses a store `index.json` `"plugins"` array, skipping invalid entries and recording
/// human-readable reasons in `problems`.
pub fn parse_index(
    json: &str,
    source: &str,
    reviewed: bool,
    problems: &mut Vec<String>,
) -> Result<Vec<StoreEntry>, String> {
    StoreCatalog::parse_index(json, source, reviewed, problems).map_err(|e| e.to_string())
}
pub fn parse_themes(
    json: &str,
    source: &str,
    reviewed: bool,
    problems: &mut Vec<String>,
) -> Vec<ThemeEntry> {
    StoreCatalog::parse_themes(json, source, reviewed, problems).unwrap_or_else(|e| {
        problems.push(e.to_string());
        Vec::new()
    })
}
pub fn parse_module_repo(
    repo: &str,
    plugin_json: &str,
    release_json: &str,
) -> Result<StoreEntry, String> {
    StoreCatalog::parse_module_repo(repo, plugin_json, release_json).map_err(|e| e.to_string())
}
pub fn download_candidates(url: &str) -> Vec<String> {
    updater::download_candidates(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use p256::ecdsa::{signature::Signer, DerSignature, SigningKey};
    use p256::pkcs8::EncodePublicKey;

    #[test]
    fn normalize_repo_variants() {
        assert_eq!(
            normalize_repo("https://github.com/AybarsBarut/Archura-Windrop.git/"),
            Some("AybarsBarut/Archura-Windrop".into())
        );
        assert_eq!(normalize_repo("owner/repo"), Some("owner/repo".into()));
        assert_eq!(normalize_repo("../escape"), None);
    }

    #[test]
    fn verify_and_parse_signed_store_index() {
        let sha = "b".repeat(64);
        let index_json = serde_json::json!({
            "format": 1,
            "plugins": [{
                "manifest": {
                    "api": 2,
                    "id": "org.example.demo",
                    "name": { "en": "Demo" },
                    "description": { "en": "Demo plugin" },
                    "version": "1.0.0",
                    "kind": "transport",
                    "entry": { "type": "exe", "program": "bridge.exe" },
                    "permissions": ["send-files"]
                },
                "download": "https://github.com/org/demo/releases/download/v1.0.0/demo.windropplugin",
                "sha256": sha,
                "size": 1024,
                "repo": "org/demo"
            }],
            "themes": [{
                "id": "catppuccin",
                "name": "Catppuccin",
                "author": "windrop",
                "version": "1.0.0",
                "download": "https://github.com/org/themes/releases/download/v1/catppuccin.windroptheme",
                "sha256": sha,
                "size": 2048
            }]
        })
        .to_string();

        let signing = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let spki = signing.verifying_key().to_public_key_der().unwrap();
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(spki.as_bytes());
        let sig: DerSignature = signing.sign(index_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_bytes());

        assert!(verify_index_signature(
            index_json.as_bytes(),
            &sig_b64,
            Some(&[pub_b64.as_str()])
        ));
        assert!(!verify_index_signature(
            b"tampered",
            &sig_b64,
            Some(&[pub_b64.as_str()])
        ));

        let mut problems = Vec::new();
        let plugins = parse_index(&index_json, OFFICIAL_SOURCE, true, &mut problems).unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0].manifest.id, "org.example.demo");
        assert!(problems.is_empty());

        let themes = parse_themes(&index_json, OFFICIAL_SOURCE, true, &mut problems);
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].id, "catppuccin");
    }

    use std::{fs, path::PathBuf};
    fn test_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("modules-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create modules test directory");
        dir
    }

    const V2_PLUGIN_JSON: &str = r#"{
      "api": 2,
      "id": "org.example.echo",
      "name": { "en": "Echo Share", "zh": "回声互传" },
      "description": "A sample",
      "version": "1.0.0",
      "kind": "transport",
      "category": "protocol",
      "minWindrop": "2.0.0",
      "entry": { "type": "exe", "program": "bridge.exe" },
      "permissions": ["lan", "send-files", "notify"],
      "firewall": ["tcp:49152-49160", "udp:5683"],
      "publisher": "Example"
    }"#;

    // ---- StoreCatalog tests (matching PluginSelfTest.cs) ----

    #[test]
    fn store_catalog_signature_verification_official_and_synthetic_p256() {
        let signed = b"windrop-store selftest\n";
        let primary_sig = "MEUCIQDbCc/SNFMUBy93+EqKf35LV8oSpFMGAFp2QIftCKoh3AIgONigVMAWqDK5Au2Wsq31Da77pBNI3d9iSLPSpIMefWo=";
        let backup_sig = "MEQCICAmL4FVQfJy/NJ05DNxB2SQ6lZm3ZJ65oRb9OviH3ElAiASX0ZkEOIgK7mu7qvJgwv7BvYZZTbDhRbaGZU/lt/g4w==";

        assert!(StoreCatalog::verify(signed, primary_sig, None));
        assert!(!StoreCatalog::verify(
            b"windrop-store selftesT\n",
            primary_sig,
            None
        ));
        assert!(!StoreCatalog::verify(signed, "bm90IGEgc2lnbmF0dXJl", None));
        assert!(StoreCatalog::verify(signed, backup_sig, None));
        assert!(StoreCatalog::verify(
            signed,
            &format!("bm90IGEgc2lnbmF0dXJl\n{backup_sig}\n"),
            None
        ));
        assert!(!StoreCatalog::verify(
            signed,
            backup_sig,
            Some(&[StoreCatalog::public_keys()[0]])
        ));
        assert_eq!(StoreCatalog::public_keys().len(), 2);

        // Fresh P-256 keypair signing a complete official index JSON.
        let signing_key = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let spki_der = signing_key.verifying_key().to_public_key_der().unwrap();
        let pub_b64 = base64::engine::general_purpose::STANDARD.encode(spki_der.as_bytes());
        let sha = "a".repeat(64);
        let index_json = format!(
            r#"{{ "format": 1, "plugins": [
                {{ "manifest": {V2_PLUGIN_JSON}, "download": "https://github.com/x/y/releases/download/t/a.windropplugin", "sha256": "{sha}", "size": 42 }}
            ] }}"#
        );
        let sig: DerSignature = signing_key.sign(index_json.as_bytes());
        let sig_b64 = base64::engine::general_purpose::STANDARD.encode(sig.as_bytes());

        let parsed = StoreCatalog::verify_official_index(
            index_json.as_bytes(),
            &sig_b64,
            Some(&[pub_b64.as_str()]),
        )
        .expect("verified official index");
        assert_eq!(parsed.entries.len(), 1);
        assert!(parsed.entries[0].reviewed);
        assert_eq!(
            StoreCatalog::find_package(&parsed.entries, "org.example.echo").map(|e| e.size),
            Some(42)
        );

        assert!(matches!(
            StoreCatalog::verify_official_index(b"tampered", &sig_b64, Some(&[pub_b64.as_str()]),),
            Err(StoreCatalogError::BadSignature)
        ));
    }

    #[test]
    fn store_catalog_normalize_repo_and_parse_index_themes_and_module_repo() {
        assert_eq!(
            StoreCatalog::normalize_repo("https://github.com/someone/my-module.git").as_deref(),
            Some("someone/my-module")
        );
        assert_eq!(
            StoreCatalog::normalize_repo("github.com/Owner/Repo/").as_deref(),
            Some("Owner/Repo")
        );
        assert_eq!(StoreCatalog::normalize_repo("../evil"), None);
        assert_eq!(StoreCatalog::normalize_repo("a/b/c"), None);

        let a64 = "a".repeat(64);
        let c64 = "c".repeat(64);
        let index = format!(
            r#"{{ "format": 1, "plugins": [
              {{ "manifest": {V2_PLUGIN_JSON}, "download": "https://github.com/x/y/releases/download/t/a.windropplugin", "sha256": "{a64}", "size": 10 }},
              {{ "manifest": {V2_PLUGIN_JSON}, "download": "http://insecure/a.windropplugin", "sha256": "{a64}" }},
              {{ "manifest": {{ "id": "bad" }} }}
            ] }}"#
        );
        let mut problems = Vec::new();
        let listed = StoreCatalog::parse_index(&index, StoreCatalog::OFFICIAL, true, &mut problems)
            .expect("parse index");
        assert_eq!(listed.len(), 1);
        assert!(listed[0].reviewed);
        assert_eq!(listed[0].manifest.id, "org.example.echo");
        assert_eq!(problems.len(), 2);

        let with_themes = format!(
            r#"{{ "format": 1, "plugins": [
              {{ "type": "something-new", "anything": 1 }},
              {{ "manifest": {V2_PLUGIN_JSON}, "download": "https://github.com/x/y/releases/download/t/a.windropplugin", "sha256": "{a64}", "size": 10 }}
            ], "themes": [
              {{ "type": "theme", "id": "sakura", "name": "Sakura", "author": "someone", "version": "1.0",
                 "preview": "https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/themes/sakura/preview.png",
                 "download": "https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/themes/sakura/sakura.windroptheme",
                 "sha256": "{c64}", "size": 1234 }},
              {{ "type": "theme", "id": "Bad Id", "name": "x", "download": "https://a/b", "sha256": "{c64}" }},
              {{ "type": "theme", "id": "insecure", "name": "x", "download": "http://a/b", "sha256": "{c64}" }},
              {{ "type": "palette", "id": "later-kind" }}
            ] }}"#
        );
        problems.clear();
        let mods =
            StoreCatalog::parse_index(&with_themes, StoreCatalog::OFFICIAL, true, &mut problems)
                .unwrap();
        assert_eq!(mods.len(), 1);
        assert!(problems.is_empty());

        let themes =
            StoreCatalog::parse_themes(&with_themes, StoreCatalog::OFFICIAL, true, &mut problems)
                .unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].id, "sakura");
        assert_eq!(themes[0].sha256, c64);
        assert!(themes[0].reviewed);
        assert!(themes[0].preview.ends_with("preview.png"));
        assert_eq!(problems.len(), 2);
        assert!(StoreCatalog::find_theme(&themes, "sakura").is_some());
        assert!(StoreCatalog::find_theme(&themes, "missing").is_none());

        // Themes-only catalog is valid for parse_index (returns 0 plugins).
        let mut p2 = Vec::new();
        assert!(
            StoreCatalog::parse_index(r#"{ "themes": [] }"#, "a/b", false, &mut p2)
                .unwrap()
                .is_empty()
        );
        assert!(
            StoreCatalog::parse_themes(&index, StoreCatalog::OFFICIAL, true, &mut p2)
                .unwrap()
                .is_empty()
        );

        // Module repository release parsing.
        let b64_upper = "B".repeat(64);
        let release = format!(
            r#"{{ "assets": [ {{ "name": "x.windropplugin", "browser_download_url": "https://github.com/a/b/releases/download/v1/x.windropplugin", "size": 5, "digest": "sha256:{b64_upper}" }} ] }}"#
        );
        let from_repo = StoreCatalog::parse_module_repo("a/b", V2_PLUGIN_JSON, &release).unwrap();
        assert!(!from_repo.reviewed);
        assert_eq!(from_repo.source, "a/b");
        assert_eq!(from_repo.sha256, "b".repeat(64));
    }

    #[test]
    fn store_catalog_sha256_validation_bytes_and_file() {
        let payload = b"windrop package payload";
        let digest = sha256_hex(payload);
        assert!(StoreCatalog::verify_bytes_sha256(payload, &digest));
        assert!(StoreCatalog::verify_bytes_sha256(
            payload,
            &digest.to_ascii_uppercase()
        ));
        assert!(!StoreCatalog::verify_bytes_sha256(b"tampered", &digest));
        assert!(!StoreCatalog::verify_bytes_sha256(payload, "not-hex"));

        let dir = test_dir("sha256");
        let file = dir.join("pkg.windropplugin");
        fs::write(&file, payload).unwrap();
        assert!(StoreCatalog::verify_file_sha256(&file, &digest).unwrap());
        assert!(!StoreCatalog::verify_file_sha256(&file, &"0".repeat(64)).unwrap());
    }

    #[tokio::test]
    async fn download_verified_package_over_local_http_and_preview_limit() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let payload = b"PK\x03\x04fake-windropplugin-archive-bytes".to_vec();
        let sha = sha256_hex(&payload);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://127.0.0.1:{}", addr.port());

        let srv_payload = payload.clone();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.contains("/big-preview.png") {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        3 * 1024 * 1024
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                } else {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                        srv_payload.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&srv_payload).await;
                }
            }
        });

        let dir = test_dir("http-dl");
        let manifest =
            PluginManifest::parse(V2_PLUGIN_JSON, false).expect("valid plugin manifest");
        let entry = StoreEntry {
            manifest,
            download: format!("{base}/pkg.windropplugin"),
            sha256: sha,
            size: payload.len() as u64,
            source: StoreCatalog::OFFICIAL.into(),
            reviewed: true,
            repo: "a/b".into(),
        };
        let path = StoreCatalog::download_entry(&entry, &dir, None)
            .await
            .expect("downloaded package");
        assert_eq!(fs::read(&path).unwrap(), payload);

        let theme = ThemeEntry {
            id: "demo".into(),
            name: "Demo".into(),
            author: "A".into(),
            version: "1.0".into(),
            preview: format!("{base}/big-preview.png"),
            download: "".into(),
            sha256: "".into(),
            size: 0,
            source: "official".into(),
            reviewed: true,
        };
        assert!(StoreCatalog::fetch_theme_preview(&theme).await.is_none());
        server.abort();
    }
}
