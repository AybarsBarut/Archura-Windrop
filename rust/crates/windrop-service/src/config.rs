// SPDX-License-Identifier: GPL-2.0-only
//! Machine-wide service settings, persisted as `service.json`.
//!
//! This mirrors `app/service/Config.cs`: a camel-case JSON document with
//! tolerant defaults so a missing, unreadable, or partially written file never
//! stops the service from starting.

use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// How Wi-Fi and AirDrop share the radio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum NetMode {
    /// The driver joins the Wi-Fi network beside AWDL.
    #[serde(alias = "Concurrent", alias = "CONCURRENT")]
    #[default]
    Concurrent,
    /// AirDrop holds the Wi-Fi card continuously without joining Wi-Fi (for wired PCs).
    #[serde(alias = "Dedicated", alias = "DEDICATED")]
    Dedicated,
    /// Windows keeps the Wi-Fi card between AirDrop sessions.
    #[serde(alias = "OnDemand", alias = "ONDEMAND")]
    OnDemand,
    /// AirDrop stays off.
    #[serde(alias = "Off", alias = "OFF")]
    Off,
}

impl NetMode {
    /// The lower-case spelling used on the control-pipe wire.
    pub fn as_wire_str(self) -> &'static str {
        match self {
            NetMode::Concurrent => "concurrent",
            NetMode::Dedicated => "dedicated",
            NetMode::OnDemand => "ondemand",
            NetMode::Off => "off",
        }
    }

    /// Parses a wire spelling, case-insensitively.
    pub fn parse_wire(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "concurrent" => Some(NetMode::Concurrent),
            "dedicated" => Some(NetMode::Dedicated),
            "ondemand" => Some(NetMode::OnDemand),
            "off" => Some(NetMode::Off),
            _ => None,
        }
    }

    /// True for modes that keep the AirDrop radio running continuously without idle release.
    pub fn is_always_on(self) -> bool {
        matches!(self, NetMode::Concurrent | NetMode::Dedicated)
    }
}


/// A network the station found it cannot join beside AirDrop, by SSID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
pub struct UnsupportedNetwork {
    pub reason: String,
    pub seen_utc: String,
}


