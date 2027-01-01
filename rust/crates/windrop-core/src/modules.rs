// SPDX-License-Identifier: GPL-2.0-only
//! Built-in module configuration and plugin dialogs.

use crate::platform_hooks::DpapiCipher;
use crate::settings::Settings;
use crate::store::StoreEntry;
use crate::updater::NumericVersion;
use windrop_contracts::plugin_manifest::PluginManifest;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use thiserror::Error;

// ---------------------------------------------------------------------------
// Built-in Modules (`Modules.cs`)
// ---------------------------------------------------------------------------

/// Built-in optional module identifiers and views (`Modules.cs`).
pub struct Modules;

impl Modules {
    pub const QUICK_SHARE: &'static str = "quickshare";
    pub const HUAWEI: &'static str = "huaweishare";
    pub const XIAOMI: &'static str = "xiaomi";
    pub const LOCAL_SEND: &'static str = "localsend";
    pub const MTA: &'static str = "mta";
    pub const MTA_V1: &'static str = "mtav1";
    pub const RELAY: &'static str = "relay";
    pub const CLASH: &'static str = "clash";
    pub const THEMES: &'static str = "themes";
    pub const DRAG_FLOAT: &'static str = "dragfloat";
    pub const FINDER: &'static str = "finder";
    pub const VIEW_RADAR: &'static str = "radar";
    pub const VIEW_LIST: &'static str = "list";
    pub const VIEW_GRID: &'static str = "grid";
    pub const APPLE_ID_PLUS: &'static str = "appleidplus";

    /// Device views in the UI switch's order.
    pub const VIEWS: &'static [&'static str] =
        &[Self::VIEW_RADAR, Self::VIEW_LIST, Self::VIEW_GRID];

    /// Every built-in optional module ID in canonical display/serialization order.
    pub const ALL: &'static [&'static str] = &[
        Self::QUICK_SHARE,
        Self::HUAWEI,
        Self::XIAOMI,
        Self::LOCAL_SEND,
        Self::MTA,
        Self::MTA_V1,
        Self::RELAY,
        Self::CLASH,
        Self::THEMES,
        Self::DRAG_FLOAT,
        Self::FINDER,
        Self::VIEW_RADAR,
        Self::VIEW_LIST,
        Self::VIEW_GRID,
        Self::APPLE_ID_PLUS,
    ];
}

/// Loaded enabled-module state from `{app}\modules.json`.
///
/// When `modules.json` is missing or unreadable (dev builds / legacy installs),
/// `managed` is `false` and legacy modules remain enabled; Apple ID Plus requires explicit installation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnabledModules {
    installed: Option<HashSet<String>>,
    managed: bool,
    clash_auto: bool,
}

impl Default for EnabledModules {
    fn default() -> Self {
        Self::unmanaged()
    }
}

impl EnabledModules {
    /// Unmanaged state (no `modules.json`): keep legacy modules, not opt-in account helpers.
    pub fn unmanaged() -> Self {
        Self {
            installed: None,
            managed: false,
            clash_auto: false,
        }
    }

    /// True when `modules.json` was loaded and parsed cleanly.
    pub fn is_managed(&self) -> bool {
        self.managed
    }

    /// True when Clash TUN switching was turned on automatically for this user.
    pub fn clash_auto(&self) -> bool {
        self.clash_auto
    }

    pub fn set_clash_auto(&mut self, on: bool) {
        self.clash_auto = on;
    }

    /// True when `module` is listed in `modules.json` (or is a legacy module on an unmanaged install).
    pub fn listed(&self, module: &str) -> bool {
        match &self.installed {
            None => !module.eq_ignore_ascii_case(Modules::APPLE_ID_PLUS),
            Some(set) => set.contains(&module.to_ascii_lowercase()),
        }
    }

    /// True when `module` is active (listed in `modules.json`, or `clash` via `clash_auto`).
    pub fn has(&self, module: &str) -> bool {
        self.listed(module) || (module.eq_ignore_ascii_case(Modules::CLASH) && self.clash_auto)
    }

