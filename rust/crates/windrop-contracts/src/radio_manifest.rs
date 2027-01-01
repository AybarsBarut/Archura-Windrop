// SPDX-License-Identifier: GPL-2.0-only

//! NPP-Radio v1 manifest (`radio.json`) types and validation.
//!
//! The parser accepts the layout described by
//! `sdk/protocol/npp-radio-v1.schema.json` (`entry` + `hardware`) as well as the
//! historical layout used by the radio plugins shipped in this repository
//! (top-level `exe` + `adapters`).

use std::fmt;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

/// Hardware bus a radio plugin drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RadioBus {
    #[default]
    Pci,
    Usb,
}

impl RadioBus {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "pci" | "pcie" => Some(Self::Pci),
            "usb" => Some(Self::Usb),
            _ => None,
        }
    }
}

/// How the service hands the adapter over to the radio daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RadioDriverKind {
    #[default]
    RegProxy,
    WinUsb,
    None,
}

impl RadioDriverKind {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "regproxy" => Some(Self::RegProxy),
            "winusb" => Some(Self::WinUsb),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// Command-line/event protocol spoken by the radio daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum RadioProtocolKind {
    #[default]
    NppRadioV1,
    LegacyText,
}

impl RadioProtocolKind {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "npp-radio-v1" => Some(Self::NppRadioV1),
            "legacy-text" => Some(Self::LegacyText),
            _ => None,
        }
    }
}

/// The daemon executable an NPP-Radio v1 plugin starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RadioEntry {
    pub exe: String,
    #[serde(default)]
    pub exe_sha256: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
}

/// One supported adapter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioHardwareId {
    #[serde(default)]
    pub bus: RadioBus,
    pub vid: String,
    pub pid: String,
    #[serde(default)]
    pub subsys: Option<String>,
    #[serde(default)]
    pub rev: Option<String>,
    #[serde(default)]
    pub driver: RadioDriverKind,
    #[serde(default)]
    pub chip_name: String,
    #[serde(default)]
    pub concurrent: bool,
}

impl RadioHardwareId {
    /// Whether a device matches this entry. Hex identifiers compare
    /// case-insensitively; an optional `subsys`/`rev` filter only matches when
    /// the caller supplies the corresponding value.
    pub fn matches(
        &self,
        bus: RadioBus,
        vid: &str,
        pid: &str,
        subsys: Option<&str>,
        rev: Option<&str>,
    ) -> bool {
        if self.bus != bus
            || !self.vid.eq_ignore_ascii_case(vid.trim())
            || !self.pid.eq_ignore_ascii_case(pid.trim())
        {
            return false;
        }
        if let Some(required) = &self.subsys {
            match subsys {
                Some(actual) if required.eq_ignore_ascii_case(actual.trim()) => {}
                _ => return false,
            }
        }
        if let Some(required) = &self.rev {
            match rev {
                Some(actual) if required.eq_ignore_ascii_case(actual.trim()) => {}
                _ => return false,
            }
        }
        true
    }
}

/// Declarative capabilities advertised by an NPP-Radio v1 plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioCapabilities {
    #[serde(default = "default_true")]
    pub awdl: bool,
    #[serde(default)]
    pub station: bool,
    #[serde(default)]
    pub concurrent: bool,
    #[serde(rename = "band6ghz", default)]
    pub band_6ghz: bool,
    #[serde(rename = "band24ghz", default)]
    pub band_24ghz: bool,
    #[serde(default)]
    pub channels: Vec<u16>,
    #[serde(default)]
    pub protocol: RadioProtocolKind,
}

impl Default for RadioCapabilities {
    fn default() -> Self {
        Self {
            awdl: true,
            station: false,
            concurrent: false,
            band_6ghz: false,
            band_24ghz: false,
            channels: Vec::new(),
            protocol: RadioProtocolKind::NppRadioV1,
        }
    }
}

/// Firmware files a radio plugin needs beside its executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RadioFirmware {
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub required: Vec<String>,
}

/// A parsed and validated NPP-Radio v1 `radio.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RadioPluginManifest {
    pub api: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub publisher: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    pub entry: RadioEntry,
    pub hardware: Vec<RadioHardwareId>,
    #[serde(default)]
    pub capabilities: RadioCapabilities,
    #[serde(default)]
    pub firmware: Option<RadioFirmware>,
}

