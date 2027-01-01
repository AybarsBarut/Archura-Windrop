// SPDX-License-Identifier: GPL-2.0-only
//! Wi-Fi access-point selection for the disconnected Concurrent station.
//!
//! Ported from `app/service/WifiSelection.cs`. This governs initial network and
//! BSSID choice when the station is disconnected, not active roaming.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Initial conservative RSSI threshold (dBm) for 2.4 GHz candidates.
pub const ADEQUATE_24_DBM: i32 = -75;
/// Initial conservative RSSI threshold (dBm) for 5 GHz candidates.
pub const ADEQUATE_5_DBM: i32 = -70;
/// Cooldown duration before retrying a specific `(ssid, bssid, channel)` that failed to join.
pub const FAILED_AP_COOLDOWN: Duration = Duration::from_secs(120);

/// Canonical identity of a single scanned BSS: `(ssid, UPPERCASE_BSSID, channel)`.
pub type ApKey = (String, String, i32);

/// One access point observed in a station Wi-Fi scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiAp {
    pub ssid: String,
    pub bssid: String,
    pub channel: i32,
    pub dbm: i32,
    pub security: String,
}

/// Alias matching scan-row terminology across the service.
pub type ScannedAp = WifiAp;

impl WifiAp {
    pub fn new(
        ssid: impl Into<String>,
        bssid: impl Into<String>,
        channel: i32,
        dbm: i32,
        security: impl Into<String>,
    ) -> Self {
        Self {
            ssid: ssid.into(),
            bssid: bssid.into(),
            channel,
            dbm,
            security: security.into(),
        }
    }

    /// True when the AP operates on 5 GHz (the station scanner reports 2.4/5 GHz channel numbers).
    pub fn is_5ghz(&self) -> bool {
        self.channel > 14
    }

    /// True when signal strength meets the conservative band threshold for selection.
    pub fn adequate(&self) -> bool {
        let threshold = if self.is_5ghz() {
            ADEQUATE_5_DBM
        } else {
            ADEQUATE_24_DBM
        };
        self.dbm >= threshold
    }

    /// Per-BSS key used for failed-AP cooldown tracking.
    pub fn key(&self) -> ApKey {
        (
            self.ssid.clone(),
            self.bssid.to_ascii_uppercase(),
            self.channel,
        )
    }
}

/// Saved network credentials and confirmed connection history for one SSID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WifiProfile {
    pub auto_connect: bool,
    pub open: bool,
    #[serde(default)]
    pub wapi: bool,
    pub has_passphrase: bool,
    pub has_psk: bool,
    /// Timestamp of the last confirmed automatic or manual join; `0` means never proven.
    pub last_success: i64,
    /// Timestamp of the last confirmed manual join; `0` means never manually proven.
    pub last_manual_success: i64,
}

/// Methods that the station can join using an ordinary saved profile.
/// Certificate and enterprise profiles are selected by their own policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Family {
    Open,
    Wpa,
    Wapi,
}

fn family(security: &str) -> Option<Family> {
    match security {
        "open" | "owe" => Some(Family::Open),
        "wpa2-psk" | "wpa2/3-psk" | "wpa3-sae" => Some(Family::Wpa),
        "wapi-psk" => Some(Family::Wapi),
        _ => None,
    }
}

pub fn is_open(security: &str) -> bool {
    family(security) == Some(Family::Open)
}

pub fn is_wapi_psk(security: &str) -> bool {
    family(security) == Some(Family::Wapi)
}

pub fn is_joinable(security: &str) -> bool {
    family(security).is_some()
}

/// True when the adapter's band capability allows joining `ap`.
pub fn supports(ap: &WifiAp, station_on_24ghz: bool) -> bool {
    ap.channel > 0 && (station_on_24ghz || ap.is_5ghz())
}