    /// Installed device views, in [`Modules::VIEWS`] order.
    pub fn installed_views(&self) -> Vec<&'static str> {
        Modules::VIEWS
            .iter()
            .copied()
            .filter(|v| self.has(v))
            .collect()
    }

    /// The view to show: `saved` if it is a known installed view, otherwise the first installed view.
    pub fn resolve_view(&self, saved: Option<&str>) -> &'static str {
        if let Some(s) = saved {
            if let Some(&view) = Modules::VIEWS.iter().find(|&&v| v == s) {
                if self.has(view) {
                    return view;
                }
            }
        }
        self.installed_views()
            .into_iter()
            .next()
            .unwrap_or(Modules::VIEW_RADAR)
    }

    /// Returns the canonical ordered list of enabled built-in module IDs.
    pub fn enabled_list(&self) -> Vec<&'static str> {
        Modules::ALL
            .iter()
            .copied()
            .filter(|m| self.has(m))
            .collect()
    }

    /// Turns off settings of modules that are not installed so disabled protocols
    /// never start, clears unsupported themes/drag-float, and normalizes `device_view`.
    pub fn apply_to_settings(&self, settings: &mut Settings) {
        if !self.has(Modules::QUICK_SHARE) {
            settings.quick_share_on = false;
        }
        if !self.has(Modules::HUAWEI) {
            settings.huawei_share_on = false;
        }
        if !self.has(Modules::XIAOMI) {
            settings.xiaomi_share_on = false;
        }
        if !self.has(Modules::LOCAL_SEND) {
            settings.local_send_on = false;
        }
        if !self.has(Modules::MTA) {
            settings.mta_on = false;
        }
        if !self.has(Modules::MTA_V1) {
            settings.mta_v1_on = false;
        }
        if !self.has(Modules::RELAY) {
            settings.relay_on = false;
        }
        if !self.has(Modules::DRAG_FLOAT) {
            settings.drag_float_window = false;
        }
        if !self.has(Modules::FINDER) {
            settings.finder_look = false;
        }
        if !self.has(Modules::THEMES) {
            settings.accent.clear();
        }
        if !self.has(Modules::APPLE_ID_PLUS) {
            settings.apple_id_plus_on = false;
        }
        settings.device_view = self.resolve_view(Some(&settings.device_view)).to_string();
    }

    /// Mutable variant matching `Modules.Apply(Settings)` in C#: updates `clash_auto`
    /// from `settings.clash_link == "auto"` before applying module gating.
    pub fn apply_to_settings_sync(&mut self, settings: &mut Settings) {
        self.clash_auto = settings.clash_link == "auto";
        self.apply_to_settings(settings);
    }
}

// ---------------------------------------------------------------------------
// Per-module settings store (`ModuleSettings.cs`)
// ---------------------------------------------------------------------------

/// Per-module settings repository (`%LocalAppData%\windrop\module-settings\<id>.json`).
/// Values marked `secret` are encrypted via [`DpapiCipher`] and stored as `"dpapi:<base64>"`.
pub struct ModuleSettingsStore {
    folder: PathBuf,
    gate: Mutex<()>,
}