/// The settings stored in `%ProgramData%\windrop\service.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServiceConfig {
    /// How Wi-Fi and AirDrop share the card.
    #[serde(default, deserialize_with = "deserialize_net_mode")]
    pub mode: NetMode,
    /// Board keys enabled through an explicit mode selection, never by an old default.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub concurrent_opt_in_cards: BTreeSet<String>,
    /// Tray Quit leaves the adapter with Windows until the desktop app reopens.
    pub paused_after_quit: bool,
    /// The AWDL channel to start on; the peer's channel is followed from there.
    pub start_channel: i32,
    /// Last country learned from a peer or a network, `""` if none.
    pub country: String,
    /// Last working 5 GHz peer channel (44 or 149), 0 if none.
    pub peer_channel: i32,
    /// Keep AirDrop on this channel instead of following peers, 0 = automatic.
    pub pin_channel: i32,
    /// Optional 5 GHz AWDL start width per adapter model. Absent = backend policy.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub channel_widths: std::collections::BTreeMap<String, i32>,
    /// A peer's sequence included 149. This is a hint, not permission to transmit.
    pub peer_visits_149: bool,
    /// Experimental fast unlock of a passive 5 GHz AWDL channel.
    pub fast_unlock: bool,
    /// Experimental coexistence plan (`radio --coex-plan`).
    pub coex_plan: bool,
    /// Experimental high-throughput mode (`awdld -H -M 1500`).
    pub high_throughput: bool,
    /// Baseline of the flags saved via native tuning. Other preferences are untouched.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radio_baseline: Option<[Option<bool>;5]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel_baseline: Option<[i32;2]>,
    /// Reuse one AWDL address for every radio start in a Windows session.
    pub stable_awdl_address: bool,
    /// Experimental station data-plane acceleration.
    pub data_plane_accel: bool,
    /// Experimental Wi-Fi 6 for windrop's own station (`sta.conf he=1`).
    pub station_wifi6: bool,
    /// Show the router the MAC address Windows' Wi-Fi adapter was using.
    pub keep_windows_mac: bool,
    /// The last MAC address Windows' Wi-Fi adapter used.
    pub windows_mac_card: String,
    pub hardware_mac_card: String,
    pub vendor_inf: String,
    pub tap_mac_applied: bool,
    #[serde(rename = "ax201SofChannel149Test20MHz")]
    pub ax201_sof_narrow_149: Option<bool>,
    pub windows_mac: String,
    /// The factory MAC address reported by the radio.
    pub hardware_mac: String,
    /// The TAP selected for the last user-mode station.
    pub station_tap_id: Option<uuid::Uuid>,
    /// The user's manual card choice (`PCI\VEN_xxxx&DEV_yyyy`), `""` for automatic.
    pub manual_card: String,
    /// The user's manual model key, `""` for automatic.
    pub manual_model: String,
    /// In on-demand mode, give the card back shortly after a transfer completes.
    #[serde(alias = "quickReleaseOnDemand")]
    pub quick_release_ondemand: bool,
    /// Seconds without AirDrop use before on-demand mode gives the card back.
    pub idle_seconds: i32,
    /// The card was offline or its register I/O / cleanup could not be verified.
    /// Keep the persisted key for compatibility; recovery must precede driver switching.
    pub card_off_bus: bool,
    /// Upper-case PnP instances and their last native INF, held until a native driver recovers.
    /// Kept independently per adapter, including across service restarts.
    pub power_cycle_required: BTreeMap<String, String>,
    /// Developer switch: allow unsigned local NPP-Radio v1 plugins.
    pub allow_unsigned_local_radio_plugins: bool,
    /// Networks the station cannot join beside AirDrop, by SSID.
    pub unsupported_networks: BTreeMap<String, UnsupportedNetwork>,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            mode: NetMode::Concurrent,
            concurrent_opt_in_cards: BTreeSet::new(),
            paused_after_quit: false,
            start_channel: 6,
            country: String::new(),
            peer_channel: 0,
            pin_channel: 0,
            channel_widths: Default::default(),
            peer_visits_149: false,
            fast_unlock: false,
            coex_plan: false,
            high_throughput: false,
            radio_baseline: None,
            channel_baseline: None,
            stable_awdl_address: true,
            data_plane_accel: false,
            station_wifi6: false,
            keep_windows_mac: true,
            windows_mac_card: String::new(),
            hardware_mac_card: String::new(),
            vendor_inf: String::new(),
            tap_mac_applied: false,
            ax201_sof_narrow_149: None,
            windows_mac: String::new(),
            hardware_mac: String::new(),
            station_tap_id: None,
            manual_card: String::new(),
            manual_model: String::new(),
            quick_release_ondemand: false,
            idle_seconds: 90,
            card_off_bus: false,
            power_cycle_required: BTreeMap::new(),
            allow_unsigned_local_radio_plugins: false,
            unsupported_networks: BTreeMap::new(),
        }
    }
}

impl ServiceConfig {
    pub fn concurrent_allowed(&self, instance_id: &str) -> bool {
        crate::card_catalog::concurrent_opt_in_key(instance_id)
            .is_none_or(|key| self.concurrent_opt_in_cards.contains(key))
    }

    /// Convert a fresh/legacy default only for the newly supported exact board.
    pub fn apply_card_mode_default(&mut self, instance_id: &str) -> bool {
        if self.mode == NetMode::Concurrent && !self.concurrent_allowed(instance_id) {
            self.mode = NetMode::OnDemand;
            true
        } else { false }
    }

    /// Called only by the existing explicit mode command, before starting hardware work.
    pub fn record_mode_choice(&mut self, instance_id: &str, mode: NetMode) -> bool {
        let Some(key) = crate::card_catalog::concurrent_opt_in_key(instance_id) else { return false; };
        if mode == NetMode::Concurrent { self.concurrent_opt_in_cards.insert(key.into()) }
        else { self.concurrent_opt_in_cards.remove(key) }
    }

