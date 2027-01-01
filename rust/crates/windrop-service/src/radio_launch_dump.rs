// SPDX-License-Identifier: GPL-2.0-only
//! `windrop-service --dump-radio-launches`: every card's radio command line over
//! channels, settings, and countries, one line each.
//!
//! Mirrors `app/service/RadioLaunchDump.cs` so CI can diff C# `WinDropService.exe`
//! against Rust `windrop-service.exe` line-for-line.

use crate::card_catalog::{
    ax211_bz_profile, be201_arl_profile, builtin_profiles, manual_models, manual_profile,
    match_active, AdapterProfile, ManualModel,
};
use crate::radio_backends::{build_radio_launch, supported_options, RadioOptions, RadioStart};
use windrop_contracts::radio_manifest::RadioBus;

fn manual_id(m: &ManualModel) -> String {
    let dev = match m.key {
        "mt7925" => "7925",
        "mt7927" => "7927",
        "rtl8922ae" => "8922",
        "rtl8832cu" => "0150",
        "aic8800dc" => "88DE",
        "wcn7850" => "1107",
        _ => "9999",
    };
    if m.key == "wcn7850" {
        return r"PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B".to_string();
    }
    if m.bus == RadioBus::Usb {
        format!(r"USB\VID_{}&PID_{}", m.vendor_id, dev)
    } else {
        format!(r"PCI\VEN_{}&DEV_{}", m.vendor_id, dev)
    }
}

fn format_options_cs(opts: RadioOptions) -> String {
    if opts.is_empty() {
        return "None".into();
    }
    let mut parts = Vec::new();
    if opts.contains(RadioOptions::FAST_UNLOCK) {
        parts.push("FastUnlock");
    }
    if opts.contains(RadioOptions::COEX_PLAN) {
        parts.push("CoexPlan");
    }
    if opts.contains(RadioOptions::HIGH_THROUGHPUT) {
        parts.push("HighThroughput");
    }
    if opts.contains(RadioOptions::DATA_PLANE_ACCEL) {
        parts.push("DataPlaneAccel");
    }
    if opts.contains(RadioOptions::STATION_WIFI6) {
        parts.push("StationWifi6");
    }
    parts.join(", ")
}

/// Generates all launch lines matching `app/service/RadioLaunchDump.cs`.
pub fn lines() -> Vec<String> {
    let mut profiles: Vec<AdapterProfile> = builtin_profiles();
    if let Some(p) = match_active(r"PCI\VEN_8086&DEV_7AF0&SUBSYS_00748086\3&1") {
        profiles.push(p);
    }
    profiles.push(ax211_bz_profile());
    profiles.push(be201_arl_profile());
    for m in manual_models() {
        if let Some(p) = manual_profile(&manual_id(&m), m.key) {
            profiles.push(p);
        }
    }
    // A card picked by hand as a sibling model keeps its own chip's behaviour.
    for (id, key) in [
        (r"PCI\VEN_14C3&DEV_7925", "mt7902"),
        (r"PCI\VEN_14C3&DEV_0717", "mt7902"),
        (r"PCI\VEN_14C3&DEV_7927", "mt7902"),
    ] {
        if let Some(p) = manual_profile(id, key) {
            profiles.push(p);
        }
    }

    let mut out = Vec::with_capacity(profiles.len() * (1 + 4 * 3 * 2 * 16 * 2));
    for p in profiles {
        let sup = format_options_cs(supported_options(&p));
        out.push(format!(
            "{}:{} {} supported={}",
            p.vendor_id, p.device_id, p.family_name, sup
        ));
        for ch in [6, 44, 149, 36] {
            for country in ["", "US", "ZZ"] {
                for sta in [None, Some("sta.conf")] {
                    for bits in 0..16u32 {
                        for sof in [false, true] {
                            let mut start = RadioStart::new(p.clone(), ch);
                            start.country = country.into();
                            start.sta_conf = sta.map(str::to_string);
                            start.aggregate = true;
                            start.fast_unlock = (bits & 1) != 0;
                            start.coex_plan = (bits & 2) != 0;
                            start.bt_coex_balanced = (bits & 4) != 0;
                            start.high_throughput = (bits & 8) != 0;
                            start.ax201_sof_narrow_149 = sof;
                            let launch = build_radio_launch(&start);
                            let he80 = match launch.awdl_he80_override {
                                Some(true) => "True",
                                Some(false) => "False",
                                None => "-",
                            };
                            out.push(format!(
                                "  ch{ch} c{country} s{} b{bits} sof{}: {} {} he80={he80}",
                                if sta.is_none() { 0 } else { 1 },
                                if sof { 1 } else { 0 },
                                launch.exe_name,
                                launch.args.join(" ")
                            ));
                        }
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_is_non_empty_and_deterministic() {
        let a = lines();
        let b = lines();
        assert_eq!(a, b);
        // 35 built-in + 1 SoF + 1 AX211 Bz + manual models + 3 sibling overrides
        assert!(a.len() > 30_000, "unexpectedly small dump: {}", a.len());
        assert!(a[0].contains("supported="));
        assert!(a.iter().any(|l| l.contains("8086:E440")));
        assert!(a.iter().any(|l| l.contains("windrop-radio.exe")));
        assert!(a.iter().any(|l| l.contains("windrop-radio-iwm.exe")));
        assert!(a.iter().any(|l| l.contains("windrop-radio-mt.exe")));
        assert!(a.iter().any(|l| l.contains("windrop-radio-rtw89.exe")));
        assert!(a.iter().any(|l| l.contains("windrop-radio-qca.exe")));
        assert!(a.iter().any(|l| l.contains("windrop-radio-aic.exe")));
    }
}
