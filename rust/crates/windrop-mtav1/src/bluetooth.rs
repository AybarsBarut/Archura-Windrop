// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Windows WinRT BLE Active Scan worker for MTA v1 discovery and v2 deduplication.

use windrop_transfer::adverts::AdvertHealth;
use crate::ble_peripheral::BlePeripheral;
use crate::crypto::{
    generate_random_psk, generate_random_ssid, sender_id, BleSecurity, DeviceInfo, P2pInfo,
    CATSHARE_COMPAT_VERSION, CHAR_P2P_UUID,
};
use crate::offer_resend::{deliver, OfferResend, NEVER_JOINED};
use crate::protocol::{
    is_v2_adv_service_data, parse_service_data_16, MtaV1Accumulator, MtaV1Sighting, RawBleFrame,
    UUID_CHAR_9896_U128, UUID_CHAR_9897_U128, UUID_CHAR_9954_U128, UUID_SVC_9955_U128,
    UUID_SVC_9999_U128,
};
use crate::transfer::{
    prepare_urls_zip, prepare_zip, receive_from_peer, ReceiveOutcome, SendOutcome, SenderServer,
    ServiceRadioGate,
};
use windrop_transfer::names::is_sendable_url;
use crate::wfd::{
    list_wifi_adapters, wait_for_active_adapter_diff, wait_for_wfd_adapters_down,
    wait_for_wifi_adapter_present, WifiDirectAp,
};
use crate::wifi_sta::WifiStaSession;
use crate::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use uuid::Uuid;
use windows::core::GUID;
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEAdvertisementWatcherStatus, BluetoothLEScanningMode,
};
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCommunicationStatus, GattDeviceService, GattSession, GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothAddressType, BluetoothCacheMode, BluetoothLEDevice,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

const MIN_RSSI: i16 = -90;
const PEER_TTL: Duration = Duration::from_secs(15);
const V2_CACHE_TTL: Duration = Duration::from_secs(120);
const V1_CACHE_TTL: Duration = Duration::from_secs(60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_CONCURRENT_PROBES: usize = 2;
fn sleep_cancellable(dur: Duration, cancel: &AtomicBool) -> std::result::Result<(), String> {
    let deadline = Instant::now() + dur;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        thread::sleep(deadline.saturating_duration_since(now).min(Duration::from_millis(100)));
    }
}

fn merge_polled_device_info(cached: &DeviceInfo, mut polled: DeviceInfo) -> DeviceInfo {
    if polled.mac.is_empty() && !cached.mac.is_empty() {
        polled.mac.clone_from(&cached.mac);
    }
    if polled.key.is_none() && cached.key.is_some() {
        polled.key.clone_from(&cached.key);
    }
    polled
}

enum Input {
    Command(Value),
    Adv {
        ble_address: u64,
        addr_type: Option<BluetoothAddressType>,
        rssi: i16,
        local_name: Option<String>,
        service_uuids: Vec<Uuid>,
        service_data_16_raw: Vec<Vec<u8>>,
    },
    Probed {
        ble_address: u64,
        addr_type: Option<BluetoothAddressType>,
        is_v2: bool,
        sighting: MtaV1Sighting,
    },
    IncomingP2p(P2pInfo),
    Quit,
}

fn read_buffer_bytes(buf: &IBuffer) -> windows::core::Result<Vec<u8>> {
    let len = buf.Length()? as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u8; len];
    DataReader::FromBuffer(buf)?.ReadBytes(&mut out)?;
    Ok(out)
}

fn start_watcher(tx: SyncSender<Input>) -> windows::core::Result<BluetoothLEAdvertisementWatcher> {
    let watcher = BluetoothLEAdvertisementWatcher::new()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
    let _ = watcher.SetAllowExtendedAdvertisements(true);
    watcher.Received(&TypedEventHandler::<
        BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementReceivedEventArgs,
    >::new(move |_, args| {
        let Some(e) = args else {
            return Ok(());
        };
        let rssi = e.RawSignalStrengthInDBm().unwrap_or(-127);
        if rssi < MIN_RSSI {
            return Ok(());
        }
        let ble_address = e.BluetoothAddress()?;
        let addr_type = e
            .BluetoothAddressType()
            .ok()
            .filter(|at| *at != BluetoothAddressType::Unspecified);
        let adv = e.Advertisement()?;
        let local_name = adv
            .LocalName()
            .ok()
            .map(|s| s.to_string_lossy())
            .filter(|s| !s.trim().is_empty());

        let mut service_uuids = Vec::new();
        if let Ok(uuids) = adv.ServiceUuids() {
            for g in uuids {
                service_uuids.push(Uuid::from_u128(g.to_u128()));
            }
        }

        let mut service_data_16_raw = Vec::new();
        if let Ok(sections) = adv.GetSectionsByType(0x16) {
            for sec in sections {
                if let Ok(buf) = sec.Data() {
                    if let Ok(bytes) = read_buffer_bytes(&buf) {
                        if bytes.len() >= 2 {
                            service_data_16_raw.push(bytes);
                        }
                    }
                }
            }
        }

        if !service_uuids.is_empty() || !service_data_16_raw.is_empty() {
            let _ = tx.try_send(Input::Adv {
                ble_address,
                addr_type,
                rssi,
                local_name,
                service_uuids,
                service_data_16_raw,
            });
        }
        Ok(())
    }))?;
    watcher.Start()?;
    Ok(watcher)
}

/// Checks whether `ble_address` exposes a complete MTA v2 GATT service (`0x9999` with both
/// `0x9896` write and `0x9897` read characteristics). Older ColorOS devices such as OPPO R15
/// expose `0x9999` without those characteristics and must fall back to MTA v1.
/// Times out cleanly so unresponsive devices (e.g. #316) still surface as MTA v1.
fn probe_has_v2_gatt(ble_address: u64) -> bool {
    let (done_tx, done_rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
            let _ = done_tx.send(false);
            return;
        }
        let found = (|| -> windows::core::Result<bool> {
            let dev = BluetoothLEDevice::FromBluetoothAddressAsync(ble_address)?.get()?;
            let res = dev
                .GetGattServicesForUuidWithCacheModeAsync(
                    GUID::from_u128(UUID_SVC_9999_U128),
                    BluetoothCacheMode::Uncached,
                )?
                .get()?;
            let mut is_v2 = false;
            if res.Status()? == GattCommunicationStatus::Success {
                if let Some(service) = res.Services()?.into_iter().next() {
                    let chars_res = service
                        .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)?
                        .get()?;
                    if chars_res.Status()? == GattCommunicationStatus::Success {
                        let write_uuid = GUID::from_u128(UUID_CHAR_9896_U128);
                        let read_uuid = GUID::from_u128(UUID_CHAR_9897_U128);
                        let mut has_write = false;
                        let mut has_read = false;
                        for ch in chars_res.Characteristics()? {
                            if let Ok(u) = ch.Uuid() {
                                if u == write_uuid {
                                    has_write = true;
                                } else if u == read_uuid {
                                    has_read = true;
                                }
                            }
                        }
                        is_v2 = has_write && has_read;
                        if !is_v2 {
                            eprintln!(
                                "mtav1: {ble_address:012x} has GATT 0x9999 without v2 chars 0x9896/0x9897, keeping as v1"
                            );
                        }
                    }
                    let _ = service.Close();
                }
            }
            let _ = dev.Close();
            Ok(is_v2)
        })()
        .unwrap_or(false);
        let _ = done_tx.send(found);
    });
    done_rx.recv_timeout(PROBE_TIMEOUT).unwrap_or(false)
}

