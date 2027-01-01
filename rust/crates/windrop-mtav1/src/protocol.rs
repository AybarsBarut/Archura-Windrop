// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Pure MTA v1 BLE discovery parsing, brand identification, and packet accumulation.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Primary MTA v1 BLE advertisement service UUID (`00003331-0000-1000-8000-008123456789`).
pub const UUID_ADV_3331_U128: u128 = 0x00003331_0000_1000_8000_008123456789;
/// Alternate standard Bluetooth SIG base UUID (`00003331-0000-1000-8000-00805f9b34fb`).
pub const UUID_ADV_3331_ALT_U128: u128 = 0x00003331_0000_1000_8000_00805f9b34fb;
/// MTA v2 GATT service UUID (`00009999-0000-1000-8000-00805f9b34fb`), used for v2 dedup.
pub const UUID_SVC_9999_U128: u128 = 0x00009999_0000_1000_8000_00805f9b34fb;
/// MTA v2 GATT write characteristic UUID (`00009896-0000-1000-8000-00805f9b34fb`), required for v2 dedup.
pub const UUID_CHAR_9896_U128: u128 = 0x00009896_0000_1000_8000_00805f9b34fb;
/// MTA v2 GATT read characteristic UUID (`00009897-0000-1000-8000-00805f9b34fb`), required for v2 dedup.
pub const UUID_CHAR_9897_U128: u128 = 0x00009897_0000_1000_8000_00805f9b34fb;
/// MTA v1 GATT service UUID (`00009955-0000-1000-8000-00805f9b34fb`).
pub const UUID_SVC_9955_U128: u128 = 0x00009955_0000_1000_8000_00805f9b34fb;
/// MTA v1 GATT DeviceInfo read characteristic UUID (`00009954-0000-1000-8000-00805f9b34fb`).
pub const UUID_CHAR_9954_U128: u128 = 0x00009954_0000_1000_8000_00805f9b34fb;

pub const ADV_SERVICE_UUID: Uuid = Uuid::from_u128(UUID_ADV_3331_U128);
pub const ADV_SERVICE_UUID_ALT: Uuid = Uuid::from_u128(UUID_ADV_3331_ALT_U128);

/// Our brand frame, as CatShare sends it: 5 GHz capable, no vendor claimed.
pub const BRAND_FRAME_UUID16: u16 = 0x01FF;
/// CatShare and Xiaomi name frame.
pub const SCAN_RESPONSE_UUID16: u16 = 0xFFFF;
/// Minimum length of the `0xFFFF` scan-response payload (`[0..8]` reserved, `[8..10]` ID, `[10..]` name, `[last]` flags).
pub const SCAN_RESPONSE_MIN_LEN: usize = 11;
/// Standard `0xFFFF` scan-response payload length defined by MTA.
pub const SCAN_RESPONSE_LEN: usize = 27;

/// The brand frame and the name frame, in the CatShare layout: both carry the
/// first two bytes of the sender id, padded with zeros.
///
/// v3.6.8 sent the Meizu layout instead (UUID `0x0100`, ten id digits before the
/// name). Honor then listed the PC under two garbage characters, after showing
/// its name correctly with this layout in v3.6.7 (#735). Meizu receivers read
/// only bytes 10..25, which are the same in both.
pub fn discovery_frames(name: &str) -> ([u8; 6], [u8; SCAN_RESPONSE_LEN]) {
    let id = crate::crypto::sender_id();
    let mut code = [0; 2];
    hex::decode_to_slice(&id[..4], &mut code).expect("the sender id is hex");
    let mut prefix = [0; 6];
    let mut response = [0; SCAN_RESPONSE_LEN];
    prefix[..2].copy_from_slice(&code);
    response[8..10].copy_from_slice(&code);
    let name = name.trim();
    let mut end = name.len().min(15);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    response[10..10 + end].copy_from_slice(&name.as_bytes()[..end]);
    response[26] = 1;
    (prefix, response)
}