/// True when `profile` holds credentials compatible with `ap`'s security mode.
pub fn can_use(ap: &WifiAp, profile: &WifiProfile) -> bool {
    let keyed = !profile.open && (profile.has_passphrase || profile.has_psk);
    match family(&ap.security) {
        Some(Family::Open) => profile.open && !profile.wapi && !profile.has_passphrase && !profile.has_psk,
        Some(Family::Wapi) => profile.wapi && keyed,
        Some(Family::Wpa) => !profile.wapi && keyed && (ap.security != "wpa3-sae" || profile.has_passphrase),
        None => false,
    }
}

/// Returns true when a failed AP recorded at `failed_at` is still inside [`FAILED_AP_COOLDOWN`].
pub fn is_cooling_down(failed_at: Option<Instant>, now: Instant) -> bool {
    failed_at.is_some_and(|t| now.saturating_duration_since(t) < FAILED_AP_COOLDOWN)
}

/// Picks the best BSS within a single credential family / SSID:
/// prefers adequate 5 GHz first, then strongest dBm, preserving input order on ties.
pub fn best_band<'a>(options: impl IntoIterator<Item = &'a WifiAp>) -> Option<&'a WifiAp> {
    let mut best: Option<&'a WifiAp> = None;
    for ap in options {
        let rank = (ap.is_5ghz() && ap.adequate(), ap.dbm);
        match best {
            None => best = Some(ap),
            Some(cur) if rank > (cur.is_5ghz() && cur.adequate(), cur.dbm) => best = Some(ap),
            _ => {}
        }
    }
    best
}

/// Selects the best BSS for an explicit or displayed network choice (all `options` share an SSID).
///
/// Keeps the choice inside one credential family so a strong open lookalike cannot
/// displace a saved protected network. Only prefers 5 GHz within the SSID.
pub fn for_name<'a>(
    options: &'a [WifiAp],
    profile: Option<&WifiProfile>,
    password: Option<&str>,
) -> Option<&'a WifiAp> {
    if options.is_empty() {
        return None;
    }

    let mut seen: Vec<&'a WifiAp> = options.iter().collect();
    seen.sort_by_key(|ap| std::cmp::Reverse(ap.dbm));

    let joinable: Vec<&'a WifiAp> = seen
        .iter()
        .copied()
        .filter(|ap| is_joinable(&ap.security))
        .collect();
    if joinable.is_empty() {
        // Preserve the strongest unsupported AP so the caller can report why it failed.
        return Some(seen[0]);
    }

    let has_new_password = password.is_some_and(|pw| !pw.is_empty());
    let raw_psk = password
        .is_some_and(|pw| pw.len() == 64 && pw.bytes().all(|b| b.is_ascii_hexdigit()));

    // An unpinned join cannot choose between WPA and WAPI by signal strength.
    if has_new_password {
        let has = |kind| joinable.iter().any(|ap| family(&ap.security) == Some(kind));
        if has(Family::Wpa) && has(Family::Wapi) {
            return None;
        }
    }
    let compatible: Vec<&'a WifiAp> = if has_new_password {
        joinable
            .iter()
            .copied()
            .filter(|ap| !is_open(&ap.security) && (!raw_psk || ap.security != "wpa3-sae"))
            .collect()
    } else if let Some(p) = profile {
        joinable
            .iter()
            .copied()
            .filter(|ap| can_use(ap, p))
            .collect()
    } else {
        Vec::new()
    };

    if !compatible.is_empty() {
        return best_band(compatible);
    }

    if profile.is_some_and(|p| p.has_passphrase || p.has_psk) || has_new_password {
        return best_band(joinable.into_iter().filter(|ap| !is_open(&ap.security)));
    }

    let open = is_open(&joinable[0].security);
    best_band(
        joinable
            .into_iter()
            .filter(|ap| is_open(&ap.security) == open),
    )
}