/// Errors produced while parsing a `radio.json` manifest.
#[derive(Debug, Error)]
pub enum ManifestError {
    /// The input is not valid JSON.
    #[error("invalid radio.json syntax: {0}")]
    Json(#[from] serde_json::Error),
    /// The JSON is valid but does not describe a valid radio manifest.
    #[error("{0}")]
    Invalid(String),
}

fn invalid(message: impl fmt::Display) -> ManifestError {
    ManifestError::Invalid(format!("radio plugin: {message}"))
}

fn invalid_id(id: &str, message: impl fmt::Display) -> ManifestError {
    ManifestError::Invalid(format!("radio plugin '{id}': {message}"))
}

fn default_true() -> bool {
    true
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

fn is_hex(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_entry_path(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'/' | b'\\'))
}

fn req_string(obj: &Map<String, Value>, key: &str) -> Result<String, String> {
    match obj.get(key) {
        Some(Value::String(value)) => {
            let value = value.trim();
            if value.is_empty() {
                Err(format!("\"{key}\" is missing"))
            } else {
                Ok(value.to_string())
            }
        }
        Some(_) => Err(format!("\"{key}\" must be a string")),
        None => Err(format!("\"{key}\" is missing")),
    }
}

fn opt_string(obj: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            let value = value.trim();
            Ok(if value.is_empty() {
                None
            } else {
                Some(value.to_string())
            })
        }
        Some(_) => Err(format!("\"{key}\" must be a string")),
    }
}

fn first_string(obj: &Map<String, Value>, keys: &[&str]) -> Result<Option<String>, String> {
    for key in keys {
        if let Some(value) = obj.get(*key) {
            if value.is_null() {
                continue;
            }
            let value = value
                .as_str()
                .ok_or_else(|| format!("\"{key}\" must be a string"))?
                .trim();
            if !value.is_empty() {
                return Ok(Some(value.to_string()));
            }
        }
    }
    Ok(None)
}

fn opt_bool(obj: &Map<String, Value>, key: &str) -> Result<Option<bool>, String> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("\"{key}\" must be a boolean")),
    }
}

fn bool_alias(
    obj: &Map<String, Value>,
    keys: &[&str],
    default: bool,
) -> Result<bool, String> {
    for key in keys {
        if let Some(value) = obj.get(*key) {
            if value.is_null() {
                continue;
            }
            return value
                .as_bool()
                .ok_or_else(|| format!("\"{key}\" must be a boolean"));
        }
    }
    Ok(default)
}

fn parse_string_list(
    obj: &Map<String, Value>,
    key: &str,
    max_items: Option<usize>,
    max_len: usize,
) -> Result<Vec<String>, String> {
    let Some(value) = obj.get(key) else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| format!("\"{key}\" must be an array"))?;
    if let Some(max) = max_items {
        if array.len() > max {
            return Err(format!("\"{key}\" accepts at most {max} entries"));
        }
    }
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let text = item
            .as_str()
            .ok_or_else(|| format!("\"{key}\" entries must be strings"))?
            .trim();
        if text.chars().count() > max_len {
            return Err(format!("\"{key}\" entries must be at most {max_len} characters"));
        }
        if !text.is_empty() {
            out.push(text.to_string());
        }
    }
    Ok(out)
}

fn validate_exe_path(id: &str, exe: &str) -> Result<(), ManifestError> {
    if !is_entry_path(exe) {
        return Err(invalid_id(
            id,
            "entry.exe must be a relative path of at most 160 characters",
        ));
    }
    if exe.contains(':') || exe.starts_with('/') || exe.starts_with('\\') {
        return Err(invalid_id(id, "entry.exe must be a relative path"));
    }
    if !exe.to_ascii_lowercase().ends_with(".exe") {
        return Err(invalid_id(id, "entry.exe must end with .exe"));
    }
    for segment in exe.split(['/', '\\']) {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(invalid_id(
                id,
                "entry.exe must not contain empty, '.' or '..' segments",
            ));
        }
    }
    Ok(())
}

