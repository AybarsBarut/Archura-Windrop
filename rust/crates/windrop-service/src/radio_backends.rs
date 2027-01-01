// SPDX-License-Identifier: GPL-2.0-only
//! Radio vendor backends, per-chip runtime traits, experimental option support,
//! and daemon launch-argument planning matching `app/service/Radio/{RadioBackends,IntelBackend,MediaTekBackend,RealtekBackend}.cs`.

use crate::card_catalog::{is_ax201_sof_hr, is_ax211_sc, is_be200, is_be201, is_be211, AdapterProfile, ChipKind};
use serde::{Deserialize, Serialize};
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};
use std::path::Path;

/// Who makes the card; one built-in backend each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RadioVendor {
    Intel,
    MediaTek,
    Realtek,
    Qualcomm,
    Aic,
}

impl RadioVendor {
    /// PCI vendor ID ("8086", "14C3", "10EC", "17CB"; empty for USB-only vendors).
    pub const fn vendor_id(self) -> &'static str {
        match self {
            RadioVendor::Intel => "8086",
            RadioVendor::MediaTek => "14C3",
            RadioVendor::Realtek => "10EC",
            RadioVendor::Qualcomm => "17CB",
            RadioVendor::Aic => "",
        }
    }

    /// PCI vendor IDs of adapters shipping this vendor's chips (e.g. ITTIM "0B48" for MT7922).
    pub const fn pci_vendor_ids(self) -> &'static [&'static str] {
        match self {
            RadioVendor::Intel => &["8086"],
            RadioVendor::MediaTek => &["14C3", "0B48"],
            RadioVendor::Realtek => &["10EC"],
            RadioVendor::Qualcomm => &["17CB"],
            RadioVendor::Aic => &[],
        }
    }

    /// USB vendor IDs of adapters shipping this vendor's chips (e.g. TP-Link "2357").
    pub const fn usb_vendor_ids(self) -> &'static [&'static str] {
        match self {
            RadioVendor::Realtek => &["2357", "0BDA", "0DB0"],
            RadioVendor::Aic => &["A69C"],
            RadioVendor::Intel | RadioVendor::MediaTek | RadioVendor::Qualcomm => &[],
        }
    }
}

/// Maps a built-in `ChipKind` to its `RadioVendor`, or `None` for external plugins.
pub const fn vendor_of(chip: ChipKind) -> Option<RadioVendor> {
    match chip {
        ChipKind::Iwx | ChipKind::Iwm => Some(RadioVendor::Intel),
        ChipKind::Rtl8852 | ChipKind::Rtl8821 | ChipKind::Rtl8852Usb | ChipKind::Rtl8821Usb
        | ChipKind::Rtl8851Usb | ChipKind::Rtw89 => {
            Some(RadioVendor::Realtek)
        }
        ChipKind::Mt7902 | ChipKind::Mt7925 | ChipKind::Mt792x | ChipKind::Mt7927 => {
            Some(RadioVendor::MediaTek)
        }
        ChipKind::QcaWcn7850 => Some(RadioVendor::Qualcomm),
        ChipKind::Aic8800Dc => Some(RadioVendor::Aic),
        ChipKind::Plugin => None,
    }
}

/// How the service stops a chip's radio so the card is safe to hand back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum RadioStop {
    /// `"quit"` on stdin, wait 6 s; a non-zero exit marks the stop unclean.
    QuitCheckExit,
    /// `"quit"` on stdin, wait 6 s (orderly WFDMA/firmware power-down).
    Quit,
    /// Exits by itself once `awdld` drops the pipe: wait 3 s, then the exit code counts.
    ExitsOnPipeClose,
    /// Terminated.
    #[default]
    Kill,
}

/// Experimental Settings options that depend on what the card's radio can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct RadioOptions(u32);

impl RadioOptions {
    pub const NONE: Self = Self(0);
    /// `radio --fast-unlock`
    pub const FAST_UNLOCK: Self = Self(1);
    /// `radio --coex-plan`
    pub const COEX_PLAN: Self = Self(2);
    /// `radio --he80` and `awdld -H -M 1500`
    pub const HIGH_THROUGHPUT: Self = Self(4);
    /// `sta.conf ba=1` (Intel only) and `tap_writers=1` (every station)
    pub const DATA_PLANE_ACCEL: Self = Self(8);
    /// `sta.conf he=1` (Intel station only)
    pub const STATION_WIFI6: Self = Self(16);

    pub const fn bits(self) -> u32 {
        self.0
    }

    pub const fn from_bits_truncate(bits: u32) -> Self {
        Self(bits & 0x1F)
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns the camelCase wire names used in `supportedOptions` state snapshots.
    pub fn to_wire_names(self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.contains(Self::FAST_UNLOCK) {
            out.push("fastUnlock");
        }
        if self.contains(Self::COEX_PLAN) {
            out.push("coexPlan");
        }
        if self.contains(Self::HIGH_THROUGHPUT) {
            out.push("highThroughput");
        }
        if self.contains(Self::DATA_PLANE_ACCEL) {
            out.push("dataPlaneAccel");
        }
        if self.contains(Self::STATION_WIFI6) {
            out.push("stationWifi6");
        }
        out
    }
}

impl BitOr for RadioOptions {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for RadioOptions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for RadioOptions {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

impl BitAndAssign for RadioOptions {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

impl Not for RadioOptions {
    type Output = Self;
    fn not(self) -> Self::Output {
        Self(!self.0 & 0x1F)
    }
}

/// Per-chip behaviour the Supervisor follows instead of branching on card kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChipTraits {
    pub stop: RadioStop,
    /// `"firmware/DMA error:"` in the first 30 s is an early firmware fault (Intel #50, #53).
    pub early_firmware_fault: bool,
    /// Full scan takes the radio off AWDL for ~10 s (MT792x #54, #56).
    pub slow_scan: bool,
    /// Radio takes `"panel-open"` / `"panel-closed"` on stdin.
    pub panel_hints: bool,
    /// A failed start puts the vendor driver back at once (MT7925 / MT7927).
    pub restore_driver_on_failed_start: bool,
    /// Silent passive 5 GHz channels may fall back to another channel (defaults to `true`).
    pub passive_channel_fallback: bool,
    /// Radio prints the card's validated factory MAC (MT7925 / MT7927 NIC_CAPA).
    pub reports_firmware_mac: bool,
    /// Station and AWDL can switch modes in the running radio without a restart (MT7925).
    pub live_station_mode_switch: bool,
    /// A running Wi-Fi scan is let finish before the radio stops (MT7921/MT7922, #54).
    pub finish_scan_before_stop: bool,
    /// Stop the radio while the device is still powered before system sleep.
    pub quiesce_before_suspend: bool,
    /// Radio receives one spatial stream, so `awdld` must not announce two (MT7902, #354).
    pub single_stream: bool,
    /// The chip cannot decode LDPC, so `awdld` must not announce it (RTL8821C, #694).
    pub no_rx_ldpc: bool,
    /// Do not let `awdld` rotate the local radio MAC after unanswered unicast
    /// probes. RTL8851BU is on-demand-only, and its radio daemon keeps the
    /// previously advertised MAC until explicitly restarted.
    pub disable_awdl_black_hole_rotation: bool,
    /// The radio sits on one channel, so Wi-Fi beside AirDrop only works while the
    /// access point is on an AirDrop channel, and that channel is the one to start on.
    pub station_on_awdl_channel: bool,
}

impl Default for ChipTraits {
    fn default() -> Self {
        Self {
            stop: RadioStop::Kill,
            early_firmware_fault: false,
            slow_scan: false,
            panel_hints: false,
            restore_driver_on_failed_start: false,
            passive_channel_fallback: true,
            reports_firmware_mac: false,
            live_station_mode_switch: false,
            finish_scan_before_stop: false,
            quiesce_before_suspend: false,
            single_stream: false,
            no_rx_ldpc: false,
            disable_awdl_black_hole_rotation: false,
            station_on_awdl_channel: false,
        }
    }
}

/// Input parameters describing a radio daemon start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioStart {
    pub profile: AdapterProfile,
    pub channel: i32,
    pub country: String,
    pub sta_conf: Option<String>,
    pub aggregate: bool,
    pub fast_unlock: bool,
    pub coex_plan: bool,
    pub bt_coex_balanced: bool,
    pub high_throughput: bool,
    pub ax201_sof_narrow_149: bool,
    /// Channel width in MHz (20 on 2.4 GHz, 80 on 5 GHz). If 0, derived from `channel`.
    pub width: i32,
    /// Set by chip adaptation when the start was narrowed so `awdld` must not advertise HE80.
    pub awdl_he80_off: bool,
    /// Specific PnP device instance ID to bind end-to-end when launching the radio daemon.
    pub instance_id: Option<String>,
}

impl RadioStart {
    /// Creates a `RadioStart` with default width (`20` on `<= 14`, `80` on 5 GHz) and flags off.
    pub fn new(profile: AdapterProfile, channel: i32) -> Self {
        Self {
            profile,
            channel,
            country: String::new(),
            sta_conf: None,
            aggregate: false,
            fast_unlock: false,
            coex_plan: false,
            bt_coex_balanced: false,
            high_throughput: false,
            ax201_sof_narrow_149: false,
            width: if channel <= 14 { 20 } else { 80 },
            awdl_he80_off: false,
            instance_id: None,
        }
    }