    /// Loads settings from `path`; any failure yields defaults.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| {
                let mut obj: serde_json::Map<String, serde_json::Value> =
                    serde_json::from_str(&text).ok()?;
                fn lower(obj: &mut serde_json::Map<String, serde_json::Value>) {
                    for (k, v) in std::mem::take(obj) {
                        let mut key = k;
                        if let Some(c) = key.get_mut(..1) {
                            c.make_ascii_lowercase();
                        }
                        obj.insert(key, v);
                    }
                }
                lower(&mut obj);
                if let Some(items) = obj
                    .get_mut("unsupportedNetworks")
                    .and_then(|v| v.as_object_mut())
                {
                    for value in items.values_mut() {
                        if let Some(entry) = value.as_object_mut() {
                            lower(entry)
                        }
                    }
                }
                serde_json::from_value(serde_json::Value::Object(obj)).ok()
            })
            .unwrap_or_default()
    }

    /// Writes settings atomically through `path.tmp` followed by a rename.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        let bytes = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let tmp = tmp_path(path);
        {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(&bytes)?;
            file.flush()?;
            file.sync_all()?;
        }

        match fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(first_error) => {
                // Windows refuses to rename onto an existing file. Remove the
                // destination and retry once; on Unix the first rename already
                // replaced it atomically.
                #[cfg(windows)]
                {
                    if path.exists() {
                        fs::remove_file(path)?;
                        return fs::rename(&tmp, path);
                    }
                }
                let _ = fs::remove_file(&tmp);
                Err(first_error)
            }
        }
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