impl ModuleSettingsStore {
    pub const SECRET_PREFIX: &'static str = "dpapi:";
    pub const ENTROPY: &'static [u8] = b"windrop module setting";

    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            gate: Mutex::new(()),
        }
    }

    pub fn default_folder() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("windrop").join("module-settings")
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn is_valid_id(id: &str) -> bool {
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
            && !id.trim_matches('.').is_empty()
    }

    fn file_of(&self, id: &str) -> io::Result<PathBuf> {
        if !Self::is_valid_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("not a module id: {id}"),
            ));
        }
        Ok(self.folder.join(format!("{id}.json")))
    }

    /// Loads stored settings for `id`, decrypting any `"dpapi:"` entries.
    pub fn load(&self, id: &str, cipher: &dyn DpapiCipher) -> BTreeMap<String, String> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let mut values = BTreeMap::new();
        let Ok(path) = self.file_of(id) else {
            return values;
        };
        let Ok(text) = fs::read_to_string(&path) else {
            return values;
        };
        let Ok(stored) = serde_json::from_str::<BTreeMap<String, String>>(text.trim_start_matches('\u{feff}')) else {
            return values;
        };
        for (key, value) in stored {
            if let Some(encoded) = value.strip_prefix(Self::SECRET_PREFIX) {
                if let Some(plain) = cipher.unprotect(encoded) {
                    values.insert(key, plain);
                }
            } else {
                values.insert(key, value);
            }
        }
        values
    }

    /// Stores a single setting value, encrypting it if `secret == true`.
    pub fn save(
        &self,
        id: &str,
        key: &str,
        value: &str,
        secret: bool,
        cipher: &dyn DpapiCipher,
    ) -> io::Result<()> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.file_of(id)?;
        // Never replace an unreadable settings file with a one-key document.
        let mut stored: BTreeMap<String,String> = match fs::read_to_string(&path) {
            Ok(text)=>serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|e|io::Error::new(io::ErrorKind::InvalidData,e))?,
            Err(e) if e.kind()==io::ErrorKind::NotFound=>BTreeMap::new(),
            Err(e)=>return Err(e),
        };
        let encoded = if secret {
            let protected = cipher.protect(value).map_err(|e| {
                io::Error::new(io::ErrorKind::Other, format!("dpapi protect: {e}"))
            })?;
            format!("{}{}", Self::SECRET_PREFIX, protected)
        } else {
            value.to_string()
        };
        stored.insert(key.to_string(), encoded);
        crate::persistence::save_json(&path, &stored)
    }

    /// Removes one stored key while preserving the module's other settings.
    pub fn remove(&self, id: &str, key: &str) -> io::Result<()> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.file_of(id)?;
        let mut stored: BTreeMap<String, String> = match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if stored.remove(key).is_some() {
            crate::persistence::save_json(&path, &stored)?;
        }
        Ok(())
    }

    /// Deletes a module's persisted settings file.
    pub fn delete(&self, id: &str) -> io::Result<()> {
        let _guard = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.file_of(id)?;
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// Migrates legacy `Settings.PluginSettings` (2.7.4) into per-module files and clears it.
    /// Returns `true` if any entries were migrated.
    pub fn migrate_from_settings(
        &self,
        settings: &mut Settings,
        cipher: &dyn DpapiCipher,
    ) -> bool {
        let Some(old) = settings.plugin_settings.as_ref() else {return false};
        if old.is_empty() {return false;}
        for (id,values) in old {
            let Ok(path)=self.file_of(id) else{return false};
            // Keep newer per-module values including opaque DPAPI payloads.
            let current:BTreeMap<String,String>=match fs::read_to_string(&path) {
                Ok(text)=>match serde_json::from_str(text.trim_start_matches('\u{feff}')){
                    Ok(map)=>map,Err(_)=>return false,
                },
                Err(e) if e.kind()==io::ErrorKind::NotFound=>BTreeMap::new(),
                Err(_)=>return false,
            };
            for (key,value) in values {
                if !current.contains_key(key) && self.save(id,key,value,false,cipher).is_err(){return false}
            }
        }
        settings.plugin_settings=None;
        true
    }
}

// ---------------------------------------------------------------------------
// Module update comparisons (`ModuleUpdates.cs`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    New,
    Update,
    Same,
    Downgrade,
}

pub struct ModuleUpdates;

impl ModuleUpdates {
    /// Compares dotted numeric versions (`"1.0"` == `"1.0.0"`).
    pub fn compare_versions(a: &str, b: &str) -> Ordering {
        let pa = Self::parse_version(a);
        let pb = Self::parse_version(b);
        pa.cmp(&pb)
    }

    fn parse_version(text: &str) -> (u32, u32, u32, u32) {
        let mut parts = text.trim().split('.');
        let p0 = parts.next().and_then(|s| s.parse::<u32>().ok());
        let p1 = parts.next().and_then(|s| s.parse::<u32>().ok());
        let p2 = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let p3 = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        if parts.next().is_some() {
            return (0, 0, 0, 0);
        }
        match (p0, p1) {
            (Some(major), Some(minor)) => (major, minor, p2, p3),
            _ => (0, 0, 0, 0),
        }
    }

    pub fn install_kind(candidate: &str, installed: Option<&str>) -> InstallKind {
        let Some(cur) = installed else {
            return InstallKind::New;
        };
        match Self::compare_versions(candidate, cur) {
            Ordering::Greater => InstallKind::Update,
            Ordering::Equal => InstallKind::Same,
            Ordering::Less => InstallKind::Downgrade,
        }
    }