    /// Returns explicit width when positive, otherwise derives `20` (2.4 GHz) or `80` (5 GHz).
    pub fn effective_width(&self) -> i32 {
        if self.width > 0 {
            self.width
        } else if self.channel <= 14 {
            20
        } else {
            80
        }
    }

    /// A country code the firmware can use: two ASCII letters, not `"ZZ"` (unknown) or `"00"` (world).
    pub fn firmware_country(&self) -> Option<&str> {
        firmware_country_str(&self.country)
    }
}

fn firmware_country_str(country: &str) -> Option<&str> {
    if country.len() == 2
        && country.is_ascii()
        && !country.eq_ignore_ascii_case("ZZ")
        && country != "00"
    {
        Some(country)
    } else {
        None
    }
}

/// Planned radio daemon executable and command-line arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RadioLaunch {
    pub exe_name: String,
    pub args: Vec<String>,
    pub awdl_he80_override: Option<bool>,
    pub exe_path: Option<String>,
}

/// Per-chip runtime traits for a `ChipKind`.
pub fn chip_traits(chip: ChipKind) -> ChipTraits {
    match chip {
        ChipKind::Iwx => ChipTraits {
            stop: RadioStop::QuitCheckExit,
            early_firmware_fault: true,
            ..Default::default()
        },
        ChipKind::Iwm => ChipTraits {
            stop: RadioStop::QuitCheckExit,
            ..Default::default()
        },
        ChipKind::Rtl8852 | ChipKind::Rtl8852Usb => ChipTraits {
            stop: RadioStop::ExitsOnPipeClose,
            ..Default::default()
        },
        ChipKind::Rtl8821 | ChipKind::Rtl8821Usb => ChipTraits {
            stop: RadioStop::ExitsOnPipeClose,
            single_stream: true,
            no_rx_ldpc: true,
            ..Default::default()
        },
        ChipKind::Rtl8851Usb => ChipTraits {
            stop: RadioStop::ExitsOnPipeClose,
            single_stream: true,
            disable_awdl_black_hole_rotation: true,
            ..Default::default()
        },
        ChipKind::Rtw89 => ChipTraits {
            stop: RadioStop::QuitCheckExit,
            ..Default::default()
        },
        ChipKind::Mt7902 => ChipTraits {
            stop: RadioStop::Quit,
            slow_scan: true,
            single_stream: true,
            ..Default::default()
        },
        ChipKind::Mt7925 => ChipTraits {
            stop: RadioStop::Quit,
            slow_scan: true,
            panel_hints: true,
            restore_driver_on_failed_start: true,
            passive_channel_fallback: false,
            reports_firmware_mac: true,
            live_station_mode_switch: true,
            ..Default::default()
        },
        ChipKind::Mt792x => ChipTraits {
            stop: RadioStop::QuitCheckExit,
            slow_scan: true,
            finish_scan_before_stop: true,
            quiesce_before_suspend: true,
            ..Default::default()
        },
        ChipKind::Mt7927 => ChipTraits {
            stop: RadioStop::Quit,
            slow_scan: true,
            panel_hints: true,
            restore_driver_on_failed_start: true,
            passive_channel_fallback: false,
            reports_firmware_mac: true,
            ..Default::default()
        },
        ChipKind::QcaWcn7850 => ChipTraits {
            stop: RadioStop::QuitCheckExit,
            restore_driver_on_failed_start: true,
            passive_channel_fallback: false,
            ..Default::default()
        },
        ChipKind::Aic8800Dc => ChipTraits {
            stop: RadioStop::ExitsOnPipeClose,
            single_stream: true,
            ..Default::default()
        },
        ChipKind::Plugin => ChipTraits::default(),
    }
}

/// Daemon filename under `radio\` for a built-in `ChipKind` (empty for `ChipKind::Plugin`).
pub const fn chip_exe_name(chip: ChipKind) -> &'static str {
    match chip {
        ChipKind::Iwx => "windrop-radio.exe",
        ChipKind::Iwm => "windrop-radio-iwm.exe",
        ChipKind::Rtl8852 | ChipKind::Rtl8821 | ChipKind::Rtl8852Usb | ChipKind::Rtl8821Usb
        | ChipKind::Rtl8851Usb => {
            "windrop-radio-rtl.exe"
        }
        ChipKind::Rtw89 => "windrop-radio-rtw89.exe",
        ChipKind::Mt7902 | ChipKind::Mt7925 | ChipKind::Mt7927 => "windrop-radio-mt.exe",
        ChipKind::Mt792x => "windrop-radio-mtk.exe",
        ChipKind::QcaWcn7850 => "windrop-radio-qca.exe",
        ChipKind::Aic8800Dc => "windrop-radio-aic.exe",
        ChipKind::Plugin => "",
    }
}

const UNII3_REGIONS: &[&str] = &[
    "TW", "CN", "HK", "MO", "US", "CA", "MX", "BR", "AR", "CL", "CO", "PE", "KR", "SG", "MY", "TH",
    "VN", "PH", "ID", "IN", "AU", "NZ",
];