struct PeerRecord {
    seen_at: Instant,
    ble_address: u64,
    addr_type: Option<BluetoothAddressType>,
    name: String,
    model: String,
    unsupported: bool,
}

fn parse_arg(args: &[String], flag: &str) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == flag {
            if let Some(val) = iter.next().filter(|s| !s.trim().is_empty()) {
                return Some(val.trim().to_owned());
            }
        }
    }
    None
}

fn parse_device_name(args: &[String]) -> String {
    parse_arg(args, "--name").unwrap_or_else(|| {
        std::env::var("COMPUTERNAME")
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Windows".to_owned())
    })
}

fn parse_save_folder(args: &[String]) -> PathBuf {
    if let Some(dir) = parse_arg(args, "--folder") {
        return PathBuf::from(dir);
    }
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Downloads")
}

struct ActiveJob {
    cancel: Arc<AtomicBool>,
    answer_tx: Option<SyncSender<bool>>,
}

struct ReceiveContext {
    rx_id: String,
    p2p: P2pInfo,
    save_folder: PathBuf,
    take_all: bool,
    cancel: Arc<AtomicBool>,
    rx_busy: Arc<AtomicBool>,
    radio_gate: Arc<ServiceRadioGate>,
    jobs: Arc<Mutex<HashMap<String, ActiveJob>>>,
}

fn asked_files_payload(file_name: &str, file_count: usize) -> Vec<String> {
    let count = file_count.clamp(1, 1024);
    vec![file_name.to_owned(); count]
}

fn run_receive_job(ctx: ReceiveContext, ask_rx: mpsc::Receiver<bool>) {
    let _ = init_winrt_mta();
    eprintln!(
        "mtav1: rx incoming P2pInfo id={} ssid_len={} port={}",
        ctx.rx_id, ctx.p2p.ssid.len(), ctx.p2p.port
    );
    struct BusyGuard {
        rx_id: String,
        rx_busy: Arc<AtomicBool>,
    }
    impl Drop for BusyGuard {
        fn drop(&mut self) {
            println!(
                "{}",
                json!({"event": "busy", "id": self.rx_id, "on": false})
            );
            println!(
                "{}",
                json!({"event": "radio_need", "id": self.rx_id, "on": false})
            );
            self.rx_busy.store(false, Ordering::Release);
        }
    }
    println!(
        "{}",
        json!({"event": "busy", "id": ctx.rx_id, "on": true})
    );
    println!(
        "{}",
        json!({"event": "radio_need", "id": ctx.rx_id, "on": true})
    );
    let _busy = BusyGuard {
        rx_id: ctx.rx_id.clone(),
        rx_busy: Arc::clone(&ctx.rx_busy),
    };

    match ctx
        .radio_gate
        .wait_until_windows_owns_wifi(&ctx.cancel, Duration::from_secs(15))
    {
        Ok(true) => {
            let _ = wait_for_wifi_adapter_present(&ctx.cancel, Duration::from_secs(8));
            if ctx.cancel.load(Ordering::Relaxed) {
                ctx.jobs.lock().unwrap().remove(&ctx.rx_id);
                return;
            }
            thread::sleep(Duration::from_millis(500));
        }
        Ok(false) => {}
        Err(e) => {
            let reason = if ctx.cancel.load(Ordering::Relaxed) {
                "cancelled".to_owned()
            } else {
                e
            };
            println!(
                "{}",
                json!({"event": "lost", "id": ctx.rx_id, "rxStage": "setup", "reason": reason})
            );
            ctx.jobs.lock().unwrap().remove(&ctx.rx_id);
            return;
        }
    }

    let sta = match WifiStaSession::connect(&ctx.p2p.ssid, &ctx.p2p.psk, &ctx.cancel) {
        Ok(s) => s,
        Err(e) => {
            let reason = if ctx.cancel.load(Ordering::Relaxed) {
                "cancelled".to_owned()
            } else {
                e.reason
            };
            println!(
                "{}",
                json!({"event": "lost", "id": ctx.rx_id, "rxStage": e.stage, "reason": reason})
            );
            ctx.jobs.lock().unwrap().remove(&ctx.rx_id);
            return;
        }
    };

    let host = sta.gateway_ip.to_string();
    eprintln!("mtav1: rx sta ready id={} gw={host} port={}", ctx.rx_id, ctx.p2p.port);
    let ask_id = ctx.rx_id.clone();
    let folder_str = ctx.save_folder.to_string_lossy().into_owned();
    let take_all = ctx.take_all;
    let jobs_for_ask = Arc::clone(&ctx.jobs);
    let cancel_for_ask = Arc::clone(&ctx.cancel);
    let prog_id = ctx.rx_id.clone();

    let is_inline_offer = AtomicBool::new(false);
    let res = receive_from_peer(
        &host,
        ctx.p2p.port,
        &ctx.save_folder,
        &ctx.cancel,
        |offer| {
            is_inline_offer.store(offer.text_content.is_some(), Ordering::Relaxed);
            let waits = !take_all;
            let is_inline_url = offer
                .text_content
                .as_deref()
                .is_some_and(|t| is_sendable_url(t.trim()));
            let ask_payload = if is_inline_url {
                json!({
                    "event": "asked",
                    "id": ask_id,
                    "sender": offer.sender_name,
                    "model": "MTA v1",
                    "name": offer.file_name,
                    "count": 1,
                    "links": 1,
                    "files": [],
                    "total": offer.total_bytes,
                    "waits": waits
                })
            } else {
                json!({
                    "event": "asked",
                    "id": ask_id,
                    "sender": offer.sender_name,
                    "model": "MTA v1",
                    "name": offer.file_name,
                    "count": offer.file_count,
                    "files": asked_files_payload(&offer.file_name, offer.file_count),
                    "total": offer.total_bytes,
                    "waits": waits
                })
            };
            println!("{ask_payload}");
            if take_all {
                return true;
            }
            // Bound unattended prompts so temporary Wi-Fi STA and radio_need
            // cannot stay held indefinitely if the user misses the popup.
            let ask_deadline = Instant::now() + Duration::from_secs(60);
            loop {
                if cancel_for_ask.load(Ordering::Relaxed) || Instant::now() >= ask_deadline {
                    return false;
                }
                match ask_rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(decision) => return decision,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                }
            }
        },
        |done, total| {
            println!(
                "{}",
                json!({"event": "incoming", "id": prog_id, "done": done, "total": total})
            );
        },
    );

    drop(sta);
    let _ = jobs_for_ask.lock().unwrap().remove(&ctx.rx_id);

    match res {
        Ok(ReceiveOutcome::Stored(names)) => {
            if is_inline_offer.load(Ordering::Relaxed) {
                eprintln!("mtav1: rx outcome id={} stored=<inline-text>", ctx.rx_id);
            } else {
                eprintln!("mtav1: rx outcome id={} stored={names:?}", ctx.rx_id);
            }
            println!(
                "{}",
                json!({"event": "stored", "id": ctx.rx_id, "names": names, "folder": folder_str})
            );
        }
        Ok(ReceiveOutcome::Declined) => {
            eprintln!("mtav1: rx outcome id={} declined", ctx.rx_id);
            println!(
                "{}",
                json!({"event": "answered", "id": ctx.rx_id, "how": "declined"})
            );
        }
        Err(err) => {
            let reason = if ctx.cancel.load(Ordering::Relaxed) {
                "cancelled".to_owned()
            } else {
                err.reason
            };
            eprintln!(
                "mtav1: rx outcome id={} stage={} lost={reason}",
                ctx.rx_id, err.stage
            );
            println!(
                "{}",
                json!({"event": "lost", "id": ctx.rx_id, "rxStage": err.stage, "reason": reason})
            );
        }
    }
}

