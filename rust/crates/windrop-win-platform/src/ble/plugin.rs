// SPDX-License-Identifier: GPL-2.0-only
//! Headless WinRT BLE / GATT / RFCOMM proxy for sandboxed plugins
//! (`app/Windrop.Core/Modules/ModuleBluetooth.cs` + `ModuleLinks.cs`).

use crate::ble::{format_mac, parse_mac};
use serde_json::{json, Map, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const APPLE_COMPANY_ID: u16 = 0x004C;
const REPEAT_MS: u64 = 500;
const MAX_PER_SECOND: usize = 100;
const SLOW_MODULE_BLE: usize = 256 * 1024;

const MAX_CONNECTIONS: usize = 16;
const MAX_SERVERS: usize = 8;
const MAX_CHARACTERISTICS: usize = 32;
const MAX_VALUE_BYTES: usize = 512;
const MAX_CHUNK_BYTES: usize = 65536;
const MAX_QUEUED_BYTES: i64 = 4 << 20;
const SLOW_MODULE_RFCOMM: usize = 1 << 20;

/// Validated plugin BLE advertisement parameters (`ModuleBluetooth.Advertisement`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAdvertisement {
    pub company: Option<(u16, Vec<u8>)>,
    pub service_short: Option<(u16, Vec<u8>)>,
    pub service_uuid128_le: Option<([u8; 16], Vec<u8>)>,
    pub extended: bool,
}

fn flag_bool(args: &Map<String, Value>, key: &str, default: bool) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("{key} must be a boolean")),
    }
}

fn req_i64(args: &Map<String, Value>, key: &str) -> Result<i64, String> {
    args.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{key} is missing"))
}

fn hex_bytes(args: &Map<String, Value>, key: &str, max: Option<usize>) -> Result<Vec<u8>, String> {
    let text = args.get(key).and_then(Value::as_str).unwrap_or("");
    if let Some(m) = max {
        if text.len() > m * 2 {
            return Err(format!("{key} is longer than {m} bytes"));
        }
    }
    hex::decode(text).map_err(|_| format!("{key} must be hex"))
}

pub fn sdp_text_element(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if bytes.len() > 100 {
        return Err("name is too long".into());
    }
    let mut out = Vec::with_capacity(2 + bytes.len());
    out.push(0x25);
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
    Ok(out)
}

/// Parses and validates `ble_advertise` arguments (blocking Apple `0x004C` and enforcing 28/200 byte caps).
pub fn parse_advertisement_args(args: &Map<String, Value>) -> Result<ParsedAdvertisement, String> {
    let extended = flag_bool(args, "extended", false)?;
    let mut size = 0usize;
    let mut company = None;
    if let Some(c) = args.get("company") {
        let cid = c
            .as_i64()
            .filter(|&v| (0..=0xFFFF).contains(&v))
            .ok_or_else(|| "company must be 0-65535".to_string())? as u16;
        if cid == APPLE_COMPANY_ID {
            return Err("Apple's company id is not allowed".into());
        }
        let data = hex_bytes(args, "data", None)?;
        size += 4 + data.len();
        company = Some((cid, data));
    }

    let mut service_short = None;
    let mut service_uuid128_le = None;
    if let Some(s) = args.get("service") {
        let text = s.as_str().unwrap_or("");
        let sdata = hex_bytes(args, "serviceData", None)?;
        if text.len() == 4 {
            let short = u16::from_str_radix(text, 16)
                .map_err(|_| "service must be 4 hex digits or a UUID".to_string())?;
            size += 2 + 2 + sdata.len();
            service_short = Some((short, sdata));
        } else if let Ok(u) = uuid::Uuid::parse_str(text) {
            let mut le = *u.as_bytes();
            le.reverse();
            size += 2 + 16 + sdata.len();
            service_uuid128_le = Some((le, sdata));
        } else {
            return Err("service must be 4 hex digits or a UUID".into());
        }
    }

    if size == 0 {
        return Err("company or service is missing".into());
    }
    let limit = if extended { 200 } else { 28 };
    if size > limit {
        let hint = if extended { "" } else { "; \"extended\": true allows 200" };
        return Err(format!(
            "the advertisement is too long: {size} bytes with its header, at most {limit}{hint}"
        ));
    }

    Ok(ParsedAdvertisement {
        company,
        service_short,
        service_uuid128_le,
        extended,
    })
}

/// Formats a received BLE advertisement packet into the plugin JSON notification (`{"do":"ble",...}`).
pub fn format_heard_ble(
    address: u64,
    address_type: &str,
    rssi: i16,
    name: &str,
    services: &[String],
    sections: &[(u8, Vec<u8>)],
) -> Value {
    let mut mfg = Map::new();
    let mut svc_data = Map::new();
    for (dtype, data) in sections {
        if *dtype == 0xFF && data.len() >= 2 {
            let cid = u16::from_le_bytes([data[0], data[1]]);
            mfg.insert(cid.to_string(), Value::String(hex::encode(&data[2..])));
        } else if *dtype == 0x16 && data.len() >= 2 {
            let sid = u16::from_le_bytes([data[0], data[1]]);
            svc_data.insert(format!("{sid:04x}"), Value::String(hex::encode(&data[2..])));
        } else if *dtype == 0x21 && data.len() >= 16 {
            let mut be = [0u8; 16];
            be.copy_from_slice(&data[..16]);
            be.reverse();
            let u = uuid::Uuid::from_bytes(be);
            svc_data.insert(u.to_string(), Value::String(hex::encode(&data[16..])));
        }
    }

    json!({
        "do": "ble",
        "address": format_mac(address),
        "addressType": address_type,
        "rssi": rssi,
        "name": name,
        "services": services,
        "manufacturer": mfg,
        "serviceData": svc_data,
    })
}

/// Headless BLE/GATT/RFCOMM proxy for one running plugin sandbox instance.
pub struct PluginBleProxy {
    post: Arc<dyn Fn(Value) + Send + Sync>,
    pending: Arc<dyn Fn() -> usize + Send + Sync>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
    #[cfg(windows)]
    inner: Arc<win::ProxyInner>,
}

impl PluginBleProxy {
    pub fn handles(call: &str) -> bool {
        matches!(
            call,
            "ble_scan"
                | "ble_advertise"
                | "bluetooth_info"
                | "gatt_connect"
                | "gatt_read"
                | "gatt_write"
                | "gatt_subscribe"
                | "gatt_serve"
                | "gatt_set"
                | "gatt_close"
                | "rfcomm_connect"
                | "rfcomm_listen"
                | "rfcomm_send"
                | "rfcomm_close"
        )
    }

    pub fn new<P, Q, L>(allow_ancs: bool, post: P, pending: Q, log: L) -> Self
    where
        P: Fn(Value) + Send + Sync + 'static,
        Q: Fn() -> usize + Send + Sync + 'static,
        L: Fn(&str) + Send + Sync + 'static,
    {
        let post: Arc<dyn Fn(Value) + Send + Sync> = Arc::new(post);
        let pending: Arc<dyn Fn() -> usize + Send + Sync> = Arc::new(pending);
        let log: Arc<dyn Fn(&str) + Send + Sync> = Arc::new(log);
        Self {
            #[cfg(windows)]
            inner: Arc::new(win::ProxyInner::new(
                allow_ancs,
                post.clone(),
                pending.clone(),
                log.clone(),
            )),
            post,
            pending,
            log,
        }
    }

    pub fn set_yield(&self, on: bool) {
        #[cfg(windows)]
        self.inner.set_yield(on);
        #[cfg(not(windows))]
        let _ = on;
    }

    pub fn answered(&self, answer: &Value) {
        #[cfg(windows)]
        self.inner.answered(answer);
        #[cfg(not(windows))]
        let _ = answer;
    }

    pub async fn handle(&self, name: &str, args: &Map<String, Value>) -> Result<Value, String> {
        #[cfg(windows)]
        {
            self.inner.handle(name, args).await
        }
        #[cfg(not(windows))]
        {
            let _ = (name, args, &self.post, &self.pending, &self.log);
            Err("unavailable".into())
        }
    }

    pub fn close(&self) {
        #[cfg(windows)]
        self.inner.dispose();
        let _ = (&self.post, &self.pending, &self.log);
    }
}

