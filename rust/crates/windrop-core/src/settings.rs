// SPDX-License-Identifier: GPL-2.0-only
//! Per-user settings, mirroring `app/Windrop.Core/Settings/Settings.cs`.
//!
//! Keys are PascalCase so an existing C# `settings.json` keeps working. Unknown
//! keys from newer builds are ignored, and missing keys fall back to
//! `Settings::default`.

use crate::media_and_folders::ReceiveFolders;
use crate::persistence::SettingsRepository;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

/// The shortcut used when `HotkeyKeys` is missing from the file.
pub const DEFAULT_HOTKEY: &str = "Win+Shift+D";

/// Explicit allowlist of PascalCase settings keys accepted by `SettingsRepository::update_and_load`.
pub const KNOWN_SETTINGS_KEYS: &[&str] = &[
    "DeviceName",
    "DeviceNameFromPc",
    "SaveFolder",
    "CustomSaveFolder",
    "Ask",
    "AutoAcceptMode",
    "MediaFormat",
    "AutoConvertHeic",
    "AutoCopyReceivedText",
    "SortFolderLanguage",
    "SortReceivedFiles",
    "PreserveTimestamps",
    "AlwaysAccept",
    "RecentSenders",
    "StartWithWindows",
    "QuitOnHomeClose",
    "Discoverable",
    "Language",
    "ServiceId",
    "CheckUpdates",
    "PreviewUpdates",
    "DeleteInstallerAfterInstall",
    "UpdateLaunch",
    "UpdateSource",
    "HubIcon",
    "TrayIcon",
    "Hotkey",
    "HotkeyKeys",
    "ShowTransferSpeed",
    "DragFloatWindow",
    "DragFloatDock",
    "DragFloatAnchor",
    "DragFloatX",
    "DragFloatY",
    "DragFloatPinned",
    "FinderLook",
    "FinderLeft",
    "FinderTop",
    "FinderWidth",
    "FinderHeight",
    "DefaultDevices",
    "LinkedDevices",
    "AppleIdOn",
    "AppleIdPlusOn",
    "AppleIdPlusNoHeaderFallback",
    "AppleIdPlusAppPasswordContacts",
    "AppleIdClientInfo",
    "AppleIdUserAgent",
    "Receive",
    "DeviceView",
    "Accent",
    "ColorMode",
    "CardRadius",
    "UiFont",
    "MtaOn",
    "MtaV1On",
    "LocalSendOn",
    "QuickShareOn",
    "HuaweiShareOn",
    "XiaomiShareOn",
    "XiaomiMode",
    "XiaomiInterface",
    "RelayOn",
    "RelayRules",
    "PluginsOff",
    "ClashLink",
    "PluginSettings",
    "StoreSources",
    "MtaRelayKeepLocal",
    "SkipVersion",
    "WarmStandby",
];

/// One relay rule as stored in `Settings.RelayRules` ("files from X go on to Y").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RelayRuleData {
    pub from: String,
    pub to: String,
}