    /// Finds the highest-priority store update for an installed module matching
    /// provenance rules (`reviewed` or same `source` as installed).
    pub fn find_update<'a>(
        installed: &PluginManifest,
        source: &str,
        online: &'a [StoreEntry],
        running_app_version: &str,
    ) -> Option<&'a StoreEntry> {
        let running = NumericVersion::parse(running_app_version)?;
        let mut best: Option<&StoreEntry> = None;
        for entry in online {
            if entry.manifest.id != installed.id {
                continue;
            }
            if !manifest_fits_running(&entry.manifest, &running) {
                continue;
            }
            if Self::install_kind(&entry.manifest.version, Some(&installed.version))
                != InstallKind::Update
            {
                continue;
            }
            let same_source =
                source.is_empty() || entry.source.eq_ignore_ascii_case(source);
            if !(entry.reviewed || same_source) {
                continue;
            }
            if best.map_or(true, |b| entry.reviewed && !b.reviewed) {
                best = Some(entry);
            }
        }
        best
    }

    /// Permissions requested by `next` that `installed` did not already have.
    pub fn added_permissions(installed: &PluginManifest, next: &PluginManifest) -> Vec<String> {
        next.permissions
            .iter()
            .filter(|p| !installed.permissions.iter().any(|old| old == *p))
            .cloned()
            .collect()
    }
}

fn manifest_fits_running(manifest: &PluginManifest, running: &NumericVersion) -> bool {
    let min_ok = if manifest.min_windrop.trim().is_empty() {
        true
    } else {
        NumericVersion::parse(&manifest.min_windrop)
            .map(|min| *running >= min)
            .unwrap_or(true)
    };
    let api_ok = manifest.api <= PluginManifest::CURRENT_API;
    min_ok && api_ok
}

/// Loads `{app}\modules.json`. Missing or unreadable files return an unmanaged
/// [`EnabledModules`] that preserves legacy modules only.
pub fn load_enabled_modules(path: &Path) -> EnabledModules {
    let Ok(text) = fs::read_to_string(path) else {
        return EnabledModules::unmanaged();
    };
    let Ok(root) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return EnabledModules::unmanaged();
    };
    let Some(obj) = root.as_object() else {
        return EnabledModules::unmanaged();
    };
    let mut set = HashSet::new();
    if let Some(arr) = obj.get("modules").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str() {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    set.insert(trimmed.to_ascii_lowercase());
                }
            }
        }
    }
    if !Modules::VIEWS.iter().any(|v| set.contains(*v)) {
        set.insert(Modules::VIEW_RADAR.to_string());
    }
    EnabledModules {
        installed: Some(set),
        managed: true,
        clash_auto: false,
    }
}

/// Normalizes and atomically writes `{ "modules": [...] }` to `path` (`modules.json`).
///
/// Unknown module IDs are ignored, duplicates are removed, at least one view
/// (`radar` by default) is guaranteed, and IDs are written in [`Modules::ALL`] order.
/// Returns the ordered list written.
pub fn save_enabled_modules<S: AsRef<str>>(path: &Path, modules: &[S]) -> io::Result<Vec<String>> {
    let mut chosen: HashSet<String> = modules
        .iter()
        .map(|s| s.as_ref().trim().to_ascii_lowercase())
        .filter(|m| Modules::ALL.contains(&m.as_str()))
        .collect();
    if !Modules::VIEWS.iter().any(|v| chosen.contains(*v)) {
        chosen.insert(Modules::VIEW_RADAR.to_string());
    }
    let ordered: Vec<String> = Modules::ALL
        .iter()
        .filter(|m| chosen.contains(**m))
        .map(|m| (*m).to_string())
        .collect();

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let payload = json!({ "modules": ordered });
    let text = serde_json::to_string(&payload)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;

    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(".tmp");
    let tmp = PathBuf::from(tmp_os);
    fs::write(&tmp, text.as_bytes())?;
    if fs::rename(&tmp, path).is_err() {
        if path.exists() {
            fs::remove_file(path)?;
        }
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
    }
    Ok(ordered)
}