fn parse_args(obj: &Map<String, Value>, id: &str) -> Result<Vec<String>, ManifestError> {
    let Some(value) = obj.get("args") else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let array = value
        .as_array()
        .ok_or_else(|| invalid_id(id, "\"args\" must be an array"))?;
    if array.len() > 16 {
        return Err(invalid_id(id, "\"args\" accepts at most 16 entries"));
    }
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let text = item
            .as_str()
            .ok_or_else(|| invalid_id(id, "\"args\" entries must be strings"))?;
        if text.chars().count() > 200 {
            return Err(invalid_id(id, "\"args\" entries must be at most 200 characters"));
        }
        out.push(text.to_string());
    }
    Ok(out)
}

fn parse_entry(obj: &Map<String, Value>, id: &str) -> Result<RadioEntry, ManifestError> {
    let (exe, sha, args) = if let Some(value) = obj.get("entry") {
        let entry = value
            .as_object()
            .ok_or_else(|| invalid_id(id, "\"entry\" must be an object"))?;
        let exe = req_string(entry, "exe").map_err(|m| invalid_id(id, m))?;
        let sha = opt_string(entry, "exeSha256").map_err(|m| invalid_id(id, m))?;
        let args = parse_args(entry, id)?;
        (exe, sha, args)
    } else {
        let exe = req_string(obj, "exe").map_err(|m| invalid_id(id, m))?;
        let sha = opt_string(obj, "exeSha256").map_err(|m| invalid_id(id, m))?;
        let args = parse_args(obj, id)?;
        (exe, sha, args)
    };

    validate_exe_path(id, &exe)?;

    let sha = sha.map(|value| value.to_ascii_lowercase());
    if let Some(value) = &sha {
        if !is_hex(value, 64) {
            return Err(invalid_id(
                id,
                "entry.exeSha256 must be 64 lower-case hex digits",
            ));
        }
    }

    Ok(RadioEntry {
        exe,
        exe_sha256: sha,
        args,
    })
}

fn parse_one_hardware(value: &Value, id: &str) -> Result<RadioHardwareId, ManifestError> {
    let hardware = value
        .as_object()
        .ok_or_else(|| invalid_id(id, "each hardware entry must be an object"))?;

    let bus_text = opt_string(hardware, "bus").map_err(|m| invalid_id(id, m))?;
    let bus = match bus_text {
        None => RadioBus::Pci,
        Some(text) => RadioBus::parse(&text)
            .ok_or_else(|| invalid_id(id, format!("unknown bus '{text}'")))?,
    };

    let vid = first_string(hardware, &["vid", "vendorId"])
        .map_err(|m| invalid_id(id, m))?
        .ok_or_else(|| invalid_id(id, "\"vid\" is missing"))?;
    let pid = first_string(hardware, &["pid", "deviceId"])
        .map_err(|m| invalid_id(id, m))?
        .ok_or_else(|| invalid_id(id, "\"pid\" is missing"))?;
    if !is_hex(&vid, 4) || !is_hex(&pid, 4) {
        return Err(invalid_id(
            id,
            format!("vid/pid must be 4 hex digits ({vid}:{pid})"),
        ));
    }

    let subsys = opt_string(hardware, "subsys").map_err(|m| invalid_id(id, m))?;
    if let Some(value) = &subsys {
        if !is_hex(value, 8) {
            return Err(invalid_id(id, "subsys must be 8 hex digits"));
        }
    }

    let rev = opt_string(hardware, "rev").map_err(|m| invalid_id(id, m))?;
    if let Some(value) = &rev {
        if !is_hex(value, 2) {
            return Err(invalid_id(id, "rev must be 2 hex digits"));
        }
    }

    let driver_text = opt_string(hardware, "driver").map_err(|m| invalid_id(id, m))?;
    let driver = match driver_text {
        None => RadioDriverKind::RegProxy,
        Some(text) => RadioDriverKind::parse(&text)
            .ok_or_else(|| invalid_id(id, format!("unknown driver '{text}'")))?,
    };

    let chip_name = first_string(hardware, &["chipName", "familyName", "vendorName"])
        .map_err(|m| invalid_id(id, m))?
        .unwrap_or_default();
    if chip_name.chars().count() > 120 {
        return Err(invalid_id(id, "chipName must be at most 120 characters"));
    }

    let concurrent =
        opt_bool(hardware, "concurrent").map_err(|m| invalid_id(id, m))?.unwrap_or(false);

    Ok(RadioHardwareId {
        bus,
        vid: vid.to_ascii_uppercase(),
        pid: pid.to_ascii_uppercase(),
        subsys: subsys.map(|value| value.to_ascii_uppercase()),
        rev: rev.map(|value| value.to_ascii_uppercase()),
        driver,
        chip_name,
        concurrent,
    })
}