/// Per-user settings, persisted in `%LocalAppData%\windrop\settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Settings {
    pub device_name: String,
    /// The Windows name `DeviceName` was taken from; `None` when the user typed their own (#479).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_name_from_pc: Option<String>,
    pub save_folder: String,
    /// Explicit user override; absent follows the Windows Downloads folder on each launch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_save_folder: Option<String>,
    /// Ask before storing what someone sends (false when `AutoAcceptMode` is "everyone").
    pub ask: bool,
    /// Auto-accept incoming transfers: "off", "contacts", or "everyone".
    pub auto_accept_mode: String,
    /// Media format negotiated with senders: "compatible", "split", or "original".
    pub media_format: String,
    pub auto_convert_heic: bool,
    pub auto_copy_received_text: bool,
    pub sort_folder_language: String,
    pub sort_received_files: bool,
    pub preserve_timestamps: bool,
    /// Senders accepted without asking, see `trusted_senders`.
    pub always_accept: Vec<String>,
    /// The last verified senders that asked, newest first, as in `always_accept`.
    pub recent_senders: Vec<String>,
    pub start_with_windows: bool,
    pub quit_on_home_close: bool,
    pub discoverable: bool,
    pub language: String,
    /// The AirDrop receiver's mDNS instance name.
    pub service_id: String,
    pub check_updates: bool,
    pub preview_updates: bool,
    pub delete_installer_after_install: bool,
    pub update_launch: String,
    pub update_source: String,
    pub hub_icon: String,
    pub tray_icon: String,
    /// The global shortcut opens the send window.
    pub hotkey: bool,
    /// The global shortcut's keys as the user recorded them.
    pub hotkey_keys: String,
    pub show_transfer_speed: bool,
    pub drag_float_window: bool,
    pub drag_float_dock: String,
    pub drag_float_anchor: f64,
    pub drag_float_x: f64,
    pub drag_float_y: f64,
    pub drag_float_pinned: bool,
    pub finder_look: bool,
    pub finder_left: f64,
    pub finder_top: f64,
    pub finder_width: f64,
    pub finder_height: f64,
    #[serde(skip_serializing_if = "serde_json::Value::is_null")]
    pub linked_devices: serde_json::Value,
    pub default_devices: Vec<String>,
    pub apple_id_on: bool,
    pub apple_id_plus_on: bool,
    pub apple_id_plus_no_header_fallback: bool,
    pub apple_id_plus_app_password_contacts: bool,
    pub apple_id_client_info: String,
    pub apple_id_user_agent: String,
    /// Who may send to this PC: "everyone" or "contacts".
    pub receive: String,
    pub device_view: String,
    pub accent: String,
    /// Window color scheme, independent of the selected theme pack.
    pub color_mode: String,
    pub card_radius: Option<u8>,
    /// Empty follows Windows. The renderer validates the family locally.
    pub ui_font: String,
    pub mta_on: bool,
    #[serde(rename = "MtaV1On", default)]
    pub mta_v1_on: bool,
    pub local_send_on: bool,
    pub quick_share_on: bool,
    pub huawei_share_on: bool,
    pub xiaomi_share_on: bool,
    pub xiaomi_mode: String,
    /// Empty prefers Wi-Fi then LAN; @wifi waits for Wi-Fi; otherwise bind an exact interface.
    pub xiaomi_interface: String,
    pub relay_on: bool,
    pub relay_rules: Vec<RelayRuleData>,
    /// Installed third-party plugins the user turned off in the plugin store.
    pub plugins_off: Vec<String>,
    pub clash_link: String,
    /// Legacy v2.7.4 per-module settings migrated into `module-settings/<id>.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_settings: Option<HashMap<String, HashMap<String, String>>>,
    pub store_sources: Vec<String>,
    pub mta_relay_keep_local: bool,
    pub skip_version: String,
    /// Optional WebView2 warm-standby toggle (keeps WebView2 alive instead of idle teardown).
    pub warm_standby: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: machine_name(),
            device_name_from_pc: None,
            save_folder: default_save_folder(),
            custom_save_folder: None,
            ask: true,
            auto_accept_mode: "off".to_string(),
            media_format: "compatible".to_string(),
            auto_convert_heic: true,
            auto_copy_received_text: false,
            sort_folder_language: "auto".to_string(),
            sort_received_files: false,
            preserve_timestamps: false,
            always_accept: Vec::new(),
            recent_senders: Vec::new(),
            start_with_windows: true,
            quit_on_home_close: false,
            discoverable: true,
            language: "auto".to_string(),
            service_id: String::new(),
            check_updates: true,
            preview_updates: false,
            delete_installer_after_install: true,
            update_launch: "window".to_string(),
            update_source: "auto".to_string(),
            hub_icon: "auto".to_string(),
            tray_icon: "auto".to_string(),
            hotkey: true,
            hotkey_keys: DEFAULT_HOTKEY.to_string(),
            show_transfer_speed: true,
            drag_float_window: true,
            drag_float_dock: "right".to_string(),
            drag_float_anchor: -1.0,
            drag_float_x: -1.0,
            drag_float_y: -1.0,
            drag_float_pinned: false,
            finder_look: false,
            finder_left: -1.0,
            finder_top: -1.0,
            finder_width: 0.0,
            finder_height: 0.0,
            linked_devices: serde_json::Value::Null,
            default_devices: Vec::new(),
            apple_id_on: false,
            apple_id_plus_on: false,
            apple_id_plus_no_header_fallback: false,
            apple_id_plus_app_password_contacts: false,
            apple_id_client_info: String::new(),
            apple_id_user_agent: String::new(),
            receive: "everyone".to_string(),
            device_view: "radar".to_string(),
            accent: String::new(),
            color_mode:"system".into(),
            card_radius: None,
            ui_font: String::new(),
            mta_on: false,
            mta_v1_on: false,
            local_send_on: false,
            quick_share_on: false,
            huawei_share_on: false,
            xiaomi_share_on: false,
            xiaomi_mode: "account".to_string(),
            xiaomi_interface: String::new(),
            relay_on: false,
            relay_rules: Vec::new(),
            plugins_off: Vec::new(),
            clash_link: String::new(),
            plugin_settings: None,
            store_sources: Vec::new(),
            mta_relay_keep_local: false,
            skip_version: String::new(),
            warm_standby: false,
        }
    }
}