// ---------------------------------------------------------------------------
// ModuleDialog & ModuleDialogGate (`ModuleDialog.cs`)
// ---------------------------------------------------------------------------

/// Validation error returned when parsing a plugin's `show_dialog` RPC arguments.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{0}")]
pub struct ModuleDialogError(pub String);

/// Text box specification inside a [`ModuleDialog`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDialogInput {
    pub label: String,
    pub value: String,
    pub max_length: usize,
}

/// What a module's `show_dialog` asks for, checked: plain text, one to three buttons,
/// at most one text box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleDialog {
    pub title: String,
    pub text: String,
    pub buttons: Vec<String>,
    pub input: Option<ModuleDialogInput>,
}

impl ModuleDialog {
    pub const MAX_TITLE: usize = 64;
    pub const MAX_TEXT: usize = 1000;
    pub const MAX_BUTTONS: usize = 3;
    pub const MAX_BUTTON: usize = 24;
    pub const MAX_INPUT: usize = 200;

    /// Parses and sanitizes a `show_dialog` JSON object.
    /// When `buttons` is omitted, `buttons` is empty (the UI displays a single OK button).
    pub fn parse(args: &Map<String, Value>) -> Result<Self, ModuleDialogError> {
        let title = clean_line(str_field(args.get("title"), "title")?, Self::MAX_TITLE);
        if title.is_empty() {
            return Err(ModuleDialogError("title is missing".into()));
        }

        let mut buttons = Vec::new();
        if let Some(given) = args.get("buttons") {
            if !given.is_null() {
                let list = given.as_array().ok_or_else(|| {
                    ModuleDialogError(format!("buttons: 1 to {} texts", Self::MAX_BUTTONS))
                })?;
                if list.is_empty() || list.len() > Self::MAX_BUTTONS {
                    return Err(ModuleDialogError(format!(
                        "buttons: 1 to {} texts",
                        Self::MAX_BUTTONS
                    )));
                }
                for item in list {
                    let label = clean_line(str_field(Some(item), "buttons")?, Self::MAX_BUTTON);
                    if label.is_empty() {
                        return Err(ModuleDialogError("buttons: a text is empty".into()));
                    }
                    buttons.push(label);
                }
            }
        }

        let mut input = None;
        if let Some(box_val) = args.get("input") {
            if !box_val.is_null() {
                let obj = box_val
                    .as_object()
                    .ok_or_else(|| ModuleDialogError("input must be an object".into()))?;
                let mut max = Self::MAX_INPUT;
                if let Some(m) = obj.get("maxLength") {
                    if !m.is_null() {
                        let parsed = m
                            .as_i64()
                            .filter(|&v| v >= 1 && v <= Self::MAX_INPUT as i64)
                            .ok_or_else(|| {
                                ModuleDialogError(format!(
                                    "input.maxLength: 1 to {}",
                                    Self::MAX_INPUT
                                ))
                            })?;
                        max = parsed as usize;
                    }
                }
                let label =
                    clean_line(str_field(obj.get("label"), "input.label")?, Self::MAX_TITLE);
                let value = clean_line(str_field(obj.get("value"), "input.value")?, max);
                input = Some(ModuleDialogInput {
                    label,
                    value,
                    max_length: max,
                });
            }
        }

        let text = sanitize_dialog_text(str_field(args.get("text"), "text")?, Self::MAX_TEXT, true);
        Ok(Self {
            title,
            text,
            buttons,
            input,
        })
    }

    pub fn parse_value(value: &Value) -> Result<Self, ModuleDialogError> {
        let obj = value
            .as_object()
            .ok_or_else(|| ModuleDialogError("dialog args must be an object".into()))?;
        Self::parse(obj)
    }

    pub fn parse_json(json: &str) -> Result<Self, ModuleDialogError> {
        let value: Value = serde_json::from_str(json)
            .map_err(|e| ModuleDialogError(format!("invalid JSON: {e}")))?;
        Self::parse_value(&value)
    }
}

fn str_field<'a>(node: Option<&'a Value>, key: &str) -> Result<&'a str, ModuleDialogError> {
    match node {
        None | Some(Value::Null) => Ok(""),
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(ModuleDialogError(format!("{key} must be text"))),
    }
}