fn send_event(id: &str, state: &str, extra: Value) {
    let mut obj = serde_json::Map::new();
    obj.insert("event".into(), json!("send"));
    obj.insert("id".into(), json!(id));
    obj.insert("state".into(), json!(state));
    if let Value::Object(map) = extra {
        for (k, v) in map {
            obj.insert(k, v);
        }
    }
    println!("{}", Value::Object(obj));
}

fn init_winrt_mta() -> std::result::Result<(), String> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.or_else(|e| {
        if e.code().0 == 0x0000_0001u32 as i32 {
            Ok(())
        } else {
            Err(format!("WinRT initialization failed: {e}"))
        }
    })
}

fn open_ble_device(
    ble_address: u64,
    addr_type: Option<BluetoothAddressType>,
) -> std::result::Result<BluetoothLEDevice, String> {
    if let Some(at) = addr_type.filter(|at| *at != BluetoothAddressType::Unspecified) {
        if let Ok(dev) =
            BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(ble_address, at)
                .and_then(|op| op.get())
        {
            return Ok(dev);
        }
    }
    BluetoothLEDevice::FromBluetoothAddressAsync(ble_address)
        .map_err(|e| format!("FromBluetoothAddressAsync: {e}"))?
        .get()
        .map_err(|e| format!("connect BLE device: {e}"))
}

#[derive(Debug, PartialEq, Eq)]
enum ServiceMiss {
    Continue,
    Reopen,
    Enumerate,
    Denied,
}

// Reserve the third UUID query for a fresh link only if both earlier
// queries were unreachable (#633). A successful empty list can instead
// mean Windows needs full enumeration. Never retry a permission denial.
fn service_miss(
    attempt: u8,
    previous: Option<GattCommunicationStatus>,
    status: Option<GattCommunicationStatus>,
) -> ServiceMiss {
    match status {
        Some(GattCommunicationStatus::Unreachable) if attempt == 2 && previous == status => {
            ServiceMiss::Reopen
        }
        Some(GattCommunicationStatus::Unreachable | GattCommunicationStatus::Success) => {
            ServiceMiss::Continue
        }
        Some(GattCommunicationStatus::AccessDenied) => ServiceMiss::Denied,
        // Some stacks cannot filter by UUID even when full discovery works.
        _ => ServiceMiss::Enumerate,
    }
}

#[test]
fn only_two_consecutive_unreachable_service_queries_reopen_the_link() {
    let down = Some(GattCommunicationStatus::Unreachable);
    let empty = Some(GattCommunicationStatus::Success);
    assert_eq!(service_miss(1, None, down), ServiceMiss::Continue);
    assert_eq!(service_miss(2, down, down), ServiceMiss::Reopen);
    assert_eq!(service_miss(3, down, down), ServiceMiss::Continue);
    assert_eq!(service_miss(2, empty, down), ServiceMiss::Continue);
    assert_eq!(service_miss(2, down, empty), ServiceMiss::Continue);
    let denied = Some(GattCommunicationStatus::AccessDenied);
    assert_eq!(service_miss(2, down, denied), ServiceMiss::Denied);
    for error in [Some(GattCommunicationStatus::ProtocolError), None] {
        assert_eq!(service_miss(2, down, error), ServiceMiss::Enumerate);
    }
}

// Ok(None) requests a fresh link for the final UUID query, not a new budget.
fn discover_0x9955_service(
    dev: &BluetoothLEDevice,
    first_attempt: u8,
) -> std::result::Result<Option<GattDeviceService>, String> {
    let target = GUID::from_u128(UUID_SVC_9955_U128);
    let mut last_status = None;
    for attempt in first_attempt..=3u8 {
        let svc_res = dev
            .GetGattServicesForUuidWithCacheModeAsync(target, BluetoothCacheMode::Uncached)
            .map_err(|e| format!("GetGattServicesForUuidWithCacheModeAsync: {e}"))?
            .get()
            .map_err(|e| format!("discover GATT 0x9955: {e}"))?;
        let status = svc_res.Status().ok();
        let count = svc_res.Services().ok().and_then(|s| s.Size().ok()).unwrap_or(0);
        eprintln!("mtav1: gatt 0x9955 lookup attempt={attempt} status={status:?} count={count}");
        if status == Some(GattCommunicationStatus::Success) && count > 0 {
            return svc_res
                .Services()
                .map_err(|e| format!("Services(): {e}"))?
                .GetAt(0)
                .map(Some)
                .map_err(|e| format!("GetAt(0): {e}"));
        }
        match service_miss(attempt, last_status, status) {
            ServiceMiss::Reopen => return Ok(None),
            ServiceMiss::Denied => return Err("GATT 0x9955 access denied".into()),
            ServiceMiss::Enumerate => {
                last_status = status;
                break;
            }
            ServiceMiss::Continue => last_status = status,
        }
        if attempt < 3 {
            thread::sleep(Duration::from_millis(300));
        }
    }

    let full_res = dev
        .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
        .map_err(|e| format!("GetGattServicesWithCacheModeAsync: {e}"))?
        .get()
        .map_err(|e| format!("full GATT discovery: {e}"))?;
    let full_status = full_res.Status().ok();
    let mut matched = None;
    let mut total = 0u32;
    if full_status == Some(GattCommunicationStatus::Success) {
        if let Ok(svcs) = full_res.Services() {
            total = svcs.Size().unwrap_or(0);
            for i in 0..total {
                if let Ok(svc) = svcs.GetAt(i) {
                    if matched.is_none() && svc.Uuid().ok() == Some(target) {
                        matched = Some(svc);
                    } else {
                        let _ = svc.Close();
                    }
                }
            }
        }
    }
    eprintln!("mtav1: gatt full discovery status={full_status:?} count={total} found_9955={}", matched.is_some());
    matched.map(Some).ok_or_else(|| {
        format!("GATT 0x9955 service not available (uuid_status={last_status:?}, full_status={full_status:?})")
    })
}

// Retry only discovery while the peer is waking, not authorization/protocol
// errors (#633). `OfferResend` decides about writing the credentials again.
fn retry_unreachable(status: Option<GattCommunicationStatus>, attempt: u8) -> bool {
    attempt < 2 && status == Some(GattCommunicationStatus::Unreachable)
}

#[test]
fn characteristic_discovery_retry_is_bounded_and_transient_only() {
    let transient = Some(GattCommunicationStatus::Unreachable);
    assert!(retry_unreachable(transient, 0));
    assert!(retry_unreachable(transient, 1));
    assert!(!retry_unreachable(transient, 2));
    assert!(!retry_unreachable(Some(GattCommunicationStatus::AccessDenied), 0));
    assert!(!retry_unreachable(Some(GattCommunicationStatus::ProtocolError), 0));
    assert!(!retry_unreachable(None, 0));
}