impl Settings {
    /// Reads settings from `path`, returning defaults when the file is missing
    /// or unreadable/corrupt. Legacy `Ask == false` is migrated to
    /// `AutoAcceptMode == "everyone"`, as the C# implementation does.
    pub fn load(path: &Path) -> Self {
        SettingsRepository(path.to_owned())
            .load()
            .unwrap_or_default()
    }

    /// Writes settings atomically via a temporary file in the same directory.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut normalized = self.clone();
        normalized.apply_legacy_rules();
        SettingsRepository(path.to_owned())
            .save_desktop(&serde_json::to_value(normalized)?)
            .map(|_| ())
    }

    pub(crate) fn apply_legacy_rules(&mut self) {
        if !self.ask && self.auto_accept_mode == "off" {
            self.auto_accept_mode = "everyone".to_string();
        }
        self.ask = self.auto_accept_mode != "everyone";
    }

    /// A device name taken from Windows follows it when the PC is renamed, or when
    /// settings were copied to another PC (#479). A user-typed name stays.
    /// Returns `true` when something changed.
    pub fn follow_pc_name(&mut self, pc: &str) -> bool {
        let from_pc = self.device_name.trim().is_empty()
            || self.device_name == pc
            || self.device_name_from_pc.as_deref() == Some(self.device_name.as_str());
        if !from_pc
            || (self.device_name == pc && self.device_name_from_pc.as_deref() == Some(pc))
        {
            return false;
        }
        self.device_name = pc.to_string();
        self.device_name_from_pc = Some(pc.to_string());
        true
    }

    /// Updates `DeviceName` from the UI name box; an empty box reverts to the Windows name.
    pub fn set_device_name(&mut self, name: &str, pc: &str) {
        self.device_name = if !name.is_empty() {
            name.to_string()
        } else {
            pc.to_string()
        };
        self.device_name_from_pc = if self.device_name == pc {
            Some(pc.to_string())
        } else {
            None
        };
    }

    /// Effective receive folder path, honoring `CustomSaveFolder` or falling back to
    /// Windows Known Folder Downloads.
    pub fn effective_save_folder(&self) -> PathBuf {
        ReceiveFolders::resolve_effective(
            self.custom_save_folder
                .as_deref()
                .or(Some(self.save_folder.as_str())),
        )
    }
}

pub fn machine_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "windrop".to_string())
}

