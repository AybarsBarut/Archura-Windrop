// SPDX-License-Identifier: GPL-2.0-only
//! Headless WinRT BLE / GATT / RFCOMM platform layer (`QuickShareBluetooth`,
//! `Wake`, `MtaEngine::ScanDiagnosticsAsync`, `ModuleBluetooth` + `ModuleLinks`).

pub mod diag;
pub mod plugin;
pub mod quickshare;
pub mod wake;

pub use diag::{scan_mta_diagnostics, scan_mta_diagnostics_secs, MtaDiagReport};
pub use plugin::PluginBleProxy;
pub use quickshare::{
    start_quickshare_ble, QuickShareBleHandle, QuickShareBlePeer, FAST_INIT_SERVICE_DATA,
};
pub use wake::{
    airdrop_ble_short_hashes, start_apple_wake_watcher, start_apple_wake_watcher_with_filter,
    WakeHandle, WakePolicy,
};

#[cfg(windows)]
pub(crate) mod winrt_util {
    use windows::core::GUID;
    use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    pub fn ensure_mta() {
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    }

    pub fn buffer_from_bytes(bytes: &[u8]) -> windows::core::Result<IBuffer> {
        let w = DataWriter::new()?;
        if !bytes.is_empty() {
            w.WriteBytes(bytes)?;
        }
        w.DetachBuffer()
    }

    pub fn bytes_from_buffer(buf: &IBuffer) -> windows::core::Result<Vec<u8>> {
        let len = buf.Length()? as usize;
        if len == 0 {
            return Ok(Vec::new());
        }
        let mut out = vec![0u8; len];
        DataReader::FromBuffer(buf)?.ReadBytes(&mut out)?;
        Ok(out)
    }

    pub fn guid_to_string(g: &GUID) -> String {
        format!(
            "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
            g.data1,
            g.data2,
            g.data3,
            g.data4[0],
            g.data4[1],
            g.data4[2],
            g.data4[3],
            g.data4[4],
            g.data4[5],
            g.data4[6],
            g.data4[7],
        )
    }

    pub fn parse_guid(s: &str) -> Option<GUID> {
        let clean = s.trim().trim_matches(['{', '}']);
        let parts: Vec<&str> = clean.split('-').collect();
        if parts.len() != 5
            || parts[0].len() != 8
            || parts[1].len() != 4
            || parts[2].len() != 4
            || parts[3].len() != 4
            || parts[4].len() != 12
        {
            return None;
        }
        let d1 = u32::from_str_radix(parts[0], 16).ok()?;
        let d2 = u16::from_str_radix(parts[1], 16).ok()?;
        let d3 = u16::from_str_radix(parts[2], 16).ok()?;
        let d4_hi = u16::from_str_radix(parts[3], 16).ok()?.to_be_bytes();
        let d4_lo = hex::decode(parts[4]).ok()?;
        if d4_lo.len() != 6 {
            return None;
        }
        Some(GUID::from_values(
            d1,
            d2,
            d3,
            [
                d4_hi[0], d4_hi[1], d4_lo[0], d4_lo[1], d4_lo[2], d4_lo[3], d4_lo[4], d4_lo[5],
            ],
        ))
    }
}

pub fn format_mac(addr: u64) -> String {
    format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        (addr >> 40) & 0xFF,
        (addr >> 32) & 0xFF,
        (addr >> 24) & 0xFF,
        (addr >> 16) & 0xFF,
        (addr >> 8) & 0xFF,
        addr & 0xFF,
    )
}

pub fn parse_mac(text: &str) -> Option<u64> {
    let clean: String = text
        .trim()
        .trim_matches(['(', ')'])
        .chars()
        .filter(|c| *c != ':' && *c != '-')
        .collect();
    if clean.len() != 12 {
        return None;
    }
    let addr = u64::from_str_radix(&clean, 16).ok()?;
    if addr == 0 {
        None
    } else {
        Some(addr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_format_and_parse_roundtrip() {
        let mac = 0x0A1B_2C3D_4E5Fu64;
        assert_eq!(format_mac(mac), "0A:1B:2C:3D:4E:5F");
        assert_eq!(parse_mac("0a:1b:2c:3d:4e:5f"), Some(mac));
        assert_eq!(parse_mac("(0A-1B-2C-3D-4E-5F)"), Some(mac));
        assert_eq!(parse_mac("00:00:00:00:00:00"), None);
        assert_eq!(parse_mac("invalid"), None);
    }
}