pub const PARTIAL_STALE_AGE: Duration = Duration::from_secs(30);

/// Metadata extracted from the 6-byte `0x01XX` / `0x00XX` brand service data section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrandAdvInfo {
    pub supports_5ghz: bool,
    pub brand_id: u8,
    pub brand: &'static str,
    pub random_prefix: [u8; 6],
}

/// Metadata extracted from the `0xFFFF` scan-response payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanResponseInfo {
    pub sender_raw: u16,
    pub sender_id: String,
    pub name: String,
    pub flags: u8,
    pub supports_5ghz: bool,
}

/// Complete MTA v1 peer sighting ready to emit to Windrop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtaV1Sighting {
    pub ble_address: u64,
    pub peer_id: String,
    pub name: String,
    pub model: String,
    pub brand_id: Option<u8>,
    pub brand: &'static str,
    pub supports_5ghz: bool,
    pub rssi: i16,
    pub seen_at: Instant,
}

/// Raw BLE advertisement frame fed into [`MtaV1Accumulator`].
#[derive(Debug, Clone)]
pub struct RawBleFrame<'a> {
    pub ble_address: u64,
    pub rssi: i16,
    pub local_name: Option<&'a str>,
    pub service_uuids: &'a [Uuid],
    pub service_data_16: &'a [(u16, &'a [u8])],
}

/// Map the 1-byte MTA brand identifier to a canonical OEM display label.
pub const fn brand_name(id: u8) -> &'static str {
    match id {
        11 => "realme",
        10..=19 => "OPPO",
        20..=29 => "vivo",
        30..=39 => "Xiaomi",
        41..=45 => "OnePlus",
        50..=59 => "Meizu",
        60..=69 => "ZTE",
        70..=75 => "Samsung",
        80..=89 => "Honor",
        90..=99 => "ASUS",
        100..=109 => "Lenovo",
        255 => "PC",
        _ => "MTA v1",
    }
}

const fn is_known_brand_id(id: u8) -> bool {
    matches!(id, 10..=19 | 20..=29 | 30..=39 | 41..=45 | 50..=59 | 60..=69 | 70..=75 | 80..=89 | 90..=99 | 100..=109 | 255)
}

/// Returns `true` if `uuid` is a known MTA v1 advertisement UUID (`0x3331`).
pub fn is_mta_v1_adv_uuid(uuid: Uuid) -> bool {
    uuid == ADV_SERVICE_UUID || uuid == ADV_SERVICE_UUID_ALT
}

/// Returns `true` when AD type `0x16` sections contain OPPO / OnePlus / realme MTA v2 (`0x3333` / `0x3334`).
pub fn is_v2_adv_service_data(service_data_16: &[(u16, &[u8])]) -> bool {
    service_data_16
        .iter()
        .any(|(uuid16, _)| *uuid16 == 0x3333 || *uuid16 == 0x3334)
}

/// Parse an AD Type `0x16` (16-bit Service Data) section into `(uuid16, payload)`.
pub fn parse_service_data_16(section: &[u8]) -> Option<(u16, &[u8])> {
    if section.len() < 2 {
        return None;
    }
    let uuid16 = u16::from_le_bytes([section[0], section[1]]);
    Some((uuid16, &section[2..]))
}

/// Parse a six-byte prefix carried under the (capability flags, brand) UUID.
pub fn parse_brand_service_data(uuid16: u16, payload: &[u8]) -> Option<BrandAdvInfo> {
    if payload.len() != 6 {
        return None;
    }
    let high = (uuid16 >> 8) as u8;
    let brand_id = uuid16 as u8;
    // Unbranded MTA-rs peers (brand zero) need the 3331 marker as well.
    if brand_id == 0 && (high > 3 || !payload.iter().all(u8::is_ascii_hexdigit)) {
        return None;
    }
    // Standard MTA uses high byte 0x00 / 0x01; Xiaomi HyperOS extends high byte flags
    // (e.g. 0x1B1E on Mi 10S where low byte 30=Xiaomi and bit 0=5GHz).
    let is_standard = high <= 1 || brand_id == 0;
    let is_known_oem_extended = (high & 0xE0) == 0 && is_known_brand_id(brand_id);
    if !is_standard && !is_known_oem_extended {
        return None;
    }
    let mut random_prefix = [0u8; 6];
    random_prefix.copy_from_slice(payload);
    Some(BrandAdvInfo {
        supports_5ghz: (high & 0x01) != 0,
        brand_id,
        brand: brand_name(brand_id),
        random_prefix,
    })
}