fn resolve_characteristic(
    service: &GattDeviceService,
    uuid_u128: u128,
    label: &str,
) -> std::result::Result<GattCharacteristic, String> {
    // An empty result while the peer is waking is not a permanent absence.
    // Retry discovery only, never a write or a transfer.
    for attempt in 0..3 {
        let res = service
            .GetCharacteristicsForUuidWithCacheModeAsync(
                GUID::from_u128(uuid_u128), BluetoothCacheMode::Uncached,
            )
            .map_err(|e| format!("{label} lookup: {e}"))?
            .get()
            .map_err(|e| format!("{label} get: {e}"))?;
        let status = res.Status().ok();
        if retry_unreachable(status, attempt) {
            thread::sleep(Duration::from_millis(300));
            continue;
        }
        if status != Some(GattCommunicationStatus::Success) {
            return Err(format!("{label} lookup failed: {status:?}"));
        }
        let chars = res.Characteristics().map_err(|e| format!("{label} list: {e}"))?;
        if chars.Size().map_err(|e| format!("{label} size: {e}"))? > 0 {
            return chars.GetAt(0).map_err(|e| format!("{label} GetAt(0): {e}"));
        }
        if attempt < 2 { thread::sleep(Duration::from_millis(300)); }
    }
    Err(format!("{label} characteristic missing"))
}

fn read_device_info_from_char(
    status_char: &GattCharacteristic,
) -> std::result::Result<DeviceInfo, String> {
    let read_res = status_char
        .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
        .map_err(|e| format!("CHAR_STATUS read: {e}"))?
        .get()
        .map_err(|e| format!("CHAR_STATUS read get: {e}"))?;
    if read_res.Status().ok() != Some(GattCommunicationStatus::Success) {
        return Err(format!("CHAR_STATUS read failed: {:?}", read_res.Status()));
    }
    let buf = read_res.Value().map_err(|e| format!("Value(): {e}"))?;
    let raw = read_buffer_bytes(&buf).map_err(|e| format!("read buffer: {e}"))?;
    serde_json::from_slice(&raw).map_err(|e| format!("parse DeviceInfo: {e}"))
}

/// A single live group per transfer. Never send placeholder credentials or
/// derive the address from another Wi-Fi Direct virtual interface.
#[derive(Clone)]
struct GroupOffer {
    ssid: String,
    psk: String,
    mac: String,
    port: u16,
    freq: Option<u32>,
}

fn build_p2p_payload(
    peer_info: &DeviceInfo,
    group: &GroupOffer,
) -> std::result::Result<(Vec<u8>, bool), String> {
    if group.ssid.is_empty() || group.ssid.len() > 32
        || !(8..=63).contains(&group.psk.len()) || group.port == 0 || group.mac.is_empty()
    {
        return Err("Wi-Fi Direct group credentials unavailable".into());
    }
    if peer_info.state != 0 {
        return Err("MTA receiver busy".into());
    }
    let negotiated = match peer_info.key.as_deref() {
        Some(pk) if !pk.trim().is_empty() => Some(BleSecurity::new_compatible_with_peer(pk)?),
        _ => None,
    };
    let encode = |s: &str| match &negotiated {
        Some((_, cipher)) => cipher.encrypt(s),
        None => s.to_owned(),
    };
    let p2p_info = P2pInfo {
        id: Some(sender_id()),
        ssid: encode(&group.ssid),
        psk: encode(&group.psk),
        mac: encode(&group.mac),
        port: group.port,
        frequency: None,
        freq: group.freq,
        key: negotiated.as_ref().map(|(sec, _)| sec.encoded_public_key()),
        cat_share: peer_info.cat_share.map(|_| CATSHARE_COMPAT_VERSION),
    };
    let p2p_bytes =
        serde_json::to_vec(&p2p_info).map_err(|e| format!("serialize P2pInfo: {e}"))?;
    Ok((p2p_bytes, negotiated.is_some()))
}

fn write_p2p_to_char(
    p2p_char: &GattCharacteristic,
    p2p_bytes: &[u8],
) -> std::result::Result<(), String> {
    let writer = DataWriter::new().map_err(|e| format!("DataWriter: {e}"))?;
    writer
        .WriteBytes(p2p_bytes)
        .map_err(|e| format!("WriteBytes: {e}"))?;
    let write_buf = writer
        .DetachBuffer()
        .map_err(|e| format!("DetachBuffer: {e}"))?;
    let write_res = p2p_char
        .WriteValueWithResultAndOptionAsync(&write_buf, GattWriteOption::WriteWithResponse)
        .map_err(|e| format!("CHAR_P2P write: {e}"))?
        .get()
        .map_err(|e| format!("CHAR_P2P write get: {e}"))?;
    let write_status = write_res
        .Status()
        .map_err(|e| format!("GattWriteResult::Status: {e}"))?;
    if write_status != GattCommunicationStatus::Success {
        return Err(format!("CHAR_P2P write rejected: {write_status:?}"));
    }
    Ok(())
}

struct OpenGattHandles {
    ble_address: u64,
    addr_type: Option<BluetoothAddressType>,
    device: BluetoothLEDevice,
    session: Option<GattSession>,
    service: GattDeviceService,
    status_char: GattCharacteristic,
    p2p_char: GattCharacteristic,
    peer_info: DeviceInfo,
}

impl OpenGattHandles {
    fn connect(
        ble_address: u64,
        addr_type: Option<BluetoothAddressType>,
    ) -> std::result::Result<Self, String> {
        let mut first_attempt = 1;
        let (device, session, service) = loop {
            let device = open_ble_device(ble_address, addr_type)?;
            let session = device
                .BluetoothDeviceId()
                .and_then(|id| GattSession::FromDeviceIdAsync(&id))
                .and_then(|op| op.get())
                .ok();
            if let Some(ref s) = session {
                let _ = s.SetMaintainConnection(true);
            }
            let lookup = discover_0x9955_service(&device, first_attempt);
            if let Ok(Some(service)) = lookup {
                break (device, session, service);
            }
            if let Some(s) = session {
                let _ = s.Close();
            }
            let _ = device.Close();
            drop(device);
            if let Err(e) = lookup {
                return Err(e);
            }
            if first_attempt != 1 {
                return Err("GATT 0x9955 service unavailable after reopen".into());
            }
            first_attempt = 3;
            thread::sleep(Duration::from_millis(300));
        };

        let init_res = (|| -> std::result::Result<_, String> {
            let status_char = resolve_characteristic(&service, UUID_CHAR_9954_U128, "CHAR_STATUS")?;
            let p2p_char = resolve_characteristic(&service, CHAR_P2P_UUID.as_u128(), "CHAR_P2P")?;
            let peer_info = read_device_info_from_char(&status_char)?;
            if let Some(ref s) = session {
                if s.MaxPduSize().unwrap_or(23) <= 23 {
                    let mtu_deadline = Instant::now() + Duration::from_millis(400);
                    while s.MaxPduSize().unwrap_or(23) <= 23 && Instant::now() < mtu_deadline {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
            Ok((status_char, p2p_char, peer_info))
        })();

        let (status_char, p2p_char, peer_info) = match init_res {
            Ok(v) => v,
            Err(e) => {
                if let Some(s) = session {
                    let _ = s.Close();
                }
                let _ = service.Close();
                let _ = device.Close();
                return Err(e);
            }
        };

        let pdu = session.as_ref().and_then(|s| s.MaxPduSize().ok());
        eprintln!(
            "mtav1: gatt DeviceInfo state={} has_key={} cat_share={:?} pdu={pdu:?}",
            peer_info.state, peer_info.key.is_some(), peer_info.cat_share
        );

        Ok(Self {
            ble_address,
            addr_type,
            device,
            session,
            service,
            status_char,
            p2p_char,
            peer_info,
        })
    }

    fn reconnect(&mut self) -> std::result::Result<(), String> {
        if let Some(s) = self.session.take() {
            let _ = s.Close();
        }
        let _ = self.service.Close();
        let _ = self.device.Close();
        *self = Self::connect(self.ble_address, self.addr_type)?;
        Ok(())
    }

    fn write_p2p(&self, group: &GroupOffer) -> std::result::Result<(), String> {
        let pdu = self.session.as_ref().and_then(|s| s.MaxPduSize().ok());
        let (p2p_bytes, encrypted) = build_p2p_payload(&self.peer_info, group)?;
        eprintln!(
            "mtav1: gatt writing CHAR_P2P ssid_len={} psk_len={} freq={:?} bytes={} encrypted={encrypted} pdu={pdu:?}",
            group.ssid.len(), group.psk.len(), group.freq, p2p_bytes.len()
        );
        write_p2p_to_char(&self.p2p_char, &p2p_bytes)
    }

    /// False: the phone is acting on the first offer, so it is left alone.
    fn offer_again(
        &mut self,
        group: &GroupOffer,
        joined: &AtomicBool,
    ) -> std::result::Result<bool, String> {
        match read_device_info_from_char(&self.status_char) {
            Ok(info) => self.peer_info = merge_polled_device_info(&self.peer_info, info),
            Err(_) => self.reconnect()?,
        }
        if self.peer_info.state != 0 || joined.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.write_p2p(group).map(|()| true)
    }
}

impl Drop for OpenGattHandles {
    fn drop(&mut self) {
        if let Some(s) = self.session.take() {
            let _ = s.Close();
        }
        let _ = self.service.Close();
        let _ = self.device.Close();
    }
}

enum GattSessionCmd {
    ReadDeviceInfo {
        reply: mpsc::SyncSender<std::result::Result<DeviceInfo, String>>,
    },
    WriteP2p {
        group: GroupOffer,
        reply: mpsc::SyncSender<std::result::Result<(), String>>,
    },
    /// Write the same credentials again, without anyone waiting for it.
    OfferAgain {
        group: GroupOffer,
        attempt: u8,
        joined: Arc<AtomicBool>,
    },
}

struct PendingGattSession {
    open_rx: mpsc::Receiver<std::result::Result<(), String>>,
    cmd_tx: mpsc::Sender<GattSessionCmd>,
}

impl PendingGattSession {
    fn wait(self, cancel: &AtomicBool) -> std::result::Result<MtaGattSession, String> {
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(self.cmd_tx);
                return Err("cancelled".into());
            }
            match self.open_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Ok(())) => {
                    return Ok(MtaGattSession {
                        cmd_tx: Some(self.cmd_tx),
                    });
                }
                Ok(Err(e)) => return Err(e),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("GATT session thread exited unexpectedly".into());
                }
            }
        }
    }
}

