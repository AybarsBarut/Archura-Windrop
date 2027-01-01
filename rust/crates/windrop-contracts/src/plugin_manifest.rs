// SPDX-License-Identifier: GPL-2.0-only

//! NPP-User v1-v3 plugin manifest (`plugin.json`) types and validation.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

/// Permissions a plugin may declare in `plugin.json`.
pub mod permissions {
    /// Inbound firewall rules for the ports in `firewall` (local subnet only).
    pub const LAN: &str = "lan";
    /// Shows devices and is sent files.
    pub const SEND_FILES: &str = "send-files";
    /// Asks to deliver files.
    pub const RECEIVE_FILES: &str = "receive-files";
    /// Windows notifications under the module's name.
    pub const NOTIFY: &str = "notify";
    /// Opens an http(s) link after the user agrees.
    pub const OPEN_URL: &str = "open-url";
    /// Writes text to the clipboard.
    pub const CLIPBOARD: &str = "clipboard";
    /// Reaches the internet.
    pub const INTERNET: &str = "internet";
    /// Bluetooth through windrop.
    pub const BLUETOOTH: &str = "bluetooth";
    /// Separate opt-in for iOS notification access, never implied by Bluetooth.
    pub const ANCS: &str = "ancs";
    pub const ANCS_GRANT: &str = "$ancs-version";
    /// Windows' Wi-Fi API.
    pub const WIFI: &str = "wifi";
    /// Programs on this PC over loopback.
    pub const LOCAL_APPS: &str = "local-apps";
    /// Reads the clipboard.
    pub const CLIPBOARD_READ: &str = "clipboard-read";
    /// Shows a dialog drawn by windrop.
    pub const DIALOG: &str = "dialog";
    /// Receives sanitized radio/service state updates (api 3).
    pub const SERVICE_STATE: &str = "service-state";
    /// Receives web URL sends (api 3).
    pub const SEND_URLS: &str = "send-urls";
    /// Receives in-place LAN address/prefix updates (api 3).
    pub const NETWORK_EVENTS: &str = "network-events";
    /// Displays a compact interactive bar in the main panel (api 3).
    pub const UI_BAR: &str = "ui-bar";
    /// Adds items to the tray menu and its own device right-click menus (api 3).
    pub const UI_MENU: &str = "ui-menu";

    /// Permissions only an api 3 (or newer) manifest may declare.
    pub const V3_ONLY: &[&str] = &[SERVICE_STATE, SEND_URLS, NETWORK_EVENTS, UI_BAR, UI_MENU, ANCS];
    /// Every permission this client understands.
    pub const ALL: &[&str] = &[
        LAN,
        SEND_FILES,
        RECEIVE_FILES,
        NOTIFY,
        OPEN_URL,
        CLIPBOARD,
        INTERNET,
        BLUETOOTH,
        ANCS,
        WIFI,
        LOCAL_APPS,
        CLIPBOARD_READ,
        DIALOG,
        SERVICE_STATE,
        SEND_URLS,
        NETWORK_EVENTS,
        UI_BAR,
        UI_MENU,
    ];
    /// Permissions the user can turn off for an installed module.
    pub const OPTIONAL: &[&str] = &[
        INTERNET,
        BLUETOOTH,
        ANCS,
        WIFI,
        NOTIFY,
        OPEN_URL,
        CLIPBOARD,
        CLIPBOARD_READ,
        DIALOG,
        SERVICE_STATE,
        NETWORK_EVENTS,
        UI_BAR,
        UI_MENU,
    ];
}

/// Runtime capabilities a plugin may declare in `plugin.json` (api 3).
pub mod capabilities {
    pub const SEND_URLS: &str = "send-urls";
    pub const DYNAMIC_NETWORK: &str = "dynamic-network";
    pub const RADIO_YIELD: &str = "radio-yield";
    pub const QR_PAIRING: &str = "qr-pairing";
    pub const RELAY_ELIGIBLE: &str = "relay-eligible";

    /// Every capability this client understands.
    pub const ALL: &[&str] = &[
        SEND_URLS,
        DYNAMIC_NETWORK,
        RADIO_YIELD,
        QR_PAIRING,
        RELAY_ELIGIBLE,
    ];
}

/// One inbound local-subnet firewall rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRule {
    pub protocol: String,
    pub ports: String,
}

/// One option a module shows in Settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSettingOption {
    pub value: String,
    pub label: BTreeMap<String, String>,
}

/// One option a module shows in Settings (`plugin.json` `settings`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSetting {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub label: BTreeMap<String, String>,
    #[serde(default)]
    pub hint: BTreeMap<String, String>,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub max_length: usize,
    #[serde(default)]
    pub options: Vec<PluginSettingOption>,
}

impl PluginSetting {
    /// One parser for the editor, persisted values and the worker's config.
    pub fn parse_stored(&self, raw: &str) -> Option<Value> {
        setting_value(&self.kind, raw, self.min, self.max, self.max_length, &self.options)
    }