fn clean_device_name(raw: &str) -> String {
    let mut cleaned: String = raw
        .chars()
        .filter(|ch| !ch.is_control() || *ch == '\t')
        .collect();
    if cleaned.ends_with('\t') {
        cleaned.pop();
        cleaned.push('…');
    }
    cleaned.replace('\t', " ").trim().to_owned()
}

/// Parse the `0xFFFF` scan-response payload (`27` bytes standard, `>= 11` minimum).
pub fn parse_scan_response_data(payload: &[u8]) -> Option<ScanResponseInfo> {
    if payload.len() < SCAN_RESPONSE_MIN_LEN {
        return None;
    }
    let sender_raw = u16::from_be_bytes([payload[8], payload[9]]);
    // A binary short ID is used by CatShare. Native phones carry a 10-byte
    // hex suffix. Using only its final two ASCII characters collapses 40 bits
    // of identity into 8 and can redirect a send to a different nearby phone.
    let sender_id = if payload[..10].iter().all(u8::is_ascii_hexdigit) {
        String::from_utf8_lossy(&payload[..10]).to_ascii_lowercase()
    } else {
        format!("{sender_raw:04x}")
    };

    let flag_index = payload.len() - 1;
    let raw_name = &payload[10..flag_index];
    let nul_pos = raw_name
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(raw_name.len());
    let name_slice = &raw_name[..nul_pos];
    let name = match std::str::from_utf8(name_slice) {
        Ok(valid) => clean_device_name(valid),
        Err(_) => {
            let lossy = String::from_utf8_lossy(name_slice);
            let stripped = clean_device_name(&lossy);
            if stripped.chars().all(|c| c == '\u{FFFD}' || c.is_whitespace()) {
                String::new()
            } else {
                stripped
            }
        }
    };

    let flags = payload[flag_index];
    Some(ScanResponseInfo {
        sender_raw,
        sender_id,
        name,
        flags,
        supports_5ghz: (flags & 0x01) != 0,
    })
}

#[derive(Debug, Clone)]
struct PartialSighting {
    has_mta_uuid: bool,
    brand_info: Option<BrandAdvInfo>,
    scan_resp: Option<ScanResponseInfo>,
    local_name: Option<String>,
    rssi: i16,
    updated_at: Instant,
}

/// Accumulates split primary-advertisement and scan-response packets per `ble_address`.
#[derive(Debug, Default)]
pub struct MtaV1Accumulator {
    partials: HashMap<u64, PartialSighting>,
}