struct MtaGattSession {
    cmd_tx: Option<mpsc::Sender<GattSessionCmd>>,
}

impl Drop for MtaGattSession {
    fn drop(&mut self) {
        drop(self.cmd_tx.take());
    }
}

impl MtaGattSession {
    fn spawn_open(ble_address: u64, addr_type: Option<BluetoothAddressType>) -> PendingGattSession {
        let (open_tx, open_rx) = mpsc::sync_channel(1);
        let (cmd_tx, cmd_rx) = mpsc::channel::<GattSessionCmd>();
        thread::Builder::new()
            .name("mtav1-gatt".to_owned())
            .spawn(move || {
                if let Err(e) = init_winrt_mta() {
                    let _ = open_tx.send(Err(e));
                    return;
                }
                let mut handles = match OpenGattHandles::connect(ble_address, addr_type) {
                    Ok(h) => {
                        let _ = open_tx.send(Ok(()));
                        h
                    }
                    Err(e) => {
                        let _ = open_tx.send(Err(e));
                        return;
                    }
                };
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        GattSessionCmd::ReadDeviceInfo { reply } => {
                            let res = match read_device_info_from_char(&handles.status_char) {
                                Ok(info) => {
                                    let merged = merge_polled_device_info(&handles.peer_info, info);
                                    handles.peer_info = merged.clone();
                                    Ok(merged)
                                }
                                Err(err) => {
                                    eprintln!(
                                        "mtav1: gatt in-place CHAR_STATUS read failed ({err}); reconnecting once"
                                    );
                                    handles.reconnect().map(|()| handles.peer_info.clone())
                                }
                            };
                            let _ = reply.send(res);
                        }
                        GattSessionCmd::WriteP2p { group, reply } => {
                            let res = match handles.write_p2p(&group) {
                                Err(err) if err.starts_with("CHAR_P2P write") => {
                                    eprintln!("mtav1: GATT write failed, reopening once: {err}");
                                    // Rebuild the payload with the fresh peer key.
                                    handles.reconnect().and_then(|()| handles.write_p2p(&group))
                                }
                                result => result,
                            };
                            if res.is_ok() {
                                thread::sleep(Duration::from_millis(150));
                            }
                            let _ = reply.send(res);
                        }
                        GattSessionCmd::OfferAgain { group, attempt, joined } => {
                            match handles.offer_again(&group, &joined) {
                                Ok(true) => eprintln!(
                                    "mtav1: phone has not joined; credentials sent again ({attempt})"
                                ),
                                Ok(false) => {}
                                Err(e) => eprintln!("mtav1: resend {attempt} skipped: {e}"),
                            }
                        }
                    }
                }
            })
            .expect("spawn mtav1-gatt thread");
        PendingGattSession { open_rx, cmd_tx }
    }

    fn read_device_info(&self) -> std::result::Result<DeviceInfo, String> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| "GATT session closed".to_owned())?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(GattSessionCmd::ReadDeviceInfo { reply: reply_tx })
            .map_err(|_| "GATT session thread disconnected".to_owned())?;
        reply_rx
            .recv()
            .map_err(|_| "GATT CHAR_STATUS read response lost".to_owned())?
    }

    fn write_p2p_credentials(&self, group: GroupOffer) -> std::result::Result<(), String> {
        let tx = self
            .cmd_tx
            .as_ref()
            .ok_or_else(|| "GATT session closed".to_owned())?;
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        tx.send(GattSessionCmd::WriteP2p {
            group,
            reply: reply_tx,
        })
        .map_err(|_| "GATT session thread disconnected".to_owned())?;
        reply_rx
            .recv()
            .map_err(|_| "GATT CHAR_P2P write response lost".to_owned())?
    }

    fn offer_again(&self, group: GroupOffer, attempt: u8, joined: &Arc<AtomicBool>) {
        if let Some(tx) = &self.cmd_tx {
            let joined = Arc::clone(joined);
            let _ = tx.send(GattSessionCmd::OfferAgain { group, attempt, joined });
        }
    }
}

enum OutgoingPayload {
    Files(Vec<PathBuf>),
    Urls(Vec<String>),
}