fn parse_hardware(obj: &Map<String, Value>, id: &str) -> Result<Vec<RadioHardwareId>, ManifestError> {
    let array = if let Some(value) = obj.get("hardware") {
        if value.is_null() {
            obj.get("adapters")
                .and_then(Value::as_array)
                .ok_or_else(|| invalid_id(id, "\"hardware\" must be an array"))?
        } else {
            value
                .as_array()
                .ok_or_else(|| invalid_id(id, "\"hardware\" must be an array"))?
        }
    } else {
        obj.get("adapters")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid_id(id, "\"hardware\" must be a non-empty array"))?
    };

    if array.is_empty() {
        return Err(invalid_id(id, "\"hardware\" must not be empty"));
    }
    if array.len() > 64 {
        return Err(invalid_id(id, "\"hardware\" accepts at most 64 entries"));
    }
    array
        .iter()
        .map(|value| parse_one_hardware(value, id))
        .collect()
}

fn parse_capabilities(
    obj: &Map<String, Value>,
    id: &str,
) -> Result<RadioCapabilities, ManifestError> {
    let Some(value) = obj.get("capabilities") else {
        return Ok(RadioCapabilities::default());
    };
    if value.is_null() {
        return Ok(RadioCapabilities::default());
    }
    let caps = value
        .as_object()
        .ok_or_else(|| invalid_id(id, "\"capabilities\" must be an object"))?;

    let awdl = bool_alias(caps, &["awdl"], true).map_err(|m| invalid_id(id, m))?;
    let station = bool_alias(caps, &["station", "stationOn24GHz"], false)
        .map_err(|m| invalid_id(id, m))?;
    let concurrent = bool_alias(caps, &["concurrent", "concurrentWifi"], false)
        .map_err(|m| invalid_id(id, m))?;
    let band_6ghz = bool_alias(caps, &["band6ghz"], false).map_err(|m| invalid_id(id, m))?;
    let band_24ghz = bool_alias(caps, &["band24ghz"], false).map_err(|m| invalid_id(id, m))?;

    let mut channels = Vec::new();
    if let Some(value) = caps.get("channels") {
        if !value.is_null() {
            let array = value
                .as_array()
                .ok_or_else(|| invalid_id(id, "\"channels\" must be an array"))?;
            for channel in array {
                let number = channel
                    .as_u64()
                    .ok_or_else(|| invalid_id(id, "channels entries must be integers"))?;
                if !(1..=233).contains(&number) {
                    return Err(invalid_id(id, "channels entries must be 1..=233"));
                }
                channels.push(number as u16);
            }
        }
    }

    let protocol_text = opt_string(caps, "protocol").map_err(|m| invalid_id(id, m))?;
    let protocol = match protocol_text {
        None => RadioProtocolKind::NppRadioV1,
        Some(text) => RadioProtocolKind::parse(&text)
            .ok_or_else(|| invalid_id(id, format!("unknown protocol '{text}'")))?,
    };

    Ok(RadioCapabilities {
        awdl,
        station,
        concurrent,
        band_6ghz,
        band_24ghz,
        channels,
        protocol,
    })
}

fn parse_firmware(
    obj: &Map<String, Value>,
    id: &str,
) -> Result<Option<RadioFirmware>, ManifestError> {
    let Some(value) = obj.get("firmware") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let firmware = value
        .as_object()
        .ok_or_else(|| invalid_id(id, "\"firmware\" must be an object"))?;
    let dir = opt_string(firmware, "dir").map_err(|m| invalid_id(id, m))?.unwrap_or_default();
    if dir.chars().count() > 120 {
        return Err(invalid_id(id, "firmware.dir must be at most 120 characters"));
    }
    let required = parse_string_list(firmware, "required", None, 160)
        .map_err(|m| invalid_id(id, m))?;
    Ok(Some(RadioFirmware { dir, required }))
}