#[cfg(windows)]
fn system_two_letter_region() -> Option<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultGeoName;
    // "Country or region" in Windows Settings, as .NET's RegionInfo.CurrentRegion
    // reads it. The regional format next to it can name another country.
    let mut buf = [0u16; 16];
    let len = unsafe { GetUserDefaultGeoName(buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 1 {
        return None;
    }
    let code = String::from_utf16_lossy(&buf[..(len as usize - 1)]);
    (code.len() == 2 && code.is_ascii()).then_some(code)
}

#[cfg(not(windows))]
fn system_two_letter_region() -> Option<String> {
    let locale = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LANG"))
        .ok()?;
    let base = locale.split('.').next().unwrap_or("");
    let cc = base.split('_').nth(1)?;
    (cc.len() == 2 && cc.is_ascii()).then(|| cc.to_ascii_uppercase())
}

#[cfg(windows)]
use crate::wlan_user_data::signed_in_region;
#[cfg(not(windows))]
fn signed_in_region() -> Option<String> {
    None
}

/// The country in the settings, else the signed-in user's region, else the
/// service's own: nobody may be signed in yet when the PC starts.
fn choose_region(
    country: Option<&str>,
    user: impl FnOnce() -> Option<String>,
    own: impl FnOnce() -> Option<String>,
) -> String {
    country
        .and_then(firmware_country_str)
        .map(str::to_owned)
        .or_else(user)
        .or_else(own)
        .unwrap_or_default()
}

/// Regional preference only. An unknown country cannot disqualify a saved
/// channel, and the radio still decides whether it may transmit.
pub(crate) fn known_5ghz_social_channel(country: &str) -> Option<i32> {
    let cc = firmware_country_str(country).filter(|cc| cc.bytes().all(|b| b.is_ascii_alphabetic()))?;
    Some(if UNII3_REGIONS.iter().any(|r| r.eq_ignore_ascii_case(cc)) {
        149
    } else {
        44
    })
}

pub(crate) fn default_5ghz_social_channel(country: Option<&str>) -> i32 {
    let cc = choose_region(country, signed_in_region, system_two_letter_region);
    known_5ghz_social_channel(&cc).unwrap_or(44)
}

/// The channel `chip` actually starts on when `channel` is requested.
///
/// MT7925 and MT7927 only run on 5 GHz social channels (44 or 149): non-social
/// channels map to 149 in UNII-3 regions and 44 elsewhere.
pub fn chip_channel_for(chip: ChipKind, channel: i32, country: Option<&str>) -> i32 {
    match chip {
        ChipKind::Mt7925 | ChipKind::Mt7927 | ChipKind::QcaWcn7850 => {
            if channel == 44 || channel == 149 {
                channel
            } else {
                default_5ghz_social_channel(country)
            }
        }
        ChipKind::Aic8800Dc => 6,
        _ => channel,
    }
}

/// The experimental Settings options a card's radio (or `awdld` beside it) acts on.
pub fn supported_options(profile: &AdapterProfile) -> RadioOptions {
    let caps = &profile.capabilities;
    match profile.chip {
        ChipKind::Iwx => {
            let mut opts = RadioOptions::NONE;
            if caps.supports_concurrent_wifi {
                opts |= RadioOptions::FAST_UNLOCK
                    | RadioOptions::COEX_PLAN
                    | RadioOptions::DATA_PLANE_ACCEL
                    | RadioOptions::STATION_WIFI6;
            }
            // Panther Lake Sc/GF AX211 (8086:E440 / 00948086) receives 0 unicast RX data
            // when HE80 / 8 KiB DMA buffers are enabled (#831), so keep HIGH_THROUGHPUT off
            // alongside the other Bz/Sc MLD cards.
            if caps.supports_aggregate
                && !is_be211(profile)
                && !is_ax211_sc(profile)
                && !is_be200(profile)
                && !is_be201(profile)
            {
                opts |= RadioOptions::HIGH_THROUGHPUT;
            }
            opts
        }
        ChipKind::Mt7902 | ChipKind::Mt7925 | ChipKind::Mt7927 | ChipKind::Mt792x => {
            let mut opts = RadioOptions::HIGH_THROUGHPUT;
            if caps.supports_concurrent_wifi {
                opts |= RadioOptions::DATA_PLANE_ACCEL;
            }
            opts
        }
        ChipKind::Rtl8852 | ChipKind::Rtl8852Usb | ChipKind::Rtw89 => {
            RadioOptions::HIGH_THROUGHPUT
        }
        ChipKind::Rtl8821 | ChipKind::Iwm | ChipKind::Aic8800Dc => RadioOptions::NONE,
        ChipKind::Rtl8821Usb | ChipKind::Rtl8851Usb => RadioOptions::HIGH_THROUGHPUT,
        // WCN7850 runs 2SS VHT80 A-MPDU natively without AWDL HE80 (-H); concurrent Wi-Fi
        // stations also support DataPlaneAccel (FIFO TAP writer thread) and StationWifi6 (HE80).
        ChipKind::QcaWcn7850 => {
            if caps.supports_concurrent_wifi {
                RadioOptions::DATA_PLANE_ACCEL | RadioOptions::STATION_WIFI6
            } else {
                RadioOptions::NONE
            }
        }
        ChipKind::Plugin => {
            let mut opts = RadioOptions::NONE;
            if caps.supports_concurrent_wifi {
                opts |= RadioOptions::DATA_PLANE_ACCEL;
            }
            if caps.supports_aggregate {
                opts |= RadioOptions::HIGH_THROUGHPUT;
            }
            opts
        }
    }
}

fn adapt_start(start: &RadioStart) -> RadioStart {
    let mut s = start.clone();
    s.width = start.effective_width();
    match s.profile.chip {
        ChipKind::Aic8800Dc => {
            s.channel = 6;
            s.width = 20;
        }
        ChipKind::Iwx
            // AX201 SoF/HR2 (docs/AX201-SOF.md): 5 GHz at 20 MHz, without HE80. Sending
            // stalls at 80 MHz on 44 as well as on 149 (#478).
            if s.ax201_sof_narrow_149 && is_ax201_sof_hr(&s.profile) && s.channel > 14 => {
                s.width = 20;
                s.high_throughput = false;
                s.awdl_he80_off = true;
            }
        ChipKind::Mt7925 | ChipKind::Mt7927 | ChipKind::QcaWcn7850 => {
            s.channel = chip_channel_for(s.profile.chip, s.channel, Some(&s.country));
            s.width = 80;
        }
        // RTL8821CU/RTL8821CE (Jaguar2 C8821C, 1T1R): 40 MHz on 5 GHz (HT MCS7/40,
        // measured about twice the 20 MHz rate on USB); 2.4 GHz stays 20 MHz.
        ChipKind::Rtl8821Usb | ChipKind::Rtl8821 => {
            s.width = if s.channel > 14 { 40 } else { 20 };
        }
        _ => {}
    }
    s
}

/// Supported 5 GHz AWDL launch widths, not the infrastructure Wi-Fi link width.
/// An empty list means the backend owns the setting (no manual selector).
pub fn channel_widths(profile: &AdapterProfile, narrow_sof: bool) -> &'static [i32] {
    match profile.chip {
        ChipKind::Aic8800Dc | ChipKind::Plugin => &[],
        ChipKind::Iwx if narrow_sof && is_ax201_sof_hr(profile) => &[],
        ChipKind::Rtl8821 | ChipKind::Rtl8821Usb => &[20, 40],
        ChipKind::Rtl8851Usb => &[20, 40, 80],
        ChipKind::QcaWcn7850 => &[20, 80],
        ChipKind::Iwx | ChipKind::Iwm | ChipKind::Mt7902 | ChipKind::Mt792x | ChipKind::Mt7925
        | ChipKind::Mt7927 | ChipKind::Rtl8852 | ChipKind::Rtl8852Usb | ChipKind::Rtw89 => &[20, 40, 80],
    }
}

/// Plans the radio daemon executable, command-line arguments, and awdld HE80 override.
pub fn build_radio_launch(start: &RadioStart) -> RadioLaunch {
    build_radio_launch_with_width(start, 0)
}