    pub fn resolved(&self, raw: Option<&str>) -> Option<Value> {
        raw.and_then(|v| self.parse_stored(v)).or_else(|| self.default.clone())
    }

    pub fn display_value(value: &Value) -> String {
        stored_value(value)
    }

    /// The value types this client understands.
    pub const TYPES: &[&str] = &["switch", "text", "number", "choice", "folder", "secret"];
}

/// Errors produced while parsing a `plugin.json` manifest.
#[derive(Debug, Error)]
pub enum PluginManifestError {
    /// The input is not valid JSON.
    #[error("plugin.json is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    /// The JSON is valid but does not describe a valid plugin manifest.
    #[error("plugin.json: {0}")]
    Invalid(String),
}

fn bad(message: impl fmt::Display) -> PluginManifestError {
    PluginManifestError::Invalid(message.to_string())
}

fn id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9.-]{2,63}$").expect("valid id regex"))
}

fn version_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\d{1,4}(\.\d{1,4}){1,3}$").expect("valid version regex")
    })
}

fn ports_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{1,5}(-\d{1,5})?$").expect("valid ports regex"))
}

fn entry_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9_.\-/\\]{1,120}$").expect("valid entry regex")
    })
}

fn key_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z][A-Za-z0-9_]{0,31}$").expect("valid key regex"))
}

fn module_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z][a-z0-9]{1,31}$").expect("valid module regex"))
}

fn file_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9_.\-]{1,64}(\.\*)?$").expect("valid file regex")
    })
}

const CATEGORIES: &[&str] = &["ui", "protocol", "account", "integration", "tool"];
const BUILTIN_KINDS: &[&str] = &["transport", "ui", "account", "integration"];
const V3_KINDS: &[&str] = &["transport", "integration"];
const LEGACY_KINDS: &[&str] = &["transport"];

fn req_string(obj: &Map<String, Value>, key: &str) -> Result<String, PluginManifestError> {
    match obj.get(key) {
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() {
                Err(bad(format!("\"{key}\" is missing")))
            } else {
                Ok(value.to_string())
            }
        }
        Some(_) => Err(bad(format!("\"{key}\" must be a string"))),
        None => Err(bad(format!("\"{key}\" is missing"))),
    }
}

fn opt_string(obj: &Map<String, Value>, key: &str) -> Result<String, PluginManifestError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(value)) => Ok(value.trim().to_string()),
        Some(_) => Err(bad(format!("\"{key}\" must be a string"))),
    }
}

fn string_list(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, PluginManifestError> {
    let Some(value) = obj.get(key) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| bad(format!("\"{key}\" must be a list")))?;
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        if let Some(text) = item.as_str() {
            let text = text.trim();
            if !text.is_empty() {
                out.push(text.to_string());
            }
        }
    }
    Ok(out)
}

fn dedup(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    values
        .into_iter()
        .filter(|value| seen.insert(value.clone()))
        .collect()
}

fn truncate_chars(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

fn parse_texts(
    value: Option<&Value>,
    key: &str,
    required: bool,
    builtin: bool,
) -> Result<BTreeMap<String, String>, PluginManifestError> {
    let mut texts = BTreeMap::new();
    match value {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) => {
            let text = text.trim();
            if let Some(key_name) = text.strip_prefix('@') {
                if !builtin {
                    return Err(bad(format!(
                        "\"{key}\" cannot name a windrop UI string"
                    )));
                }
                texts.insert("@".to_string(), key_name.to_string());
            } else if !text.is_empty() {
                texts.insert("en".to_string(), truncate_chars(text, 400));
            }
        }
        Some(Value::Object(map)) => {
            for (lang, value) in map {
                if lang == "@" {
                    continue;
                }
                if let Some(text) = value.as_str() {
                    let text = text.trim();
                    if !text.is_empty() {
                        texts.insert(lang.clone(), truncate_chars(text, 400));
                    }
                }
            }
        }
        Some(_) => {
            return Err(bad(format!(
                "\"{key}\" must be a string or an object of languages"
            )))
        }
    }
    if required && texts.is_empty() {
        return Err(bad(format!("\"{key}\" is missing")));
    }
    Ok(texts)
}

fn validate_entry_file(file: &str) -> bool {
    entry_regex().is_match(file)
        && !file.contains("..")
        && !file.contains(':')
        && !file.starts_with('/')
        && !file.starts_with('\\')
}

fn parse_entry(
    obj: &Map<String, Value>,
    builtin: bool,
) -> Result<(String, String, Vec<String>), PluginManifestError> {
    let Some(value) = obj.get("entry") else {
        if builtin {
            return Ok((String::new(), String::new(), Vec::new()));
        }
        return Err(bad("\"entry\" is missing"));
    };
    if value.is_null() {
        if builtin {
            return Ok((String::new(), String::new(), Vec::new()));
        }
        return Err(bad("\"entry\" is missing"));
    }
    let entry = value
        .as_object()
        .ok_or_else(|| bad("\"entry\" must be an object"))?;
    let entry_type = req_string(entry, "type")?;
    if entry_type != "exe" {
        return Err(bad("native exe entry required; install an updated plugin"));
    }
    let file = req_string(entry, "program")?;
    if !validate_entry_file(&file) {
        return Err(bad("the entry must be a file inside the plugin folder"));
    }
    if !file.to_ascii_lowercase().ends_with(".exe") {
        return Err(bad("entry.program must be an .exe file"));
    }

    let mut args = string_list(entry, "args")?;
    if args.len() > 16 || args.iter().any(|arg| arg.chars().count() > 200) {
        return Err(bad("entry.args is too long"));
    }
    args.shrink_to_fit();

    Ok((entry_type, file.replace('/', "\\"), args))
}

