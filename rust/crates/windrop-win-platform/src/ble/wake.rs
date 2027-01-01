// SPDX-License-Identifier: GPL-2.0-only
//! On-demand AirDrop BLE wake watcher (`app/Windrop.Core/Networking/Wake.cs`).
//!
//! Listens passively for Apple company ID `0x004C` advertisements whose first byte is
//! type `0x05` (AirDrop sheet open), debounced at 15 seconds.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const APPLE_COMPANY_ID: u16 = 0x004C;
const AIRDROP_ADV_TYPE: u8 = 0x05;
const DEBOUNCE: Duration = Duration::from_secs(15);

/// Policy controlling whether a passive Apple AirDrop (`0x05`) BLE advertisement
/// may wake the on-demand Wi-Fi radio (#613).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WakePolicy {
    /// Receiving is disabled (`Discoverable=false` or `Receive=off`). Never wake.
    #[default]
    Off,
    /// Open to everyone: any Apple AirDrop `0x05` advertisement may wake.
    Everyone,
    /// Contacts-only mode: wake only when at least one non-zero 2-byte hash slot
    /// in the `0x05` payload matches the owner's Apple ID or imported contacts.
    Contacts(HashSet<[u8; 2]>),
}

impl WakePolicy {
    pub fn is_enabled(&self) -> bool {
        !matches!(self, Self::Off)
    }

    pub fn allows_airdrop_ble(&self, payload: &[u8]) -> bool {
        match self {
            Self::Off => false,
            Self::Everyone => payload.first().copied() == Some(AIRDROP_ADV_TYPE),
            Self::Contacts(allowed) => {
                if payload.first().copied() != Some(AIRDROP_ADV_TYPE) {
                    return false;
                }
                if allowed.is_empty() {
                    return true;
                }
                let Some(slots) = airdrop_ble_short_hashes(payload) else {
                    return false;
                };
                slots
                    .iter()
                    .any(|slot| *slot != [0, 0] && allowed.contains(slot))
            }
        }
    }
}

/// Extracts the four 2-byte truncated SHA-256 contact hashes from an Apple
/// AirDrop (`0x05`) BLE manufacturer-data payload:
/// `[0x05, 0x12, 0x00*8, version, h0[2], h1[2], h2[2], h3[2], 0x00]`.
pub fn airdrop_ble_short_hashes(bytes: &[u8]) -> Option<[[u8; 2]; 4]> {
    if bytes.first().copied() != Some(AIRDROP_ADV_TYPE) || bytes.len() < 19 {
        return None;
    }
    Some([
        [bytes[11], bytes[12]],
        [bytes[13], bytes[14]],
        [bytes[15], bytes[16]],
        [bytes[17], bytes[18]],
    ])
}

/// Active Apple BLE wake watcher handle; stops automatically on drop.
pub struct WakeHandle {
    #[cfg(windows)]
    watcher: Option<windows::Devices::Bluetooth::Advertisement::BluetoothLEAdvertisementWatcher>,
    started: bool,
}

impl WakeHandle {
    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn stop(&mut self) {
        #[cfg(windows)]
        if let Some(w) = self.watcher.take() {
            let _ = w.Stop();
        }
        self.started = false;
    }
}

impl Drop for WakeHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts a passive WinRT `BluetoothLEAdvertisementWatcher` listening for Apple
/// `0x004C` type `0x05` advertisements and invoking `on_nearby()` (15s debounce).
#[cfg(windows)]
pub fn start_apple_wake_watcher<F>(on_nearby: F) -> WakeHandle
where
    F: Fn() + Send + Sync + 'static,
{
    start_apple_wake_watcher_with_filter(|_| true, on_nearby)
}