impl RadioPluginManifest {
    /// The newest `radio.json` API this crate understands.
    pub const CURRENT_API: u32 = 1;

    /// Parses and strictly validates a `radio.json` manifest.
    pub fn parse(json: &str) -> Result<Self, ManifestError> {
        let root: Value = serde_json::from_str(json)?;
        let obj = root
            .as_object()
            .ok_or_else(|| invalid("radio.json must be a JSON object"))?;

        let api = match obj.get("api") {
            Some(value) => value
                .as_u64()
                .ok_or_else(|| invalid("\"api\" must be a whole number"))?,
            None => 0,
        };
        if api != Self::CURRENT_API as u64 {
            return Err(invalid(format!(
                "unsupported api version {api} (expected {})",
                Self::CURRENT_API
            )));
        }

        let id = req_string(obj, "id").map_err(invalid)?;
        if !id_regex().is_match(&id) {
            return Err(invalid_id(
                &id,
                "id must match ^[a-z0-9][a-z0-9.-]{2,63}$",
            ));
        }

        let name = req_string(obj, "name").map_err(|m| invalid_id(&id, m))?;
        if name.chars().count() > 120 {
            return Err(invalid_id(&id, "name must be at most 120 characters"));
        }

        let version = req_string(obj, "version").map_err(|m| invalid_id(&id, m))?;
        if !version_regex().is_match(&version) {
            return Err(invalid_id(
                &id,
                "version must match ^\\d{1,4}(\\.\\d{1,4}){1,3}$",
            ));
        }

        let publisher = opt_string(obj, "publisher").map_err(|m| invalid_id(&id, m))?;
        if let Some(value) = &publisher {
            if value.chars().count() > 120 {
                return Err(invalid_id(&id, "publisher must be at most 120 characters"));
            }
        }
        let homepage = opt_string(obj, "homepage").map_err(|m| invalid_id(&id, m))?;

        let entry = parse_entry(obj, &id)?;
        let hardware = parse_hardware(obj, &id)?;
        let capabilities = parse_capabilities(obj, &id)?;
        let firmware = parse_firmware(obj, &id)?;

        Ok(Self {
            api: api as u32,
            id,
            name,
            version,
            publisher,
            homepage,
            entry,
            hardware,
            capabilities,
            firmware,
        })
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

    fn repo_manifest(name: &str) -> RadioPluginManifest {
        let path = repo_root().join(name).join("radio.json");
        let json = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        RadioPluginManifest::parse(&json)
            .unwrap_or_else(|e| panic!("parse {}: {e}", path.display()))
    }

    #[test]
    fn parses_all_repo_radio_manifests() {
        let cases = [
            ("iwxradio", "windrop-iwxradio", "windrop-radio.exe"),
            ("iwmradio", "windrop-iwmradio", "windrop-radio-iwm.exe"),
            ("mtradio", "windrop-mtradio", "windrop-radio-mt.exe"),
            ("mtkradio", "windrop-mtkradio", "windrop-radio-mtk.exe"),
            ("rtw89radio", "windrop-rtw89radio", "windrop-radio-rtw89.exe"),
            ("qcaradio", "windrop-qcaradio", "windrop-radio-qca.exe"),
            ("aicradio", "windrop-aicradio", "windrop-radio-aic.exe"),
        ];
        for (dir, id, exe) in cases {
            let manifest = repo_manifest(dir);
            assert_eq!(manifest.api, RadioPluginManifest::CURRENT_API);
            assert_eq!(manifest.id, id);
            assert_eq!(manifest.entry.exe, exe);
            assert!(!manifest.hardware.is_empty(), "{dir} has no adapters");
            assert!(manifest.hardware.len() <= 64);
            assert_eq!(manifest.capabilities.protocol, RadioProtocolKind::NppRadioV1);
        }
    }

    #[test]
    fn repo_hardware_matches_case_insensitively() {
        let manifest = repo_manifest("iwxradio");
        let first = &manifest.hardware[0];
        assert_eq!(first.vid, "8086");
        assert_eq!(first.pid, "43F0");
        assert!(first.matches(RadioBus::Pci, "8086", "43f0", None, None));
        assert!(first.matches(RadioBus::Pci, "8086", "43F0", None, None));
        assert!(!first.matches(RadioBus::Usb, "8086", "43F0", None, None));
        assert!(!first.matches(RadioBus::Pci, "8087", "43F0", None, None));
    }

    #[test]
    fn matches_optional_subsystem_and_revision_filters() {
        let hardware = RadioHardwareId {
            bus: RadioBus::Pci,
            vid: "1234".into(),
            pid: "ABCD".into(),
            subsys: Some("00AA00BB".into()),
            rev: Some("0C".into()),
            driver: RadioDriverKind::RegProxy,
            chip_name: "Test".into(),
            concurrent: true,
        };
        assert!(hardware.matches(
            RadioBus::Pci,
            "1234",
            "abcd",
            Some("00aa00bb"),
            Some("0c")
        ));
        assert!(!hardware.matches(RadioBus::Pci, "1234", "abcd", None, Some("0c")));
        assert!(!hardware.matches(
            RadioBus::Pci,
            "1234",
            "abcd",
            Some("00aa00bb"),
            None
        ));
        assert!(!hardware.matches(
            RadioBus::Pci,
            "1234",
            "abcd",
            Some("00aa00bc"),
            Some("0c")
        ));
    }

    fn minimal_manifest() -> String {
        r#"{
            "api": 1,
            "id": "com.example.radio",
            "name": "Example Radio",
            "version": "1.0.0",
            "entry": {
                "exe": "bin/radio.exe",
                "exeSha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "args": ["--one"]
            },
            "hardware": [
                {
                    "bus": "pci",
                    "vid": "1234",
                    "pid": "abcd",
                    "subsys": "00aa00bb",
                    "rev": "0c",
                    "driver": "regproxy",
                    "chipName": "Example",
                    "concurrent": true
                }
            ],
            "capabilities": {
                "awdl": true,
                "station": true,
                "concurrent": true,
                "band6ghz": true,
                "band24ghz": true,
                "channels": [1, 6, 11, 149],
                "protocol": "npp-radio-v1"
            },
            "firmware": { "dir": "firmware", "required": ["a.bin", "b.bin"] }
        }"#
        .to_string()
    }