fn parse_firewall(
    obj: &Map<String, Value>,
) -> Result<Vec<FirewallRule>, PluginManifestError> {
    let Some(value) = obj.get("firewall") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| bad("\"firewall\" must be a list"))?;
    if array.len() > 8 {
        return Err(bad("at most 8 firewall rules"));
    }
    let mut rules = Vec::with_capacity(array.len());
    for item in array {
        let text = item
            .as_str()
            .ok_or_else(|| bad("firewall rules must be strings"))?
            .trim();
        let mut parts = text.split(':');
        let protocol = parts.next().unwrap_or_default();
        let ports = parts.next().unwrap_or_default();
        if parts.next().is_some()
            || !matches!(protocol, "tcp" | "udp")
            || !ports_regex().is_match(ports)
        {
            return Err(bad(format!(
                "firewall rule \"{text}\" must look like tcp:49152-49160"
            )));
        }
        let bounds: Vec<u32> = ports
            .split('-')
            .map(|part| {
                part.parse::<u32>()
                    .map_err(|_| bad(format!("firewall ports \"{ports}\" are invalid")))
            })
            .collect::<Result<_, _>>()?;
        if bounds.iter().any(|port| !(1024..=65535).contains(port))
            || (bounds.len() == 2 && bounds[1] < bounds[0])
        {
            return Err(bad(format!(
                "firewall ports \"{ports}\" must be 1024-65535"
            )));
        }
        rules.push(FirewallRule {
            protocol: protocol.to_string(),
            ports: ports.to_string(),
        });
    }
    Ok(rules)
}

fn number_value(value: f64) -> Option<Value> {
    serde_json::Number::from_f64(value).map(Value::Number)
}