/// Like [`start_apple_wake_watcher`], but runs `accept(&bytes)` on the raw Apple
/// `0x05` payload *before* updating the 15-second debounce so filtered packets
/// (e.g. `Discoverable=false` or non-contact devices in `Receive=contacts` mode)
/// never wake the radio or block subsequent legitimate wakeups.
#[cfg(windows)]
pub fn start_apple_wake_watcher_with_filter<P, F>(accept: P, on_nearby: F) -> WakeHandle
where
    P: Fn(&[u8]) -> bool + Send + Sync + 'static,
    F: Fn() + Send + Sync + 'static,
{
    use crate::ble::winrt_util::{buffer_from_bytes, bytes_from_buffer, ensure_mta};
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementFilter, BluetoothLEAdvertisementReceivedEventArgs,
        BluetoothLEAdvertisementWatcher, BluetoothLEManufacturerData, BluetoothLEScanningMode,
    };
    use windows::Foundation::TypedEventHandler;

    ensure_mta();
    let accept = Arc::new(accept);
    let cb = Arc::new(on_nearby);
    let last_hit = Arc::new(Mutex::new(None::<Instant>));

    let try_start = || -> windows::core::Result<BluetoothLEAdvertisementWatcher> {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        watcher.SetScanningMode(BluetoothLEScanningMode::Passive)?;

        if let Ok(filter) = BluetoothLEAdvertisementFilter::new() {
            if let (Ok(adv), Ok(buf)) = (filter.Advertisement(), buffer_from_bytes(&[AIRDROP_ADV_TYPE]))
            {
                if let (Ok(list), Ok(mfg)) = (
                    adv.ManufacturerData(),
                    BluetoothLEManufacturerData::Create(APPLE_COMPANY_ID, &buf),
                ) {
                    let _ = list.Append(&mfg);
                    let _ = watcher.SetAdvertisementFilter(&filter);
                }
            }
        }

        let accept_inner = accept.clone();
        let cb_inner = cb.clone();
        let last_inner = last_hit.clone();
        watcher.Received(&TypedEventHandler::<
            BluetoothLEAdvertisementWatcher,
            BluetoothLEAdvertisementReceivedEventArgs,
        >::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let Ok(adv) = args.Advertisement() else {
                return Ok(());
            };
            let Ok(mfgs) = adv.ManufacturerData() else {
                return Ok(());
            };
            for m in mfgs {
                if m.CompanyId().ok() != Some(APPLE_COMPANY_ID) {
                    continue;
                }
                let Ok(data) = m.Data() else { continue };
                let Ok(bytes) = bytes_from_buffer(&data) else {
                    continue;
                };
                if bytes.first().copied() != Some(AIRDROP_ADV_TYPE) {
                    continue;
                }
                if !accept_inner(&bytes) {
                    continue;
                }
                let now = Instant::now();
                let mut guard = last_inner.lock().unwrap();
                if guard.is_some_and(|prev| now.saturating_duration_since(prev) < DEBOUNCE) {
                    return Ok(());
                }
                *guard = Some(now);
                drop(guard);
                cb_inner();
                return Ok(());
            }
            Ok(())
        }))?;

        watcher.Start()?;
        Ok(watcher)
    };

    match try_start() {
        Ok(w) => WakeHandle {
            watcher: Some(w),
            started: true,
        },
        Err(_) => WakeHandle {
            watcher: None,
            started: false,
        },
    }
}

#[cfg(not(windows))]
pub fn start_apple_wake_watcher<F>(_on_nearby: F) -> WakeHandle
where
    F: Fn() + Send + Sync + 'static,
{
    WakeHandle { started: false }
}

#[cfg(not(windows))]
pub fn start_apple_wake_watcher_with_filter<P, F>(_accept: P, _on_nearby: F) -> WakeHandle
where
    P: Fn(&[u8]) -> bool + Send + Sync + 'static,
    F: Fn() + Send + Sync + 'static,
{
    WakeHandle { started: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_airdrop_payload(slots: [[u8; 2]; 4]) -> Vec<u8> {
        let mut p = vec![0x05, 0x12];
        p.extend_from_slice(&[0; 8]);
        p.push(0x01);
        for s in slots {
            p.extend_from_slice(&s);
        }
        p.push(0x00);
        p
    }

    #[test]
    fn start_and_drop_wake_watcher_is_safe() {
        let mut handle = start_apple_wake_watcher(|| {});
        handle.stop();
        assert!(!handle.is_started());
    }

    #[test]
    fn wake_policy_filters_off_and_contacts_only_payloads() {
        let stranger = sample_airdrop_payload([[0xaa, 0xbb], [0xcc, 0xdd], [0, 0], [0, 0]]);
        let friend = sample_airdrop_payload([[0x12, 0x34], [0x56, 0x78], [0, 0], [0, 0]]);
        let empty = sample_airdrop_payload([[0, 0], [0, 0], [0, 0], [0, 0]]);

        assert!(!WakePolicy::Off.allows_airdrop_ble(&friend));
        assert!(!WakePolicy::Off.allows_airdrop_ble(&stranger));

        assert!(WakePolicy::Everyone.allows_airdrop_ble(&stranger));
        assert!(WakePolicy::Everyone.allows_airdrop_ble(&empty));
        assert!(!WakePolicy::Everyone.allows_airdrop_ble(&[0x09, 0x06]));

        let mut contacts = HashSet::new();
        contacts.insert([0x56, 0x78]);
        let policy = WakePolicy::Contacts(contacts);
        assert!(policy.allows_airdrop_ble(&friend));
        assert!(!policy.allows_airdrop_ble(&stranger));
        assert!(!policy.allows_airdrop_ble(&empty));
        assert!(!policy.allows_airdrop_ble(&[0x05, 0x02, 0x00]));
    }
}