    #[test]
    fn parses_full_schema_layout() {
        let manifest = RadioPluginManifest::parse(&minimal_manifest()).unwrap();
        assert_eq!(manifest.id, "com.example.radio");
        assert_eq!(manifest.entry.exe, "bin/radio.exe");
        assert_eq!(manifest.hardware.len(), 1);
        assert_eq!(manifest.hardware[0].vid, "1234");
        assert_eq!(manifest.hardware[0].pid, "ABCD");
        assert_eq!(manifest.hardware[0].subsys.as_deref(), Some("00AA00BB"));
        assert_eq!(manifest.hardware[0].rev.as_deref(), Some("0C"));
        assert_eq!(manifest.hardware[0].driver, RadioDriverKind::RegProxy);
        assert!(manifest.hardware[0].concurrent);
        assert_eq!(manifest.capabilities.channels, vec![1, 6, 11, 149]);
        assert_eq!(manifest.capabilities.protocol, RadioProtocolKind::NppRadioV1);
        assert_eq!(manifest.firmware.unwrap().required.len(), 2);
    }

    #[test]
    fn applies_schema_defaults() {
        let json = r#"{
            "api": 1,
            "id": "com.example.radio",
            "name": "Example",
            "version": "1.0",
            "entry": { "exe": "radio.exe" },
            "hardware": [{ "vid": "1234", "pid": "5678" }]
        }"#;
        let manifest = RadioPluginManifest::parse(json).unwrap();
        assert_eq!(manifest.hardware[0].bus, RadioBus::Pci);
        assert_eq!(manifest.hardware[0].driver, RadioDriverKind::RegProxy);
        assert!(manifest.capabilities.awdl);
        assert!(!manifest.capabilities.station);
        assert!(manifest.firmware.is_none());
    }

    #[test]
    fn rejects_bad_api_id_name_and_version() {
        let cases = [
            minimal_manifest().replace("\"api\": 1", "\"api\": 2"),
            minimal_manifest().replace("\"api\": 1", "\"api\": 0"),
            minimal_manifest().replace("com.example.radio", "Com.Example"),
            minimal_manifest().replace("com.example.radio", "ab"),
            minimal_manifest().replace("Example Radio", "   "),
            minimal_manifest().replace("\"1.0.0\"", "\"1\""),
            minimal_manifest().replace("\"1.0.0\"", "\"1.2.3.4.5\""),
        ];
        for json in cases {
            assert!(RadioPluginManifest::parse(&json).is_err(), "should reject: {json}");
        }
    }

    #[test]
    fn rejects_bad_entry_paths() {
        for exe in [
            "../radio.exe",
            "bin/../radio.exe",
            "/radio.exe",
            "\\\\radio.exe",
            "C:\\\\radio.exe",
            "C:/radio.exe",
            "bin//radio.exe",
            "bin/./radio.exe",
            "radio",
            "bin/radio.dll",
        ] {
            let json = minimal_manifest().replace("bin/radio.exe", exe);
            assert!(
                RadioPluginManifest::parse(&json).is_err(),
                "should reject exe {exe:?}"
            );
        }
    }

    #[test]
    fn rejects_bad_sha_and_args() {
        for sha in ["abc", "g123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"] {
            let json = minimal_manifest().replace(
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                sha,
            );
            assert!(RadioPluginManifest::parse(&json).is_err(), "sha {sha:?}");
        }
        let too_many = (0..17)
            .map(|i| format!("\"a{i}\""))
            .collect::<Vec<_>>()
            .join(",");
        let json = minimal_manifest().replace("\"--one\"", &too_many);
        assert!(RadioPluginManifest::parse(&json).is_err());
    }

    #[test]
    fn rejects_bad_hardware() {
        let empty = minimal_manifest().replace(
            r#""hardware": [
                {
                    "bus": "pci",
                    "vid": "1234",
                    "pid": "abcd",
                    "subsys": "00aa00bb",
                    "rev": "0c",
                    "driver": "regproxy",
                    "chipName": "Example",
                    "concurrent": true
                }
            ]"#,
            "\"hardware\": []",
        );
        assert!(RadioPluginManifest::parse(&empty).is_err());

        for (from, to) in [
            ("\"vid\": \"1234\"", "\"vid\": \"123\""),
            ("\"pid\": \"abcd\"", "\"pid\": \"abcg\""),
            ("\"subsys\": \"00aa00bb\"", "\"subsys\": \"00aa00b\""),
            ("\"rev\": \"0c\"", "\"rev\": \"0c0\""),
            ("\"bus\": \"pci\"", "\"bus\": \"isa\""),
            ("\"driver\": \"regproxy\"", "\"driver\": \"magic\""),
            ("\"channels\": [1, 6, 11, 149]", "\"channels\": [0]"),
            ("\"channels\": [1, 6, 11, 149]", "\"channels\": [234]"),
            ("\"protocol\": \"npp-radio-v1\"", "\"protocol\": \"unknown\""),
        ] {
            let json = minimal_manifest().replace(from, to);
            assert!(RadioPluginManifest::parse(&json).is_err(), "should reject {to}");
        }
    }

    #[test]
    fn rejects_more_than_64_hardware_entries() {
        let entries = (0..65).map(|_| {
            r#"{"bus":"usb","vid":"1234","pid":"5678","driver":"winusb","chipName":"x"}"#
        });
        let json = format!(
            r#"{{"api":1,"id":"com.example.radio","name":"Example","version":"1.0","entry":{{"exe":"radio.exe"}},"hardware":[{}]}}"#,
            entries.collect::<Vec<_>>().join(",")
        );
        assert!(RadioPluginManifest::parse(&json).is_err());
    }

    #[test]
    fn rejects_malformed_json_and_non_object() {
        assert!(matches!(
            RadioPluginManifest::parse("{"),
            Err(ManifestError::Json(_))
        ));
        assert!(RadioPluginManifest::parse("[]").is_err());
    }
}