fn stored_value(value: &Value) -> String {
    match value {
        Value::Bool(value) => {
            if *value {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        Value::Number(number) => number
            .as_f64()
            .map(|value| format!("{value}"))
            .unwrap_or_default(),
        Value::String(value) => value.clone(),
        _ => String::new(),
    }
}

fn setting_value(
    kind: &str,
    stored: &str,
    min: Option<f64>,
    max: Option<f64>,
    max_length: usize,
    options: &[PluginSettingOption],
) -> Option<Value> {
    match kind {
        "switch" => match stored.to_ascii_lowercase().as_str() {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        "number" => stored.parse::<f64>().ok().and_then(|value| {
            if !value.is_finite()
                || min.is_some_and(|min| value < min)
                || max.is_some_and(|max| value > max)
            {
                None
            } else {
                number_value(value)
            }
        }),
        "choice" => options
            .iter()
            .any(|option| option.value == stored)
            .then(|| Value::String(stored.to_string())),
        "text" | "folder" | "secret" => (stored.chars().count() <= max_length)
            .then(|| Value::String(stored.to_string())),
        _ => None,
    }
}

fn parse_settings(
    obj: &Map<String, Value>,
    builtin: bool,
) -> Result<Vec<PluginSetting>, PluginManifestError> {
    let Some(value) = obj.get("settings") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| bad("\"settings\" must be a list"))?;
    if array.len() > 20 {
        return Err(bad("at most 20 settings"));
    }

    let mut settings = Vec::with_capacity(array.len());
    let mut keys = HashSet::new();
    for item in array {
        let setting = item
            .as_object()
            .ok_or_else(|| bad("each setting must be an object"))?;
        let key = req_string(setting, "key")?;
        if !key_regex().is_match(&key) {
            return Err(bad(format!(
                "setting key \"{key}\" must be 1-32 of A-Z a-z 0-9 _, starting with a letter"
            )));
        }
        if !keys.insert(key.clone()) {
            return Err(bad(format!("setting \"{key}\" twice")));
        }
        let kind = req_string(setting, "type")?;
        if !PluginSetting::TYPES.contains(&kind.as_str()) {
            return Err(bad(format!("setting type \"{kind}\" is unknown")));
        }
        let label = parse_texts(setting.get("label"), "label", true, builtin)?;
        let hint = parse_texts(setting.get("hint"), "hint", false, builtin)?;

        let number = |name: &str| -> Result<Option<f64>, PluginManifestError> {
            match setting.get(name) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_f64()
                    .filter(|value| value.is_finite())
                    .map(Some)
                    .ok_or_else(|| {
                        bad(format!("setting \"{key}\": \"{name}\" must be a number"))
                    }),
            }
        };
        let min = number("min")?;
        let max = number("max")?;

        let mut max_length = 200usize;
        if let Some(value) = setting.get("maxLength") {
            if !value.is_null() {
                let parsed = value
                    .as_i64()
                    .filter(|value| (1..=2000).contains(value))
                    .ok_or_else(|| {
                        bad(format!(
                            "setting \"{key}\": maxLength must be 1-2000"
                        ))
                    })?;
                max_length = parsed as usize;
            }
        }
        if kind == "folder" {
            max_length = 260;
        }

        let mut options = Vec::new();
        if kind == "choice" {
            let array = setting
                .get("options")
                .and_then(Value::as_array)
                .filter(|array| !array.is_empty() && array.len() <= 20)
                .ok_or_else(|| {
                    bad(format!("setting \"{key}\" needs 1-20 options"))
                })?;
            for option in array {
                let option = option
                    .as_object()
                    .ok_or_else(|| bad(format!("setting \"{key}\": each option must be an object")))?;
                let value = req_string(option, "value")?;
                if value.chars().count() > 64
                    || options.iter().any(|existing: &PluginSettingOption| {
                        existing.value == value
                    })
                {
                    return Err(bad(format!("setting \"{key}\": option \"{value}\"")));
                }
                let label = parse_texts(option.get("label"), "label", true, builtin)?;
                options.push(PluginSettingOption { value, label });
            }
        }

        let fallback = match kind.as_str() {
            "switch" => Value::Bool(false),
            "number" => number_value(min.unwrap_or(0.0))
                .unwrap_or_else(|| Value::Number(serde_json::Number::from(0))),
            "choice" => Value::String(options[0].value.clone()),
            _ => Value::String(String::new()),
        };

        let default = match setting.get("default") {
            None | Some(Value::Null) => fallback,
            Some(given) => {
                let stored = stored_value(given);
                setting_value(&kind, &stored, min, max, max_length, &options).ok_or_else(
                    || bad(format!("setting \"{key}\": the default does not fit")),
                )?
            }
        };

        settings.push(PluginSetting {
            key,
            kind,
            label,
            hint,
            default: Some(default),
            min,
            max,
            max_length,
            options,
        });
    }
    Ok(settings)
}

/// A parsed and validated `plugin.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    #[serde(default = "default_api")]
    pub api: u32,
    pub id: String,
    pub name: BTreeMap<String, String>,
    #[serde(default)]
    pub description: BTreeMap<String, String>,
    pub version: String,
    pub kind: String,
    #[serde(default = "default_category")]
    pub category: String,
    #[serde(default)]
    pub min_windrop: String,
    #[serde(default)]
    pub entry_type: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    #[serde(default)]
    pub firewall: Vec<FirewallRule>,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub homepage: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub settings: Vec<PluginSetting>,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub module: String,
    #[serde(default)]
    pub files: Vec<String>,
}

fn default_api() -> u32 {
    1
}

fn default_category() -> String {
    "protocol".to_string()
}

impl PluginManifest {
    pub fn ancs_authorized(&self, grant: Option<&str>) -> bool {
        self.api >= 3 && self.has_permission(permissions::ANCS)
            && self.has_permission(permissions::BLUETOOTH)
            && !self.version.is_empty() && grant == Some(self.version.as_str())
    }

    /// The manifest file name inside a module folder.
    pub const FILE_NAME: &str = "plugin.json";
    /// The newest manifest API this client speaks.
    pub const CURRENT_API: u32 = 3;
    /// Minimum manifest API accepted for new store submissions.
    pub const MIN_STORE_API: u32 = 2;

