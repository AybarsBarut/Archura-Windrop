// SPDX-License-Identifier: GPL-2.0-only
//! Read-only MTA BLE & GATT diagnostic scan matching `MtaEngine::ScanDiagnosticsAsync`
//! (`app/Windrop.Core/Protocols/MtaEngine.cs`, lines 37–177).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DEFAULT_SCAN_SECONDS: u64 = 8;

/// Redacted BLE + GATT diagnostic report for MTA troubleshooting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtaDiagReport {
    pub text: String,
    pub adapter_available: bool,
    pub captured_count: usize,
}

impl fmt::Display for MtaDiagReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl AsRef<str> for MtaDiagReport {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

fn timestamp_banner() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!("unix:{secs}")
}

/// Runs the default 8-second MTA BLE + GATT diagnostic scan (`MtaEngine::ScanDiagnosticsAsync`).
pub async fn scan_mta_diagnostics() -> MtaDiagReport {
    scan_mta_diagnostics_secs(DEFAULT_SCAN_SECONDS).await
}

/// Runs an MTA BLE + GATT diagnostic scan for `seconds`.
#[cfg(windows)]
pub async fn scan_mta_diagnostics_secs(seconds: u64) -> MtaDiagReport {
    use crate::ble::winrt_util::{bytes_from_buffer, ensure_mta, guid_to_string};
    use windows::core::GUID;
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
        BluetoothLEScanningMode,
    };
    use windows::Devices::Bluetooth::{
        BluetoothAdapter, BluetoothCacheMode, BluetoothLEDevice,
    };
    use windows::Devices::Bluetooth::GenericAttributeProfile::GattCommunicationStatus;
    use windows::Foundation::TypedEventHandler;

    const UUID_ADV_3331: GUID = GUID::from_u128(0x00003331_0000_1000_8000_008123456789);
    const KNOWN_VENDORS: &[u16] = &[
        0x038F, 0x027D, 0x079A, 0x0075, 0x00E0, 0x004C, 0x0528, 0x0664,
    ];

    fn short_uuid(g: &GUID) -> String {
        let s = guid_to_string(g);
        if s.ends_with("-0000-1000-8000-00805f9b34fb") && s.len() >= 8 {
            s[4..8].to_string()
        } else {
            s
        }
    }

    let handle = tokio::task::spawn_blocking(move || -> MtaDiagReport {
        ensure_mta();
        let mut out = String::new();
        out.push_str(&format!(
            "windrop MTA BLE Diagnostic Report ({})\n",
            timestamp_banner()
        ));
        out.push_str("Privacy: device names and Bluetooth MAC addresses are redacted.\n\n");

        let adapter = BluetoothAdapter::GetDefaultAsync()
            .ok()
            .and_then(|op| op.get().ok());
        let Some(adapter) = adapter else {
            out.push_str("Adapter: NONE\n");
            return MtaDiagReport {
                text: out,
                adapter_available: false,
                captured_count: 0,
            };
        };

        let le = adapter.IsLowEnergySupported().unwrap_or(false);
        let periph = adapter.IsPeripheralRoleSupported().unwrap_or(false);
        let ext = adapter.IsExtendedAdvertisingSupported().unwrap_or(false);
        let max_len = adapter.MaxAdvertisementDataLength().unwrap_or(0);
        out.push_str(&format!(
            "Adapter: LE={le}, Peripheral={periph}, ExtAdv={ext}, MaxAdvLen={max_len}\n\n"
        ));

        let addr_map = Arc::new(Mutex::new(HashMap::<u64, usize>::new()));
        let records = Arc::new(Mutex::new(BTreeMap::<String, String>::new()));
        let mta_addresses = Arc::new(Mutex::new(HashMap::<u64, String>::new()));

        let watcher = match BluetoothLEAdvertisementWatcher::new() {
            Ok(w) => w,
            Err(e) => {
                out.push_str(&format!("Watcher unavailable: {e}\n"));
                return MtaDiagReport {
                    text: out,
                    adapter_available: true,
                    captured_count: 0,
                };
            }
        };
        let _ = watcher.SetScanningMode(BluetoothLEScanningMode::Active);
        let _ = watcher.SetAllowExtendedAdvertisements(true);

        let addr_map_cb = addr_map.clone();
        let records_cb = records.clone();
        let mta_cb = mta_addresses.clone();

        let _ = watcher.Received(&TypedEventHandler::<
            BluetoothLEAdvertisementWatcher,
            BluetoothLEAdvertisementReceivedEventArgs,
        >::new(move |_, args| {
            let Some(e) = args else { return Ok(()) };
            let Ok(bt_addr) = e.BluetoothAddress() else {
                return Ok(());
            };
            let alias = {
                let mut map = addr_map_cb.lock().unwrap();
                let next = map.len() + 1;
                *map.entry(bt_addr).or_insert(next)
            };
            let Ok(adv) = e.Advertisement() else {
                return Ok(());
            };
            let mut parts: Vec<String> = Vec::new();
            let mut interesting = false;

            if let Ok(uuids) = adv.ServiceUuids() {
                for u in uuids {
                    if u == UUID_ADV_3331 {
                        parts.push("SvcUUID=3331(MTA-v1)".into());
                        interesting = true;
                        mta_cb
                            .lock()
                            .unwrap()
                            .entry(bt_addr)
                            .or_insert_with(|| "v1-3331".into());
                    } else {
                        parts.push(format!("SvcUUID={}", short_uuid(&u)));
                    }
                }
            }

            if let Ok(sections) = adv.GetSectionsByType(0x16) {
                for sec in sections {
                    let Ok(buf) = sec.Data() else { continue };
                    let Ok(raw) = bytes_from_buffer(&buf) else {
                        continue;
                    };
                    if raw.len() < 2 {
                        continue;
                    }
                    let u16_id = u16::from_le_bytes([raw[0], raw[1]]);
                    let p = &raw[2..];
                    interesting = true;
                    if u16_id == 0x3333 {
                        let id = String::from_utf8_lossy(p).trim_end_matches('\0').to_string();
                        let fields: Vec<&str> = id.split('-').collect();
                        let safe = if fields.len() >= 2 {
                            format!("<id:{}ch>-{}", fields[0].len(), fields[1..].join("-"))
                        } else {
                            format!("len={}", p.len())
                        };
                        parts.push(format!("SD[3333]({}B)={safe}", p.len()));
                        mta_cb
                            .lock()
                            .unwrap()
                            .entry(bt_addr)
                            .or_insert_with(|| "v2-3333".into());
                    } else if u16_id == 0x3334 {
                        parts.push(format!("SD[3334]({}B)=<redacted-name>", p.len()));
                        mta_cb
                            .lock()
                            .unwrap()
                            .entry(bt_addr)
                            .or_insert_with(|| "v2-3334".into());
                    } else if u16_id == 0xFFFF && p.len() == 27 {
                        parts.push(format!("SD[FFFF](27B,tail=0x{:02X})=<redacted-v1-name>", p[26]));
                        mta_cb
                            .lock()
                            .unwrap()
                            .entry(bt_addr)
                            .or_insert_with(|| "v1-FFFF".into());
                    } else if p.len() == 6 && (u16_id >> 8) <= 1 {
                        parts.push(format!(
                            "SD[0x{u16_id:04X}](6B,5G={},brand={})",
                            u16_id >> 8,
                            u16_id & 0xFF
                        ));
                        mta_cb
                            .lock()
                            .unwrap()
                            .entry(bt_addr)
                            .or_insert_with(|| "v1-01XX".into());
                    } else {
                        let head = hex::encode_upper(&p[..p.len().min(4)]);
                        parts.push(format!("SD[0x{u16_id:04X}]({}B,head={head})", p.len()));
                    }
                }
            }

            if let Ok(mfgs) = adv.ManufacturerData() {
                for m in mfgs {
                    let Ok(cid) = m.CompanyId() else { continue };
                    if !KNOWN_VENDORS.contains(&cid) {
                        continue;
                    }
                    let d = m
                        .Data()
                        .ok()
                        .and_then(|b| bytes_from_buffer(&b).ok())
                        .unwrap_or_default();
                    interesting = true;
                    let head = hex::encode_upper(&d[..d.len().min(4)]);
                    parts.push(format!("Mfg[0x{cid:04X}]({}B,head={head})", d.len()));
                }
            }

            if !interesting {
                return Ok(());
            }
            let rssi = e.RawSignalStrengthInDBm().unwrap_or(0);
            let adv_type = e.AdvertisementType().map(|t| format!("{t:?}")).unwrap_or_default();
            let key = format!("dev#{alias}:{adv_type}:{}", parts.join("|"));
            let line = format!(
                "dev#{alias:<3} RSSI={rssi:>4} {adv_type:<22} | {}",
                parts.join(" ; ")
            );
            records_cb.lock().unwrap().entry(key).or_insert(line);
            Ok(())
        }));

        if watcher.Start().is_ok() {
            std::thread::sleep(Duration::from_secs(seconds));
            let _ = watcher.Stop();
        }

        let captured: Vec<String> = {
            let map = records.lock().unwrap();
            map.values().cloned().collect()
        };
        let captured_count = captured.len();
        out.push_str(&format!("--- Captured Advertisements ({captured_count}) ---\n"));
        for line in captured {
            out.push_str(&line);
            out.push('\n');
        }

        out.push_str("\n--- Read-only GATT Service UUIDs (MTA candidates) ---\n");
        let candidates: Vec<(u64, String)> = {
            let map = mta_addresses.lock().unwrap();
            map.iter().take(3).map(|(k, v)| (*k, v.clone())).collect()
        };
        let aliases = addr_map.lock().unwrap().clone();
        for (addr, tag) in candidates {
            let alias = aliases.get(&addr).copied().unwrap_or(0);
            let probe: Result<Vec<String>, String> = (|| {
                let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)
                    .map_err(|e| format!("{e}"))?
                    .get()
                    .map_err(|e| format!("{e}"))?;
                let svcs_res = dev
                    .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
                    .map_err(|e| format!("{e}"))?
                    .get()
                    .map_err(|e| format!("{e}"))?;
                let status = svcs_res.Status().map_err(|e| format!("{e}"))?;
                let services = svcs_res.Services().map_err(|e| format!("{e}"))?;
                let mut lines = vec![format!(
                    "dev#{alias} ({tag}): status={status:?}, services={}",
                    services.Size().unwrap_or(0)
                )];
                if status == GattCommunicationStatus::Success {
                    for svc in services {
                        let su = svc.Uuid().map(|g| short_uuid(&g)).unwrap_or_default();
                        let ch_list = svc
                            .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)
                            .ok()
                            .and_then(|op| op.get().ok())
                            .and_then(|res| res.Characteristics().ok())
                            .map(|chs| {
                                chs.into_iter()
                                    .map(|c| {
                                        let cu = c
                                            .Uuid()
                                            .map(|g| {
                                                let s = guid_to_string(&g);
                                                if s.ends_with("-0000-1000-8000-00805f9b34fb")
                                                    && s.len() >= 8
                                                {
                                                    s[4..8].to_string()
                                                } else {
                                                    s.chars().take(8).collect()
                                                }
                                            })
                                            .unwrap_or_default();
                                        let props = c
                                            .CharacteristicProperties()
                                            .map(|p| format!("{p:?}"))
                                            .unwrap_or_default();
                                        format!("{cu}({props})")
                                    })
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            })
                            .unwrap_or_default();
                        lines.push(format!("  svc {su}: {ch_list}"));
                    }
                }
                Ok(lines)
            })();

            match probe {
                Ok(lines) => {
                    for l in lines {
                        out.push_str(&l);
                        out.push('\n');
                    }
                }
                Err(err) => {
                    out.push_str(&format!("dev#{alias} ({tag}): gatt probe skipped ({err})\n"));
                }
            }
        }

        MtaDiagReport {
            text: out,
            adapter_available: true,
            captured_count,
        }
    });

    handle.await.unwrap_or_else(|e| MtaDiagReport {
        text: format!("MTA diagnostic scan panicked: {e}\n"),
        adapter_available: false,
        captured_count: 0,
    })
}

#[cfg(not(windows))]
pub async fn scan_mta_diagnostics_secs(_seconds: u64) -> MtaDiagReport {
    MtaDiagReport {
        text: "MTA diagnostics only supported on Windows\n".into(),
        adapter_available: false,
        captured_count: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scan_mta_diagnostics_zero_secs_completes_cleanly() {
        let report = scan_mta_diagnostics_secs(0).await;
        assert!(report.text.contains("windrop MTA BLE Diagnostic Report"));
        assert!(report.text.contains("Privacy: device names and Bluetooth MAC addresses are redacted."));
    }
}