impl MtaV1Accumulator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.partials.clear();
    }

    pub fn evict_stale(&mut self, now: Instant, max_age: Duration) {
        self.partials
            .retain(|_, partial| now.saturating_duration_since(partial.updated_at) <= max_age);
    }

    /// Ingest one BLE advertisement frame and return a complete [`MtaV1Sighting`]
    /// once the address is confirmed MTA v1 and has scan-response identity metadata.
    pub fn ingest(&mut self, frame: &RawBleFrame<'_>, now: Instant) -> Option<MtaV1Sighting> {
        self.evict_stale(now, PARTIAL_STALE_AGE);

        if is_v2_adv_service_data(frame.service_data_16) {
            self.partials.remove(&frame.ble_address);
            return None;
        }

        let frame_has_mta_uuid = frame
            .service_uuids
            .iter()
            .copied()
            .any(is_mta_v1_adv_uuid);
        let mut frame_brand = None;
        let mut frame_scan_resp = None;

        for (uuid16, payload) in frame.service_data_16 {
            if *uuid16 == SCAN_RESPONSE_UUID16 || payload.len() == SCAN_RESPONSE_LEN {
                if let Some(parsed) = parse_scan_response_data(payload) {
                    frame_scan_resp = Some(parsed);
                }
            } else if let Some(brand) = parse_brand_service_data(*uuid16, payload) {
                frame_brand = Some(brand);
            }
        }

        if !frame_has_mta_uuid
            && frame_brand.is_none()
            && frame_scan_resp.is_none()
            && !self.partials.contains_key(&frame.ble_address)
        {
            return None;
        }

        let entry = self
            .partials
            .entry(frame.ble_address)
            .or_insert_with(|| PartialSighting {
                has_mta_uuid: false,
                brand_info: None,
                scan_resp: None,
                local_name: None,
                rssi: frame.rssi,
                updated_at: now,
            });

        entry.rssi = frame.rssi;
        entry.updated_at = now;
        if frame_has_mta_uuid {
            entry.has_mta_uuid = true;
        }
        if let Some(brand) = frame_brand {
            entry.brand_info = Some(brand);
        }
        if let Some(scan_resp) = frame_scan_resp {
            entry.scan_resp = Some(scan_resp);
        }
        if let Some(local) = frame.local_name.map(clean_device_name).filter(|s| !s.is_empty()) {
            entry.local_name = Some(local);
        }

        let is_mta = entry.has_mta_uuid
            || entry.brand_info.as_ref().is_some_and(|b| b.brand_id != 0);
        if !is_mta {
            return None;
        }

        let scan_resp = entry.scan_resp.as_ref()?;
        let (brand_id, brand, brand_5ghz) = match &entry.brand_info {
            Some(b) => (Some(b.brand_id), b.brand, b.supports_5ghz),
            None => (None, "MTA v1", scan_resp.supports_5ghz),
        };

        let name = if !scan_resp.name.is_empty() {
            scan_resp.name.clone()
        } else if let Some(local) = &entry.local_name {
            local.clone()
        } else if brand == "MTA v1" {
            format!("MTA-{}", scan_resp.sender_id)
        } else {
            format!("{brand} Phone")
        };

        let peer_id = if scan_resp.sender_raw != 0 {
            format!("mtav1:{}", scan_resp.sender_id)
        } else {
            let digest = Sha256::digest(
                format!("{}|{brand}", name.trim().to_ascii_lowercase()).as_bytes(),
            );
            format!("mtav1:n:{}", hex::encode(&digest[..6]))
        };

        let model = if brand == "MTA v1" {
            "MTA v1".to_string()
        } else {
            format!("{brand} · MTA v1")
        };

        Some(MtaV1Sighting {
            ble_address: frame.ble_address,
            peer_id,
            name,
            model,
            brand_id,
            brand,
            supports_5ghz: brand_5ghz || scan_resp.supports_5ghz,
            rssi: entry.rssi,
            seen_at: now,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_frames_use_the_catshare_layout_and_fit_a_legacy_packet() {
        let (prefix, scan) = discovery_frames("魅族手机测试设备");
        let code = &crate::crypto::sender_id()[..4];
        assert_eq!(hex::encode(&prefix[..2]), code);
        assert_eq!(&prefix[2..], &[0; 4]);
        assert_eq!(&scan[..8], &[0; 8]);
        assert_eq!(hex::encode(&scan[8..10]), code);
        // The only part phones read: 15 bytes of UTF-8, no cut character.
        assert_eq!(std::str::from_utf8(&scan[10..25]).unwrap(), "魅族手机测");
        assert_eq!(&scan[25..], &[0, 1]);
        let seen = parse_scan_response_data(&scan).unwrap();
        assert_eq!((seen.sender_id.as_str(), seen.name.as_str()), (code, "魅族手机测"));
        let (_, scan) = discovery_frames("  a魅族手机测试  ");
        assert_eq!(&scan[10..25], "a魅族手机\0\0".as_bytes());

        // An AD section is length + type + 16-bit UUID + data, 31 bytes at most.
        assert!(4 + prefix.len() <= 31);
        assert_eq!(4 + scan.len(), 31);
        let brand = parse_brand_service_data(BRAND_FRAME_UUID16, &prefix).unwrap();
        assert!(brand.supports_5ghz);
    }

    #[test]
    fn meizu_split_discovery_keeps_phones_apart() {
        let (_, mut scan) = discovery_frames("魅族手机测试设备");
        let mut acc = MtaV1Accumulator::new();
        let now = Instant::now();
        for (address, tail) in [(1, b"bf15cf42e0"), (2, b"af15cf42e0")] {
            scan[..10].copy_from_slice(tail);
            let result = acc.ingest(&RawBleFrame {
                ble_address: address, rssi: -47, local_name: None,
                service_uuids: &[ADV_SERVICE_UUID],
                service_data_16: &[(0x0332, b"c67802"), (0x0100, &scan)],
            }, now).unwrap();
            assert_eq!(result.brand, "Meizu");
            assert_eq!(result.peer_id, format!("mtav1:{}", String::from_utf8_lossy(tail)));
        }
    }

    fn make_scan_resp(sender_id: u16, name: &[u8], flags: u8) -> Vec<u8> {
        let mut buf = vec![0u8; SCAN_RESPONSE_LEN];
        let id = sender_id.to_be_bytes();
        buf[8] = id[0];
        buf[9] = id[1];
        let copy_len = name.len().min(SCAN_RESPONSE_LEN - 11);
        buf[10..10 + copy_len].copy_from_slice(&name[..copy_len]);
        buf[SCAN_RESPONSE_LEN - 1] = flags;
        buf
    }

    #[test]
    fn parses_split_active_scan_across_brands() {
        let mut acc = MtaV1Accumulator::new();
        let t0 = Instant::now();

        // Primary advertisement: vivo (brand 22 = 0x16, 5 GHz = 0x0116)
        let prefix = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        assert!(acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0x1122_3344_5566,
                    rssi: -58,
                    local_name: None,
                    service_uuids: &[ADV_SERVICE_UUID],
                    service_data_16: &[(0x0116, &prefix)],
                },
                t0,
            )
            .is_none());

        // Scan response: 0xFFFF with sender_id 0x80ff and name
        let sr = make_scan_resp(0x80FF, b"vivo X100", 0x01);
        let sighting = acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0x1122_3344_5566,
                    rssi: -55,
                    local_name: None,
                    service_uuids: &[],
                    service_data_16: &[(0xFFFF, &sr)],
                },
                t0 + Duration::from_millis(20),
            )
            .expect("merged vivo sighting");
        assert_eq!(sighting.peer_id, "mtav1:80ff");
        assert_eq!(sighting.name, "vivo X100");
        assert_eq!(sighting.brand, "vivo");
        assert_eq!(sighting.model, "vivo · MTA v1");
        assert!(sighting.supports_5ghz);

        // Honor (brand 81 = 0x51) & Meizu (brand 50 = 0x32)
        assert_eq!(brand_name(81), "Honor");
        assert_eq!(brand_name(50), "Meizu");
        assert_eq!(brand_name(31), "Xiaomi");
        assert_eq!(brand_name(100), "Lenovo");
        assert_eq!(brand_name(72), "Samsung");
    }

    #[test]
    fn parses_3331_without_brand_section_as_generic_mta_v1() {
        let mut acc = MtaV1Accumulator::new();
        let t0 = Instant::now();
        let sr = make_scan_resp(0x1234, b"NIO Phone", 0x01);
        let sighting = acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0xAA00_BB11_CC22,
                    rssi: -61,
                    local_name: None,
                    service_uuids: &[ADV_SERVICE_UUID],
                    service_data_16: &[(0xFFFF, &sr)],
                },
                t0,
            )
            .expect("NIO phone sighting without 0x01XX");
        assert_eq!(sighting.peer_id, "mtav1:1234");
        assert_eq!(sighting.brand, "MTA v1");
        assert_eq!(sighting.model, "MTA v1");
        assert_eq!(sighting.name, "NIO Phone");
    }

    #[test]
    fn fast_path_skips_v2_3333_3334_service_data() {
        assert!(is_v2_adv_service_data(&[(0x3333, b"abc")]));
        assert!(is_v2_adv_service_data(&[(0x3334, b"OnePlus 12")]));
        assert!(!is_v2_adv_service_data(&[(0x0116, b"123456")]));

        let mut acc = MtaV1Accumulator::new();
        let t0 = Instant::now();
        let prefix = [1, 2, 3, 4, 5, 6];
        let _ = acc.ingest(
            &RawBleFrame {
                ble_address: 0x7788_99AA_BBCC,
                rssi: -50,
                local_name: None,
                service_uuids: &[ADV_SERVICE_UUID],
                service_data_16: &[(0x010A, &prefix)],
            },
            t0,
        );
        // Once v2 0x3333 arrives on the same address, partial state is dropped.
        assert!(acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0x7788_99AA_BBCC,
                    rssi: -50,
                    local_name: None,
                    service_uuids: &[],
                    service_data_16: &[(0x3333, b"abcdef-r-1-0-11-9")],
                },
                t0 + Duration::from_millis(5),
            )
            .is_none());
        let sr = make_scan_resp(0x4321, b"OnePlus 12", 0x01);
        assert!(acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0x7788_99AA_BBCC,
                    rssi: -50,
                    local_name: None,
                    service_uuids: &[],
                    service_data_16: &[(0xFFFF, &sr)],
                },
                t0 + Duration::from_millis(10),
            )
            .is_none());
    }

    #[test]
    fn sanitizes_empty_or_control_names_and_handles_zero_sender_id() {
        let mut acc = MtaV1Accumulator::new();
        let t0 = Instant::now();
        let prefix = [9, 8, 7, 6, 5, 4];
        let sr = make_scan_resp(0x0000, b"\x00\x01\x02\x00", 0x00);
        let sighting = acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0x1020_3040_5060,
                    rssi: -65,
                    local_name: None,
                    service_uuids: &[ADV_SERVICE_UUID_ALT],
                    service_data_16: &[(0x0051, &prefix), (0xFFFF, &sr)],
                },
                t0,
            )
            .expect("fallback name sighting");
        assert_eq!(sighting.name, "Honor Phone");
        assert!(sighting.peer_id.starts_with("mtav1:n:"));
        assert_eq!(sighting.model, "Honor · MTA v1");
    }

    #[test]
    fn evicts_stale_partial_entries() {
        let mut acc = MtaV1Accumulator::new();
        let t0 = Instant::now();
        let prefix = [1, 2, 3, 4, 5, 6];
        let _ = acc.ingest(
            &RawBleFrame {
                ble_address: 0xCAFE_BABE_0001,
                rssi: -60,
                local_name: None,
                service_uuids: &[ADV_SERVICE_UUID],
                service_data_16: &[(0x0116, &prefix)],
            },
            t0,
        );
        // After 31 s, partial entry was evicted, so a bare 0xFFFF without brand/3331 is ignored.
        let sr = make_scan_resp(0x9999, b"vivo", 0x01);
        assert!(acc
            .ingest(
                &RawBleFrame {
                    ble_address: 0xCAFE_BABE_0001,
                    rssi: -60,
                    local_name: None,
                    service_uuids: &[],
                    service_data_16: &[(0xFFFF, &sr)],
                },
                t0 + Duration::from_secs(31),
            )
            .is_none());
    }
}