    /// Parses and strictly validates a `plugin.json` manifest.
    ///
    /// `builtin` marks a manifest built into the client. Only those may say
    /// `"builtin": true`, use `@key` UI strings, have no entry, and use the
    /// `ui`/`account` kinds.
    pub fn parse(json: &str, builtin: bool) -> Result<Self, PluginManifestError> {
        let root: Value = serde_json::from_str(json.trim_start_matches('\u{feff}'))?;
        let obj = root
            .as_object()
            .ok_or_else(|| bad("plugin.json must be an object"))?;

        let mut api = 1u32;
        if let Some(value) = obj.get("api") {
            if !value.is_null() {
                let parsed = value
                    .as_i64()
                    .ok_or_else(|| bad("\"api\" must be a whole number"))?;
                if parsed < 1 {
                    return Err(bad("\"api\" must be a whole number"));
                }
                if parsed > Self::CURRENT_API as i64 {
                    return Err(bad(format!(
                        "api {parsed} needs a newer windrop (this one speaks {})",
                        Self::CURRENT_API
                    )));
                }
                api = parsed as u32;
            }
        }

        let json_builtin = matches!(obj.get("builtin"), Some(Value::Bool(true)));
        if json_builtin && !builtin {
            return Err(bad("only windrop's own modules are \"builtin\""));
        }
        let is_builtin = builtin;

        let id = req_string(obj, "id")?;
        if !id_regex().is_match(&id) {
            return Err(bad(format!(
                "id \"{id}\" must be 3-64 of a-z 0-9 . -"
            )));
        }
        if !is_builtin
            && id.starts_with("org.windrop.")
            && !id.starts_with("org.windrop.sample.")
        {
            return Err(bad("ids under org.windrop. are windrop's own"));
        }

        let version = req_string(obj, "version")?;
        if !version_regex().is_match(&version) {
            return Err(bad(format!("version \"{version}\" must look like 1.2.3")));
        }

        let kind = req_string(obj, "kind")?;
        let allowed_kinds = if is_builtin {
            BUILTIN_KINDS
        } else if api >= 3 {
            V3_KINDS
        } else {
            LEGACY_KINDS
        };
        if !allowed_kinds.contains(&kind.as_str()) {
            return Err(bad(format!(
                "kind \"{kind}\" is not supported (allowed: {})",
                allowed_kinds.join(", ")
            )));
        }

        let mut category = opt_string(obj, "category")?;
        if category.is_empty() {
            category = "protocol".to_string();
        }
        if !CATEGORIES.contains(&category.as_str()) {
            return Err(bad(format!("category \"{category}\" is unknown")));
        }

        let min_windrop = opt_string(obj, "minWindrop")?;
        if !min_windrop.is_empty() && !version_regex().is_match(&min_windrop) {
            return Err(bad("minWindrop must look like 3.0.0"));
        }

        let name = parse_texts(obj.get("name"), "name", true, is_builtin)?;
        let description =
            parse_texts(obj.get("description"), "description", false, is_builtin)?;

        let (entry_type, entry, args) = parse_entry(obj, is_builtin)?;
        let firewall = parse_firewall(obj)?;

        let permissions = dedup(string_list(obj, "permissions")?);
        if permissions.iter().any(|p| p == permissions::ANCS)
            && (api < 3 || !permissions.iter().any(|p| p == permissions::BLUETOOTH))
        {
            return Err(bad("ancs requires api 3 and bluetooth"));
        }
        if api >= 2 {
            if let Some(unknown) = permissions
                .iter()
                .find(|permission| !permissions::ALL.contains(&permission.as_str()))
            {
                return Err(bad(format!("permission \"{unknown}\" is unknown")));
            }
            if api == 2 {
                if let Some(v3) = permissions
                    .iter()
                    .find(|permission| permissions::V3_ONLY.contains(&permission.as_str()))
                {
                    return Err(bad(format!(
                        "permission \"{v3}\" requires api 3 or later"
                    )));
                }
            }
            if !firewall.is_empty() && !permissions.iter().any(|p| p == permissions::LAN) {
                return Err(bad("firewall rules need the \"lan\" permission"));
            }
        }

        let mut capabilities = Vec::new();
        if let Some(value) = obj.get("capabilities") {
            if !value.is_null() {
                if api < 3 {
                    return Err(bad("\"capabilities\" requires api 3 or later"));
                }
                let array = value
                    .as_array()
                    .ok_or_else(|| bad("\"capabilities\" must be a list"))?;
                for item in array {
                    if let Some(text) = item.as_str() {
                        let text = text.trim();
                        if !text.is_empty() {
                            capabilities.push(text.to_string());
                        }
                    }
                }
                capabilities = dedup(capabilities);
                if let Some(unknown) = capabilities
                    .iter()
                    .find(|capability| !capabilities::ALL.contains(&capability.as_str()))
                {
                    return Err(bad(format!("capability \"{unknown}\" is unknown")));
                }
            }
        }

        let requires = string_list(obj, "requires")?;
        if !is_builtin
            && requires
                .iter()
                .any(|required| !id_regex().is_match(required))
        {
            return Err(bad("requires lists plugin ids"));
        }

        let settings = parse_settings(obj, is_builtin)?;

        let mut module = String::new();
        let mut files = Vec::new();
        if is_builtin {
            module = opt_string(obj, "module")?;
            if !module.is_empty() && !module_regex().is_match(&module) {
                return Err(bad(format!("module \"{module}\" is invalid")));
            }
            files = string_list(obj, "files")?;
            if files.iter().any(|file| !file_regex().is_match(file)) {
                return Err(bad("files are top-level names in the install folder"));
            }
        }

        Ok(Self {
            api,
            id,
            name,
            description,
            version,
            kind,
            category,
            min_windrop,
            entry_type,
            entry,
            args,
            permissions,
            requires,
            firewall,
            publisher: opt_string(obj, "publisher")?,
            homepage: opt_string(obj, "homepage")?,
            capabilities,
            settings,
            builtin: is_builtin,
            module,
            files,
        })
    }

    /// What this client lets the module do. Api 1 manifests keep the beta
    /// grants: sending, receiving, internet, and LAN when a firewall rule
    /// exists.
    pub fn has_permission(&self, permission: &str) -> bool {
        if self.api >= 2 {
            return self
                .permissions
                .iter()
                .any(|declared| declared == permission);
        }
        permission == permissions::SEND_FILES
            || permission == permissions::RECEIVE_FILES
            || permission == permissions::INTERNET
            || (permission == permissions::LAN && !self.firewall.is_empty())
    }