/// Automatically selects the best known, auto-connectable BSS from a full scan.
///
/// Groups by exact ordinal SSID, filters out cooling-down or credential-incompatible
/// BSSs, picks the best band per SSID, and ranks viable SSIDs by
/// `(last_manual_success, last_success, dbm)` without giving 5 GHz a cross-SSID bonus.
pub fn automatic<'a, F, C>(
    options: &'a [WifiAp],
    mut profile_for: F,
    mut is_cooling: C,
) -> Option<&'a WifiAp>
where
    F: FnMut(&str) -> Option<WifiProfile>,
    C: FnMut(&WifiAp) -> bool,
{
    // Group by ordinal SSID while preserving first-seen order (matching C# LINQ GroupBy).
    let mut group_idx: HashMap<&'a str, usize> = HashMap::new();
    let mut groups: Vec<(&'a str, Vec<&'a WifiAp>)> = Vec::new();
    for ap in options {
        if let Some(&idx) = group_idx.get(ap.ssid.as_str()) {
            groups[idx].1.push(ap);
        } else {
            let idx = groups.len();
            group_idx.insert(ap.ssid.as_str(), idx);
            groups.push((ap.ssid.as_str(), vec![ap]));
        }
    }

    let mut candidates: Vec<(&'a WifiAp, WifiProfile)> = Vec::new();
    for (ssid, group) in groups {
        let Some(profile) = profile_for(ssid) else {
            continue;
        };
        if !profile.auto_connect {
            continue;
        }
        let available: Vec<&'a WifiAp> = group
            .into_iter()
            .filter(|ap| !is_cooling(ap) && can_use(ap, &profile))
            .collect();
        let usable: Vec<&'a WifiAp> = available
            .iter()
            .copied()
            .filter(|ap| ap.adequate())
            .collect();
        let pool = if usable.is_empty() { available } else { usable };
        if let Some(ap) = best_band(pool) {
            candidates.push((ap, profile));
        }
    }

    let viable: Vec<(&'a WifiAp, WifiProfile)> = candidates
        .iter()
        .copied()
        .filter(|(ap, _)| ap.adequate())
        .collect();

    if viable.is_empty() {
        // Don't strand a machine when only weak networks are visible.
        let mut best: Option<&'a WifiAp> = None;
        for (ap, _) in candidates {
            match best {
                None => best = Some(ap),
                Some(cur) if ap.dbm > cur.dbm => best = Some(ap),
                _ => {}
            }
        }
        return best;
    }

    let mut best: Option<(&'a WifiAp, WifiProfile)> = None;
    for cand in viable {
        let rank = (
            cand.1.last_manual_success,
            cand.1.last_success,
            cand.0.dbm,
        );
        match best {
            None => best = Some(cand),
            Some(cur)
                if rank
                    > (
                        cur.1.last_manual_success,
                        cur.1.last_success,
                        cur.0.dbm,
                    ) =>
            {
                best = Some(cand);
            }
            _ => {}
        }
    }
    best.map(|(ap, _)| ap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved_wpa() -> WifiProfile {
        WifiProfile {
            auto_connect: true,
            wapi: false,
            open: false,
            has_passphrase: true,
            has_psk: false,
            last_success: 0,
            last_manual_success: 0,
        }
    }

    #[test]
    fn selftest_parity_with_csharp_wifi_selection() {
        let earlier = 1_795_132_800_i64; // 2026-11-20T00:00:00Z
        let later = earlier + 86_400;

        let saved = saved_wpa();
        let home = WifiAp::new("home", "aa", 44, -63, "wpa2-psk");
        let wide = WifiAp::new("wide", "bb", 6, -43, "wpa2-psk");
        let mut same24 = wide.clone();
        same24.ssid = home.ssid.clone();
        let mut weak = home.clone();
        weak.dbm = -82;

        let mut profiles: HashMap<String, WifiProfile> = HashMap::new();
        profiles.insert(
            home.ssid.clone(),
            WifiProfile {
                last_success: later,
                ..saved
            },
        );
        profiles.insert(
            wide.ssid.clone(),
            WifiProfile {
                last_success: earlier,
                ..saved
            },
        );

        let pick = |aps: &[WifiAp], profs: &HashMap<String, WifiProfile>| -> Option<WifiAp> {
            automatic(aps, |ssid| profs.get(ssid).copied(), |_| false).cloned()
        };

        // Recent proven SSID beats stronger unrelated network.
        assert_eq!(pick(&[home.clone(), wide.clone()], &profiles), Some(home.clone()));
        // Usable 5 GHz wins inside a dual-band SSID.
        assert_eq!(pick(&[home.clone(), same24.clone()], &profiles), Some(home.clone()));
        // Same SSID falls back to 2.4 GHz when 5 GHz is weak.
        assert_eq!(pick(&[weak.clone(), same24.clone()], &profiles), Some(same24.clone()));
        // Weak remembered SSID does not displace a usable choice.
        assert_eq!(pick(&[weak.clone(), wide.clone()], &profiles), Some(wide.clone()));
        // Only weak choice is not rejected.
        assert_eq!(pick(&[weak.clone()], &profiles), Some(weak.clone()));

        // 5 GHz-only station keeps its band restriction.
        assert!(!supports(&wide, false));
        assert!(supports(&home, false));
        assert!(supports(&wide, true));
        assert!(!supports(&WifiAp::new("zero", "00", 0, -40, "open"), true));

        // Failed BSSID cools down without blocking the network's other BSSID.
        let home_key = home.key();
        let pair = [home.clone(), same24.clone()];
        let cooled = automatic(
            &pair,
            |ssid| profiles.get(ssid).copied(),
            |ap| ap.key() == home_key,
        );
        assert_eq!(cooled, Some(&same24));

        // Only cooling BSSID does not loop.
        assert_eq!(
            automatic(std::slice::from_ref(&home), |ssid| profiles.get(ssid).copied(), |_| true),
            None
        );

        // Imported/unproven profile does not count as a prior connection.
        profiles.insert(wide.ssid.clone(), saved);
        assert_eq!(pick(&[home.clone(), wide.clone()], &profiles), Some(home.clone()));

        // Without history, do not prefer 5 GHz across unrelated SSIDs.
        profiles.insert(home.ssid.clone(), saved);
        assert_eq!(pick(&[home.clone(), wide.clone()], &profiles), Some(wide.clone()));

        // Successful manual preference beats newer automatic success.
        profiles.insert(
            home.ssid.clone(),
            WifiProfile {
                last_success: later,
                ..saved
            },
        );
        profiles.insert(
            wide.ssid.clone(),
            WifiProfile {
                last_manual_success: earlier,
                ..saved
            },
        );
        assert_eq!(pick(&[home.clone(), wide.clone()], &profiles), Some(wide.clone()));

        // Respect auto-connect disabled.
        profiles.get_mut(&wide.ssid).unwrap().auto_connect = false;
        assert_eq!(pick(&[home.clone(), wide.clone()], &profiles), Some(home.clone()));
        assert_eq!(pick(std::slice::from_ref(&wide), &profiles), None);

        // A saved protected profile must not auto-join an open lookalike.
        let open_twin = WifiAp::new(home.ssid.clone(), "cc", 44, -40, "open");
        assert_eq!(
            pick(&[open_twin.clone(), same24.clone()], &profiles),
            Some(same24.clone())
        );
        assert_eq!(pick(std::slice::from_ref(&open_twin), &profiles), None);

        // Explicit choice by name uses the same safe band preference.
        assert_eq!(
            for_name(&[same24.clone(), home.clone()], Some(&saved), None),
            Some(&home)
        );
        assert_eq!(
            for_name(&[same24.clone(), weak.clone()], Some(&saved), None),
            Some(&same24)
        );
        // Explicit protected profile avoids an open lookalike.
        assert_eq!(for_name(std::slice::from_ref(&open_twin), Some(&saved), None), None);

        // Raw PSK is not a WPA3-SAE passphrase.
        let mut sae = home.clone();
        sae.security = "wpa3-sae".into();
        profiles.insert(
            home.ssid.clone(),
            WifiProfile {
                has_passphrase: false,
                has_psk: true,
                ..saved
            },
        );
        assert_eq!(
            pick(&[sae.clone(), same24.clone()], &profiles),
            Some(same24.clone())
        );
        let raw_psk = "a".repeat(64);
        assert_eq!(
            for_name(&[sae.clone(), same24.clone()], None, Some(&raw_psk)),
            Some(&same24)
        );

        // All unsupported scan rows still have a diagnostic.
        let mut wep = home.clone();
        wep.security = "wep".into();
        assert_eq!(
            for_name(&[wep], Some(&saved), None).map(|ap| ap.security.as_str()),
            Some("wep")
        );
    }

    #[test]
    fn wapi_credentials_do_not_follow_an_ssid_across_protocols() {
        let both = [
            WifiAp::new("home", "aa", 36, -40, "wpa2-psk"),
            WifiAp::new("home", "bb", 6, -60, "wapi-psk"),
        ];
        let profile = WifiProfile { wapi: true, ..saved_wpa() };
        assert!(can_use(&both[1], &profile));
        assert!(!can_use(&both[0], &profile));
        assert!(!can_use(&both[1], &saved_wpa()));
        assert!(!can_use(&both[1], &WifiProfile { open: true, ..profile }));
        assert!(!is_joinable("wapi-unsupported"));
        for bytes in [8, 63, 64] {
            let input = "a".repeat(bytes);
            assert!(for_name(&both, None, Some(&input)).is_none());
        }
        assert_eq!(automatic(&both, |_| Some(profile), |_| false), Some(&both[1]));
        assert!(automatic(&both[..1], |_| Some(profile), |_| false).is_none());
    }

    #[test]
    fn open_and_owe_credential_family_rules() {
        let open_ap = WifiAp::new("cafe", "11:22:33:44:55:66", 36, -65, "open");
        let owe_ap = WifiAp::new("cafe", "11:22:33:44:55:67", 6, -50, "owe");
        let wpa_ap = WifiAp::new("cafe", "11:22:33:44:55:68", 44, -60, "wpa2-psk");

        let open_profile = WifiProfile {
            auto_connect: true,
            wapi: false,
            open: true,
            has_passphrase: false,
            has_psk: false,
            last_success: 10,
            last_manual_success: 0,
        };
        assert!(can_use(&open_ap, &open_profile));
        assert!(can_use(&owe_ap, &open_profile));
        assert!(!can_use(&wpa_ap, &open_profile));

        // Without profile or password, strongest joinable AP determines open vs protected family.
        assert_eq!(
            for_name(&[open_ap.clone(), owe_ap.clone(), wpa_ap.clone()], None, None),
            Some(&open_ap) // owe is strongest (-50, open family), then best_band picks adequate 5 GHz open_ap!
        );

        // Explicit new passphrase filters out open APs and prefers adequate 5 GHz WPA.
        assert_eq!(
            for_name(
                &[open_ap.clone(), owe_ap.clone(), wpa_ap.clone()],
                None,
                Some("supersecret")
            ),
            Some(&wpa_ap)
        );
    }

    #[test]
    fn cooldown_and_bssid_key_normalization() {
        let t0 = Instant::now();
        assert!(!is_cooling_down(None, t0));
        assert!(is_cooling_down(Some(t0), t0 + Duration::from_secs(119)));
        assert!(!is_cooling_down(Some(t0), t0 + FAILED_AP_COOLDOWN));

        let a = WifiAp::new("net", "aa:bb:cc:dd:ee:ff", 36, -60, "wpa2-psk");
        let b = WifiAp::new("net", "AA:BB:CC:DD:EE:FF", 36, -60, "wpa2-psk");
        assert_eq!(a.key(), b.key());
    }
}