#[allow(clippy::too_many_arguments)]
fn run_send_job(
    id: String,
    ble_address: u64,
    addr_type: Option<BluetoothAddressType>,
    device_name: String,
    payload: OutgoingPayload,
    cancel: Arc<AtomicBool>,
    radio_gate: Arc<ServiceRadioGate>,
    stage: &mut &'static str,
) -> SendOutcome {
    struct SendBusyGuard {
        id: String,
    }
    impl Drop for SendBusyGuard {
        fn drop(&mut self) {
            println!("{}", json!({"event": "busy", "id": self.id, "on": false}));
        }
    }
    println!("{}", json!({"event": "busy", "id": id, "on": true}));
    let _busy = SendBusyGuard { id: id.clone() };

    if let Err(e) = init_winrt_mta() {
        return SendOutcome::Failed(e);
    }

    if cancel.load(Ordering::Relaxed) {
        return SendOutcome::Cancelled;
    }

    // Acquire the GATT session before Wi-Fi Direct starts using airtime.
    let pending_gatt = MtaGattSession::spawn_open(ble_address, addr_type);

    *stage = "handoff";
    let handback_waited = match radio_gate.wait_until_windows_owns_wifi(&cancel, Duration::from_secs(15)) {
        Ok(w) => w,
        Err(e) if e == "cancelled" => return SendOutcome::Cancelled,
        Err(e) => return SendOutcome::Failed(e),
    };

    *stage = "prepare";
    let prepared = match match payload {
        OutgoingPayload::Files(paths) => prepare_zip(&paths, &cancel),
        OutgoingPayload::Urls(urls) => prepare_urls_zip(&urls, &cancel),
    } {
        Ok(p) => p,
        Err(e) if e == "cancelled" => return SendOutcome::Cancelled,
        Err(e) => return SendOutcome::Failed(e),
    };
    let total_size = prepared.zip_len.max(1);

    if cancel.load(Ordering::Relaxed) {
        return SendOutcome::Cancelled;
    }
    if handback_waited {
        let _ = wait_for_wifi_adapter_present(&cancel, Duration::from_secs(8));
        if cancel.load(Ordering::Relaxed) {
            return SendOutcome::Cancelled;
        }
        thread::sleep(Duration::from_millis(500));
    }
    wait_for_wfd_adapters_down(Duration::from_secs(2));

    *stage = "gatt";
    let gatt_session = match pending_gatt.wait(&cancel) {
        Ok(s) => s,
        Err(e) if e == "cancelled" => return SendOutcome::Cancelled,
        Err(e) => return SendOutcome::Failed(e),
    };

    // A phone already transferring a file can briefly advertise a busy status.
    // Poll real status instead of sending Xiaomi a fictitious warm-up group.
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return SendOutcome::Cancelled;
        }
        match gatt_session.read_device_info() {
            Ok(info) if info.state == 0 => break,
            Ok(_) if Instant::now() >= deadline => return SendOutcome::Failed("MTA receiver busy".into()),
            Err(e) => return SendOutcome::Failed(e),
            _ => {
                if sleep_cancellable(Duration::from_millis(250), &cancel).is_err() {
                    return SendOutcome::Cancelled;
                }
            }
        }
    }

    *stage = "wifi-direct";
    let before = list_wifi_adapters();
    let req_ssid = generate_random_ssid();
    let req_psk = generate_random_psk();
    let retry_window = if handback_waited {
        Duration::from_secs(10)
    } else {
        Duration::from_secs(3)
    };
    let mut ap = match WifiDirectAp::start_with_retry(&req_ssid, &req_psk, &cancel, retry_window) {
        Ok(ap) => ap,
        Err(e) if e == "cancelled" => return SendOutcome::Cancelled,
        Err(e) => return SendOutcome::Failed(e),
    };
    let adapter = wait_for_active_adapter_diff(&before, &cancel, Duration::from_secs(8));
    if cancel.load(Ordering::Relaxed) {
        return SendOutcome::Cancelled;
    }
    let Some(local_mac) = adapter.p2p_mac else {
        return SendOutcome::Failed("no unambiguous active Wi-Fi Direct group".into());
    };

    let progress_id = id.clone();
    let Some(go_index) = adapter.if_index else {
        return SendOutcome::Failed("Wi-Fi Direct interface unavailable".into());
    };
    ap.remember_interface(go_index, &local_mac);
    let group_mac = local_mac.clone();
    *stage = "server";
    let server = match SenderServer::start(
        device_name,
        sender_id(),
        prepared,
        &adapter.ipv4_addrs,
        Arc::new(move |local| {
            let adapters = list_wifi_adapters();
            super::wfd::is_go_address(&adapters, go_index, local)
                && adapters.iter().any(|a| a.if_index == go_index && a.mac.as_ref() == Some(&group_mac))
        }),
        Arc::clone(&cancel),
        Arc::new(move |done, total| {
            send_event(
                &progress_id,
                "sending",
                json!({"done": done, "total": total}),
            );
        }),
    ) {
        Ok(s) => s,
        Err(e) => return SendOutcome::Failed(e),
    };
    let freq = crate::wifi_sta::group_frequency_mhz(go_index);
    eprintln!("mtav1: wfd group ready iface={go_index} freq={freq:?} port={}", server.port);

    if cancel.load(Ordering::Relaxed) {
        return SendOutcome::Cancelled;
    }

    *stage = "negotiate";
    let offer = GroupOffer {
        ssid: ap.ssid.clone(),
        psk: ap.psk.clone(),
        mac: local_mac,
        port: server.port,
        freq,
    };
    if let Err(e) = gatt_session.write_p2p_credentials(offer.clone()) {
        return SendOutcome::Failed(e);
    }

    *stage = "transfer";
    send_event(&id, "asking", json!({"total": total_size}));
    // A phone may only remember our id on first contact. Offer the same group
    // again until it joins, then let go of Bluetooth.
    let joined = Arc::new(AtomicBool::new(false));
    let outcome = deliver(
        &server,
        &cancel,
        Duration::from_secs(120),
        OfferResend::new(Instant::now()),
        &joined,
        || ap.phone_joined(),
        gatt_session,
        |gatt, attempt| gatt.offer_again(offer.clone(), attempt, &joined),
    );
    if matches!(&outcome, SendOutcome::Failed(why) if why == NEVER_JOINED) {
        *stage = "join";
    }
    outcome
}

fn emit_peer(
    peers: &mut HashMap<String, PeerRecord>,
    sighting: &MtaV1Sighting,
    addr_type: Option<BluetoothAddressType>,
    concurrent: bool,
) {
    let should_emit = match peers.get_mut(&sighting.peer_id) {
        None => {
            peers.insert(
                sighting.peer_id.clone(),
                PeerRecord {
                    seen_at: sighting.seen_at,
                    ble_address: sighting.ble_address,
                    addr_type,
                    name: sighting.name.clone(),
                    model: sighting.model.clone(),
                    unsupported: concurrent,
                },
            );
            true
        }
        Some(existing) => {
            existing.seen_at = sighting.seen_at;
            existing.ble_address = sighting.ble_address;
            if addr_type.is_some() {
                existing.addr_type = addr_type;
            }
            let changed = existing.unsupported != concurrent
                || existing.name != sighting.name
                || existing.model != sighting.model;
            existing.unsupported = concurrent;
            existing.name = sighting.name.clone();
            existing.model = sighting.model.clone();
            changed
        }
    };
    if should_emit {
        println!(
            "{}",
            json!({
                "event": "peer",
                "id": sighting.peer_id,
                "name": sighting.name,
                "model": sighting.model,
                "unsupported": concurrent
            })
        );
    }
}

fn reemit_peers_for_mode(peers: &mut HashMap<String, PeerRecord>, concurrent: bool) {
    for (id, rec) in peers.iter_mut() {
        if rec.unsupported != concurrent {
            rec.unsupported = concurrent;
            println!(
                "{}",
                json!({
                    "event": "peer",
                    "id": id,
                    "name": rec.name,
                    "model": rec.model,
                    "unsupported": concurrent
                })
            );
        }
    }
}