fn clean_line(s: &str, max: usize) -> String {
    sanitize_dialog_text(s, max, false)
}

/// Strips control characters and Unicode bidirectional override/isolate characters
/// (`U+202A..=U+202E`, `U+2066..=U+2069`), normalizes CRLF, collapses newlines to
/// spaces when `allow_newlines` is `false`, trims whitespace, and caps length to `max`
/// UTF-16 code units without splitting scalar values.
pub fn sanitize_dialog_text(s: &str, max: usize, allow_newlines: bool) -> String {
    let normalized = s.replace("\r\n", "\n");
    let normalized = if allow_newlines {
        normalized
    } else {
        normalized.replace('\n', " ")
    };
    let filtered: String = normalized
        .chars()
        .filter(|&c| {
            c == '\n'
                || (!c.is_control()
                    && !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        })
        .collect();
    let trimmed = filtered.trim();

    let mut out = String::with_capacity(trimmed.len().min(max));
    let mut utf16_len = 0usize;
    for ch in trimmed.chars() {
        let units = ch.len_utf16();
        if utf16_len + units > max {
            break;
        }
        out.push(ch);
        utf16_len += units;
    }
    out
}

#[derive(Debug, Default)]
struct GateState {
    open: bool,
    next: i64,
}

/// Keeps a module from flooding the screen: one dialog at a time, at most one a second,
/// and a 30-second cooldown after the user dismisses one without answering.
#[derive(Debug, Default)]
pub struct ModuleDialogGate {
    state: Mutex<GateState>,
}

impl ModuleDialogGate {
    pub const INTERVAL_MS: i64 = 1000;
    pub const AFTER_CLOSED_MS: i64 = 30_000;

    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `Ok(())` when the dialog may open, or `Err("busy" | "too often")`.
    pub fn enter(&self, now_ms: i64) -> Result<(), &'static str> {
        let mut st = self.state.lock().unwrap();
        if st.open {
            return Err("busy");
        }
        if now_ms < st.next {
            return Err("too often");
        }
        st.open = true;
        st.next = now_ms + Self::INTERVAL_MS;
        Ok(())
    }

    /// Marks the currently open dialog as closed. If `answered` is `false`, applies the
    /// 30-second cooldown from `now_ms`.
    pub fn leave(&self, now_ms: i64, answered: bool) {
        let mut st = self.state.lock().unwrap();
        if !st.open {
            return;
        }
        st.open = false;
        if !answered {
            st.next = now_ms + Self::AFTER_CLOSED_MS;
        }
    }
}

// Preserve existing imports while the catalog lives in store.
pub use crate::store::{ParsedCatalog, StoreCatalog, StoreCatalogError, ThemeEntry};