fn default_save_folder() -> String {
    ReceiveFolders::default_folder()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn test_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create settings test directory");
        dir
    }

    // A payload written by the C# app, including keys this crate does not model.
    const CSHARP_SETTINGS: &str = r#"{
  "DeviceName": "Kitchen PC",
  "SaveFolder": "D:\\Drop",
  "Ask": false,
  "AutoAcceptMode": "everyone",
  "MediaFormat": "original",
  "AutoConvertHeic": true,
  "AutoCopyReceivedText": false,
  "SortFolderLanguage": "zh",
  "SortReceivedFiles": true,
  "PreserveTimestamps": true,
  "AlwaysAccept": ["iPhone|15 Pro"],
  "RecentSenders": ["iPad|Air", "Mac|Studio"],
  "StartWithWindows": true,
  "Discoverable": false,
  "Language": "zh",
  "ServiceId": "abc123",
  "CheckUpdates": false,
  "PreviewUpdates": true,
  "DeleteInstallerAfterInstall": false,
  "UpdateLaunch": "background",
  "UpdateSource": "github",
  "HubIcon": "laptop",
  "Hotkey": false,
  "HotkeyKeys": "Ctrl+Alt+K",
  "ShowTransferSpeed": false,
  "DragFloatWindow": false,
  "DragFloatDock": "left",
  "DragFloatAnchor": 0.25,
  "DragFloatX": 0.5,
  "DragFloatY": 0.75,
  "DragFloatPinned": true,
  "FinderLook": true,
  "FinderLeft": 100,
  "FinderTop": 120,
  "FinderWidth": 800,
  "FinderHeight": 600,
  "AppleIdOn": true,
  "AppleIdClientInfo": "<Mac>",
  "AppleIdUserAgent": "akd/1.0",
  "Receive": "contacts",
  "DeviceView": "list",
  "Accent": "indigo",
  "MtaOn": true,
  "MtaV1On": true,
  "LocalSendOn": true,
  "QuickShareOn": true,
  "HuaweiShareOn": true,
  "XiaomiShareOn": true,
  "RelayOn": true,
  "RelayRules": [
    { "From": "iphone", "To": "pixel" }
  ],
  "PluginsOff": ["com.example.plugin"],
  "ClashLink": "auto",
  "StoreSources": ["owner/repo"],
  "MtaRelayKeepLocal": true,
  "SkipVersion": "3.2.4",
  "CustomSaveFolder": "D:\\Drop",
  "DefaultDevices": ["living-room"],
  "TrayIcon": "mono"
}"#;

    #[test]
    fn deserializes_a_csharp_settings_payload() {
        let dir = test_dir("csharp-payload");
        let path = dir.join("settings.json");
        fs::write(&path, CSHARP_SETTINGS).unwrap();

        let settings = Settings::load(&path);
        assert_eq!(settings.device_name, "Kitchen PC");
        assert_eq!(settings.save_folder, "D:\\Drop");
        assert_eq!(settings.custom_save_folder.as_deref(), Some("D:\\Drop"));
        assert!(!settings.ask);
        assert_eq!(settings.auto_accept_mode, "everyone");
        assert_eq!(settings.media_format, "original");
        assert!(settings.auto_convert_heic);
        assert!(!settings.auto_copy_received_text);
        assert_eq!(settings.sort_folder_language, "zh");
        assert!(settings.sort_received_files);
        assert_eq!(settings.always_accept, vec!["iPhone|15 Pro"]);
        assert_eq!(settings.recent_senders, vec!["iPad|Air", "Mac|Studio"]);
        assert!(settings.start_with_windows);
        assert!(!settings.discoverable);
        assert_eq!(settings.language, "zh");
        assert_eq!(settings.service_id, "abc123");
        assert!(!settings.check_updates);
        assert!(settings.preview_updates);
        assert!(!settings.delete_installer_after_install);
        assert_eq!(settings.update_launch, "background");
        assert_eq!(settings.update_source, "github");
        assert_eq!(settings.hub_icon, "laptop");
        assert!(!settings.hotkey);
        assert_eq!(settings.hotkey_keys, "Ctrl+Alt+K");
        assert!(!settings.show_transfer_speed);
        assert!(!settings.drag_float_window);
        assert_eq!(settings.drag_float_dock, "left");
        assert_eq!(settings.drag_float_anchor, 0.25);
        assert!(settings.drag_float_pinned);
        assert!(settings.finder_look);
        assert_eq!(settings.finder_width, 800.0);
        assert!(settings.apple_id_on);
        assert_eq!(settings.apple_id_client_info, "<Mac>");
        assert_eq!(settings.apple_id_user_agent, "akd/1.0");
        assert_eq!(settings.receive, "contacts");
        assert_eq!(settings.device_view, "list");
        assert_eq!(settings.accent, "indigo");
        assert!(settings.mta_on);
        assert!(settings.mta_v1_on);
        assert!(!Settings::default().mta_v1_on);
        assert!(settings.local_send_on);
        assert!(settings.quick_share_on);
        assert!(settings.huawei_share_on);
        assert!(settings.xiaomi_share_on);
        assert!(settings.relay_on);
        assert_eq!(
            settings.relay_rules,
            vec![RelayRuleData {
                from: "iphone".to_string(),
                to: "pixel".to_string(),
            }]
        );
        assert_eq!(settings.plugins_off, vec!["com.example.plugin"]);
        assert_eq!(settings.clash_link, "auto");
        assert_eq!(settings.store_sources, vec!["owner/repo"]);
        assert!(settings.mta_relay_keep_local);
        assert_eq!(settings.skip_version, "3.2.4");
        assert_eq!(settings.default_devices, vec!["living-room"]);
        assert_eq!(settings.tray_icon, "mono");
    }

    #[test]
    fn missing_fields_use_the_documented_defaults() {
        let settings: Settings =
            serde_json::from_str(r#"{"DeviceName":"Bare"}"#).expect("deserialize minimal settings");
        assert_eq!(settings.device_name, "Bare");
        assert_eq!(settings.hotkey_keys, DEFAULT_HOTKEY);
        assert!(settings.ask);
        assert_eq!(settings.auto_accept_mode, "off");
        assert_eq!(settings.media_format, "compatible");
        assert_eq!(settings.language, "auto");
        assert_eq!(settings.receive, "everyone");
        assert!(settings.start_with_windows);
        assert!(settings.discoverable);
        assert!(settings.check_updates);
        assert!(!settings.preview_updates);
        assert!(settings.delete_installer_after_install);
        assert_eq!(settings.update_launch, "window");
        assert_eq!(settings.update_source, "auto");
        assert_eq!(settings.sort_folder_language, "auto");
        assert!(!settings.sort_received_files);
        assert!(!settings.warm_standby);
        assert!(!settings.relay_on);
        assert!(settings.relay_rules.is_empty());
    }

    #[test]
    fn load_migrates_legacy_ask_flag() {
        let dir = test_dir("legacy-ask");
        let path = dir.join("settings.json");
        fs::write(
            &path,
            r#"{"Ask": false, "AutoAcceptMode": "off", "DeviceName": "Old PC"}"#,
        )
        .unwrap();

        let settings = Settings::load(&path);
        assert_eq!(settings.auto_accept_mode, "everyone");
        assert!(!settings.ask);
    }

    #[test]
    fn follow_pc_name_and_set_device_name_match_csharp() {
        let mut s = Settings {
            device_name: "OLD-PC".into(),
            device_name_from_pc: Some("OLD-PC".into()),
            ..Settings::default()
        };
        assert!(s.follow_pc_name("NEW-PC"));
        assert_eq!(s.device_name, "NEW-PC");
        assert_eq!(s.device_name_from_pc.as_deref(), Some("NEW-PC"));
        assert!(!s.follow_pc_name("NEW-PC"));

        s.set_device_name("My Custom Name", "NEW-PC");
        assert_eq!(s.device_name, "My Custom Name");
        assert_eq!(s.device_name_from_pc, None);
        // Custom name is NOT overwritten when PC renames
        assert!(!s.follow_pc_name("OTHER-PC"));
        assert_eq!(s.device_name, "My Custom Name");

        // Clearing box reverts to PC name and re-enables tracking
        s.set_device_name("", "OTHER-PC");
        assert_eq!(s.device_name, "OTHER-PC");
        assert_eq!(s.device_name_from_pc.as_deref(), Some("OTHER-PC"));
    }

    #[test]
    fn round_trip_save_and_load() {
        let dir = test_dir("round-trip");
        let path = dir.join("settings.json");

        let mut original = Settings {
            device_name: "Round Trip".to_string(),
            language: "en".to_string(),
            always_accept: vec!["peer|model".to_string()],
            ..Settings::default()
        };
        original.relay_rules = vec![RelayRuleData {
            from: "a".to_string(),
            to: "b".to_string(),
        }];
        original.plugins_off = vec!["plugin.one".to_string()];

        original.save(&path).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);

        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"DeviceName\""));
        assert!(raw.contains("\"HotkeyKeys\""));
        assert!(raw.contains("\"RelayRules\""));
        assert!(!raw.contains("\"DeviceNameFromPc\""));
        assert!(!raw.contains("\"CustomSaveFolder\""));

        let loaded = Settings::load(&path);
        assert_eq!(loaded, original);

        // Saving over an existing file must replace it, not fail.
        let mut second = original.clone();
        second.device_name = "Round Trip 2".to_string();
        second.save(&path).unwrap();
        assert_eq!(Settings::load(&path).device_name, "Round Trip 2");
    }

    #[test]
    fn ui_font_defaults_to_auto_and_can_be_reset() {
        let dir = test_dir("ui-font");
        let repo = SettingsRepository(dir.join("settings.json"));
        assert!(repo.load().unwrap().ui_font.is_empty());
        for name in ["Microsoft YaHei UI", ""] {
            repo.update(&serde_json::json!({"UiFont":name})).unwrap();
            assert_eq!(repo.load().unwrap().ui_font, name);
        }
    }

    #[test]
    fn color_mode_is_persisted_independently_of_the_accent(){
        let dir=test_dir("window-mode");
        let repo=SettingsRepository(dir.join("settings.json"));
        assert_eq!(Settings::default().color_mode,"system");
        for radius in [Some(0u8),Some(20),None] {
            repo.update(&serde_json::json!({"CardRadius":radius})).unwrap();
            assert_eq!(repo.load().unwrap().card_radius,radius);
        }
        for mode in ["dark","light","system"] {
            repo.update(&serde_json::json!({"ColorMode":mode})).unwrap();
            repo.update(&serde_json::json!({"Accent":"teal"})).unwrap();
            assert_eq!(repo.load().unwrap().color_mode,mode);
        }
    }

    #[test]
    fn patch_allowlist_handles_optional_fields_and_null_folder_reset() {
        let dir = test_dir("patch-allowlist");
        let path = dir.join("settings.json");
        let repo = SettingsRepository(path.clone());

        repo.update(&serde_json::json!({
            "CustomSaveFolder": "D:\\Custom",
            "DeviceNameFromPc": "WIN-1",
            "SortReceivedFiles": true,
            "SortFolderLanguage": "ja",
            "WarmStandby": true
        }))
        .unwrap();

        let loaded = repo.load().unwrap();
        assert_eq!(loaded.custom_save_folder.as_deref(), Some("D:\\Custom"));
        assert_eq!(loaded.save_folder, "D:\\Custom");
        assert_eq!(loaded.device_name_from_pc.as_deref(), Some("WIN-1"));
        assert!(loaded.sort_received_files);
        assert_eq!(loaded.sort_folder_language, "ja");
        assert!(loaded.warm_standby);

        // Clearing CustomSaveFolder or SaveFolder to null removes both keys
        repo.update(&serde_json::json!({ "CustomSaveFolder": null }))
            .unwrap();
        let doc = repo.document().unwrap();
        assert!(!doc.contains_key("SaveFolder"));
        assert!(!doc.contains_key("CustomSaveFolder"));

        // Unknown keys are rejected
        assert!(repo
            .update(&serde_json::json!({ "BogusSettingKey": 123 }))
            .is_err());
    }

    #[test]
    fn corrupt_or_missing_files_fall_back_to_defaults() {
        let dir = test_dir("fallback");
        let missing = Settings::load(&dir.join("does-not-exist.json"));
        assert_eq!(missing.hotkey_keys, DEFAULT_HOTKEY);

        let path = dir.join("broken.json");
        fs::write(&path, "{ not json").unwrap();
        let broken = Settings::load(&path);
        assert_eq!(broken.hotkey_keys, DEFAULT_HOTKEY);
        assert_eq!(broken.auto_accept_mode, "off");
    }
}