    /// True when an api 3+ manifest declares a runtime capability.
    pub fn has_capability(&self, capability: &str) -> bool {
        self.api >= 3
            && self
                .capabilities
                .iter()
                .any(|declared| declared == capability)
    }

    /// A text in the UI language, then English, then the first non-empty text.
    pub fn pick_text<'a>(map: &'a BTreeMap<String, String>, lang: &str) -> Option<&'a str> {
        if let Some(text) = map.get("@") {
            return Some(text.as_str());
        }

        let mut wanted: Vec<&str> = Vec::new();
        let lang = lang.trim();
        if !lang.is_empty() {
            wanted.push(lang);
            if let Some(base) = lang.split(['-', '_']).next() {
                if !base.is_empty() && base != lang {
                    wanted.push(base);
                }
            }
        }
        if !wanted.contains(&"en") {
            wanted.push("en");
        }

        for candidate in wanted {
            if let Some(text) = map.get(candidate) {
                if !text.is_empty() {
                    return Some(text.as_str());
                }
            }
            if let Some((_, text)) = map
                .iter()
                .find(|(key, _)| key.as_str().eq_ignore_ascii_case(candidate))
            {
                if !text.is_empty() {
                    return Some(text.as_str());
                }
            }
        }

        map.values().find(|text| !text.is_empty()).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
    }

    fn parse_ok(json: &str, builtin: bool) -> PluginManifest {
        PluginManifest::parse(json, builtin)
            .unwrap_or_else(|e| panic!("parse failed: {e}\n{json}"))
    }

    #[test]
    fn permission_and_capability_tables_are_complete() {
        assert_eq!(permissions::ALL.len(), 18);
        assert_eq!(permissions::V3_ONLY.len(), 6);
        assert_eq!(permissions::OPTIONAL.len(), 13);
        assert_eq!(capabilities::ALL.len(), 5);
        for permission in permissions::ALL {
            assert!(!permission.is_empty());
        }
        for capability in capabilities::ALL {
            assert!(!capability.is_empty());
        }
    }

    #[test]
    fn parses_all_fifteen_builtin_manifests() {
        let dir = repo_root().join("app").join("client").join("modules");
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path().join("plugin.json"))
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        assert_eq!(paths.len(), 15, "expected 15 built-in manifests, got {paths:?}");

        for path in paths {
            let json = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            let manifest = PluginManifest::parse(&json, true)
                .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
            assert_eq!(manifest.api, PluginManifest::CURRENT_API);
            assert!(manifest.builtin);
            assert!(!manifest.id.is_empty());
            assert!(manifest.id.starts_with("org.windrop."));
            assert!(!manifest.module.is_empty(), "{} has no module", path.display());
            assert!(
                PluginManifest::pick_text(&manifest.name, "en").is_some(),
                "{} has no display name",
                path.display()
            );
            assert!(matches!(
                manifest.kind.as_str(),
                "transport" | "ui" | "account" | "integration"
            ));
        }
    }

    #[test]
    fn builtin_manifest_texts_are_ui_string_keys() {
        let path = repo_root()
            .join("app")
            .join("client")
            .join("modules")
            .join("clash")
            .join("plugin.json");
        let json = std::fs::read_to_string(path).unwrap();
        let manifest = PluginManifest::parse(&json, true).unwrap();
        assert_eq!(
            PluginManifest::pick_text(&manifest.name, "en"),
            Some("store.item.clash")
        );
    }

    const V1: &str = r#"{
        "api": 1,
        "id": "com.example.v1",
        "name": "V1",
        "version": "1.0.0",
        "kind": "transport",
        "entry": { "type": "exe", "program": "v1.exe" },
        "firewall": ["tcp:5000"]
    }"#;

    const V2: &str = r#"{
        "api": 2,
        "id": "com.example.v2",
        "name": { "en": "V2", "de": "V2" },
        "version": "2.0.0",
        "kind": "transport",
        "category": "protocol",
        "entry": { "type": "exe", "program": "main.exe" },
        "firewall": ["tcp:49152-49160"],
        "permissions": ["lan", "send-files", "notify"]
    }"#;

    const V3: &str = r#"{
        "api": 3,
        "id": "com.example.v3",
        "name": "V3",
        "description": "integration",
        "version": "3.0.0",
        "kind": "integration",
        "entry": { "type": "exe", "program": "v3.exe" },
        "permissions": ["service-state", "send-urls", "network-events"],
        "capabilities": ["send-urls", "dynamic-network", "radio-yield"]
    }"#;

    #[test]
    fn api_one_keeps_beta_permissions() {
        let manifest = parse_ok(V1, false);
        assert_eq!(manifest.api, 1);
        assert!(manifest.has_permission(permissions::SEND_FILES));
        assert!(manifest.has_permission(permissions::RECEIVE_FILES));
        assert!(manifest.has_permission(permissions::INTERNET));
        assert!(manifest.has_permission(permissions::LAN));
        assert!(!manifest.has_permission(permissions::NOTIFY));
        assert!(!manifest.has_permission(permissions::CLIPBOARD));
        assert!(!manifest.has_capability(capabilities::SEND_URLS));
    }

    #[test]
    fn api_one_without_firewall_has_no_lan() {
        let mut obj: serde_json::Value = serde_json::from_str(V1).unwrap();
        obj.as_object_mut().unwrap().remove("firewall");
        let manifest = parse_ok(&obj.to_string(), false);
        assert!(!manifest.has_permission(permissions::LAN));
    }

    #[test]
    fn api_two_enforces_declared_permissions() {
        let manifest = parse_ok(V2, false);
        assert_eq!(manifest.api, 2);
        assert!(manifest.has_permission(permissions::LAN));
        assert!(manifest.has_permission(permissions::SEND_FILES));
        assert!(manifest.has_permission(permissions::NOTIFY));
        assert!(!manifest.has_permission(permissions::RECEIVE_FILES));
        assert!(!manifest.has_capability(capabilities::DYNAMIC_NETWORK));
        assert_eq!(manifest.firewall[0].protocol, "tcp");
        assert_eq!(manifest.firewall[0].ports, "49152-49160");
    }

    #[test]
    fn api_three_supports_integration_and_capabilities() {
        let manifest = parse_ok(V3, false);
        assert_eq!(manifest.api, 3);
        assert_eq!(manifest.kind, "integration");
        assert!(manifest.has_permission(permissions::SERVICE_STATE));
        assert!(manifest.has_capability(capabilities::SEND_URLS));
        assert!(manifest.has_capability(capabilities::DYNAMIC_NETWORK));
        assert!(!manifest.has_capability(capabilities::QR_PAIRING));
    }

    #[test]
    fn ancs_requires_bluetooth_and_explicit_version_grant() {
        let mut v: serde_json::Value = serde_json::from_str(V3).unwrap();
        v["capabilities"] = serde_json::json!([]);
        v["permissions"] = serde_json::json!(["ancs"]);
        assert!(PluginManifest::parse(&v.to_string(), false).is_err());
        v["permissions"] = serde_json::json!(["ancs","bluetooth"]);
        let m = parse_ok(&v.to_string(), false);
        assert!(!m.ancs_authorized(None));
        assert!(!m.ancs_authorized(Some("older")));
        assert!(m.ancs_authorized(Some(&m.version)));
    }

    #[test]
    fn api_two_rejects_v3_only_permissions() {
        for permission in permissions::V3_ONLY {
            let json = V2.replace(
                "\"notify\"",
                &format!("\"notify\", \"{permission}\""),
            );
            assert!(
                PluginManifest::parse(&json, false).is_err(),
                "api 2 accepted {permission}"
            );
        }
    }

    #[test]
    fn api_two_rejects_capabilities() {
        let json = V2.replace(
            "\"permissions\": [\"lan\", \"send-files\", \"notify\"]",
            "\"permissions\": [\"lan\", \"send-files\", \"notify\"], \"capabilities\": []",
        );
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn api_two_rejects_integration_kind() {
        let json = V2.replace("\"kind\": \"transport\"", "\"kind\": \"integration\"");
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn api_one_rejects_v3_capabilities() {
        let json = V1.replace(
            "\"kind\": \"transport\"",
            "\"kind\": \"transport\", \"capabilities\": [\"send-urls\"]",
        );
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn firewall_requires_lan_on_api_two() {
        let json = V2.replace("\"permissions\": [\"lan\", \"send-files\", \"notify\"]", "\"permissions\": [\"send-files\"]");
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn rejects_bad_firewall_rules() {
        for rule in [
            "tcp:80",
            "tcp:70000",
            "tcp:5000-4000",
            "icmp:5000",
            "tcp:",
            "tcp:5000:6000",
            "tcp:abc",
            "tcp:1023",
        ] {
            let json = V1.replace("tcp:5000", rule);
            assert!(
                PluginManifest::parse(&json, false).is_err(),
                "accepted firewall rule {rule:?}"
            );
        }
    }

    #[test]
    fn rejects_unknown_permissions_and_capabilities() {
        let json = V2.replace("\"notify\"", "\"teleport\"");
        assert!(PluginManifest::parse(&json, false).is_err());

        let json = V3.replace("\"radio-yield\"", "\"time-travel\"");
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn rejects_bad_ids_versions_and_kinds() {
        for (from, to) in [
            ("com.example.v2", "Com.Example"),
            ("com.example.v2", "ab"),
            ("com.example.v2", "-bad-id"),
            ("2.0.0", "2"),
            ("2.0.0", "2.0.0.0.0"),
            ("\"kind\": \"transport\"", "\"kind\": \"ui\""),
            ("\"kind\": \"transport\"", "\"kind\": \"integration\""),
            ("\"category\": \"protocol\"", "\"category\": \"plugin\""),
        ] {
            let json = V2.replace(from, to);
            assert!(
                PluginManifest::parse(&json, false).is_err(),
                "accepted {to}"
            );
        }
    }

    #[test]
    fn rejects_third_party_builtin_and_ui_strings() {
        let json = V2.replace(
            "\"version\": \"2.0.0\"",
            "\"builtin\": true, \"version\": \"2.0.0\"",
        );
        assert!(PluginManifest::parse(&json, false).is_err());

        let json = V2.replace(
            "\"name\": { \"en\": \"V2\", \"de\": \"V2\" }",
            "\"name\": \"@store.item.v2\"",
        );
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn rejects_reserved_third_party_ids() {
        let json = V2.replace("com.example.v2", "org.windrop.evil");
        assert!(PluginManifest::parse(&json, false).is_err());
        let json = V1.replace("com.example.v1", "org.windrop.sample.test");
        assert!(PluginManifest::parse(&json, false).is_ok());
    }

    #[test]
    fn rejects_bad_entries() {
        for program in ["../v2.exe", "C:\\\\v2.exe", "v2.dll"] {
            let json = V2.replace(
                "{ \"type\": \"exe\", \"program\": \"main.exe\" }",
                &format!("{{ \"type\": \"exe\", \"program\": \"{program}\" }}"),
            );
            assert!(
                PluginManifest::parse(&json, false).is_err(),
                "accepted entry {program:?}"
            );
        }
        let json = V1.replace(
            "{ \"type\": \"exe\", \"program\": \"v1.exe\" }",
            "{ \"type\": \"python\", \"script\": \"v1.py\" }",
        );
        assert!(PluginManifest::parse(&json, false).is_err());
        let mut obj: serde_json::Value = serde_json::from_str(V1).unwrap();
        obj.as_object_mut().unwrap().remove("entry");
        assert!(PluginManifest::parse(&obj.to_string(), false).is_err());
    }

    #[test]
    fn rejects_more_than_eight_firewall_rules() {
        let rules = (0..9)
            .map(|i| format!("\"tcp:{}\"", 5000 + i))
            .collect::<Vec<_>>()
            .join(",");
        let json = V1.replace("\"tcp:5000\"", &rules);
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn rejects_more_than_sixteen_entry_args() {
        let args = (0..17)
            .map(|i| format!("\"a{i}\""))
            .collect::<Vec<_>>()
            .join(",");
        let json = V1.replace(
            "{ \"type\": \"exe\", \"program\": \"v1.exe\" }",
            &format!(
                "{{ \"type\": \"exe\", \"program\": \"v1.exe\", \"args\": [{args}] }}"
            ),
        );
        assert!(PluginManifest::parse(&json, false).is_err());
    }

    #[test]
    fn pick_text_prefers_language_then_english_then_first() {
        let mut map = BTreeMap::new();
        map.insert("en".to_string(), "Hello".to_string());
        map.insert("de".to_string(), "Hallo".to_string());
        assert_eq!(PluginManifest::pick_text(&map, "de-DE"), Some("Hallo"));
        assert_eq!(PluginManifest::pick_text(&map, "fr"), Some("Hello"));
        assert_eq!(PluginManifest::pick_text(&map, "DE"), Some("Hallo"));

        let mut only = BTreeMap::new();
        only.insert("ja".to_string(), "こんにちは".to_string());
        assert_eq!(PluginManifest::pick_text(&only, "fr"), Some("こんにちは"));

        let mut ui_key = BTreeMap::new();
        ui_key.insert("en".to_string(), "ignored".to_string());
        ui_key.insert("@".to_string(), "store.item.x".to_string());
        assert_eq!(PluginManifest::pick_text(&ui_key, "en"), Some("store.item.x"));
    }

    #[test]
    fn parses_settings_and_validates_defaults() {
        let json = V3.replace(
            "\"capabilities\": [\"send-urls\", \"dynamic-network\", \"radio-yield\"]",
            "\"capabilities\": [\"send-urls\"], \"settings\": [{\"key\": \"mode\", \"type\": \"choice\", \"label\": {\"en\": \"Mode\"}, \"options\": [{\"value\": \"fast\", \"label\": {\"en\": \"Fast\"}}, {\"value\": \"safe\", \"label\": {\"en\": \"Safe\"}}], \"default\": \"safe\"}, {\"key\": \"enabled\", \"type\": \"switch\", \"label\": \"Enabled\"}]",
        );
        let manifest = parse_ok(&json, false);
        assert_eq!(manifest.settings.len(), 2);
        assert_eq!(manifest.settings[0].kind, "choice");
        assert_eq!(
            manifest.settings[0].default,
            Some(Value::String("safe".to_string()))
        );
        assert_eq!(
            manifest.settings[1].default,
            Some(Value::Bool(false))
        );

        let bad = json.replace("\"default\": \"safe\"", "\"default\": \"turbo\"");
        assert!(PluginManifest::parse(&bad, false).is_err());
    }

    #[test]
    fn rejects_malformed_json_and_non_object() {
        assert!(matches!(
            PluginManifest::parse("{", false),
            Err(PluginManifestError::Json(_))
        ));
        assert!(PluginManifest::parse("[]", false).is_err());
    }
}