pub fn run_with_args(args: &[String]) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let _opts = windrop_plugin_sdk::PluginLaunchOptions::parse(args);

    let (tx, rx) = mpsc::sync_channel(512);
    let input = tx.clone();
    thread::spawn(move || {
        for line in io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if input.send(Input::Command(v)).is_err() {
                    return;
                }
            }
        }
        let _ = input.send(Input::Quit);
    });

    let mut device_name = parse_device_name(args);
    let save_folder = parse_save_folder(args);
    let radio_gate = Arc::new(ServiceRadioGate::new());
    let mut discoverable = false;
    let mut take_all = false;
    let mut watcher: Option<BluetoothLEAdvertisementWatcher> = None;
    let mut peripheral: Option<BlePeripheral> = None;
    let mut acc = MtaV1Accumulator::new();
    let mut peers = HashMap::<String, PeerRecord>::new();
    let mut v2_addrs = HashMap::<u64, Instant>::new();
    let mut v1_verified = HashMap::<u64, Instant>::new();
    let mut probing = HashSet::<u64>::new();
    let active_jobs: Arc<Mutex<HashMap<String, ActiveJob>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let rx_busy = Arc::new(AtomicBool::new(false));
    let (p2p_tx, p2p_rx) = mpsc::sync_channel::<P2pInfo>(16);
    let tx_p2p_bridge = tx.clone();
    thread::spawn(move || {
        while let Ok(info) = p2p_rx.recv() {
            if tx_p2p_bridge.send(Input::IncomingP2p(info)).is_err() {
                break;
            }
        }
    });
    let (mut looking, mut paused) = (false, false);
    let mut retry = Instant::now();
    let mut periph_retry = Instant::now();
    let mut advert_health = AdvertHealth::new();
    let mut watcher_check = Instant::now();

    loop {
        let now = Instant::now();
        if (!looking || paused) && watcher.is_some() {
            let _ = watcher.take().unwrap().Stop();
            acc.clear();
            for (id, _) in peers.drain() {
                println!("{}", json!({"event":"peer_gone","id":id}));
            }
        }

        if looking && !paused && now >= watcher_check {
            watcher_check = now + Duration::from_secs(4);
            if watcher.as_ref().is_some_and(|w| {
                matches!(w.Status(), Ok(BluetoothLEAdvertisementWatcherStatus::Aborted
                    | BluetoothLEAdvertisementWatcherStatus::Stopped))
            }) {
                watcher = None;
                acc.clear();
                eprintln!("MTA v1 scan: restarting stopped watcher");
            }
        }
        if looking && !paused && watcher.is_none() && now >= retry {
            match start_watcher(tx.clone()) {
                Ok(w) => watcher = Some(w),
                Err(e) => {
                    eprintln!("MTA v1 scan: {e}");
                    retry = now + Duration::from_secs(4);
                }
            }
        }

        let want_peripheral = discoverable && !paused && !radio_gate.is_concurrent();
        if want_peripheral
            && peripheral.as_mut().is_some_and(|p| {
                p.supervise(&mut advert_health, now, rx_busy.load(Ordering::Acquire))
            })
        {
            eprintln!("mtav1: all BLE advertisers stayed aborted; restarting");
            peripheral = None;
            periph_retry = now + Duration::from_secs(2);
        }
        if !want_peripheral && peripheral.is_some() {
            peripheral = None;
        } else if want_peripheral && peripheral.is_none() && now >= periph_retry {
            let local_mac = list_wifi_adapters()
                .into_iter()
                .find_map(|a| a.mac)
                .unwrap_or_else(|| "02:00:00:00:00:00".to_owned());
            match BlePeripheral::start(&device_name, &local_mac, Arc::clone(&rx_busy), p2p_tx.clone())
            {
                Ok(p) => peripheral = Some(p),
                Err(e) => {
                    eprintln!("MTA v1 peripheral: {e}");
                    periph_retry = now + Duration::from_secs(5);
                }
            }
        }

        v2_addrs.retain(|_, at| now.saturating_duration_since(*at) <= V2_CACHE_TTL);
        v1_verified.retain(|_, at| now.saturating_duration_since(*at) <= V1_CACHE_TTL);
        peers.retain(|id, rec| {
            let keep = now.saturating_duration_since(rec.seen_at) <= PEER_TTL;
            if !keep {
                println!("{}", json!({"event":"peer_gone","id":id}));
            }
            keep
        });

        match rx.recv_timeout(Duration::from_secs(1)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) | Ok(Input::Quit) => break,
            Ok(Input::Adv {
                ble_address,
                addr_type,
                rssi,
                local_name,
                service_uuids,
                service_data_16_raw,
            }) if watcher.is_some() => {
                let parsed_sd: Vec<(u16, &[u8])> = service_data_16_raw
                    .iter()
                    .filter_map(|s| parse_service_data_16(s))
                    .collect();

                if is_v2_adv_service_data(&parsed_sd) {
                    v2_addrs.insert(ble_address, now);
                    v1_verified.remove(&ble_address);
                    continue;
                }

                let frame = RawBleFrame {
                    ble_address,
                    rssi,
                    local_name: local_name.as_deref(),
                    service_uuids: &service_uuids,
                    service_data_16: &parsed_sd,
                };
                let Some(sighting) = acc.ingest(&frame, now) else {
                    continue;
                };

                if v2_addrs.contains_key(&ble_address) {
                    continue;
                }

                if v1_verified.contains_key(&ble_address) {
                    emit_peer(&mut peers, &sighting, addr_type, radio_gate.is_concurrent());
                    continue;
                }

                if probing.contains(&ble_address) || probing.len() >= MAX_CONCURRENT_PROBES {
                    continue;
                }
                probing.insert(ble_address);
                let tx_probe = tx.clone();
                thread::spawn(move || {
                    let is_v2 = probe_has_v2_gatt(ble_address);
                    let _ = tx_probe.send(Input::Probed {
                        ble_address,
                        addr_type,
                        is_v2,
                        sighting,
                    });
                });
            }
            Ok(Input::Probed {
                ble_address,
                addr_type,
                is_v2,
                mut sighting,
            }) => {
                probing.remove(&ble_address);
                let at = Instant::now();
                sighting.seen_at = at;
                if is_v2 {
                    eprintln!(
                        "mtav1: {} exposes GATT 0x9999 with v2 chars (MTA v2), skipping duplicate v1 peer",
                        sighting.peer_id
                    );
                    v2_addrs.insert(ble_address, at);
                    v1_verified.remove(&ble_address);
                } else {
                    v1_verified.insert(ble_address, at);
                    if watcher.is_some() {
                        emit_peer(&mut peers, &sighting, addr_type, radio_gate.is_concurrent());
                    }
                }
            }
            Ok(Input::IncomingP2p(p2p)) => {
                if radio_gate.is_concurrent() {
                    eprintln!("mtav1: ignoring incoming P2pInfo while Wi-Fi is held");
                    continue;
                }
                if rx_busy.swap(true, Ordering::AcqRel) {
                    eprintln!("mtav1: receiver busy, ignoring overlapping P2pInfo");
                    continue;
                }
                let rx_id = format!("mv1r:{}", Uuid::new_v4().simple());
                let cancel = Arc::new(AtomicBool::new(false));
                let (ask_tx, ask_rx) = mpsc::sync_channel(1);
                active_jobs.lock().unwrap().insert(
                    rx_id.clone(),
                    ActiveJob {
                        cancel: Arc::clone(&cancel),
                        answer_tx: Some(ask_tx),
                    },
                );
                let ctx = ReceiveContext {
                    rx_id,
                    p2p,
                    save_folder: save_folder.clone(),
                    take_all,
                    cancel,
                    rx_busy: Arc::clone(&rx_busy),
                    radio_gate: Arc::clone(&radio_gate),
                    jobs: Arc::clone(&active_jobs),
                };
                thread::spawn(move || run_receive_job(ctx, ask_rx));
            }
            Ok(Input::Command(v)) => {
                let id = v["id"].as_str().unwrap_or_default().to_owned();
                match v["do"].as_str().unwrap_or_default() {
                    "look" => looking = v["on"] == true,
                    "radio_yield" => paused = v["on"] == true,
                    cmd @ ("send" | "send_urls") => {
                        let peer_id = v["peer"].as_str().unwrap_or_default().to_owned();
                        if radio_gate.is_concurrent() {
                            send_event(&id, "failed", json!({"reason": "mtav1_concurrent"}));
                            continue;
                        }
                        let Some(peer) = peers.get(&peer_id) else {
                            send_event(&id, "failed", json!({"reason": "gone"}));
                            continue;
                        };
                        let payload = if cmd == "send_urls" {
                            let raw_urls: Vec<String> = v["urls"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|x| x.as_str().map(str::trim))
                                .map(str::to_owned)
                                .collect();
                            if raw_urls.is_empty()
                                || raw_urls.iter().any(|s| !is_sendable_url(s))
                            {
                                send_event(&id, "failed", json!({"reason": "invalid_url"}));
                                continue;
                            }
                            OutgoingPayload::Urls(raw_urls)
                        } else {
                            let paths: Vec<PathBuf> = v["files"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .filter_map(|x| x.as_str().map(PathBuf::from))
                                .collect();
                            if paths.is_empty() {
                                send_event(&id, "failed", json!({"reason": "not_a_file"}));
                                continue;
                            }
                            OutgoingPayload::Files(paths)
                        };

                        // A Windows GO and a connection to a phone GO cannot share this session.
                        if rx_busy.swap(true, Ordering::AcqRel) {
                            send_event(&id, "failed", json!({"reason":"MTA transfer already active","txStage":"setup"}));
                            continue;
                        }
                        let busy = Arc::clone(&rx_busy);
                        let cancel = Arc::new(AtomicBool::new(false));
                        active_jobs.lock().unwrap().insert(
                            id.clone(),
                            ActiveJob {
                                cancel: Arc::clone(&cancel),
                                answer_tx: None,
                            },
                        );
                        let jobs_ref = Arc::clone(&active_jobs);
                        let ble_address = peer.ble_address;
                        let addr_type = peer.addr_type;
                        let name_copy = device_name.clone();
                        let gate_ref = Arc::clone(&radio_gate);
                        send_event(&id, "connecting", json!({}));
                        thread::spawn(move || {
                            let mut stage = "setup";
                            let out = run_send_job(
                                id.clone(),
                                ble_address,
                                addr_type,
                                name_copy,
                                payload,
                                cancel,
                                gate_ref,
                                &mut stage,
                            );
                            busy.store(false, Ordering::Release);
                            jobs_ref.lock().unwrap().remove(&id);
                            match out {
                                SendOutcome::Done => send_event(&id, "done", json!({})),
                                SendOutcome::Declined => send_event(&id, "declined", json!({})),
                                SendOutcome::Cancelled => send_event(&id, "cancelled", json!({})),
                                SendOutcome::Failed(reason) => {
                                    send_event(&id, "failed", json!({"reason": reason, "txStage": stage}))
                                }
                            }
                        });
                    }
                    "answer" => {
                        let accept = v["accept"] == true;
                        if let Some(job) = active_jobs.lock().unwrap().get(&id) {
                            if let Some(tx) = &job.answer_tx {
                                let _ = tx.send(accept);
                            }
                            if !accept {
                                job.cancel.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                    "cancel" => {
                        if let Some(job) = active_jobs.lock().unwrap().get(&id) {
                            job.cancel.store(true, Ordering::Relaxed);
                            if let Some(tx) = &job.answer_tx {
                                let _ = tx.send(false);
                            }
                        }
                    }
                    "config" => {
                        if let Some(b) = v["values"]["discoverable"].as_bool() {
                            discoverable = b;
                        }
                        if let Some(b) = v["values"]["takeAll"].as_bool() {
                            take_all = b;
                        }
                        if let Some(name) = v["values"]["deviceName"]
                            .as_str()
                            .filter(|s| !s.trim().is_empty())
                        {
                            let next = name.trim().to_owned();
                            if next != device_name {
                                device_name = next;
                                peripheral = None;
                            }
                        }
                    }
                    "service_state" => {
                        if radio_gate.update(&v) {
                            reemit_peers_for_mode(&mut peers, radio_gate.is_concurrent());
                        }
                    }
                    "quit" => {
                        for job in active_jobs.lock().unwrap().values() {
                            job.cancel.store(true, Ordering::Relaxed);
                            if let Some(tx) = &job.answer_tx {
                                let _ = tx.send(false);
                            }
                        }
                        break;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    drop(peripheral);
    if let Some(w) = watcher {
        let _ = w.Stop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_polled_device_info_preserves_cached_mac_and_key() {
        let cached = DeviceInfo {
            state: 0,
            key: Some("cached-key".to_owned()),
            mac: "3e:b8:0b:53:ea:57".to_owned(),
            cat_share: None,
        };
        let busy_poll = DeviceInfo {
            state: 1,
            key: None,
            mac: String::new(),
            cat_share: None,
        };

        let merged = merge_polled_device_info(&cached, busy_poll);
        assert_eq!(merged.state, 1);
        assert_eq!(merged.mac, "3e:b8:0b:53:ea:57");
        assert_eq!(merged.key.as_deref(), Some("cached-key"));
    }

    #[test]
    fn group_credentials_reach_the_receiver_in_both_negotiated_formats() {
        let receiver = BleSecurity::new();
        let mut offer = GroupOffer {
            ssid: generate_random_ssid(), psk: generate_random_psk(),
            mac: "02:ab:01:cd:02:ef".into(), port: 45321, freq: Some(5180),
        };
        let mut peer = DeviceInfo { state: 0, key: None, mac: String::new(), cat_share: None };
        for key in [None, Some(receiver.encoded_public_key())] {
            peer.key = key;
            let (bytes, encrypted) = build_p2p_payload(&peer, &offer).unwrap();
            assert_eq!(encrypted, peer.key.is_some());
            let group = crate::ble_peripheral::decode_and_decrypt_p2p(&bytes, &receiver).unwrap();
            assert_eq!(group.id, Some(sender_id()));
            assert_eq!(group.ssid, offer.ssid);
            assert_eq!(group.psk, offer.psk);
            assert_eq!(group.mac, offer.mac);
            assert_eq!(group.port, offer.port);
            assert_eq!(group.freq, Some(5180));
        }
        peer.state = 1;
        assert!(build_p2p_payload(&peer, &offer).is_err());
        peer.state = 0;
        offer.ssid.clear();
        offer.psk.clear();
        assert!(build_p2p_payload(&peer, &offer).is_err());
    }

    #[test]
    fn asked_files_payload_preserves_name_and_count() {
        assert_eq!(asked_files_payload("photo.jpg", 0), vec!["photo.jpg"]);
        assert_eq!(asked_files_payload("photo.jpg", 1), vec!["photo.jpg"]);
        assert_eq!(
            asked_files_payload("clip.mp4", 3),
            vec!["clip.mp4", "clip.mp4", "clip.mp4"]
        );
    }
}

#[cfg(test)]
#[path = "fake_phone.rs"]
mod fake_phone;