pub fn build_radio_launch_with_width(start: &RadioStart, width: i32) -> RadioLaunch {
    let mut adapted = adapt_start(start);
    // Keep the old launch byte-for-byte for automatic, 2.4 GHz and stale settings.
    if adapted.channel > 14 && adapted.channel != 165
        && channel_widths(&adapted.profile, adapted.ax201_sof_narrow_149).contains(&width)
    {
        adapted.width = width;
        if width < 80 {
            adapted.high_throughput = false;
            adapted.awdl_he80_off = true;
        }
    }
    let supported = supported_options(&adapted.profile);
    let chip = adapted.profile.chip;
    let mut args = vec![
        adapted.channel.to_string(),
        "--width".to_string(),
        adapted.width.to_string(),
    ];
    let mut exe_name = chip_exe_name(chip).to_string();
    let mut exe_path: Option<String> = None;
    let mut awdl_he80_follows_radio = false;

    match chip {
        ChipKind::Iwx => {
            if !adapted.country.is_empty() {
                args.push("--country".to_string());
                args.push(adapted.country.clone());
            }
            if let Some(sta) = &adapted.sta_conf {
                args.push("--sta-config".to_string());
                args.push(sta.clone());
            }
            let caps = &adapted.profile.capabilities;
            if caps.supports_fast_send {
                args.push("--tx-window".to_string());
                args.push("64".to_string());
            }
            if adapted.aggregate && caps.supports_aggregate {
                args.push("--aggregate".to_string());
            }
            if adapted.fast_unlock && supported.contains(RadioOptions::FAST_UNLOCK) {
                args.push("--fast-unlock".to_string());
            }
            if adapted.coex_plan && supported.contains(RadioOptions::COEX_PLAN) {
                args.push("--coex-plan".to_string());
            }
            if adapted.bt_coex_balanced {
                args.push("--bt-coex".to_string());
                args.push("1".to_string());
            }
            // On BE201 the radio needs --he80 for RX A-MSDU even at VHT rates.
            // Keep awdld HE disabled even if another card saved high_throughput.
            let be201 = is_be201(&adapted.profile);
            let he80 = if be201 {
                adapted.width == 80
            } else {
                adapted.high_throughput && supported.contains(RadioOptions::HIGH_THROUGHPUT)
            };
            if he80 {
                args.push("--he80".to_string());
            }
            if be201 || adapted.profile.device_id.eq_ignore_ascii_case("272B") || is_be211(&adapted.profile) {
                args.push("--bz-block-ack".to_string());
            }
            if let Some(family) = adapted
                .profile
                .radio_family
                .as_deref()
                .filter(|f| !f.is_empty())
            {
                args.push("--family".to_string());
                args.push(family.to_string());
            }
        }
        ChipKind::Iwm => {
            if let Some(c) = adapted.firmware_country() {
                args.push("--country".to_string());
                args.push(c.to_string());
            }
            if let Some(sta) = &adapted.sta_conf {
                args.push("--sta-config".to_string());
                args.push(sta.clone());
            }
        }
        ChipKind::Mt7902 | ChipKind::Mt7925 | ChipKind::Mt7927 | ChipKind::Mt792x => {
            if chip == ChipKind::Mt7925 {
                args.push("--mt7925".to_string());
                awdl_he80_follows_radio = true;
            } else if chip == ChipKind::Mt7927 {
                args.push("--mt7927".to_string());
                awdl_he80_follows_radio = true;
            }
            if let Some(c) = adapted.firmware_country() {
                args.push("--country".to_string());
                args.push(c.to_string());
            }
            if let Some(sta) = &adapted.sta_conf {
                args.push("--sta-config".to_string());
                args.push(sta.clone());
            }
            if adapted.high_throughput && chip != ChipKind::Mt7902 {
                args.push("--he80".to_string());
            }
        }
        ChipKind::Rtl8852 | ChipKind::Rtl8821 => {}
        ChipKind::Aic8800Dc => {
            if let Some(inst) = adapted.instance_id.as_deref().filter(|s| !s.is_empty()) {
                args.push("--instance".to_string());
                args.push(inst.to_string());
            }
        }
        ChipKind::Rtl8852Usb | ChipKind::Rtl8821Usb | ChipKind::Rtl8851Usb => {
            args.push("--usb".to_string());
            args.push(
                format!("{}:{}", adapted.profile.vendor_id, adapted.profile.device_id)
                    .to_ascii_lowercase(),
            );
            // RTL8821CU: the default 7 hardware retries are exhausted inside the
            // iPhone's 100-600 ms AWDL pauses; a lost TCP ACK then stops an upload
            // until the 120 s read timeout. Use the descriptor maximum for every
            // rate and width, not only for the VHT high-throughput path.
            if matches!(chip, ChipKind::Rtl8821Usb | ChipKind::Rtl8851Usb) {
                args.push("--retries".to_string());
                args.push("62".to_string());
            }
            // The USB radio's "auto" rate is HT MCS7/20; a 40 MHz start names the rate
            // itself. RTL8821CU high-throughput is 1SS VHT MCS9 at that same 40 MHz.
            if chip == ChipKind::Rtl8821Usb && adapted.channel > 14 && adapted.width == 40 {
                args.push("--data-rate".to_string());
                args.push(
                    if adapted.high_throughput {
                        "VHT1SS_MCS9/40/SGI"
                    } else {
                        "MCS7/40"
                    }
                    .to_string(),
                );
            }
        }
        ChipKind::Rtw89 => {
            if let Some(c) = adapted.firmware_country() {
                args.push("--country".to_string());
                args.push(c.to_string());
            }
        }
        ChipKind::QcaWcn7850 => {
            if let Some(c) = adapted.firmware_country() {
                args.push("--country".to_string());
                args.push(c.to_string());
            }
            if adapted.profile.capabilities.supports_concurrent_wifi {
                if let Some(sta) = &adapted.sta_conf {
                    args.push("--sta-config".to_string());
                    args.push(sta.clone());
                }
            }
            if let Some(inst) = adapted.instance_id.as_deref().filter(|s| !s.is_empty()) {
                args.push("--instance".to_string());
                args.push(inst.to_string());
            }
        }
        ChipKind::Plugin => {
            if let Some(meta) = &adapted.profile.plugin_launch {
                exe_name = Path::new(&meta.exe)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&meta.exe)
                    .to_string();
                exe_path = meta.exe_path.clone();
                args.extend(meta.args.iter().cloned());
                if let Some(c) = adapted.firmware_country() {
                    args.push("--country".to_string());
                    args.push(c.to_string());
                }
                if let Some(sta) = &adapted.sta_conf {
                    if adapted.profile.capabilities.supports_concurrent_wifi {
                        args.push("--sta-config".to_string());
                        args.push(sta.clone());
                    }
                }
                if adapted.high_throughput && supported.contains(RadioOptions::HIGH_THROUGHPUT) {
                    args.push("--he80".to_string());
                }
                if meta.structured_events {
                    args.push("--json-events".to_string());
                }
            }
        }
    }

    // awdld advertises HE80 only where the radio takes --he80 too.
    let awdl_he80_override =
        if adapted.awdl_he80_off ||
            chip == ChipKind::Rtl8821Usb ||
            !supported.contains(RadioOptions::HIGH_THROUGHPUT) {
            Some(false)
        } else if awdl_he80_follows_radio {
            Some(args.iter().any(|a| a == "--he80"))
        } else {
            None
        };

    RadioLaunch {
        exe_name,
        args,
        awdl_he80_override,
        exe_path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_catalog::{
        ax201_sof_hr_7a70_profile, ax201_sof_hr_profile, ax211_bz_profile, builtin_profiles,
        manual_profile, match_active, profiles_from_radio_plugin, RadioBusKind,
    };
    use windrop_contracts::radio_manifest::RadioPluginManifest;

    #[test]
    fn manual_width_respects_backend_and_band() {
        for p in builtin_profiles() {
            let mut start = RadioStart::new(p.clone(), 44);
            start.high_throughput = true;
            let auto = build_radio_launch(&start);
            assert_eq!(auto.args, build_radio_launch_with_width(&start, 0).args);
            assert_eq!(auto.args, build_radio_launch_with_width(&start, 160).args);
            for &width in channel_widths(&p, false) {
                let launch = build_radio_launch_with_width(&start, width);
                assert_eq!(launch.args[2], width.to_string());
                if width < 80 {
                    assert!(!launch.args.iter().any(|v| v == "--he80"));
                    assert_eq!(launch.awdl_he80_override, Some(false));
                }
                if width == 20 {
                    assert!(!launch.args.iter().any(|v| v == "MCS7/40"));
                }
            }
            if matches!(p.chip, ChipKind::Rtl8821 | ChipKind::Rtl8821Usb) {
                assert_eq!(channel_widths(&p, false), &[20, 40]);
                assert_eq!(auto.args[2], "40");
                assert_eq!(build_radio_launch_with_width(&start, 80).args, auto.args);
            }
            start.channel = 6;
            start.width = 20;
            let launch = build_radio_launch_with_width(&start, 40);
            if launch.args[0] == "6" { assert_eq!(launch.args[2], "20"); }
        }
        let mut sof = RadioStart::new(ax201_sof_hr_profile(), 44);
        sof.ax201_sof_narrow_149 = true;
        assert!(channel_widths(&sof.profile, true).is_empty());
        assert_eq!(build_radio_launch_with_width(&sof, 80).args[2], "20");
    }

    #[allow(clippy::too_many_arguments)]
    fn plan(
        profile: AdapterProfile,
        channel: i32,
        country: &str,
        sta_conf: Option<&str>,
        aggregate: bool,
        fast_unlock: bool,
        coex_plan: bool,
        bt_coex_balanced: bool,
        high_throughput: bool,
        ax201_sof_narrow_149: bool,
    ) -> RadioLaunch {
        let mut s = RadioStart::new(profile, channel);
        s.country = country.to_string();
        s.sta_conf = sta_conf.map(str::to_string);
        s.aggregate = aggregate;
        s.fast_unlock = fast_unlock;
        s.coex_plan = coex_plan;
        s.bt_coex_balanced = bt_coex_balanced;
        s.high_throughput = high_throughput;
        s.ax201_sof_narrow_149 = ax201_sof_narrow_149;
        build_radio_launch(&s)
    }

    fn assert_launch(got: &RadioLaunch, exe: &str, expected_args: &[&str]) {
        assert_eq!(got.exe_name, exe);
        let want: Vec<String> = expected_args.iter().map(|s| (*s).to_string()).collect();
        assert_eq!(got.args, want);
    }

    #[test]
    fn chip_traits_match_csharp_selftest() {
        let cases = [
            (
                ChipKind::Iwx,
                ChipTraits {
                    stop: RadioStop::QuitCheckExit,
                    early_firmware_fault: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Iwm,
                ChipTraits {
                    stop: RadioStop::QuitCheckExit,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Rtl8852,
                ChipTraits {
                    stop: RadioStop::ExitsOnPipeClose,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Rtl8852Usb,
                ChipTraits {
                    stop: RadioStop::ExitsOnPipeClose,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Rtl8821,
                ChipTraits {
                    stop: RadioStop::ExitsOnPipeClose,
                    single_stream: true,
                    no_rx_ldpc: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Rtl8821Usb,
                ChipTraits {
                    stop: RadioStop::ExitsOnPipeClose,
                    single_stream: true,
                    no_rx_ldpc: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Rtl8851Usb,
                ChipTraits {
                    stop: RadioStop::ExitsOnPipeClose,
                    single_stream: true,
                    disable_awdl_black_hole_rotation: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Aic8800Dc,
                ChipTraits {
                    stop: RadioStop::ExitsOnPipeClose,
                    single_stream: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Rtw89,
                ChipTraits {
                    stop: RadioStop::QuitCheckExit,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Mt7902,
                ChipTraits {
                    stop: RadioStop::Quit,
                    slow_scan: true,
                    single_stream: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Mt7925,
                ChipTraits {
                    stop: RadioStop::Quit,
                    slow_scan: true,
                    panel_hints: true,
                    restore_driver_on_failed_start: true,
                    passive_channel_fallback: false,
                    reports_firmware_mac: true,
                    live_station_mode_switch: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Mt792x,
                ChipTraits {
                    stop: RadioStop::QuitCheckExit,
                    slow_scan: true,
                    finish_scan_before_stop: true,
                    quiesce_before_suspend: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::Mt7927,
                ChipTraits {
                    stop: RadioStop::Quit,
                    slow_scan: true,
                    panel_hints: true,
                    restore_driver_on_failed_start: true,
                    passive_channel_fallback: false,
                    reports_firmware_mac: true,
                    ..Default::default()
                },
            ),
            (
                ChipKind::QcaWcn7850,
                ChipTraits {
                    stop: RadioStop::QuitCheckExit,
                    restore_driver_on_failed_start: true,
                    passive_channel_fallback: false,
                    ..Default::default()
                },
            ),
        ];
        for (chip, want) in cases {
            assert_eq!(chip_traits(chip), want, "traits mismatch for {chip:?}");
            assert!(!chip_exe_name(chip).is_empty());
            assert!(vendor_of(chip).is_some());
        }
    }

    #[test]
    fn every_builtin_profile_matches_its_vendor_id() {
        for p in builtin_profiles() {
            let vendor = vendor_of(p.chip).expect("built-in profile must have a vendor");
            if p.bus == RadioBusKind::Usb {
                assert!(
                    vendor.usb_vendor_ids().contains(&p.vendor_id.as_str()),
                    "USB profile {}:{} not in {:?} USB VIDs",
                    p.vendor_id,
                    p.device_id,
                    vendor
                );
            } else {
                assert!(
                    vendor.pci_vendor_ids().contains(&p.vendor_id.as_str()),
                    "PCI profile {}:{} mismatched vendor {:?}",
                    p.vendor_id,
                    p.device_id,
                    vendor
                );
            }
        }
    }

    #[test]
    fn the_signed_in_users_region_beats_the_services_own() {
        let (user, own) = (|| Some("JP".to_owned()), || Some("CN".to_owned()));
        assert_eq!(choose_region(None, user, own), "JP");
        assert_eq!(choose_region(Some("ZZ"), user, own), "JP");
        assert_eq!(choose_region(Some("US"), user, own), "US");
        assert_eq!(choose_region(None, || None, own), "CN");
        assert_eq!(choose_region(None, || None, || None), "");
    }

    #[test]
    fn mt7925_and_mt7927_select_5ghz_social_channel_by_country() {
        for chip in [ChipKind::Mt7925, ChipKind::Mt7927, ChipKind::QcaWcn7850] {
            assert_eq!(chip_channel_for(chip, 6, Some("TW")), 149);
            assert_eq!(chip_channel_for(chip, 6, Some("US")), 149);
            assert_eq!(chip_channel_for(chip, 6, Some("JP")), 44);
            assert_eq!(chip_channel_for(chip, 6, Some("DE")), 44);
            assert_eq!(chip_channel_for(chip, 149, Some("JP")), 149);
            assert_eq!(chip_channel_for(chip, 44, Some("TW")), 44);
        }
        assert_eq!(chip_channel_for(ChipKind::Mt7902, 6, Some("TW")), 6);
        assert_eq!(chip_channel_for(ChipKind::Iwx, 6, Some("TW")), 6);
    }

    #[test]
    fn iwx_launch_plans_including_sof_hr2_be201_and_be200() {
        let iwx = builtin_profiles().into_iter().next().unwrap();
        assert_launch(
            &plan(iwx.clone(), 6, "", None, false, false, false, false, false, false),
            "windrop-radio.exe",
            &["6", "--width", "20", "--tx-window", "64"],
        );
        assert_launch(
            &plan(
                iwx.clone(),
                149,
                "JP",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                false,
                false,
                false,
                false,
            ),
            "windrop-radio.exe",
            &[
                "149",
                "--width",
                "80",
                "--country",
                "JP",
                "--sta-config",
                r"C:\run\sta.conf",
                "--tx-window",
                "64",
                "--aggregate",
                "--fast-unlock",
            ],
        );
        assert_launch(
            &plan(
                iwx.clone(),
                149,
                "",
                Some(r"C:\run\sta.conf"),
                false,
                false,
                true,
                false,
                false,
                false,
            ),
            "windrop-radio.exe",
            &[
                "149",
                "--width",
                "80",
                "--sta-config",
                r"C:\run\sta.conf",
                "--tx-window",
                "64",
                "--coex-plan",
            ],
        );
        assert_launch(
            &plan(iwx.clone(), 149, "", None, false, false, false, true, false, false),
            "windrop-radio.exe",
            &["149", "--width", "80", "--tx-window", "64", "--bt-coex", "1"],
        );
        assert_launch(
            &plan(iwx.clone(), 149, "", None, true, false, false, false, true, false),
            "windrop-radio.exe",
            &["149", "--width", "80", "--tx-window", "64", "--aggregate", "--he80"],
        );

        // AX201 SoF/HR2 (both 7AF0 and 7A70) ch 149 20 MHz narrowing
        for (variant, dev) in [
            (ax201_sof_hr_profile(), "7AF0"),
            (ax201_sof_hr_7a70_profile(), "7A70"),
        ] {
            let narrow = plan(variant.clone(), 149, "CN", None, true, false, false, false, true, true);
            assert_eq!(narrow.awdl_he80_override, Some(false));
            assert_launch(
                &narrow,
                "windrop-radio.exe",
                &["149", "--width", "20", "--country", "CN", "--tx-window", "64", "--aggregate"],
            );

            let with_sta = plan(
                variant.clone(),
                149,
                "CN",
                Some(r"C:\run\sta.conf"),
                true,
                false,
                false,
                false,
                true,
                true,
            );
            assert_eq!(with_sta.awdl_he80_override, Some(false));
            assert_launch(
                &with_sta,
                "windrop-radio.exe",
                &[
                    "149",
                    "--width",
                    "20",
                    "--country",
                    "CN",
                    "--sta-config",
                    r"C:\run\sta.conf",
                    "--tx-window",
                    "64",
                    "--aggregate",
                ],
            );

            let normal = plan(variant.clone(), 149, "CN", None, true, false, false, false, true, false);
            assert_eq!(normal.awdl_he80_override, None);
            assert_launch(
                &normal,
                "windrop-radio.exe",
                &[
                    "149",
                    "--width",
                    "80",
                    "--country",
                    "CN",
                    "--tx-window",
                    "64",
                    "--aggregate",
                    "--he80",
                ],
            );

            let ch44 = plan(variant.clone(), 44, "CN", None, true, false, false, false, true, true);
            assert_eq!(ch44.awdl_he80_override, Some(false));
            assert_launch(
                &ch44,
                "windrop-radio.exe",
                &["44", "--width", "20", "--country", "CN", "--tx-window", "64", "--aggregate"],
            );

            // Narrowing must not affect ch 6 or generic 7AF0/7A70
            let generic = match_active(&format!(r"PCI\VEN_8086&DEV_{dev}")).unwrap();
            for (p, ch) in [(generic.clone(), 149), (generic, 44), (variant, 6)] {
                let off = plan(p.clone(), ch, "CN", None, true, false, false, false, true, false);
                let on = plan(p, ch, "CN", None, true, false, false, false, true, true);
                assert_eq!(off.awdl_he80_override, None);
                assert_eq!(on.awdl_he80_override, None);
                assert_eq!(off.args, on.args);
            }
        }

        // BE201 (8086:A840)
        let be201 = match_active(r"PCI\VEN_8086&DEV_A840").unwrap();
        assert_launch(
            &plan(be201.clone(), 6, "", None, true, false, false, false, false, false),
            "windrop-radio.exe",
            &["6", "--width", "20", "--aggregate", "--bz-block-ack"],
        );
        assert_launch(
            &plan(be201.clone(), 149, "", None, true, false, false, false, false, false),
            "windrop-radio.exe",
            &["149", "--width", "80", "--aggregate", "--he80", "--bz-block-ack"],
        );
        assert_launch(
            &plan(be201.clone(), 149, "", None, false, false, false, false, false, false),
            "windrop-radio.exe",
            &["149", "--width", "80", "--he80", "--bz-block-ack"],
        );
        let be201_all = plan(
            be201.clone(),
            149,
            "JP",
            Some(r"C:\run\sta.conf"),
            true,
            true,
            true,
            true,
            true,
            false,
        );
        assert_eq!(be201_all.awdl_he80_override, Some(false));
        let narrow = plan(be201.clone(), 6, "", None, true, false, false, false, true, false);
        assert!(!narrow.args.iter().any(|a| a == "--he80"));
        assert_eq!(narrow.awdl_he80_override, Some(false));
        assert_launch(
            &be201_all,
            "windrop-radio.exe",
            &[
                "149",
                "--width",
                "80",
                "--country",
                "JP",
                "--sta-config",
                r"C:\run\sta.conf",
                "--aggregate",
                "--fast-unlock",
                "--coex-plan",
                "--bt-coex",
                "1",
                "--he80",
                "--bz-block-ack",
            ],
        );
        assert_eq!(
            supported_options(&be201),
            RadioOptions::FAST_UNLOCK
                | RadioOptions::COEX_PLAN
                | RadioOptions::DATA_PLANE_ACCEL
                | RadioOptions::STATION_WIFI6
        );

        // BE201 on Arrow Lake-H (8086:7740, subsystem 00E4, #347): Phase 1 launch.
        let be201_arl = match_active(r"PCI\VEN_8086&DEV_7740&SUBSYS_00E48086&REV_00\3&1").unwrap();
        assert_eq!(be201_arl.family_name, "BE201 (experimental)");
        assert_eq!(be201_arl.device_id, "7740");
        assert_eq!(supported_options(&be201_arl), supported_options(&be201));
        assert_launch(
            &plan(be201_arl.clone(), 6, "", None, true, false, false, false, false, false),
            "windrop-radio.exe",
            &["6", "--width", "20", "--bz-block-ack"],
        );
        let arl_all = plan(
            be201_arl.clone(),
            149,
            "JP",
            Some(r"C:\run\sta.conf"),
            true,
            true,
            true,
            true,
            true,
            false,
        );
        assert_launch(
            &arl_all,
            "windrop-radio.exe",
            &[
                "149",
                "--width",
                "80",
                "--country",
                "JP",
                "--sta-config",
                r"C:\run\sta.conf",
                "--fast-unlock",
                "--coex-plan",
                "--bt-coex",
                "1",
                "--he80",
                "--bz-block-ack",
            ],
        );
        assert_eq!(arl_all.awdl_he80_override, be201_all.awdl_he80_override);

        // AX211 sharing A840 has full Intel options like 7740
        let bz7740 = match_active(r"PCI\VEN_8086&DEV_7740").unwrap();
        assert_eq!(supported_options(&ax211_bz_profile()), supported_options(&bz7740));
        assert_eq!(
            supported_options(&bz7740),
            RadioOptions::FAST_UNLOCK
                | RadioOptions::HIGH_THROUGHPUT
                | RadioOptions::COEX_PLAN
                | RadioOptions::DATA_PLANE_ACCEL
                | RadioOptions::STATION_WIFI6
        );
        let ax203_all = plan(
            bz7740.clone(),
            149,
            "JP",
            Some(r"C:\run\sta.conf"),
            true,
            true,
            true,
            true,
            true,
            false,
        );
        assert_ne!(ax203_all.args, arl_all.args);

        // BE200 (8086:272B): --tx-window 64, --aggregate, --bz-block-ack, --family be200,
        // never --he80 (asked for or not).
        let be200 = match_active(r"PCI\VEN_8086&DEV_272B&SUBSYS_00F48086&REV_1A\4&1").unwrap();
        assert!(!supported_options(&be200).contains(RadioOptions::HIGH_THROUGHPUT));
        assert_launch(
            &plan(be200.clone(), 6, "", None, true, false, false, false, true, false),
            "windrop-radio.exe",
            &[
                "6",
                "--width",
                "20",
                "--tx-window",
                "64",
                "--aggregate",
                "--bz-block-ack",
                "--family",
                "be200",
            ],
        );
        // The A-MPDU setting off leaves the old launch.
        assert_launch(
            &plan(be200.clone(), 6, "", None, false, false, false, false, false, false),
            "windrop-radio.exe",
            &["6", "--width", "20", "--tx-window", "64", "--bz-block-ack", "--family", "be200"],
        );
        assert_launch(
            &plan(
                be200,
                149,
                "JP",
                Some(r"C:\run\sta.conf"),
                true,
                false,
                false,
                false,
                false,
                false,
            ),
            "windrop-radio.exe",
            &[
                "149",
                "--width",
                "80",
                "--country",
                "JP",
                "--sta-config",
                r"C:\run\sta.conf",
                "--tx-window",
                "64",
                "--aggregate",
                "--bz-block-ack",
                "--family",
                "be200",
            ],
        );
        // BE211 (8086:E440, WH): --aggregate and --bz-block-ack, never --he80.
        // Panther Lake AX211 (8086:E440 / 00948086, sc-a0-gf) also keeps --he80 off (#831).
        let be211 = match_active(r"PCI\VEN_8086&DEV_E440&SUBSYS_41108086&REV_00\3&1").unwrap();
        assert!(!supported_options(&be211).contains(RadioOptions::HIGH_THROUGHPUT));
        assert_launch(
            &plan(be211, 149, "", None, true, false, false, false, true, false),
            "windrop-radio.exe",
            &["149", "--width", "80", "--tx-window", "64", "--aggregate", "--bz-block-ack"],
        );
        let sc_gf = match_active(r"PCI\VEN_8086&DEV_E440&SUBSYS_00948086&REV_00\3&1").unwrap();
        assert!(!supported_options(&sc_gf).contains(RadioOptions::HIGH_THROUGHPUT));
        assert_eq!(
            supported_options(&sc_gf),
            RadioOptions::FAST_UNLOCK
                | RadioOptions::COEX_PLAN
                | RadioOptions::DATA_PLANE_ACCEL
                | RadioOptions::STATION_WIFI6
        );
        let sc_gf_launch = plan(sc_gf, 149, "", None, true, false, false, false, true, false);
        assert_eq!(sc_gf_launch.awdl_he80_override, Some(false));
        assert_launch(
            &sc_gf_launch,
            "windrop-radio.exe",
            &["149", "--width", "80", "--tx-window", "64", "--aggregate"],
        );
        // The BE200 chosen by hand for another Intel device ID aggregates too, and
        // never takes --he80 either.
        let mbe_other = manual_profile(r"PCI\VEN_8086&DEV_9999", "be200").unwrap();
        assert!(!supported_options(&mbe_other).contains(RadioOptions::HIGH_THROUGHPUT));
        let mbe = manual_profile(r"PCI\VEN_8086&DEV_272B&SUBSYS_00F48086&REV_1A\4&1", "be200")
            .unwrap();
        assert_launch(
            &plan(
                mbe,
                149,
                "JP",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                true,
                true,
                false,
                false,
            ),
            "windrop-radio.exe",
            &[
                "149",
                "--width",
                "80",
                "--country",
                "JP",
                "--sta-config",
                r"C:\run\sta.conf",
                "--tx-window",
                "64",
                "--aggregate",
                "--fast-unlock",
                "--coex-plan",
                "--bt-coex",
                "1",
                "--bz-block-ack",
                "--family",
                "be200",
            ],
        );

        // Manual Intel model passes --family
        let mq = manual_profile(r"PCI\VEN_8086&DEV_9999&SUBSYS_00748086\3&1", "qu").unwrap();
        assert_launch(
            &plan(mq, 6, "", None, false, false, false, false, false, false),
            "windrop-radio.exe",
            &["6", "--width", "20", "--tx-window", "64", "--family", "qu"],
        );
    }

    #[test]
    fn realtek_pci_usb_and_rtw89_launch_plans() {
        let rtl = match_active(r"PCI\VEN_10EC&DEV_C852&SUBSYS_C85210EC\4&1").unwrap();
        assert_eq!(supported_options(&rtl), RadioOptions::HIGH_THROUGHPUT);
        assert_launch(
            &plan(
                rtl.clone(),
                6,
                "JP",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                true,
                true,
                true,
                false,
            ),
            "windrop-radio-rtl.exe",
            &["6", "--width", "20"],
        );
        assert_launch(
            &plan(rtl, 149, "", None, false, false, false, true, false, false),
            "windrop-radio-rtl.exe",
            &["149", "--width", "80"],
        );

        // RTL8922AE (Rtw89): passes --country only when not ZZ/00/empty
        let r89 = match_active(r"PCI\VEN_10EC&DEV_8922&SUBSYS_892210EC&REV_01\4&1").unwrap();
        assert_launch(
            &plan(
                r89.clone(),
                6,
                "ZZ",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                true,
                true,
                true,
                false,
            ),
            "windrop-radio-rtw89.exe",
            &["6", "--width", "20"],
        );
        assert_launch(
            &plan(r89.clone(), 149, "00", None, false, false, false, false, false, false),
            "windrop-radio-rtw89.exe",
            &["149", "--width", "80"],
        );
        assert_launch(
            &plan(
                r89,
                149,
                "CA",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                true,
                true,
                true,
                false,
            ),
            "windrop-radio-rtw89.exe",
            &["149", "--width", "80", "--country", "CA"],
        );

        let msi = match_active(r"USB\VID_0DB0&PID_991D\1").unwrap();
        for (channel, ch, width) in [(6, "6", "20"), (149, "149", "80")] {
            assert_launch(
                &plan(msi.clone(), channel, "", None, false, false, false, false, false, false),
                "windrop-radio-rtl.exe",
                &[ch, "--width", width, "--usb", "0db0:991d"],
            );
        }

        // TP-Link RTL8832CU USB
        let usb = match_active(r"USB\VID_2357&PID_0150\00e04c000001").unwrap();
        assert_eq!(supported_options(&usb), RadioOptions::HIGH_THROUGHPUT);
        assert_launch(
            &plan(usb.clone(), 6, "", None, false, false, false, false, false, false),
            "windrop-radio-rtl.exe",
            &["6", "--width", "20", "--usb", "2357:0150"],
        );
        let usb_ht = plan(
            usb,
            149,
            "JP",
            Some(r"C:\run\sta.conf"),
            true,
            true,
            true,
            true,
            true,
            false,
        );
        assert_launch(
            &usb_ht,
            "windrop-radio-rtl.exe",
            &["149", "--width", "80", "--usb", "2357:0150"],
        );
        assert_eq!(usb_ht.awdl_he80_override, None);

        // RTL8851BU: AX 1SS on the Kestrel USB transport, 20 MHz on 2.4 GHz,
        // 80 MHz on 5 GHz; MI_00 Bluetooth is never selected as the radio.
        let rtl8851 = match_active(r"USB\VID_0BDA&PID_B851&MI_02\7&14814B67&0&0002").unwrap();
        assert_eq!(supported_options(&rtl8851), RadioOptions::HIGH_THROUGHPUT);
        assert_eq!(chip_traits(rtl8851.chip).single_stream, true);
        assert_launch(
            &plan(rtl8851.clone(), 6, "", None, false, false, false, false, false, false),
            "windrop-radio-rtl.exe",
            &["6", "--width", "20", "--usb", "0bda:b851", "--retries", "62"],
        );
        let rtl8851_80 = plan(rtl8851, 149, "", None, false, false, false, false, false, false);
        assert_launch(
            &rtl8851_80,
            "windrop-radio-rtl.exe",
            &["149", "--width", "80", "--usb", "0bda:b851", "--retries", "62"],
        );
        assert_eq!(rtl8851_80.awdl_he80_override, None);

        // RTL8821CU: 40 MHz HT MCS7/40 on 5 GHz; 2.4 GHz keeps 20 MHz and the default rate.
        let rtl8821 = match_active(r"USB\VID_0BDA&PID_C820&MI_02\7&1D92DF5B&0&0002").unwrap();
        assert_eq!(supported_options(&rtl8821), RadioOptions::HIGH_THROUGHPUT);
        assert_launch(
            &plan(
                rtl8821.clone(),
                6,
                "",
                None,
                false,
                false,
                false,
                false,
                false,
                false,
            ),
            "windrop-radio-rtl.exe",
            &["6", "--width", "20", "--usb", "0bda:c820", "--retries", "62"],
        );
        assert_launch(
            &plan(rtl8821.clone(), 149, "", None, false, false, false, false, false, false),
            "windrop-radio-rtl.exe",
            &[
                "149",
                "--width",
                "40",
                "--usb",
                "0bda:c820",
                "--retries",
                "62",
                "--data-rate",
                "MCS7/40",
            ],
        );
        // Experimental high-throughput on RTL8821CU: 40 MHz 1SS VHT MCS9 on 5 GHz;
        // 2.4 GHz stays 20 MHz and 5 GHz keeps its 40 MHz receive/fallback width.
        assert_launch(
            &plan(
                rtl8821.clone(),
                6,
                "",
                None,
                false,
                false,
                false,
                false,
                true,
                false,
            ),
            "windrop-radio-rtl.exe",
            &["6", "--width", "20", "--usb", "0bda:c820", "--retries", "62"],
        );
        let rtl8821_vht40 =
            plan(rtl8821, 149, "", None, false, false, false, false, true, false);
        assert_launch(
            &rtl8821_vht40,
            "windrop-radio-rtl.exe",
            &[
                "149",
                "--width",
                "40",
                "--usb",
                "0bda:c820",
                "--retries",
                "62",
                "--data-rate",
                "VHT1SS_MCS9/40/SGI",
            ],
        );
        assert_eq!(rtl8821_vht40.awdl_he80_override, Some(false));
    }

    #[test]
    fn mediatek_mt7902_mt7925_mt7927_mt792x_launch_plans() {
        // MT7902: no --he80, awdl_he80_override = None
        let mt7902 = match_active(r"PCI\VEN_14C3&DEV_7902&SUBSYS_60401A3B&REV_00\6&1").unwrap();
        assert_eq!(
            supported_options(&mt7902),
            RadioOptions::HIGH_THROUGHPUT | RadioOptions::DATA_PLANE_ACCEL
        );
        let l7902 = plan(
            mt7902.clone(),
            44,
            "JP",
            Some(r"C:\run\sta.conf"),
            true,
            true,
            true,
            true,
            true,
            false,
        );
        assert_eq!(l7902.awdl_he80_override, None);
        assert_launch(
            &l7902,
            "windrop-radio-mt.exe",
            &["44", "--width", "80", "--country", "JP", "--sta-config", r"C:\run\sta.conf"],
        );
        assert_launch(
            &plan(mt7902, 6, "", None, false, false, false, false, false, false),
            "windrop-radio-mt.exe",
            &["6", "--width", "20"],
        );

        // MT7925: 5 GHz social channel, --mt7925, awdl_he80 follows --he80
        let mt7925 = match_active(r"PCI\VEN_14C3&DEV_7925&SUBSYS_60001A3B").unwrap();
        assert_eq!(
            plan(mt7925.clone(), 149, "TW", None, true, true, false, false, false, true)
                .awdl_he80_override,
            Some(false)
        );
        assert_eq!(
            plan(mt7925.clone(), 149, "TW", None, true, true, false, false, true, true)
                .awdl_he80_override,
            Some(true)
        );
        assert_launch(
            &plan(
                mt7925.clone(),
                6,
                "TW",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                false,
                false,
                false,
                false,
            ),
            "windrop-radio-mt.exe",
            &[
                "149",
                "--width",
                "80",
                "--mt7925",
                "--country",
                "TW",
                "--sta-config",
                r"C:\run\sta.conf",
            ],
        );
        assert_launch(
            &plan(
                mt7925.clone(),
                6,
                "TW",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                false,
                false,
                true,
                false,
            ),
            "windrop-radio-mt.exe",
            &[
                "149",
                "--width",
                "80",
                "--mt7925",
                "--country",
                "TW",
                "--sta-config",
                r"C:\run\sta.conf",
                "--he80",
            ],
        );
        assert_launch(
            &plan(mt7925, 6, "JP", None, true, true, false, false, false, false),
            "windrop-radio-mt.exe",
            &["44", "--width", "80", "--mt7925", "--country", "JP"],
        );

        // MT7927 (7927 / 6639 / 0738)
        for dev in ["7927", "6639", "0738"] {
            let mt7927 = match_active(&format!(r"PCI\VEN_14C3&DEV_{dev}&SUBSYS_E0FE105B\6&1"))
                .unwrap();
            assert_eq!(supported_options(&mt7927), RadioOptions::HIGH_THROUGHPUT);
            assert_launch(
                &plan(mt7927.clone(), 6, "TW", None, true, true, false, false, false, false),
                "windrop-radio-mt.exe",
                &["149", "--width", "80", "--mt7927", "--country", "TW"],
            );
            let ht = plan(mt7927, 6, "JP", None, true, true, false, false, true, false);
            assert_eq!(ht.awdl_he80_override, Some(true));
            assert_launch(
                &ht,
                "windrop-radio-mt.exe",
                &["44", "--width", "80", "--mt7927", "--country", "JP", "--he80"],
            );
        }

        // MT7922 / MT7921 (Mt792x)
        for dev in ["0616", "7922", "7920", "7961", "0608"] {
            let mtk = match_active(&format!(r"PCI\VEN_14C3&DEV_{dev}&SUBSYS_E0CD1A3B\4&1"))
                .unwrap();
            assert_launch(
                &plan(
                    mtk.clone(),
                    149,
                    "JP",
                    Some(r"C:\run\sta.conf"),
                    true,
                    true,
                    true,
                    true,
                    false,
                    false,
                ),
                "windrop-radio-mtk.exe",
                &[
                    "149",
                    "--width",
                    "80",
                    "--country",
                    "JP",
                    "--sta-config",
                    r"C:\run\sta.conf",
                ],
            );
            assert_launch(
                &plan(mtk.clone(), 6, "ZZ", None, false, false, false, false, false, false),
                "windrop-radio-mtk.exe",
                &["6", "--width", "20"],
            );
            assert_launch(
                &plan(mtk.clone(), 44, "00", None, false, false, false, false, false, false),
                "windrop-radio-mtk.exe",
                &["44", "--width", "80"],
            );
            assert_launch(
                &plan(mtk, 149, "JP", None, false, false, false, false, true, false),
                "windrop-radio-mtk.exe",
                &["149", "--width", "80", "--country", "JP", "--he80"],
            );
        }
    }

    #[test]
    fn every_active_profile_respects_its_supported_options() {
        for p in builtin_profiles() {
            let sup = supported_options(&p);
            let launch = plan(
                p.clone(),
                149,
                "JP",
                Some(r"C:\run\sta.conf"),
                true,
                true,
                true,
                true,
                true,
                false,
            );
            let has = |flag: &str| launch.args.iter().any(|a| a == flag);
            assert!(sup.contains(RadioOptions::FAST_UNLOCK) || !has("--fast-unlock"));
            assert!(sup.contains(RadioOptions::COEX_PLAN) || !has("--coex-plan"));
            assert!(
                sup.contains(RadioOptions::HIGH_THROUGHPUT)
                    || ((is_be201(&p) || !has("--he80")) && launch.awdl_he80_override == Some(false))
            );
            if p.chip == ChipKind::Iwx {
                assert_eq!(is_be201(&p) || sup.contains(RadioOptions::HIGH_THROUGHPUT), has("--he80"));
            }
        }
    }

    #[test]
    fn qca_wcn7850_concurrent_launch_plans() {
        let qca_id = r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA&REV_01\4&1";
        let qca = match_active(qca_id).expect("verified WCN7850 board must be active");
        assert!(qca.capabilities.supports_concurrent_wifi);
        assert!(qca.capabilities.station_on_24ghz);
        assert_eq!(
            supported_options(&qca),
            RadioOptions::DATA_PLANE_ACCEL | RadioOptions::STATION_WIFI6
        );

        let mut start = RadioStart::new(qca.clone(), 6);
        start.country = "US".into();
        start.sta_conf = Some(r"C:\run\sta.conf".into());
        start.instance_id = Some(qca_id.into());
        start.high_throughput = true;
        let launch = build_radio_launch(&start);
        assert_launch(
            &launch,
            "windrop-radio-qca.exe",
            &[
                "149",
                "--width",
                "80",
                "--country",
                "US",
                "--sta-config",
                r"C:\run\sta.conf",
                "--instance",
                qca_id,
            ],
        );
        assert_eq!(launch.awdl_he80_override, Some(false));

        let no_sta = plan(qca, 44, "ZZ", None, true, true, true, true, true, false);
        assert_launch(&no_sta, "windrop-radio-qca.exe", &["44", "--width", "80"]);
        assert_eq!(no_sta.awdl_he80_override, Some(false));

        // E0F7105B and 80001EAC keep on-demand behavior and strip --sta-config.
        for ondemand_id in [
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B&REV_01\4&1",
            r"PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC&REV_01\4&1",
        ] {
            let od = match_active(ondemand_id).expect("verified on-demand WCN7850 board");
            assert!(!od.capabilities.supports_concurrent_wifi, "{ondemand_id}");
            assert_eq!(supported_options(&od), RadioOptions::NONE, "{ondemand_id}");
            let mut s = RadioStart::new(od, 6);
            s.country = "US".into();
            s.sta_conf = Some(r"C:\run\sta.conf".into());
            s.instance_id = Some(ondemand_id.into());
            let od_launch = build_radio_launch(&s);
            assert_launch(
                &od_launch,
                "windrop-radio-qca.exe",
                &["149", "--width", "80", "--country", "US", "--instance", ondemand_id],
            );
            assert_eq!(od_launch.awdl_he80_override, Some(false));
        }
    }

    #[test]
    fn aic_usb_channel_and_match() {
        let p = match_active(r"USB\VID_A69C&PID_88DE&REV_0100").unwrap();
        assert!(match_active(r"USB\VID_A69C&PID_88DF").is_none());
        assert!(match_active(r"USB\VID_A69C&PID_88DE0").is_none());
        assert!(!p.capabilities.supports_concurrent_wifi);
        let launch = plan(p.clone(), 149, "US", Some(r"C:\run\sta.conf"), true, true, true, true, true, false);
        assert_launch(&launch, "windrop-radio-aic.exe", &["6", "--width", "20"]);
        assert_eq!(launch.awdl_he80_override, Some(false));
        let mut with_inst = RadioStart::new(p, 149);
        with_inst.instance_id = Some(r"USB\VID_A69C&PID_88DE\00000001".into());
        let launch_inst = build_radio_launch(&with_inst);
        assert_launch(
            &launch_inst,
            "windrop-radio-aic.exe",
            &["6", "--width", "20", "--instance", r"USB\VID_A69C&PID_88DE\00000001"],
        );
    }

    #[test]
    fn plugin_profile_builds_npp_v1_launch() {
        let json = r#"{
            "api": 1,
            "id": "org.example.usb-wifi",
            "name": "Example USB Radio",
            "version": "1.0.0",
            "publisher": "Example",
            "entry": { "exe": "bin/usb_radio.exe", "args": ["--custom"] },
            "hardware": [
                { "bus": "usb", "vid": "0E8D", "pid": "7961", "driver": "winusb", "chipName": "MT7921U", "concurrent": false }
            ],
            "capabilities": { "protocol": "npp-radio-v1" }
        }"#;
        let manifest = RadioPluginManifest::parse(json).unwrap();
        let profiles = profiles_from_radio_plugin(&manifest);
        assert_eq!(profiles.len(), 1);
        let launch = plan(
            profiles[0].clone(),
            149,
            "JP",
            Some(r"C:\run\sta.conf"),
            true,
            true,
            true,
            true,
            true,
            false,
        );
        assert_launch(
            &launch,
            "usb_radio.exe",
            &["149", "--width", "80", "--custom", "--country", "JP", "--json-events"],
        );
        assert_eq!(launch.awdl_he80_override, Some(false));
    }
}