impl Drop for PluginBleProxy {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::ble::winrt_util::{
        buffer_from_bytes, bytes_from_buffer, ensure_mta, guid_to_string, parse_guid,
    };
    use windows::core::{IInspectable, GUID, HSTRING};
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisement, BluetoothLEAdvertisementDataSection,
        BluetoothLEAdvertisementPublisher, BluetoothLEAdvertisementPublisherStatus,
        BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
        BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEManufacturerData,
        BluetoothLEScanningMode,
    };
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristic, GattCharacteristicProperties,
        GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
        GattDeviceService, GattLocalCharacteristic, GattLocalCharacteristicParameters,
        GattProtectionLevel, GattReadRequestedEventArgs, GattServiceProvider,
        GattServiceProviderAdvertisementStatus, GattServiceProviderAdvertisementStatusChangedEventArgs,
        GattServiceProviderAdvertisingParameters, GattSession, GattValueChangedEventArgs,
        GattWriteOption, GattWriteRequestedEventArgs,
    };
    use windows::Devices::Bluetooth::Rfcomm::{RfcommServiceId, RfcommServiceProvider};
    use windows::Devices::Bluetooth::{
        BluetoothAdapter, BluetoothAddressType, BluetoothCacheMode, BluetoothConnectionStatus,
        BluetoothDevice, BluetoothError, BluetoothLEDevice, BluetoothUuidHelper,
    };
    use windows::Devices::Radios::RadioState;
    use windows::Foundation::TypedEventHandler;
    use windows::Networking::Sockets::{
        SocketProtectionLevel, StreamSocket, StreamSocketListener,
        StreamSocketListenerConnectionReceivedEventArgs,
    };
    use windows::Storage::Streams::{Buffer, InputStreamOptions};

    const APPLE_NOTIFICATIONS: GUID = GUID::from_u128(0x7905f431_b5ce_4e99_a40f_4b1e122d00d0);

    fn parse_uuid_arg(args: &Map<String, Value>, key: &str) -> Result<GUID, String> {
        let text = args.get(key).and_then(Value::as_str).unwrap_or("");
        if text.len() == 4 {
            if let Ok(short) = u16::from_str_radix(text, 16) {
                return BluetoothUuidHelper::FromShortId(short as u32)
                    .map_err(|e| format!("BluetoothUuidHelper: {e}"));
            }
        }
        parse_guid(text).ok_or_else(|| format!("{key} must be 4 hex digits or a UUID"))
    }

    fn prop_names(p: GattCharacteristicProperties) -> Vec<&'static str> {
        let mut out = Vec::new();
        if (p.0 & GattCharacteristicProperties::Read.0) != 0 {
            out.push("read");
        }
        if (p.0 & GattCharacteristicProperties::Write.0) != 0 {
            out.push("write");
        }
        if (p.0 & GattCharacteristicProperties::WriteWithoutResponse.0) != 0 {
            out.push("write-no-response");
        }
        if (p.0 & GattCharacteristicProperties::Notify.0) != 0 {
            out.push("notify");
        }
        if (p.0 & GattCharacteristicProperties::Indicate.0) != 0 {
            out.push("indicate");
        }
        out
    }

    fn parse_props(val: Option<&Value>) -> Result<GattCharacteristicProperties, String> {
        let arr = val
            .and_then(Value::as_array)
            .ok_or_else(|| "properties must be a list".to_string())?;
        let mut flags = GattCharacteristicProperties::None;
        for item in arr {
            let name = item.as_str().unwrap_or("");
            let bit = match name {
                "read" => GattCharacteristicProperties::Read,
                "write" => GattCharacteristicProperties::Write,
                "write-no-response" => GattCharacteristicProperties::WriteWithoutResponse,
                "notify" => GattCharacteristicProperties::Notify,
                "indicate" => GattCharacteristicProperties::Indicate,
                _ => return Err(format!("unknown property \"{name}\"")),
            };
            flags = GattCharacteristicProperties(flags.0 | bit.0);
        }
        if flags == GattCharacteristicProperties::None {
            return Err("properties is empty".into());
        }
        Ok(flags)
    }

    fn gatt_status_err(status: GattCommunicationStatus, protocol_err: Option<u8>) -> Result<(), String> {
        if status == GattCommunicationStatus::Success {
            return Ok(());
        }
        Err(match status {
            GattCommunicationStatus::Unreachable => "the device does not answer".into(),
            GattCommunicationStatus::AccessDenied => "Windows refused access".into(),
            _ => format!("GATT error {}", protocol_err.unwrap_or(0)),
        })
    }

    fn build_winrt_advertisement(parsed: &ParsedAdvertisement) -> Result<BluetoothLEAdvertisement, String> {
        let adv = BluetoothLEAdvertisement::new().map_err(|e| format!("{e}"))?;
        if let Some((cid, ref data)) = parsed.company {
            let buf = buffer_from_bytes(data).map_err(|e| format!("{e}"))?;
            let mfg = BluetoothLEManufacturerData::Create(cid, &buf).map_err(|e| format!("{e}"))?;
            adv.ManufacturerData()
                .map_err(|e| format!("{e}"))?
                .Append(&mfg)
                .map_err(|e| format!("{e}"))?;
        }
        if let Some((short, ref sdata)) = parsed.service_short {
            let mut body = Vec::with_capacity(2 + sdata.len());
            body.extend_from_slice(&short.to_le_bytes());
            body.extend_from_slice(sdata);
            let buf = buffer_from_bytes(&body).map_err(|e| format!("{e}"))?;
            let sec = BluetoothLEAdvertisementDataSection::Create(0x16, &buf)
                .map_err(|e| format!("{e}"))?;
            adv.DataSections()
                .map_err(|e| format!("{e}"))?
                .Append(&sec)
                .map_err(|e| format!("{e}"))?;
        }
        if let Some((le_uuid, ref sdata)) = parsed.service_uuid128_le {
            let mut body = Vec::with_capacity(16 + sdata.len());
            body.extend_from_slice(&le_uuid);
            body.extend_from_slice(sdata);
            let buf = buffer_from_bytes(&body).map_err(|e| format!("{e}"))?;
            let sec = BluetoothLEAdvertisementDataSection::Create(0x21, &buf)
                .map_err(|e| format!("{e}"))?;
            adv.DataSections()
                .map_err(|e| format!("{e}"))?
                .Append(&sec)
                .map_err(|e| format!("{e}"))?;
        }
        Ok(adv)
    }

    #[derive(Default)]
    struct BleState {
        scan: bool,
        active: bool,
        extended_scan: bool,
        extended_advert: bool,
        advert: Option<ParsedAdvertisement>,
        watcher: Option<BluetoothLEAdvertisementWatcher>,
        publisher: Option<BluetoothLEAdvertisementPublisher>,
        heard: HashMap<u64, (Instant, u64)>,
        window_start: Option<Instant>,
        in_window: usize,
        yield_on: bool,
        disposed: bool,
    }

    struct GattLink {
        device: BluetoothLEDevice,
        session: GattSession,
        _services: Vec<GattDeviceService>,
        characteristics: HashMap<i32, GattCharacteristic>,
        closed: Arc<AtomicBool>,
        op_lock: Arc<tokio::sync::Mutex<()>>,
    }

    impl GattLink {
        fn close(&self) {
            self.closed.store(true, Ordering::Release);
            let _ = self.session.Close();
            let _ = self.device.Close();
        }
    }

    struct GattServerState {
        provider: GattServiceProvider,
        params: GattServiceProviderAdvertisingParameters,
        restarts: Arc<AtomicU64>,
        characteristics: Arc<Mutex<HashMap<String, (GattLocalCharacteristic, Vec<u8>)>>>,
        closed: Arc<AtomicBool>,
        op_lock: Arc<tokio::sync::Mutex<()>>,
    }

    impl GattServerState {
        fn advertise(&self, on: bool) -> Result<(), String> {
            if on {
                self.provider
                    .StartAdvertisingWithParameters(&self.params)
                    .map_err(|e| format!("{e}"))
            } else {
                self.provider.StopAdvertising().map_err(|e| format!("{e}"))
            }
        }
        fn close(&self) {
            self.closed.store(true, Ordering::Release);
            let _ = self.provider.StopAdvertising();
        }
    }

    struct RfcommLink {
        socket: StreamSocket,
        queued: Arc<AtomicI64>,
        closed: Arc<AtomicBool>,
        known_tx: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>,
        op_lock: Arc<tokio::sync::Mutex<()>>,
    }

    impl RfcommLink {
        fn close(&self) {
            self.closed.store(true, Ordering::Release);
            let _ = self.socket.Close();
        }
    }

    struct RfcommServer {
        provider: RfcommServiceProvider,
        listener: StreamSocketListener,
        closed: Arc<AtomicBool>,
    }

    impl RfcommServer {
        fn close(&self) {
            self.closed.store(true, Ordering::Release);
            let _ = self.provider.StopAdvertising();
            let _ = self.listener.Close();
        }
    }

    enum LinkEntry {
        GattConn(Arc<GattLink>),
        RfcommConn(Arc<RfcommLink>),
        GattSrv(Arc<GattServerState>),
        RfcommSrv(Arc<RfcommServer>),
    }

    impl LinkEntry {
        fn is_server(&self) -> bool {
            matches!(self, Self::GattSrv(_) | Self::RfcommSrv(_))
        }
        fn close(&self) {
            match self {
                Self::GattConn(l) => l.close(),
                Self::RfcommConn(l) => l.close(),
                Self::GattSrv(s) => s.close(),
                Self::RfcommSrv(s) => s.close(),
            }
        }
    }

    struct LinksState {
        next_id: i32,
        opening: usize,
        yield_on: bool,
        disposed: bool,
        links: HashMap<i32, LinkEntry>,
    }

    pub struct ProxyInner {
        allow_ancs: bool,
        post: Arc<dyn Fn(Value) + Send + Sync>,
        pending: Arc<dyn Fn() -> usize + Send + Sync>,
        log: Arc<dyn Fn(&str) + Send + Sync>,
        ble: Arc<Mutex<BleState>>,
        links: Arc<Mutex<LinksState>>,
    }

    impl ProxyInner {
        pub fn new(
            allow_ancs: bool,
            post: Arc<dyn Fn(Value) + Send + Sync>,
            pending: Arc<dyn Fn() -> usize + Send + Sync>,
            log: Arc<dyn Fn(&str) + Send + Sync>,
        ) -> Self {
            Self {
                post,
                pending,
                log,
                allow_ancs,
                ble: Arc::new(Mutex::new(BleState::default())),
                links: Arc::new(Mutex::new(LinksState {
                    next_id: 0,
                    opening: 0,
                    yield_on: false,
                    disposed: false,
                    links: HashMap::new(),
                })),
            }
        }

        pub fn set_yield(&self, yield_on: bool) {
            {
                let mut b = self.ble.lock().unwrap();
                if !b.disposed && b.yield_on != yield_on {
                    b.yield_on = yield_on;
                    if b.scan || b.advert.is_some() {
                        (self.log)(if yield_on {
                            "Bluetooth paused for an AirDrop transfer"
                        } else {
                            "Bluetooth resumed"
                        });
                    }
                    if yield_on {
                        if let Some(w) = b.watcher.take() {
                            let _ = w.Stop();
                        }
                        if let Some(p) = b.publisher.take() {
                            let _ = p.Stop();
                        }
                    } else {
                        let _ = self.resume_ble_locked(&mut b);
                    }
                }
            }

            let servers: Vec<Arc<GattServerState>> = {
                let mut l = self.links.lock().unwrap();
                if l.disposed || l.yield_on == yield_on {
                    return;
                }
                l.yield_on = yield_on;
                l.links
                    .values()
                    .filter_map(|e| match e {
                        LinkEntry::GattSrv(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect()
            };
            for s in servers {
                if let Err(e) = s.advertise(!yield_on) {
                    (self.log)(&format!("gatt_serve: {e}"));
                }
            }
        }

        pub fn answered(&self, answer: &Value) {
            let Some(id) = answer.get("conn").and_then(Value::as_i64).map(|v| v as i32) else {
                return;
            };
            let guard = self.links.lock().unwrap();
            if let Some(LinkEntry::RfcommConn(link)) = guard.links.get(&id) {
                if let Some(tx) = link.known_tx.lock().unwrap().take() {
                    let _ = tx.send(());
                }
            }
        }

        fn resume_ble_locked(&self, b: &mut BleState) -> Result<(), String> {
            ensure_mta();
            if b.yield_on || b.disposed {
                return Ok(());
            }
            if b.scan && b.watcher.is_none() {
                b.heard.clear();
                let w = BluetoothLEAdvertisementWatcher::new().map_err(|e| format!("{e}"))?;
                let _ = w.SetScanningMode(if b.active {
                    BluetoothLEScanningMode::Active
                } else {
                    BluetoothLEScanningMode::Passive
                });
                if b.extended_scan {
                    let _ = w.SetAllowExtendedAdvertisements(true);
                }

                let ble_arc = self.ble.clone();
                let post_cb = self.post.clone();
                let pend_cb = self.pending.clone();
                let log_cb = self.log.clone();
                let w_cmp = w.clone();
                w.Received(&TypedEventHandler::<
                    BluetoothLEAdvertisementWatcher,
                    BluetoothLEAdvertisementReceivedEventArgs,
                >::new(move |_, args| {
                    let Some(e) = args else { return Ok(()) };
                    let Ok(addr) = e.BluetoothAddress() else {
                        return Ok(());
                    };
                    let Ok(adv) = e.Advertisement() else {
                        return Ok(());
                    };
                    let mut sections = Vec::new();
                    let mut hasher = DefaultHasher::new();
                    if let Ok(list) = adv.DataSections() {
                        for s in list {
                            let dt = s.DataType().unwrap_or(0);
                            let data = s
                                .Data()
                                .ok()
                                .and_then(|buf| bytes_from_buffer(&buf).ok())
                                .unwrap_or_default();
                            dt.hash(&mut hasher);
                            data.hash(&mut hasher);
                            sections.push((dt, data));
                        }
                    }
                    let h = hasher.finish();
                    let now = Instant::now();
                    {
                        let mut st = ble_arc.lock().unwrap();
                        let same_watcher = st.watcher.as_ref().is_some_and(|cur| cur == &w_cmp);
                        if st.disposed || !same_watcher {
                            return Ok(());
                        }
                        if let Some(&(when, prev_h)) = st.heard.get(&addr) {
                            if prev_h == h && now.saturating_duration_since(when) < Duration::from_millis(REPEAT_MS) {
                                return Ok(());
                            }
                        }
                        if st.window_start.is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(1)) {
                            st.window_start = Some(now);
                            st.in_window = 0;
                        }
                        st.in_window += 1;
                        if st.in_window > MAX_PER_SECOND {
                            return Ok(());
                        }
                        if st.heard.len() > 2000 {
                            st.heard.clear();
                        }
                        st.heard.insert(addr, (now, h));
                    }
                    if pend_cb() > SLOW_MODULE_BLE {
                        return Ok(());
                    }
                    let rssi = e.RawSignalStrengthInDBm().unwrap_or(0);
                    let name = adv.LocalName().map(|s| s.to_string()).unwrap_or_default();
                    let mut svcs = Vec::new();
                    if let Ok(uuids) = adv.ServiceUuids() {
                        for u in uuids {
                            svcs.push(guid_to_string(&u));
                        }
                    }
                    let addr_type = if e.BluetoothAddressType().ok() == Some(BluetoothAddressType::Random) {
                        "random"
                    } else {
                        "public"
                    };
                    let msg = format_heard_ble(addr, addr_type, rssi, &name, &svcs, &sections);
                    post_cb(msg);
                    let _ = &log_cb;
                    Ok(())
                }))
                .map_err(|e| format!("{e}"))?;

                let ble_stop = self.ble.clone();
                let post_stop = self.post.clone();
                let log_stop = self.log.clone();
                let w_stop_cmp = w.clone();
                w.Stopped(&TypedEventHandler::<
                    BluetoothLEAdvertisementWatcher,
                    BluetoothLEAdvertisementWatcherStoppedEventArgs,
                >::new(move |_, args| {
                    let should_emit = {
                        let mut st = ble_stop.lock().unwrap();
                        let same = st.watcher.as_ref().is_some_and(|cur| cur == &w_stop_cmp);
                        if !st.disposed && same {
                            st.watcher = None;
                            st.scan = false;
                            true
                        } else {
                            false
                        }
                    };
                    if should_emit {
                        let err = args.as_ref().and_then(|a| a.Error().ok()).map(|e| format!("{e:?}")).unwrap_or_default();
                        log_stop(&format!("ble_scan ended: {err}"));
                        post_stop(json!({"do":"ble_stopped","call":"ble_scan","error":err}));
                    }
                    Ok(())
                }))
                .map_err(|e| format!("{e}"))?;

                w.Start().map_err(|e| format!("{e}"))?;
                b.watcher = Some(w);
            }

            if let Some(ref parsed) = b.advert {
                if b.publisher.is_none() {
                    let adv = build_winrt_advertisement(parsed)?;
                    let p = BluetoothLEAdvertisementPublisher::Create(&adv)
                        .map_err(|e| format!("{e}"))?;
                    if b.extended_advert {
                        let _ = p.SetUseExtendedAdvertisement(true);
                    }
                    let ble_pub = self.ble.clone();
                    let post_pub = self.post.clone();
                    let log_pub = self.log.clone();
                    let p_cmp = p.clone();
                    p.StatusChanged(&TypedEventHandler::<
                        BluetoothLEAdvertisementPublisher,
                        BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
                    >::new(move |_, args| {
                        let Some(e) = args else { return Ok(()) };
                        let Ok(status) = e.Status() else {
                            return Ok(());
                        };
                        if status == BluetoothLEAdvertisementPublisherStatus::Started
                            || status == BluetoothLEAdvertisementPublisherStatus::Waiting
                        {
                            log_pub(&format!("ble_advertise: {status:?}"));
                        }
                        if status != BluetoothLEAdvertisementPublisherStatus::Aborted {
                            return Ok(());
                        }
                        let should_emit = {
                            let mut st = ble_pub.lock().unwrap();
                            let same = st.publisher.as_ref().is_some_and(|cur| cur == &p_cmp);
                            if !st.disposed && same {
                                st.publisher = None;
                                st.advert = None;
                                true
                            } else {
                                false
                            }
                        };
                        if should_emit {
                            let err = e.Error().ok().map(|er| format!("{er:?}")).unwrap_or_default();
                            log_pub(&format!("ble_advertise ended: {err}"));
                            post_pub(json!({"do":"ble_stopped","call":"ble_advertise","error":err}));
                        }
                        Ok(())
                    }))
                    .map_err(|e| format!("{e}"))?;

                    p.Start().map_err(|e| format!("{e}"))?;
                    b.publisher = Some(p);
                }
            }
            Ok(())
        }

        pub async fn handle(&self, name: &str, args: &Map<String, Value>) -> Result<Value, String> {
            match name {
                "ble_scan" | "ble_advertise" => {
                    let on = flag_bool(args, "on", true)?;
                    let parsed_adv = if name == "ble_advertise" && on {
                        Some(parse_advertisement_args(args)?)
                    } else {
                        None
                    };
                    let active = flag_bool(args, "active", false)?;
                    let ext = flag_bool(args, "extended", false)?;
                    let mut b = self.ble.lock().unwrap();
                    if b.disposed {
                        return Err("unavailable".into());
                    }
                    if name == "ble_scan" {
                        if let Some(w) = b.watcher.take() {
                            let _ = w.Stop();
                        }
                        b.scan = on;
                        b.active = active;
                        b.extended_scan = ext;
                    } else {
                        if let Some(p) = b.publisher.take() {
                            let _ = p.Stop();
                        }
                        b.advert = parsed_adv;
                        b.extended_advert = ext;
                    }
                    if let Err(e) = self.resume_ble_locked(&mut b) {
                        if name == "ble_scan" {
                            b.scan = false;
                        } else {
                            b.advert = None;
                        }
                        (self.log)(&format!("{name}: {e}"));
                        return Err("Bluetooth is unavailable".into());
                    }
                    Ok(json!({}))
                }
                "bluetooth_info" => {
                    tokio::task::spawn_blocking(|| {
                        ensure_mta();
                        let Ok(adapter) = BluetoothAdapter::GetDefaultAsync().and_then(|o| o.get())
                        else {
                            return Ok(json!({"on": false}));
                        };
                        let radio_on = adapter
                            .GetRadioAsync()
                            .and_then(|o| o.get())
                            .and_then(|r| r.State())
                            .is_ok_and(|s| s == RadioState::On);
                        Ok(json!({
                            "on": radio_on,
                            "address": format_mac(adapter.BluetoothAddress().unwrap_or(0)),
                            "le": adapter.IsLowEnergySupported().unwrap_or(false),
                            "server": adapter.IsPeripheralRoleSupported().unwrap_or(false),
                            "extended": adapter.IsExtendedAdvertisingSupported().unwrap_or(false),
                            "classic": adapter.IsClassicSupported().unwrap_or(false),
                        }))
                    })
                    .await
                    .map_err(|e| format!("{e}"))?
                }
                "gatt_connect" => self.gatt_connect(args).await,
                "gatt_read" => self.gatt_read(args).await,
                "gatt_write" => self.gatt_write(args).await,
                "gatt_subscribe" => self.gatt_subscribe(args).await,
                "gatt_serve" => self.gatt_serve(args).await,
                "gatt_set" => self.gatt_set(args).await,
                "rfcomm_connect" => self.rfcomm_connect(args).await,
                "rfcomm_listen" => self.rfcomm_listen(args).await,
                "rfcomm_send" => self.rfcomm_send(args).await,
                "gatt_close" | "rfcomm_close" => self.close_link(args).await,
                _ => Err("unknown call".into()),
            }
        }

        fn reserve_slot(&self, server: bool) -> Result<(), String> {
            let mut st = self.links.lock().unwrap();
            if st.disposed {
                return Err("unavailable".into());
            }
            let count = st.links.values().filter(|l| l.is_server() == server).count();
            if count + st.opening >= if server { MAX_SERVERS } else { MAX_CONNECTIONS } {
                return Err("too many connections".into());
            }
            st.opening += 1;
            Ok(())
        }

        fn release_slot(&self) {
            let mut st = self.links.lock().unwrap();
            st.opening = st.opening.saturating_sub(1);
        }

        fn add_link(&self, entry: LinkEntry) -> Result<i32, String> {
            let mut st = self.links.lock().unwrap();
            if st.disposed {
                entry.close();
                return Err("unavailable".into());
            }
            st.next_id += 1;
            let id = st.next_id;
            st.links.insert(id, entry);
            Ok(id)
        }

        fn drop_link(&self, id: i32) -> bool {
            let removed = {
                let mut st = self.links.lock().unwrap();
                st.links.remove(&id)
            };
            if let Some(e) = removed {
                e.close();
                true
            } else {
                false
            }
        }

        async fn close_link(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let id = if args.contains_key("server") {
                req_i64(args, "server")? as i32
            } else {
                req_i64(args, "conn")? as i32
            };
            let lock = {
                let st = self.links.lock().unwrap();
                match st.links.get(&id) {
                    Some(LinkEntry::GattConn(l)) => Some(l.op_lock.clone()),
                    Some(LinkEntry::RfcommConn(l)) => Some(l.op_lock.clone()),
                    Some(LinkEntry::GattSrv(s)) => Some(s.op_lock.clone()),
                    _ => None,
                }
            };
            if let Some(lk) = lock {
                let _ = tokio::time::timeout(Duration::from_secs(15), lk.lock()).await;
            }
            self.drop_link(id);
            Ok(json!({}))
        }

        async fn gatt_connect(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let mac_str = args.get("address").and_then(Value::as_str).unwrap_or("");
            let address = parse_mac(mac_str)
                .ok_or_else(|| "address must look like 0A:1B:2C:3D:4E:5F".to_string())?;
            let addr_type = args.get("addressType").and_then(Value::as_str).unwrap_or("").to_string();
            let svc_filter = if args.get("service").is_some_and(|v| !v.is_null()) {
                Some(parse_uuid_arg(args, "service")?)
            } else {
                None
            };

            // Even an authorized plugin must explicitly request this service.
            let wants_ancs = svc_filter == Some(APPLE_NOTIFICATIONS);
            if wants_ancs && !self.allow_ancs {
                return Err("permission denied: ancs".into());
            }
            self.reserve_slot(false)?;
            let post_cb = self.post.clone();
            let links_arc = self.links.clone();

            let res = tokio::time::timeout(
                Duration::from_secs(30),
                tokio::task::spawn_blocking(move || -> Result<(Arc<GattLink>, String, u16, Value), String> {
                    ensure_mta();
                    let dev_op = match addr_type.as_str() {
                        "random" => BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                            address,
                            BluetoothAddressType::Random,
                        ),
                        "public" => BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                            address,
                            BluetoothAddressType::Public,
                        ),
                        _ => BluetoothLEDevice::FromBluetoothAddressAsync(address),
                    };
                    let dev = dev_op
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|_| "the device was not found".to_string())?;
                    let dev_id = dev.BluetoothDeviceId().map_err(|e| format!("{e}"))?;
                    let session = GattSession::FromDeviceIdAsync(&dev_id)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    let _ = session.SetMaintainConnection(true);

                    let found = if let Some(uuid) = svc_filter {
                        dev.GetGattServicesForUuidWithCacheModeAsync(uuid, BluetoothCacheMode::Uncached)
                    } else {
                        dev.GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
                    }
                    .map_err(|e| format!("{e}"))?
                    .get()
                    .map_err(|e| format!("{e}"))?;

                    gatt_status_err(
                        found.Status().map_err(|e| format!("{e}"))?,
                        found.ProtocolError().ok().and_then(|r| r.Value().ok()),
                    )?;

                    let mut services_vec = Vec::new();
                    let mut chars_map = HashMap::new();
                    let mut services_json = Vec::new();
                    if let Ok(svcs) = found.Services() {
                        for svc in svcs {
                            let suuid = svc.Uuid().unwrap_or_default();
                            services_vec.push(svc.clone());
                            if suuid == APPLE_NOTIFICATIONS && !wants_ancs {
                                continue;
                            }
                            let mut ch_list = Vec::new();
                            if let Ok(ch_res) = svc
                                .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)
                                .and_then(|o| o.get())
                            {
                                if ch_res.Status().ok() == Some(GattCommunicationStatus::Success) {
                                    if let Ok(chs) = ch_res.Characteristics() {
                                        for c in chs {
                                            let handle = c.AttributeHandle().unwrap_or(0) as i32;
                                            let cuuid = c.Uuid().map(|g| guid_to_string(&g)).unwrap_or_default();
                                            let props = c.CharacteristicProperties().unwrap_or(GattCharacteristicProperties::None);
                                            chars_map.insert(handle, c);
                                            ch_list.push(json!({
                                                "handle": handle,
                                                "uuid": cuuid,
                                                "properties": prop_names(props),
                                            }));
                                        }
                                    }
                                }
                            }
                            services_json.push(json!({
                                "uuid": guid_to_string(&suuid),
                                "characteristics": ch_list,
                            }));
                        }
                    }

                    let dev_name = dev.Name().map(|s| s.to_string()).unwrap_or_default();
                    let mtu = session.MaxPduSize().unwrap_or(23);
                    let link = Arc::new(GattLink {
                        device: dev,
                        session,
                        _services: services_vec,
                        characteristics: chars_map,
                        closed: Arc::new(AtomicBool::new(false)),
                        op_lock: Arc::new(tokio::sync::Mutex::new(())),
                    });
                    Ok((link, dev_name, mtu, Value::Array(services_json)))
                }),
            )
            .await;

            self.release_slot();

            let (link, dev_name, mtu, services_json) = match res {
                Ok(Ok(Ok(tuple))) => tuple,
                Ok(Ok(Err(e))) => return Err(e),
                _ => return Err("timed out".into()),
            };

            let id = self.add_link(LinkEntry::GattConn(link.clone()))?;
            for (&handle, ch) in &link.characteristics {
                let closed = link.closed.clone();
                let post = post_cb.clone();
                let _ = ch.ValueChanged(&TypedEventHandler::<
                    GattCharacteristic,
                    GattValueChangedEventArgs,
                >::new(move |_, e| {
                    if !closed.load(Ordering::Acquire) {
                        if let Some(e) = e {
                            if let Ok(val) = e.CharacteristicValue() {
                                if let Ok(bytes) = bytes_from_buffer(&val) {
                                    post(json!({
                                        "do": "gatt_value",
                                        "conn": id,
                                        "handle": handle,
                                        "data": hex::encode(bytes),
                                    }));
                                }
                            }
                        }
                    }
                    Ok(())
                }));
            }

            let links_lost = links_arc.clone();
            let post_lost = post_cb.clone();
            let _ = link.device.ConnectionStatusChanged(&TypedEventHandler::<
                BluetoothLEDevice,
                IInspectable,
            >::new(move |d, _| {
                if let Some(d) = d {
                    if d.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Disconnected) {
                        let removed = links_lost.lock().unwrap().links.remove(&id);
                        if let Some(e) = removed {
                            e.close();
                            post_lost(json!({"do":"gatt_closed","conn":id}));
                        }
                    }
                }
                Ok(())
            }));

            if link.device.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Disconnected) {
                self.drop_link(id);
                return Err("the device disconnected".into());
            }

            Ok(json!({
                "conn": id,
                "name": dev_name,
                "mtu": mtu,
                "services": services_json,
            }))
        }

        fn find_gatt_char(&self, args: &Map<String, Value>) -> Result<(Arc<GattLink>, GattCharacteristic), String> {
            let conn = req_i64(args, "conn")? as i32;
            let handle = req_i64(args, "handle")? as i32;
            let st = self.links.lock().unwrap();
            let Some(LinkEntry::GattConn(link)) = st.links.get(&conn) else {
                return Err(format!("no conn {conn}"));
            };
            let ch = link
                .characteristics
                .get(&handle)
                .cloned()
                .ok_or_else(|| format!("no handle {handle}"))?;
            Ok((link.clone(), ch))
        }

        async fn gatt_read(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let (link, ch) = self.find_gatt_char(args)?;
            let _guard = link.op_lock.lock().await;
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<Vec<u8>, String> {
                    ensure_mta();
                    let r = ch
                        .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    gatt_status_err(
                        r.Status().map_err(|e| format!("{e}"))?,
                        r.ProtocolError().ok().and_then(|x| x.Value().ok()),
                    )?;
                    let buf = r.Value().map_err(|e| format!("{e}"))?;
                    bytes_from_buffer(&buf).map_err(|e| format!("{e}"))
                }),
            )
            .await;
            match res {
                Ok(Ok(Ok(bytes))) => Ok(json!({"data": hex::encode(bytes)})),
                Ok(Ok(Err(e))) => Err(e),
                _ => Err("timed out".into()),
            }
        }

        async fn gatt_write(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let (link, ch) = self.find_gatt_char(args)?;
            let data = hex_bytes(args, "data", Some(MAX_VALUE_BYTES))?;
            let has_write = ch
                .CharacteristicProperties()
                .map(|p| (p.0 & GattCharacteristicProperties::Write.0) != 0)
                .unwrap_or(false);
            let with_resp = flag_bool(args, "response", has_write)?;
            let option = if with_resp {
                GattWriteOption::WriteWithResponse
            } else {
                GattWriteOption::WriteWithoutResponse
            };

            let _guard = link.op_lock.lock().await;
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    ensure_mta();
                    let buf = buffer_from_bytes(&data).map_err(|e| format!("{e}"))?;
                    let r = ch
                        .WriteValueWithResultAndOptionAsync(&buf, option)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    gatt_status_err(
                        r.Status().map_err(|e| format!("{e}"))?,
                        r.ProtocolError().ok().and_then(|x| x.Value().ok()),
                    )
                }),
            )
            .await;
            match res {
                Ok(Ok(Ok(()))) => Ok(json!({})),
                Ok(Ok(Err(e))) => Err(e),
                _ => Err("timed out".into()),
            }
        }

        async fn gatt_subscribe(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let (link, ch) = self.find_gatt_char(args)?;
            let on = flag_bool(args, "on", true)?;
            let props = ch
                .CharacteristicProperties()
                .unwrap_or(GattCharacteristicProperties::None);
            let cccd = if !on {
                GattClientCharacteristicConfigurationDescriptorValue::None
            } else if (props.0 & GattCharacteristicProperties::Notify.0) != 0 {
                GattClientCharacteristicConfigurationDescriptorValue::Notify
            } else if (props.0 & GattCharacteristicProperties::Indicate.0) != 0 {
                GattClientCharacteristicConfigurationDescriptorValue::Indicate
            } else {
                return Err("this characteristic does not notify".into());
            };

            let _guard = link.op_lock.lock().await;
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    ensure_mta();
                    let r = ch
                        .WriteClientCharacteristicConfigurationDescriptorWithResultAsync(cccd)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    gatt_status_err(
                        r.Status().map_err(|e| format!("{e}"))?,
                        r.ProtocolError().ok().and_then(|x| x.Value().ok()),
                    )
                }),
            )
            .await;
            match res {
                Ok(Ok(Ok(()))) => Ok(json!({})),
                Ok(Ok(Err(e))) => Err(e),
                _ => Err("timed out".into()),
            }
        }

        async fn gatt_serve(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let svc_uuid = parse_uuid_arg(args, "service")?;
            let chars_arr = args
                .get("characteristics")
                .and_then(Value::as_array)
                .ok_or_else(|| "characteristics must be a list".to_string())?;
            let mut wanted = Vec::new();
            let mut seen_uuids = std::collections::HashSet::new();
            for item in chars_arr {
                let obj = item
                    .as_object()
                    .ok_or_else(|| "each characteristic must be an object".to_string())?;
                let cuuid = parse_uuid_arg(obj, "uuid")?;
                let cuuid_str = guid_to_string(&cuuid);
                if !seen_uuids.insert(cuuid_str) {
                    return Err(format!("1-{MAX_CHARACTERISTICS} characteristics, each UUID once"));
                }
                let props = parse_props(obj.get("properties"))?;
                let val = hex_bytes(obj, "value", Some(MAX_VALUE_BYTES))?;
                wanted.push((cuuid, props, val));
            }
            if wanted.is_empty() || wanted.len() > MAX_CHARACTERISTICS {
                return Err(format!("1-{MAX_CHARACTERISTICS} characteristics, each UUID once"));
            }

            let connectable = flag_bool(args, "connectable", true)?;
            let discoverable = flag_bool(args, "discoverable", true)?;
            let svc_data = if args.get("serviceData").is_some_and(|v| !v.is_null()) {
                Some(hex_bytes(args, "serviceData", Some(MAX_VALUE_BYTES))?)
            } else {
                None
            };

            self.reserve_slot(true)?;
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<Arc<GattServerState>, String> {
                    ensure_mta();
                    let params = GattServiceProviderAdvertisingParameters::new()
                        .map_err(|e| format!("{e}"))?;
                    let _ = params.SetIsConnectable(connectable);
                    let _ = params.SetIsDiscoverable(discoverable);
                    if let Some(sd) = svc_data {
                        let buf = buffer_from_bytes(&sd).map_err(|e| format!("{e}"))?;
                        let _ = params.SetServiceData(&buf);
                    }
                    let made = GattServiceProvider::CreateAsync(svc_uuid)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    let err = made.Error().unwrap_or(BluetoothError::OtherError);
                    let provider = made
                        .ServiceProvider()
                        .map_err(|_| format!("the service was not made ({err:?})"))?;
                    if err != BluetoothError::Success {
                        return Err(format!("the service was not made ({err:?})"));
                    }
                    let service = provider.Service().map_err(|e| format!("{e}"))?;
                    let mut chars_map = HashMap::new();
                    for (cuuid, props, val) in wanted {
                        let cp = GattLocalCharacteristicParameters::new()
                            .map_err(|e| format!("{e}"))?;
                        let _ = cp.SetCharacteristicProperties(props);
                        let _ = cp.SetReadProtectionLevel(GattProtectionLevel::Plain);
                        let _ = cp.SetWriteProtectionLevel(GattProtectionLevel::Plain);
                        let cr = service
                            .CreateCharacteristicAsync(cuuid, &cp)
                            .map_err(|e| format!("{e}"))?
                            .get()
                            .map_err(|e| format!("{e}"))?;
                        let cerr = cr.Error().unwrap_or(BluetoothError::OtherError);
                        let ch = cr
                            .Characteristic()
                            .map_err(|_| format!("characteristic was not made ({cerr:?})"))?;
                        chars_map.insert(guid_to_string(&cuuid), (ch, val));
                    }
                    Ok(Arc::new(GattServerState {
                        provider,
                        params,
                        restarts: Arc::new(AtomicU64::new(0)),
                        characteristics: Arc::new(Mutex::new(chars_map)),
                        closed: Arc::new(AtomicBool::new(false)),
                        op_lock: Arc::new(tokio::sync::Mutex::new(())),
                    }))
                }),
            )
            .await;
            self.release_slot();

            let server = match res {
                Ok(Ok(Ok(s))) => s,
                Ok(Ok(Err(e))) => return Err(e),
                _ => return Err("timed out".into()),
            };

            let id = self.add_link(LinkEntry::GattSrv(server.clone()))?;
            let chars_list: Vec<(String, GattLocalCharacteristic)> = {
                let guard = server.characteristics.lock().unwrap();
                guard.iter().map(|(u, (c, _))| (u.clone(), c.clone())).collect()
            };

            for (uuid_str, ch) in chars_list {
                let chars_arc = server.characteristics.clone();
                let u_read = uuid_str.clone();
                let _ = ch.ReadRequested(&TypedEventHandler::<
                    GattLocalCharacteristic,
                    GattReadRequestedEventArgs,
                >::new(move |_, args| {
                    if let Some(e) = args {
                        let d = e.GetDeferral()?;
                        if let Ok(req) = e.GetRequestAsync()?.get() {
                            let offset = req.Offset().unwrap_or(0) as usize;
                            let val = chars_arc
                                .lock()
                                .unwrap()
                                .get(&u_read)
                                .map(|(_, v)| v.clone())
                                .unwrap_or_default();
                            if offset > val.len() {
                                let _ = req.RespondWithProtocolError(0x07); // InvalidOffset
                            } else if let Ok(buf) = buffer_from_bytes(&val[offset..]) {
                                let _ = req.RespondWithValue(&buf);
                            }
                        }
                        let _ = d.Complete();
                    }
                    Ok(())
                }));

                let closed_w = server.closed.clone();
                let post_w = self.post.clone();
                let u_write = uuid_str.clone();
                let _ = ch.WriteRequested(&TypedEventHandler::<
                    GattLocalCharacteristic,
                    GattWriteRequestedEventArgs,
                >::new(move |_, args| {
                    if let Some(e) = args {
                        let d = e.GetDeferral()?;
                        if let Ok(req) = e.GetRequestAsync()?.get() {
                            if !closed_w.load(Ordering::Acquire) {
                                let dev_addr = e
                                    .Session()
                                    .ok()
                                    .and_then(|s| s.DeviceId().ok())
                                    .and_then(|did| did.Id().ok())
                                    .map(|s| {
                                        let text = s.to_string();
                                        text.rsplit('-')
                                            .next()
                                            .unwrap_or("")
                                            .to_ascii_uppercase()
                                    })
                                    .unwrap_or_default();
                                let data = req
                                    .Value()
                                    .ok()
                                    .and_then(|b| bytes_from_buffer(&b).ok())
                                    .unwrap_or_default();
                                let offset = req.Offset().unwrap_or(0);
                                post_w(json!({
                                    "do": "gatt_written",
                                    "server": id,
                                    "uuid": u_write,
                                    "device": dev_addr,
                                    "offset": offset,
                                    "data": hex::encode(data),
                                }));
                            }
                            if req.Option().ok() == Some(GattWriteOption::WriteWithResponse) {
                                let _ = req.Respond();
                            }
                        }
                        let _ = d.Complete();
                    }
                    Ok(())
                }));

                let closed_s = server.closed.clone();
                let post_s = self.post.clone();
                let u_sub = uuid_str;
                let _ = ch.SubscribedClientsChanged(&TypedEventHandler::<
                    GattLocalCharacteristic,
                    IInspectable,
                >::new(move |c, _| {
                    if !closed_s.load(Ordering::Acquire) {
                        if let Some(c) = c {
                            let count = c.SubscribedClients().ok().and_then(|v| v.Size().ok()).unwrap_or(0);
                            post_s(json!({
                                "do": "gatt_subscribers",
                                "server": id,
                                "uuid": u_sub,
                                "count": count,
                            }));
                        }
                    }
                    Ok(())
                }));
            }

            let links_adv = self.links.clone();
            let post_adv = self.post.clone();
            let srv_adv = server.clone();
            let rt_adv = tokio::runtime::Handle::current();
            let _ = server.provider.AdvertisementStatusChanged(&TypedEventHandler::<
                GattServiceProvider,
                GattServiceProviderAdvertisementStatusChangedEventArgs,
            >::new(move |_, args| {
                let Some(e) = args else { return Ok(()) };
                let Ok(status) = e.Status() else {
                    return Ok(());
                };
                if status == GattServiceProviderAdvertisementStatus::Started {
                    srv_adv.restarts.store(0, Ordering::Release);
                }
                if status != GattServiceProviderAdvertisementStatus::Aborted {
                    return Ok(());
                }
                let err = e.Error().unwrap_or(BluetoothError::OtherError);
                if err == BluetoothError::Success
                    && srv_adv.restarts.fetch_add(1, Ordering::AcqRel) < 5
                {
                    let srv_r = srv_adv.clone();
                    let links_r = links_adv.clone();
                    rt_adv.spawn(async move {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        let skip = {
                            let l = links_r.lock().unwrap();
                            l.yield_on || l.disposed
                        };
                        if !skip
                            && !srv_r.closed.load(Ordering::Acquire)
                            && srv_r.provider.AdvertisementStatus().ok()
                                == Some(GattServiceProviderAdvertisementStatus::Aborted)
                        {
                            let _ = srv_r.advertise(false);
                            let _ = srv_r.advertise(true);
                        }
                    });
                    return Ok(());
                }
                let removed = links_adv.lock().unwrap().links.remove(&id);
                if let Some(entry) = removed {
                    entry.close();
                    post_adv(json!({"do":"gatt_closed","server":id,"error":format!("{err:?}")}));
                }
                Ok(())
            }));

            let yield_now = self.links.lock().unwrap().yield_on;
            if !yield_now {
                if let Err(e) = server.advertise(true) {
                    self.drop_link(id);
                    return Err(e);
                }
            }
            Ok(json!({"server": id}))
        }

        async fn gatt_set(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let server_id = req_i64(args, "server")? as i32;
            let uuid_str = guid_to_string(&parse_uuid_arg(args, "uuid")?);
            let data = hex_bytes(args, "data", Some(MAX_VALUE_BYTES))?;
            let notify = flag_bool(args, "notify", false)?;

            let server = {
                let st = self.links.lock().unwrap();
                match st.links.get(&server_id) {
                    Some(LinkEntry::GattSrv(s)) => s.clone(),
                    _ => return Err(format!("no server {server_id}")),
                }
            };

            let ch = {
                let mut map = server.characteristics.lock().unwrap();
                let Some((c, val)) = map.get_mut(&uuid_str) else {
                    return Err(format!("no characteristic {uuid_str}"));
                };
                *val = data.clone();
                c.clone()
            };

            if !notify {
                return Ok(json!({"notified": 0}));
            }

            let _guard = server.op_lock.lock().await;
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<usize, String> {
                    ensure_mta();
                    let buf = buffer_from_bytes(&data).map_err(|e| format!("{e}"))?;
                    let list = ch
                        .NotifyValueAsync(&buf)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    let mut ok_count = 0usize;
                    for r in list {
                        if r.Status().ok() == Some(GattCommunicationStatus::Success) {
                            ok_count += 1;
                        }
                    }
                    Ok(ok_count)
                }),
            )
            .await;

            match res {
                Ok(Ok(Ok(notified))) => Ok(json!({"notified": notified})),
                Ok(Ok(Err(e))) => Err(e),
                _ => Err("timed out".into()),
            }
        }

        async fn rfcomm_connect(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let mac_str = args.get("address").and_then(Value::as_str).unwrap_or("");
            let address = parse_mac(mac_str)
                .ok_or_else(|| "address must look like 0A:1B:2C:3D:4E:5F".to_string())?;
            let uuid = parse_uuid_arg(args, "service")?;

            self.reserve_slot(false)?;
            let res = tokio::time::timeout(
                Duration::from_secs(30),
                tokio::task::spawn_blocking(move || -> Result<StreamSocket, String> {
                    ensure_mta();
                    let dev = BluetoothDevice::FromBluetoothAddressAsync(address)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|_| "the device was not found".to_string())?;
                    let svc_id = RfcommServiceId::FromUuid(uuid).map_err(|e| format!("{e}"))?;
                    let found = dev
                        .GetRfcommServicesForIdWithCacheModeAsync(&svc_id, BluetoothCacheMode::Uncached)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    let err = found.Error().unwrap_or(BluetoothError::OtherError);
                    let svc = found
                        .Services()
                        .map_err(|e| format!("{e}"))?
                        .into_iter()
                        .next()
                        .ok_or_else(|| format!("the device does not offer this service ({err:?})"))?;
                    let sock = StreamSocket::new().map_err(|e| format!("{e}"))?;
                    sock.ConnectWithProtectionLevelAsync(
                        &svc.ConnectionHostName().map_err(|e| format!("{e}"))?,
                        &svc.ConnectionServiceName().map_err(|e| format!("{e}"))?,
                        SocketProtectionLevel::PlainSocket,
                    )
                    .map_err(|e| format!("{e}"))?
                    .get()
                    .map_err(|e| format!("{e}"))?;
                    Ok(sock)
                }),
            )
            .await;
            self.release_slot();

            let socket = match res {
                Ok(Ok(Ok(s))) => s,
                Ok(Ok(Err(e))) => return Err(e),
                _ => return Err("timed out".into()),
            };

            let (known_tx, known_rx) = tokio::sync::oneshot::channel();
            let link = Arc::new(RfcommLink {
                socket,
                queued: Arc::new(AtomicI64::new(0)),
                closed: Arc::new(AtomicBool::new(false)),
                known_tx: Arc::new(Mutex::new(Some(known_tx))),
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
            });
            let id = self.add_link(LinkEntry::RfcommConn(link.clone()))?;
            self.spawn_rfcomm_pump(id, link, known_rx);
            Ok(json!({"conn": id}))
        }

        async fn rfcomm_listen(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let uuid = parse_uuid_arg(args, "service")?;
            let svc_name = args.get("name").and_then(Value::as_str).unwrap_or("").to_string();
            let sdp = if !svc_name.is_empty() {
                Some(sdp_text_element(&svc_name)?)
            } else {
                None
            };

            self.reserve_slot(true)?;
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<Arc<RfcommServer>, String> {
                    ensure_mta();
                    let svc_id = RfcommServiceId::FromUuid(uuid).map_err(|e| format!("{e}"))?;
                    let provider = RfcommServiceProvider::CreateAsync(&svc_id)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    let listener = StreamSocketListener::new().map_err(|e| format!("{e}"))?;
                    if let Some(sdp_bytes) = sdp {
                        let buf = buffer_from_bytes(&sdp_bytes).map_err(|e| format!("{e}"))?;
                        let _ = provider
                            .SdpRawAttributes()
                            .map_err(|e| format!("{e}"))?
                            .Insert(0x0100, &buf);
                    }
                    Ok(Arc::new(RfcommServer {
                        provider,
                        listener,
                        closed: Arc::new(AtomicBool::new(false)),
                    }))
                }),
            )
            .await;
            self.release_slot();

            let server = match res {
                Ok(Ok(Ok(s))) => s,
                Ok(Ok(Err(e))) => return Err(e),
                _ => return Err("timed out".into()),
            };

            let id = self.add_link(LinkEntry::RfcommSrv(server.clone()))?;
            let links_acc = self.links.clone();
            let post_acc = self.post.clone();
            let pend_acc = self.pending.clone();
            let log_acc = self.log.clone();
            let srv_acc = server.clone();
            let rt_acc = tokio::runtime::Handle::current();

            let _ = server.listener.ConnectionReceived(&TypedEventHandler::<
                StreamSocketListener,
                StreamSocketListenerConnectionReceivedEventArgs,
            >::new(move |_, args| {
                let Some(e) = args else { return Ok(()) };
                let Ok(sock) = e.Socket() else { return Ok(()) };
                let addr = sock
                    .Information()
                    .ok()
                    .and_then(|i| i.RemoteHostName().ok())
                    .and_then(|h| h.RawName().ok())
                    .map(|s| s.to_string().trim_matches(['(', ')']).to_string())
                    .unwrap_or_default();

                let (known_tx, known_rx) = tokio::sync::oneshot::channel();
                let _ = known_tx.send(());
                let link = Arc::new(RfcommLink {
                    socket: sock,
                    queued: Arc::new(AtomicI64::new(0)),
                    closed: Arc::new(AtomicBool::new(false)),
                    known_tx: Arc::new(Mutex::new(None)),
                    op_lock: Arc::new(tokio::sync::Mutex::new(())),
                });

                let conn_id = {
                    let mut st = links_acc.lock().unwrap();
                    let active_conns = st.links.values().filter(|l| !l.is_server()).count();
                    if st.disposed
                        || srv_acc.closed.load(Ordering::Acquire)
                        || active_conns + st.opening >= MAX_CONNECTIONS
                    {
                        link.close();
                        return Ok(());
                    }
                    st.next_id += 1;
                    let cid = st.next_id;
                    st.links.insert(cid, LinkEntry::RfcommConn(link.clone()));
                    cid
                };

                post_acc(json!({
                    "do": "rfcomm_opened",
                    "server": id,
                    "conn": conn_id,
                    "address": addr,
                }));

                let links_p = links_acc.clone();
                let post_p = post_acc.clone();
                let pend_p = pend_acc.clone();
                rt_acc.spawn(pump_rfcomm_loop(conn_id, link, known_rx, links_p, post_p, pend_p));
                let _ = &log_acc;
                Ok(())
            }));

            let srv_bind = server.clone();
            let bind_res = tokio::time::timeout(
                Duration::from_secs(15),
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    ensure_mta();
                    let svc_name_h: HSTRING = srv_bind
                        .provider
                        .ServiceId()
                        .and_then(|s| s.AsString())
                        .map_err(|e| format!("{e}"))?;
                    srv_bind
                        .listener
                        .BindServiceNameWithProtectionLevelAsync(
                            &svc_name_h,
                            SocketProtectionLevel::PlainSocket,
                        )
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    srv_bind
                        .provider
                        .StartAdvertising(&srv_bind.listener)
                        .map_err(|e| format!("{e}"))?;
                    Ok(())
                }),
            )
            .await;

            match bind_res {
                Ok(Ok(Ok(()))) => Ok(json!({"server": id})),
                Ok(Ok(Err(e))) => {
                    self.drop_link(id);
                    Err(e)
                }
                _ => {
                    self.drop_link(id);
                    Err("timed out".into())
                }
            }
        }

        fn spawn_rfcomm_pump(
            &self,
            id: i32,
            link: Arc<RfcommLink>,
            known_rx: tokio::sync::oneshot::Receiver<()>,
        ) {
            let links = self.links.clone();
            let post = self.post.clone();
            let pend = self.pending.clone();
            tokio::spawn(pump_rfcomm_loop(id, link, known_rx, links, post, pend));
        }

        async fn rfcomm_send(&self, args: &Map<String, Value>) -> Result<Value, String> {
            let conn = req_i64(args, "conn")? as i32;
            let data = hex_bytes(args, "data", Some(MAX_CHUNK_BYTES))?;
            let link = {
                let st = self.links.lock().unwrap();
                match st.links.get(&conn) {
                    Some(LinkEntry::RfcommConn(l)) => l.clone(),
                    _ => return Err(format!("no conn {conn}")),
                }
            };
            let len = data.len() as i64;
            if link.queued.fetch_add(len, Ordering::AcqRel) + len > MAX_QUEUED_BYTES {
                link.queued.fetch_sub(len, Ordering::AcqRel);
                return Err("too much is queued; wait for the answers".into());
            }

            let res = {
                let _guard = link.op_lock.lock().await;
                let l_w = link.clone();
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    ensure_mta();
                    let out = l_w.socket.OutputStream().map_err(|e| format!("{e}"))?;
                    let buf = buffer_from_bytes(&data).map_err(|e| format!("{e}"))?;
                    out.WriteAsync(&buf)
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    out.FlushAsync()
                        .map_err(|e| format!("{e}"))?
                        .get()
                        .map_err(|e| format!("{e}"))?;
                    Ok(())
                })
                .await
            };
            link.queued.fetch_sub(len, Ordering::AcqRel);

            match res {
                Ok(Ok(())) => Ok(json!({})),
                Ok(Err(e)) => Err(e),
                Err(e) => Err(format!("{e}")),
            }
        }

        pub fn dispose(&self) {
            {
                let mut b = self.ble.lock().unwrap();
                if !b.disposed {
                    b.disposed = true;
                    if let Some(w) = b.watcher.take() {
                        let _ = w.Stop();
                    }
                    if let Some(p) = b.publisher.take() {
                        let _ = p.Stop();
                    }
                }
            }
            let entries: Vec<LinkEntry> = {
                let mut l = self.links.lock().unwrap();
                if l.disposed {
                    return;
                }
                l.disposed = true;
                l.links.drain().map(|(_, v)| v).collect()
            };
            for e in entries {
                e.close();
            }
        }
    }

    async fn pump_rfcomm_loop(
        id: i32,
        link: Arc<RfcommLink>,
        known_rx: tokio::sync::oneshot::Receiver<()>,
        links: Arc<Mutex<LinksState>>,
        post: Arc<dyn Fn(Value) + Send + Sync>,
        pending: Arc<dyn Fn() -> usize + Send + Sync>,
    ) {
        let _ = known_rx.await;
        if !link.closed.load(Ordering::Acquire) {
            let l_r = link.clone();
            let post_r = post.clone();
            let pend_r = pending.clone();
            let _ = tokio::task::spawn_blocking(move || {
                ensure_mta();
                let Ok(input) = l_r.socket.InputStream() else {
                    return;
                };
                let Ok(buf) = Buffer::Create(16384) else {
                    return;
                };
                while !l_r.closed.load(Ordering::Acquire) {
                    while pend_r() > SLOW_MODULE_RFCOMM {
                        if l_r.closed.load(Ordering::Acquire) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    let Ok(op) = input.ReadAsync(&buf, 16384, InputStreamOptions::Partial) else {
                        break;
                    };
                    let Ok(rbuf) = op.get() else { break };
                    let Ok(bytes) = bytes_from_buffer(&rbuf) else {
                        break;
                    };
                    if bytes.is_empty() {
                        break;
                    }
                    post_r(json!({
                        "do": "rfcomm_data",
                        "conn": id,
                        "data": hex::encode(bytes),
                    }));
                }
            })
            .await;
        }
        let removed = links.lock().unwrap().links.remove(&id);
        if let Some(entry) = removed {
            entry.close();
            post(json!({"do": "rfcomm_closed", "conn": id}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertisement_validation_blocks_apple_and_enforces_lengths() {
        let apple: Map<String, Value> = serde_json::from_str(r#"{"company":76,"data":"05"}"#).unwrap();
        assert!(parse_advertisement_args(&apple)
            .unwrap_err()
            .contains("Apple"));

        let ok: Map<String, Value> =
            serde_json::from_str(r#"{"service":"fe2c","serviceData":"fc128e0442"}"#).unwrap();
        let parsed = parse_advertisement_args(&ok).unwrap();
        assert_eq!(parsed.service_short, Some((0xFE2C, vec![0xFC, 0x12, 0x8E, 0x04, 0x42])));

        let too_long_hex = "aa".repeat(30);
        let too_long: Map<String, Value> =
            serde_json::from_str(&format!(r#"{{"company":100,"data":"{too_long_hex}"}}"#)).unwrap();
        assert_eq!(
            parse_advertisement_args(&too_long).err().unwrap(),
            "the advertisement is too long: 34 bytes with its header, at most 28; \"extended\": true allows 200"
        );

        let ext_ok: Map<String, Value> = serde_json::from_str(&format!(
            r#"{{"company":100,"data":"{too_long_hex}","extended":true}}"#
        ))
        .unwrap();
        assert!(parse_advertisement_args(&ext_ok).is_ok());
    }

    #[test]
    fn sdp_text_and_heard_json_formatting() {
        assert_eq!(sdp_text_element("Hi").unwrap(), vec![0x25, 2, b'H', b'i']);
        let heard = format_heard_ble(
            0x010203040506,
            "random",
            -55,
            "Phone",
            &["0000fef3-0000-1000-8000-00805f9b34fb".into()],
            &[(0xFF, vec![0x4C, 0x00, 0x05, 0xAA]), (0x16, vec![0x2C, 0xFE, 0x01])],
        );
        assert_eq!(heard["do"], "ble");
        assert_eq!(heard["address"], "01:02:03:04:05:06");
        assert_eq!(heard["addressType"], "random");
        assert_eq!(heard["manufacturer"]["76"], "05aa");
        assert_eq!(heard["serviceData"]["fe2c"], "01");
    }
}