#[cfg(test)]
mod tests {
    use super::*;
    fn test_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("modules-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create modules test directory");
        dir
    }

    // ---- Modules tests ----

    #[test]
    fn modules_constants_and_unmanaged_default() {
        assert_eq!(Modules::ALL.len(), 15);
        assert_eq!(Modules::VIEWS, &["radar", "list", "grid"]);

        let dir = test_dir("missing-file");
        let state = load_enabled_modules(&dir.join("modules.json"));
        assert!(!state.is_managed());
        for m in Modules::ALL {
            assert_eq!(state.has(m), *m != Modules::APPLE_ID_PLUS, "{m}");
        }
        assert_eq!(state.resolve_view(Some("grid")), "grid");
    }

    #[test]
    fn load_and_save_enabled_modules_round_trip_and_view_fallback() {
        let dir = test_dir("round-trip");
        let path = dir.join("modules.json");

        // Saving without any view must force "radar" in and keep Modules::ALL order.
        let saved = save_enabled_modules(&path, &["themes", "QuickShare", "unknown", "themes"])
            .expect("save modules.json");
        assert_eq!(saved, vec!["quickshare", "themes", "radar"]);

        let mut loaded = load_enabled_modules(&path);
        assert!(loaded.is_managed());
        assert!(loaded.has(Modules::QUICK_SHARE));
        assert!(loaded.has(Modules::THEMES));
        assert!(loaded.has(Modules::VIEW_RADAR));
        assert!(!loaded.has(Modules::HUAWEI));
        assert!(!loaded.has(Modules::CLASH));
        assert_eq!(loaded.installed_views(), vec!["radar"]);
        assert_eq!(loaded.resolve_view(Some("list")), "radar");
        assert_eq!(loaded.resolve_view(Some("radar")), "radar");

        // clash_auto turns on Clash without listing it in modules.json.
        loaded.set_clash_auto(true);
        assert!(loaded.has(Modules::CLASH));
        assert!(!loaded.listed(Modules::CLASH));

        // apply_to_settings disables uninstalled modules.
        let mut settings = Settings {
            quick_share_on: true,
            huawei_share_on: true,
            mta_v1_on: true,
            finder_look: true,
            apple_id_plus_on: true,
            ..Settings::default()
        };
        loaded.apply_to_settings(&mut settings);
        assert!(settings.quick_share_on);
        assert!(!settings.huawei_share_on);
        assert!(!settings.mta_v1_on);
        assert!(!settings.finder_look);
        assert!(!settings.apple_id_plus_on);

        // Legacy modules survive a corrupt file; optional account helpers must not.
        fs::write(&path, "{ not valid json").unwrap();
        let broken = load_enabled_modules(&path);
        assert!(!broken.is_managed());
        assert!(broken.has(Modules::HUAWEI));
        assert!(!broken.has("AppleIdPlus"));
    }

    #[test]
    fn plus_requires_a_valid_install_and_independent_consent() {
        let dir = test_dir("plus-opt-in");
        let path = dir.join("modules.json");
        let mut settings = Settings { apple_id_on: true, ..Settings::default() };
        save_enabled_modules(&path, &["radar", Modules::APPLE_ID_PLUS]).unwrap();
        let installed = load_enabled_modules(&path);
        installed.apply_to_settings(&mut settings);
        assert!(!settings.apple_id_plus_on);
        settings.apple_id_plus_on = true;
        installed.apply_to_settings(&mut settings);
        assert!(settings.apple_id_plus_on);
        save_enabled_modules(&path, &["radar"]).unwrap();
        load_enabled_modules(&path).apply_to_settings(&mut settings);
        assert!(settings.apple_id_on && !settings.apple_id_plus_on);
        settings.apple_id_plus_on = true;
        fs::remove_file(&path).unwrap();
        load_enabled_modules(&path).apply_to_settings(&mut settings);
        assert!(settings.apple_id_on && !settings.apple_id_plus_on);
    }

    // ---- ModuleDialog & ModuleDialogGate tests (matching PluginSelfTest.cs) ----

    fn dialog_error(json: &str) -> String {
        match ModuleDialog::parse_json(json) {
            Ok(_) => String::new(),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn module_dialog_parsing_and_sanitization() {
        let ask = ModuleDialog::parse_json(
            r#"{"title": " Pair\nnow? ", "text": "a\r\nb\u202Ec\u0007\u2066d\u2069", "buttons": ["No", "Yes"], "input": {"label": "Code", "maxLength": 6, "value": "12345678"}}"#,
        )
        .expect("valid dialog");
        assert_eq!(ask.title, "Pair now?");
        assert_eq!(ask.text, "a\nbcd");
        assert_eq!(ask.buttons, vec!["No", "Yes"]);
        assert_eq!(
            ask.input,
            Some(ModuleDialogInput {
                label: "Code".into(),
                value: "123456".into(),
                max_length: 6,
            })
        );

        assert_eq!(dialog_error(r#"{"title": "x"}"#), "");
        assert_eq!(dialog_error(r#"{"text": "x"}"#), "title is missing");

        assert!(!dialog_error(r#"{"title": "x", "buttons": []}"#).is_empty());
        assert!(!dialog_error(r#"{"title": "x", "buttons": ["1", "2", "3", "4"]}"#).is_empty());
        assert!(!dialog_error(r#"{"title": "x", "buttons": [" "]}"#).is_empty());
        assert!(!dialog_error(r#"{"title": "x", "buttons": "OK"}"#).is_empty());

        assert!(!dialog_error(r#"{"title": 1}"#).is_empty());
        assert!(!dialog_error(r#"{"title": "x", "input": true}"#).is_empty());
        assert!(!dialog_error(r#"{"title": "x", "input": {"maxLength": 0}}"#).is_empty());
        assert!(!dialog_error(r#"{"title": "x", "input": {"maxLength": 201}}"#).is_empty());

        let long_args = json!({
            "title": "x".repeat(99),
            "text": "y".repeat(5000),
        });
        let cut = ModuleDialog::parse_value(&long_args).unwrap();
        assert_eq!(cut.title.len(), ModuleDialog::MAX_TITLE);
        assert_eq!(cut.text.len(), ModuleDialog::MAX_TEXT);
    }

    #[test]
    fn module_dialog_gate_rate_limits() {
        let gate = ModuleDialogGate::new();
        assert_eq!(gate.enter(5000), Ok(()));
        assert_eq!(gate.enter(9000), Err("busy"));

        gate.leave(5100, true);
        assert_eq!(gate.enter(5200), Err("too often"));
        assert_eq!(gate.enter(6000), Ok(()));

        gate.leave(7000, false);
        assert_eq!(gate.enter(36_000), Err("too often"));
        assert_eq!(gate.enter(37_000), Ok(()));
    }

    #[test]
    fn module_settings_store_secret_roundtrip_and_migration() {
        struct MockCipher;
        impl DpapiCipher for MockCipher {
            fn protect(&self, plain: &str) -> io::Result<String> {
                Ok(plain.bytes().map(|b| format!("{b:02x}")).collect())
            }
            fn unprotect(&self, encoded: &str) -> Option<String> {
                let bytes = hex::decode(encoded).ok()?;
                String::from_utf8(bytes).ok()
            }
        }

        let dir = test_dir("module-settings");
        let store = ModuleSettingsStore::new(&dir);
        let cipher = MockCipher;

        store
            .save("sample.plugin", "token", "secret123", true, &cipher)
            .unwrap();
        store
            .save("sample.plugin", "folder", r"C:\Temp", false, &cipher)
            .unwrap();

        let raw = fs::read_to_string(dir.join("sample.plugin.json")).unwrap();
        assert!(raw.contains("dpapi:"));
        assert!(!raw.contains("secret123"));

        let loaded = store.load("sample.plugin", &cipher);
        assert_eq!(loaded.get("token").map(String::as_str), Some("secret123"));
        assert_eq!(loaded.get("folder").map(String::as_str), Some(r"C:\Temp"));

        let mut settings = Settings::default();
        let mut legacy = std::collections::HashMap::new();
        let mut m = std::collections::HashMap::new();
        m.insert("host".to_string(), "127.0.0.1".to_string());
        legacy.insert("legacy.mod".to_string(), m);
        settings.plugin_settings = Some(legacy);

        assert!(store.migrate_from_settings(&mut settings, &cipher));
        assert!(settings.plugin_settings.is_none());
        assert_eq!(
            store.load("legacy.mod", &cipher).get("host").map(String::as_str),
            Some("127.0.0.1")
        );
    }

    #[test]
    fn module_updates_compare_and_apply_to_settings_sync() {
        assert_eq!(
            ModuleUpdates::compare_versions("1.0", "1.0.0"),
            Ordering::Equal
        );
        assert_eq!(
            ModuleUpdates::install_kind("1.2.0", Some("1.1")),
            InstallKind::Update
        );
        assert_eq!(
            ModuleUpdates::install_kind("1.0.0", Some("1.0")),
            InstallKind::Same
        );
        assert_eq!(
            ModuleUpdates::install_kind("0.9", Some("1.0")),
            InstallKind::Downgrade
        );

        let dir = test_dir("apply-sync");
        let path = dir.join("modules.json");
        save_enabled_modules(&path, &["quickshare", "list"]).unwrap();
        let mut mods = load_enabled_modules(&path);
        let mut s = Settings {
            drag_float_window: true,
            accent: "pink".into(),
            clash_link: "auto".into(),
            device_view: "grid".into(),
            ..Settings::default()
        };
        mods.apply_to_settings_sync(&mut s);
        assert!(!s.drag_float_window);
        assert!(s.accent.is_empty());
        assert!(mods.has(Modules::CLASH));
        assert_eq!(s.device_view, "list");
    }
}