fn deserialize_net_mode<'de, D>(deserializer: D) -> Result<NetMode, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    NetMode::parse_wire(&raw).ok_or_else(|| {
        <D::Error as serde::de::Error>::custom(format!("unknown network mode: {raw}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(_name: &str) -> tempfile::TempDir {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp");
        fs::create_dir_all(&dir).unwrap();
        tempfile::tempdir_in(dir).unwrap()
    }

    #[test]
    fn net_mode_wire_contract() {
        assert_eq!(NetMode::Concurrent.as_wire_str(), "concurrent");
        assert_eq!(NetMode::Dedicated.as_wire_str(), "dedicated");
        assert_eq!(NetMode::OnDemand.as_wire_str(), "ondemand");
        assert_eq!(NetMode::Off.as_wire_str(), "off");

        assert_eq!(NetMode::parse_wire("concurrent"), Some(NetMode::Concurrent));
        assert_eq!(NetMode::parse_wire("Dedicated"), Some(NetMode::Dedicated));
        assert_eq!(NetMode::parse_wire("OnDemand"), Some(NetMode::OnDemand));
        assert_eq!(NetMode::parse_wire("  OFF  "), Some(NetMode::Off));
        assert_eq!(NetMode::parse_wire("on-demand"), None);
        assert_eq!(NetMode::parse_wire(""), None);
        assert!(NetMode::Concurrent.is_always_on());
        assert!(NetMode::Dedicated.is_always_on());
        assert!(!NetMode::OnDemand.is_always_on());
        assert!(!NetMode::Off.is_always_on());

        assert_eq!(NetMode::default(), NetMode::Concurrent);
        assert_eq!(
            serde_json::to_string(&NetMode::Dedicated).unwrap(),
            "\"dedicated\""
        );
        assert_eq!(
            serde_json::from_str::<NetMode>("\"Dedicated\"").unwrap(),
            NetMode::Dedicated
        );
        assert_eq!(
            serde_json::to_string(&NetMode::OnDemand).unwrap(),
            "\"ondemand\""
        );
        assert_eq!(
            serde_json::from_str::<NetMode>("\"Concurrent\"").unwrap(),
            NetMode::Concurrent
        );
        assert_eq!(
            serde_json::from_str::<NetMode>("\"OFF\"").unwrap(),
            NetMode::Off
        );
    }

    #[test]
    fn newly_supported_board_requires_a_persisted_explicit_mode_choice() {
        for id in [
            r"PCI\VEN_14C3&DEV_7961&SUBSYS_46801A3B&REV_00\TEST",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA&REV_01\TEST",
        ] {
            let dir = test_dir("concurrent-opt-in");
            let path = dir.path().join("service.json");
            let mut cfg = ServiceConfig::load(&path);
            assert!(cfg.apply_card_mode_default(id), "{id}");
            assert_eq!(cfg.mode, NetMode::OnDemand, "{id}");
            assert!(cfg.concurrent_opt_in_cards.is_empty(), "{id}");
            fs::write(&path, r#"{"mode":"Concurrent","keepWindowsMac":false,"idleSeconds":47}"#).unwrap();
            cfg = ServiceConfig::load(&path);
            assert!(cfg.apply_card_mode_default(id), "{id}");
            assert_eq!(cfg.mode, NetMode::OnDemand, "{id}");
            assert!(!cfg.keep_windows_mac, "{id}");
            assert_eq!(cfg.idle_seconds, 47, "{id}");
            assert!(cfg.record_mode_choice(id, NetMode::Concurrent), "{id}");
            cfg.mode = NetMode::Concurrent;
            cfg.save(&path).unwrap();
            let mut enabled = ServiceConfig::load(&path);
            assert!(!enabled.apply_card_mode_default(id), "{id}");
            assert_eq!(enabled.mode, NetMode::Concurrent, "{id}");
            assert!(enabled.concurrent_allowed(&id.to_ascii_lowercase()), "{id}");
            assert!(enabled.record_mode_choice(id, NetMode::OnDemand), "{id}");
            enabled.mode = NetMode::OnDemand;
            enabled.save(&path).unwrap();
            let mut disabled = ServiceConfig::load(&path);
            assert_eq!(disabled.mode, NetMode::OnDemand, "{id}");
            assert!(disabled.concurrent_opt_in_cards.is_empty(), "{id}");
            // An inherited/default Concurrent preference still is not a later opt-in.
            disabled.mode = NetMode::Concurrent;
            assert!(disabled.apply_card_mode_default(id), "{id}");
            assert_eq!(disabled.mode, NetMode::OnDemand, "{id}");
        }
    }

    #[test]
    fn concurrent_opt_in_policy_leaves_other_boards_and_modes_unchanged() {
        for id in [r"PCI\VEN_8086&DEV_2723", r"PCI\VEN_14C3&DEV_7922",
            r"PCI\VEN_14C3&DEV_7961&SUBSYS_46801A3B&REV_01",
            r"PCI\VEN_14C3&DEV_7961&SUBSYS_46821A3B&REV_00",
            r"PCI\VEN_14C3&DEV_0608&SUBSYS_46801A3B&REV_00",
            r"PCI\VEN_14C3&DEV_7961&SUBSYS_46801A3B&REV_000", r"PCI\VEN_14C3&DEV_7961",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC&REV_01",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0E717AA&REV_01",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA0&REV_01",
            r"PCI\VEN_17CB&DEV_1107"] {
            let mut cfg = ServiceConfig::default();
            assert!(!cfg.apply_card_mode_default(id), "{id}");
            assert!(!cfg.record_mode_choice(id, NetMode::Concurrent), "{id}");
            assert_eq!(cfg.mode, NetMode::Concurrent, "{id}");
            assert!(cfg.concurrent_opt_in_cards.is_empty(), "{id}");
        }
        for id in [
            r"PCI\VEN_14C3&DEV_7961&SUBSYS_46801A3B&REV_00",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA",
        ] {
            for mode in [NetMode::OnDemand, NetMode::Dedicated, NetMode::Off] {
                let mut cfg = ServiceConfig { mode, ..Default::default() };
                assert!(!cfg.apply_card_mode_default(id), "{id} {mode:?}");
                assert_eq!(cfg.mode, mode, "{id} {mode:?}");
            }
        }
    }

    #[test]
    fn defaults_match_contract() {
        let cfg = ServiceConfig::default();
        assert_eq!(cfg.mode, NetMode::Concurrent);
        assert!(!cfg.paused_after_quit);
        assert_eq!(cfg.start_channel, 6);
        assert_eq!(cfg.country, "");
        assert_eq!(cfg.peer_channel, 0);
        assert_eq!(cfg.pin_channel, 0);
        assert!(!cfg.peer_visits_149);
        assert!(!cfg.fast_unlock);
        assert!(!cfg.coex_plan);
        assert!(!cfg.high_throughput);
        assert!(cfg.stable_awdl_address);
        assert!(!cfg.data_plane_accel);
        assert!(!cfg.station_wifi6);
        assert!(cfg.keep_windows_mac);
        assert_eq!(cfg.windows_mac, "");
        assert_eq!(cfg.hardware_mac, "");
        assert_eq!(cfg.station_tap_id, None);
        assert_eq!(cfg.manual_card, "");
        assert_eq!(cfg.manual_model, "");
        assert!(!cfg.quick_release_ondemand);
        assert_eq!(cfg.idle_seconds, 90);
        assert!(!cfg.card_off_bus);
        assert!(!cfg.allow_unsigned_local_radio_plugins);
        assert!(cfg.unsupported_networks.is_empty());
    }

    #[test]
    fn missing_malformed_and_partial_files_use_defaults() {
        let dir = test_dir("load");
        let path = dir.path().join("service.json");

        assert_eq!(ServiceConfig::load(&path).start_channel, 6);

        fs::write(&path, "{not json").unwrap();
        assert_eq!(ServiceConfig::load(&path).start_channel, 6);

        fs::write(&path, "{}").unwrap();
        let empty = ServiceConfig::load(&path);
        assert_eq!(empty.mode, NetMode::Concurrent);
        assert_eq!(empty.start_channel, 6);
        assert_eq!(empty.idle_seconds, 90);
        assert!(empty.stable_awdl_address);

        fs::write(
            &path,
            r#"{
                "mode": "ONDEMAND",
                "startChannel": 44,
                "stableAwdlAddress": false,
                "idleSeconds": 15,
                "unsupportedNetworks": {
                    "Home": { "reason": "tkip-group", "seenUtc": "2026-01-02T03:04:05Z" }
                }
            }"#,
        )
        .unwrap();
        let cfg = ServiceConfig::load(&path);
        assert_eq!(cfg.mode, NetMode::OnDemand);
        assert_eq!(cfg.start_channel, 44);
        assert!(!cfg.stable_awdl_address);
        assert_eq!(cfg.idle_seconds, 15);
        assert!(cfg.keep_windows_mac);
        assert_eq!(
            cfg.unsupported_networks.get("Home"),
            Some(&UnsupportedNetwork {
                reason: "tkip-group".into(),
                seen_utc: "2026-01-02T03:04:05Z".into(),
            })
        );
    }

    #[test]
    fn reads_windows_service_settings() {
        let dir = test_dir("windows");
        let p = dir.path().join("service.json");
        fs::write(&p,r#"{"Mode":"OnDemand","QuickReleaseOnDemand":true,"VendorInf":"vendor.inf","UnsupportedNetworks":{"Campus":{"Reason":"enterprise","SeenUtc":"2026-01-01T00:00:00Z"}}}"#).unwrap();
        let c = ServiceConfig::load(&p);
        assert_eq!(c.mode, NetMode::OnDemand);
        assert_eq!(c.vendor_inf, "vendor.inf");
        assert!(c.quick_release_ondemand);
        assert_eq!(c.unsupported_networks["Campus"].reason, "enterprise");
    }
    #[test]
    fn save_is_camel_case_atomic_and_round_trips() {
        let dir = test_dir("save");
        let path = dir.path().join("service.json");

        let mut cfg = ServiceConfig {
            mode: NetMode::OnDemand,
            country: "JP".into(),
            start_channel: 44,
            peer_visits_149: true,
            ..ServiceConfig::default()
        };
        cfg.stable_awdl_address = false;
        cfg.keep_windows_mac = false;
        cfg.idle_seconds = 120;
        cfg.station_tap_id =
            Some(uuid::Uuid::parse_str("12345678-1234-1234-1234-1234567890ab").unwrap());
        cfg.unsupported_networks.insert(
            "Home".into(),
            UnsupportedNetwork {
                reason: "no-ccmp".into(),
                seen_utc: "2026-02-03T04:05:06Z".into(),
            },
        );

        cfg.save(&path).unwrap();
        assert!(!tmp_path(&path).exists());
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"mode\": \"ondemand\""));
        assert!(raw.contains("\"stableAwdlAddress\": false"));
        assert!(raw.contains("\"keepWindowsMac\": false"));
        assert!(raw.contains("\"startChannel\": 44"));
        assert!(raw.contains("\"stationTapId\""));
        assert!(raw.contains("\"unsupportedNetworks\""));

        let loaded = ServiceConfig::load(&path);
        assert_eq!(loaded.mode, NetMode::OnDemand);
        assert_eq!(loaded.country, "JP");
        assert_eq!(loaded.start_channel, 44);
        assert!(loaded.peer_visits_149);
        assert!(!loaded.stable_awdl_address);
        assert!(!loaded.keep_windows_mac);
        assert_eq!(loaded.idle_seconds, 120);
        assert_eq!(loaded.station_tap_id, cfg.station_tap_id);
        assert_eq!(
            loaded.unsupported_networks.get("Home").unwrap().reason,
            "no-ccmp"
        );

        // Saving over an existing file must replace it cleanly.
        cfg.country = "TW".into();
        cfg.idle_seconds = 15;
        cfg.save(&path).unwrap();
        assert!(!tmp_path(&path).exists());
        let replaced = ServiceConfig::load(&path);
        assert_eq!(replaced.country, "TW");
        assert_eq!(replaced.idle_seconds, 15);
    }
}
