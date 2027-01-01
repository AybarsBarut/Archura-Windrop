// SPDX-License-Identifier: GPL-2.0-only
//! Google Nearby Connections BLE v2 bidirectional discovery (`0xFEF3` Copresence +
//! GATT slot 0 + `0xFE2C` Fast Initiation) and Bluetooth Classic RFCOMM stream
//! transport (`NearbySharing` UUID v3) bridged over an authenticated `127.0.0.1`
//! loopback TCP proxy (`app/Windrop.Core/Protocols/QuickShareBluetooth.cs`).

use crate::ble::{format_mac, parse_mac};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use windrop_transfer::adverts::QuickShareAdverts;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Fast Initiation (`0xFE2C`) service data: model `FC 12 8E`, V1 Silent (`0x04`), TX power `42`.
pub const FAST_INIT_SERVICE_DATA: [u8; 5] = [0xFC, 0x12, 0x8E, 0x04, 0x42];

const SERVICE_ID_BYTES: &[u8] = b"NearbySharing";
const SERVICE_ID_HASH: [u8; 3] = [0xFC, 0x9F, 0x5E];
// Nearby's 80-bit BloomFilter sets bits 5, 28, 33, 56, 57 for "NearbySharing".
const SERVICE_ID_BLOOM: [u8; 10] = [0x20, 0x00, 0x00, 0x10, 0x02, 0x00, 0x00, 0x03, 0x00, 0x00];

/// Discovered Quick Share BLE peer matching `QuickShareBluetooth.BlePeer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickShareBlePeer {
    pub endpoint_id_hex: String,
    pub name: String,
    pub device_type: i32,
    pub bt_mac: String,
}

fn legacy_medium_service_id_hash() -> [u8; 3] {
    let formatted = SERVICE_ID_BYTES
        .iter()
        .map(|b| format!("0x{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let input = format!("[ {formatted} ]");
    let digest = Sha256::digest(input.as_bytes());
    [digest[0], digest[1], digest[2]]
}

fn fill_random(buf: &mut [u8]) {
    #[cfg(windows)]
    {
        use windows::Security::Cryptography::CryptographicBuffer;
        if let Ok(ibuf) = CryptographicBuffer::GenerateRandom(buf.len() as u32) {
            if let Ok(bytes) = crate::ble::winrt_util::bytes_from_buffer(&ibuf) {
                let n = buf.len().min(bytes.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                return;
            }
        }
    }
    let u = uuid::Uuid::new_v4();
    let b = u.as_bytes();
    for (i, slot) in buf.iter_mut().enumerate() {
        *slot = b[i % b.len()] ^ ((i as u8).wrapping_mul(31));
    }
}

pub fn generate_proxy_token() -> String {
    let mut bytes = [0u8; 16];
    fill_random(&mut bytes);
    hex::encode_upper(bytes)
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn truncate_utf8_to_bytes(s: &str, max_bytes: usize) -> &[u8] {
    let bytes = s.as_bytes();
    if bytes.len() <= max_bytes {
        return bytes;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &bytes[..end]
}

pub fn build_endpoint_info(name: &str) -> Vec<u8> {
    let name_bytes = truncate_utf8_to_bytes(name, 131 - 18);
    let mut buf = vec![0u8; 18 + name_bytes.len()];
    buf[0] = 0x06; // ShareTargetType.LAPTOP=3 -> (3 << 1)
    fill_random(&mut buf[1..17]);
    buf[17] = name_bytes.len() as u8;
    buf[18..].copy_from_slice(name_bytes);
    buf
}

pub fn build_medium_advertisement(endpoint_id: &[u8; 4], device_name: &str, bt_addr: u64) -> Vec<u8> {
    let ep_info = build_endpoint_info(device_name);
    let mut inner = Vec::with_capacity(1 + 3 + 4 + 1 + ep_info.len() + 6 + 2);
    inner.push(0x23); // v1, P2P_POINT_TO_POINT=3
    inner.extend_from_slice(&SERVICE_ID_HASH);
    inner.extend_from_slice(endpoint_id);
    inner.push(ep_info.len() as u8);
    inner.extend_from_slice(&ep_info);
    for i in (0..6).rev() {
        inner.push(((bt_addr >> (i * 8)) & 0xFF) as u8);
    }
    inner.push(0x00); // uwb_address_length
    inner.push(0x00); // extra_field

    let mut outer = Vec::with_capacity(1 + 3 + 4 + inner.len() + 2);
    outer.push(0x48); // v2, socket_v2
    outer.extend_from_slice(&SERVICE_ID_HASH);
    outer.extend_from_slice(&(inner.len() as i32).to_be_bytes());
    outer.extend_from_slice(&inner);
    let mut token = [0u8; 2];
    fill_random(&mut token);
    outer.extend_from_slice(&token);
    outer
}

pub fn build_advertisement_header(medium_adv: &[u8], extended_supported: bool) -> [u8; 15] {
    let mut hdr = [0u8; 15];
    hdr[0] = 0x41 | if extended_supported { 0x10 } else { 0x00 };
    hdr[1..11].copy_from_slice(&SERVICE_ID_BLOOM);
    let mut hash_input = Vec::with_capacity(4 + medium_adv.len());
    let mut salt = [0u8; 4];
    fill_random(&mut salt);
    hash_input.extend_from_slice(&salt);
    hash_input.extend_from_slice(medium_adv);
    let digest = Sha256::digest(&hash_input);
    hdr[11..15].copy_from_slice(&digest[..4]);
    hdr
}

pub fn try_parse_medium_advertisement(raw: &[u8]) -> Result<QuickShareBlePeer, &'static str> {
    if raw.len() < 2 {
        return Err("truncated medium header");
    }
    let b0 = raw[0];
    let ver = (b0 >> 5) & 0x07;
    let sock_ver = (b0 >> 2) & 0x07;
    let fast = ((b0 >> 1) & 0x01) != 0;
    if !(1..=2).contains(&ver) || !(1..=2).contains(&sock_ver) {
        return Err("unsupported medium or socket version");
    }

    let mut pos = 1usize;
    if !fast {
        if raw.len() < pos + 3 + 4 {
            return Err("truncated regular medium header");
        }
        let expected_hash = if ver == 1 {
            legacy_medium_service_id_hash()
        } else {
            SERVICE_ID_HASH
        };
        if raw[pos..pos + 3] != expected_hash {
            return Err("different medium service hash");
        }
        pos += 3;
        let dlen = u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
        pos += 4;
        if dlen == 0 || dlen > 512 || raw.len() < pos + dlen {
            return Err("invalid medium data length");
        }
        try_parse_connections_adv(&raw[pos..pos + dlen], false)
    } else {
        let dlen = raw[pos] as usize;
        pos += 1;
        if dlen == 0 || raw.len() < pos + dlen {
            return Err("invalid fast medium data length");
        }
        try_parse_connections_adv(&raw[pos..pos + dlen], true)
    }
}

fn try_parse_connections_adv(data: &[u8], fast: bool) -> Result<QuickShareBlePeer, &'static str> {
    let min_len = if fast { 1 + 4 + 1 } else { 1 + 3 + 4 + 1 + 6 };
    if data.len() < min_len {
        return Err("truncated Connections advertisement");
    }
    let b0 = data[0];
    let ver = (b0 >> 5) & 0x07;
    let pcp = b0 & 0x1F;
    if ver != 1 || !(1..=3).contains(&pcp) {
        return Err("unsupported Connections version or PCP");
    }

    let mut pos = 1usize;
    if !fast {
        if data[pos..pos + 3] != SERVICE_ID_HASH {
            return Err("different Connections service hash");
        }
        pos += 3;
    }
    let ep_id = &data[pos..pos + 4];
    pos += 4;
    let info_len = data[pos] as usize;
    pos += 1;
    let max_info = if fast { 17 } else { 131 };
    let tail = if fast { 0 } else { 6 };
    if info_len < 17 || info_len > max_info || data.len() < pos + info_len + tail {
        return Err("invalid endpoint info length");
    }
    let ep_info = &data[pos..pos + info_len];
    pos += info_len;

    let mut bt_addr = 0u64;
    if !fast {
        for i in 0..6 {
            bt_addr = (bt_addr << 8) | (data[pos + i] as u64);
        }
    }

    let eb0 = ep_info[0];
    if (eb0 >> 5) > 1 {
        return Err("unsupported Sharing endpoint info version");
    }
    let has_no_name = ((eb0 >> 4) & 0x01) != 0;
    let mut dev_type = ((eb0 >> 1) & 0x07) as i32;
    if dev_type == 7 {
        dev_type = 0;
    }
    let name = if has_no_name {
        String::new()
    } else {
        if ep_info.len() <= 17 {
            return Err("invalid public name length");
        }
        let nlen = ep_info[17] as usize;
        if nlen == 0 || ep_info.len() < 18 + nlen {
            return Err("invalid public name length");
        }
        std::str::from_utf8(&ep_info[18..18 + nlen])
            .map_err(|_| "invalid UTF-8 public name")?
            .trim()
            .to_string()
    };

    Ok(QuickShareBlePeer {
        endpoint_id_hex: hex::encode_upper(ep_id),
        name,
        device_type: dev_type,
        bt_mac: if bt_addr != 0 {
            format_mac(bt_addr)
        } else {
            String::new()
        },
    })
}

pub fn try_parse_advertisement_header(raw: &[u8]) -> Option<(usize, u32, bool)> {
    let decoded: Vec<u8>;
    let slice = if matches!(raw.len(), 20 | 23 | 24) {
        let mut s = std::str::from_utf8(raw).ok()?.replace('-', "+").replace('_', "/");
        if s.len() == 23 {
            s.push('=');
        }
        decoded = B64.decode(s).ok()?;
        if !matches!(decoded.len(), 15 | 17) {
            return None;
        }
        decoded.as_slice()
    } else {
        raw
    };

    if !matches!(slice.len(), 15 | 17) || (slice[0] >> 5) != 2 {
        return None;
    }
    for i in 0..SERVICE_ID_BLOOM.len() {
        if (slice[i + 1] & SERVICE_ID_BLOOM[i]) != SERVICE_ID_BLOOM[i] {
            return None;
        }
    }
    let extended_supported = (slice[0] & 0x10) != 0;
    let slots = (slice[0] & 0x0F) as usize;
    let hash = u32::from_be_bytes([slice[11], slice[12], slice[13], slice[14]]);
    if slots == 0 {
        None
    } else {
        Some((slots, hash, extended_supported))
    }
}

pub fn should_fetch_gatt_slots(local_ext_adv: bool, peer_ext_adv: bool) -> bool {
    !local_ext_adv || !peer_ext_adv
}

pub fn is_public_rfcomm_peer(peer: &QuickShareBlePeer) -> bool {
    !peer.name.is_empty() && peer.name != "(unnamed device)" && !peer.bt_mac.is_empty()
}

#[derive(Default)]
struct ConfigState {
    enabled: bool,
    discoverable: bool,
    looking: bool,
    radio_yield: bool,
    shared_air: bool,
    disposed: bool,
    device_name: String,
    endpoint_id: Option<[u8; 4]>,
    py_bt_rx_port: u16,
    adv_version: u64,
    local_bt_addr: u64,
    ext_adv_supported: bool,
}

/// Active Quick Share BLE + RFCOMM loopback proxy handle.
pub struct QuickShareBleHandle {
    pub proxy_port: u16,
    pub proxy_token: String,
    state: Arc<Mutex<ConfigState>>,
    notify_radio: Arc<tokio::sync::Notify>,
    stopped: Arc<AtomicBool>,
    rt_handle: Option<tokio::runtime::Handle>,
    #[cfg(windows)]
    _owned_rt: Option<tokio::runtime::Runtime>,
}

impl QuickShareBleHandle {
    pub fn configure(
        &self,
        enabled: bool,
        device_name: &str,
        endpoint_id: Option<[u8; 4]>,
        py_bt_rx_port: Option<u16>,
    ) {
        let mut st = self.state.lock().unwrap();
        if st.disposed {
            return;
        }
        let clean_name = if device_name.trim().is_empty() {
            std::env::var("COMPUTERNAME").unwrap_or_else(|_| "windrop".into())
        } else {
            device_name.trim().to_string()
        };
        if st.device_name != clean_name {
            st.device_name = clean_name;
            st.adv_version += 1;
        }
        if let Some(ep) = endpoint_id {
            if st.endpoint_id != Some(ep) {
                st.endpoint_id = Some(ep);
                st.adv_version += 1;
            }
        }
        if let Some(port) = py_bt_rx_port.filter(|&p| p > 0) {
            st.py_bt_rx_port = port;
        }
        if !enabled {
            st.py_bt_rx_port = 0;
            if st.enabled {
                st.adv_version += 1;
            }
        }
        st.enabled = enabled;
        self.notify_radio.notify_one();
    }

    pub fn set_discoverable(&self, discoverable: bool) {
        let mut st = self.state.lock().unwrap();
        if !st.disposed && st.discoverable != discoverable {
            st.discoverable = discoverable;
            self.notify_radio.notify_one();
        }
    }

    pub fn set_looking(&self, looking: bool) {
        let mut st = self.state.lock().unwrap();
        if !st.disposed && st.looking != looking {
            st.looking = looking;
            self.notify_radio.notify_one();
        }
    }

    pub fn set_radio_yield(&self, yield_radio: bool) {
        let mut st = self.state.lock().unwrap();
        if !st.disposed && st.radio_yield != yield_radio {
            st.radio_yield = yield_radio;
            self.notify_radio.notify_one();
        }
    }

    /// MTA advertises next to us. An aborted GATT advert is then retried with
    /// back-off, since each retry makes Windows interrupt the MTA adverts (#735).
    /// Without MTA the retry stays at every tick.
    pub fn set_shared_air(&self, shared: bool) {
        let mut st = self.state.lock().unwrap();
        if !st.disposed {
            st.shared_air = shared;
        }
    }

    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap();
        if st.disposed {
            return;
        }
        st.disposed = true;
        st.enabled = false;
        st.looking = false;
        self.stopped.store(true, Ordering::Release);
        self.notify_radio.notify_one();
    }
}

impl Drop for QuickShareBleHandle {
    fn drop(&mut self) {
        self.stop();
        let _ = &self.rt_handle;
    }
}

/// Starts the Quick Share BLE/GATT/RFCOMM + `127.0.0.1` loopback proxy subsystem.
pub fn start_quickshare_ble<P, N, L>(on_peer: P, on_nudge: N, log: L) -> QuickShareBleHandle
where
    P: Fn(QuickShareBlePeer) + Send + Sync + 'static,
    N: Fn() + Send + Sync + 'static,
    L: Fn(&str) + Send + Sync + 'static,
{
    let token = generate_proxy_token();
    let listener = std::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
        .expect("bind QuickShare loopback proxy");
    listener.set_nonblocking(true).ok();
    let proxy_port = listener.local_addr().map(|a| a.port()).unwrap_or(0);

    let state = Arc::new(Mutex::new(ConfigState {
        discoverable: true,
        device_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "windrop".into()),
        ..ConfigState::default()
    }));
    let notify_radio = Arc::new(tokio::sync::Notify::new());
    let stopped = Arc::new(AtomicBool::new(false));

    let on_peer = Arc::new(on_peer);
    let on_nudge = Arc::new(on_nudge);
    let log = Arc::new(log);

    #[cfg(windows)]
    {
        let owned_rt = if tokio::runtime::Handle::try_current().is_ok() {
            None
        } else {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .worker_threads(2)
                .build()
                .ok()
        };
        let handle = owned_rt
            .as_ref()
            .map(|r| r.handle().clone())
            .unwrap_or_else(|| tokio::runtime::Handle::current());

        let async_listener = {
            let _guard = handle.enter();
            tokio::net::TcpListener::from_std(listener).expect("tokio TcpListener")
        };

        // Spawn TCP loopback proxy loop
        {
            let token_p = token.clone();
            let stopped_p = stopped.clone();
            let log_p = log.clone();
            handle.spawn(win::accept_proxy_loop(
                async_listener,
                token_p,
                stopped_p,
                log_p,
            ));
        }

        // Spawn radio synchronization loop
        {
            let state_r = state.clone();
            let notify_r = notify_radio.clone();
            let stopped_r = stopped.clone();
            let token_r = token.clone();
            handle.spawn(win::run_radio_loop(
                state_r,
                notify_r,
                stopped_r,
                token_r,
                on_peer,
                on_nudge,
                log,
            ));
        }

        QuickShareBleHandle {
            proxy_port,
            proxy_token: token,
            state,
            notify_radio,
            stopped,
            rt_handle: Some(handle),
            _owned_rt: owned_rt,
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (listener, on_peer, on_nudge, log);
        QuickShareBleHandle {
            proxy_port,
            proxy_token: token,
            state,
            notify_radio,
            stopped,
            rt_handle: None,
        }
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use crate::ble::winrt_util::{buffer_from_bytes, bytes_from_buffer, ensure_mta};
    use std::collections::HashSet;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use windows::core::GUID;
    use windows::Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisement, BluetoothLEAdvertisementDataSection,
        BluetoothLEAdvertisementPublisher, BluetoothLEAdvertisementPublisherStatus,
        BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
        BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementWatcherStatus, BluetoothLEAdvertisementWatcherStoppedEventArgs,
        BluetoothLEScanningMode,
    };
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristicProperties, GattCommunicationStatus, GattLocalCharacteristicParameters,
        GattProtectionLevel, GattServiceProvider, GattServiceProviderAdvertisementStatus,
        GattServiceProviderAdvertisingParameters,
    };
    use windows::Devices::Bluetooth::Rfcomm::{RfcommServiceId, RfcommServiceProvider};
    use windows::Devices::Bluetooth::{
        BluetoothAdapter, BluetoothAddressType, BluetoothCacheMode, BluetoothDevice,
        BluetoothError, BluetoothLEDevice,
    };
    use windows::Devices::Radios::RadioState;
    use windows::Foundation::TypedEventHandler;
    use windows::Networking::Sockets::{
        SocketProtectionLevel, SocketQualityOfService, StreamSocket, StreamSocketListener,
        StreamSocketListenerConnectionReceivedEventArgs,
    };
    use windows::Storage::Streams::{Buffer, DataWriter, InputStreamOptions};

    const COPRESENCE_UUID: GUID = GUID::from_u128(0x0000fef3_0000_1000_8000_00805f9b34fb);
    const NEARBY_SHARING_RFCOMM_UUID: GUID =
        GUID::from_u128(0xa82efa21_ae5c_3dde_9bbc_f16da7b16c5a);

    fn slot_uuid(slot: u8) -> GUID {
        GUID::from_values(0, 0, 0x3000, [0x80, 0x00, 0, 0, 0, 0, 0, slot])
    }

    pub async fn accept_proxy_loop(
        listener: TcpListener,
        token: String,
        stopped: Arc<AtomicBool>,
        log: Arc<dyn Fn(&str) + Send + Sync>,
    ) {
        while !stopped.load(Ordering::Acquire) {
            tokio::select! {
                res = listener.accept() => {
                    match res {
                        Ok((stream, _)) => {
                            let tok = token.clone();
                            let stp = stopped.clone();
                            let lg = log.clone();
                            tokio::spawn(handle_proxy_client(stream, tok, stp, lg));
                        }
                        Err(_) => break,
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
    }

    async fn handle_proxy_client(
        stream: TcpStream,
        token: String,
        stopped: Arc<AtomicBool>,
        log: Arc<dyn Fn(&str) + Send + Sync>,
    ) {
        let _ = stream.set_nodelay(true);
        let (rx, mut tx) = stream.into_split();
        let mut reader = BufReader::new(rx);
        let mut line = String::new();
        let read_res = tokio::time::timeout(Duration::from_secs(12), async {
            let mut limited = (&mut reader).take(256);
            limited.read_line(&mut line).await
        })
        .await;
        let Ok(Ok(n)) = read_res else {
            return;
        };
        if n == 0 {
            return;
        }
        let parts: Vec<&str> = line.trim().split_whitespace().collect();
        if parts.len() != 3
            || !parts[0].eq_ignore_ascii_case("CONNECT")
            || !constant_time_eq(parts[2], &token)
        {
            let _ = tx.write_all(b"ERR unauthorized\n").await;
            return;
        }
        let Some(bt_addr) = parse_mac(parts[1]) else {
            let _ = tx.write_all(b"ERR bad_mac\n").await;
            return;
        };

        let dial_res = tokio::time::timeout(
            Duration::from_secs(12),
            tokio::task::spawn_blocking(move || -> Result<StreamSocket, String> {
                ensure_mta();
                let dev = BluetoothDevice::FromBluetoothAddressAsync(bt_addr)
                    .map_err(|e| format!("{e}"))?
                    .get()
                    .map_err(|e| format!("{e}"))?;
                let svc_id = RfcommServiceId::FromUuid(NEARBY_SHARING_RFCOMM_UUID)
                    .map_err(|e| format!("{e}"))?;
                let res = dev
                    .GetRfcommServicesForIdWithCacheModeAsync(&svc_id, BluetoothCacheMode::Uncached)
                    .map_err(|e| format!("{e}"))?
                    .get()
                    .map_err(|e| format!("{e}"))?;
                let svcs = res.Services().map_err(|e| format!("{e}"))?;
                let first = svcs
                    .into_iter()
                    .next()
                    .ok_or_else(|| format!("RFCOMM service unavailable"))?;
                let sock = StreamSocket::new().map_err(|e| format!("{e}"))?;
                sock.ConnectWithProtectionLevelAsync(
                    &first.ConnectionHostName().map_err(|e| format!("{e}"))?,
                    &first.ConnectionServiceName().map_err(|e| format!("{e}"))?,
                    SocketProtectionLevel::PlainSocket,
                )
                .map_err(|e| format!("{e}"))?
                .get()
                .map_err(|e| format!("{e}"))?;
                Ok(sock)
            }),
        )
        .await;

        let sock = match dial_res {
            Ok(Ok(Ok(s))) => s,
            Ok(Ok(Err(e))) => {
                log(&format!("Quick Share BT RFCOMM dial failed: {e}"));
                let _ = tx.write_all(b"ERR rfcomm_dial\n").await;
                return;
            }
            _ => {
                log("Quick Share BT RFCOMM dial failed: timeout");
                let _ = tx.write_all(b"ERR rfcomm_dial\n").await;
                return;
            }
        };

        if tx.write_all(b"OK\n").await.is_err() {
            let _ = sock.Close();
            return;
        }
        let remote_mac = format_mac(bt_addr);
        log(&format!("Quick Share BT RFCOMM connected -> {remote_mac}"));
        let tcp_rx = reader.into_inner();
        pump_bidirectional(sock, tcp_rx, tx, stopped).await;
    }

    async fn pump_bidirectional(
        sock: StreamSocket,
        mut tcp_rx: tokio::net::tcp::OwnedReadHalf,
        mut tcp_tx: tokio::net::tcp::OwnedWriteHalf,
        stopped: Arc<AtomicBool>,
    ) {
        let (bt_out_tx, mut bt_out_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(32);
        let sock_close_flag = Arc::new(AtomicBool::new(false));
        let flag_r = sock_close_flag.clone();
        let stop_r = stopped.clone();
        let sock_r = sock.clone();

        let rt = tokio::runtime::Handle::current();
        let bt_reader_task = tokio::task::spawn_blocking(move || {
            ensure_mta();
            let Ok(input) = sock_r.InputStream() else {
                return;
            };
            let Ok(buf) = Buffer::Create(16384) else { return };
            while !flag_r.load(Ordering::Acquire) && !stop_r.load(Ordering::Acquire) {
                let Ok(op) = input.ReadAsync(&buf, 16384, InputStreamOptions::Partial) else {
                    break;
                };
                let Ok(read_buf) = op.get() else { break };
                let Ok(bytes) = bytes_from_buffer(&read_buf) else {
                    break;
                };
                if bytes.is_empty() {
                    break;
                }
                if bt_out_tx.blocking_send(bytes).is_err() {
                    break;
                }
            }
        });

        let to_tcp = async {
            while let Some(chunk) = bt_out_rx.recv().await {
                if tcp_tx.write_all(&chunk).await.is_err() {
                    break;
                }
            }
            let _ = tcp_tx.shutdown().await;
        };

        let sock_w = sock.clone();
        let to_bt = async {
            let mut buf = vec![0u8; 16384];
            loop {
                match tcp_rx.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let data = buf[..n].to_vec();
                        let sw = sock_w.clone();
                        let res = tokio::task::spawn_blocking(move || -> windows::core::Result<()> {
                            ensure_mta();
                            let out = sw.OutputStream()?;
                            let ibuf = buffer_from_bytes(&data)?;
                            out.WriteAsync(&ibuf)?.get()?;
                            out.FlushAsync()?.get()?;
                            Ok(())
                        })
                        .await;
                        if !matches!(res, Ok(Ok(()))) {
                            break;
                        }
                    }
                }
            }
        };

        tokio::select! {
            _ = to_tcp => {}
            _ = to_bt => {}
        }

        sock_close_flag.store(true, Ordering::Release);
        let _ = sock.Close();
        let _ = rt.spawn(async move {
            let _ = bt_reader_task.await;
        });
    }

    #[derive(Default)]
    struct RadioHandles {
        rfcomm: Option<RfcommServiceProvider>,
        rfcomm_listener: Option<StreamSocketListener>,
        gatt: Option<GattServiceProvider>,
        ext_adv_pub: Option<BluetoothLEAdvertisementPublisher>,
        fast_init_pub: Option<BluetoothLEAdvertisementPublisher>,
        watcher: Option<BluetoothLEAdvertisementWatcher>,
        published_version: Option<u64>,
        medium_adv: Option<Vec<u8>>,
        last_error: Option<String>,
        last_fast_init_log: Option<Instant>,
    }

    impl RadioHandles {
        fn stop_watcher(&mut self) {
            if let Some(w) = self.watcher.take() {
                let _ = w.Stop();
            }
        }
        fn stop_fast_init(&mut self) {
            if let Some(p) = self.fast_init_pub.take() {
                let _ = p.Stop();
            }
        }
        fn stop_gatt(&mut self) {
            if let Some(g) = self.gatt.take() {
                let _ = g.StopAdvertising();
            }
            if let Some(p) = self.ext_adv_pub.take() {
                let _ = p.Stop();
            }
            self.medium_adv = None;
            self.published_version = None;
        }
        fn stop_rfcomm(&mut self) {
            if let Some(r) = self.rfcomm.take() {
                let _ = r.StopAdvertising();
            }
            if let Some(l) = self.rfcomm_listener.take() {
                let _ = l.Close();
            }
        }
        fn stop_all(&mut self) {
            self.stop_watcher();
            self.stop_fast_init();
            self.stop_gatt();
            self.stop_rfcomm();
        }
    }

    fn start_service_data_publisher(
        uuid16: u16,
        body: &[u8],
        extended: bool,
        label: &str,
        log: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Option<BluetoothLEAdvertisementPublisher> {
        let mut data = Vec::with_capacity(2 + body.len());
        data.extend_from_slice(&uuid16.to_le_bytes());
        data.extend_from_slice(body);
        let ibuf = buffer_from_bytes(&data).ok()?;
        let sec = BluetoothLEAdvertisementDataSection::Create(0x16, &ibuf).ok()?;
        let adv = BluetoothLEAdvertisement::new().ok()?;
        adv.DataSections().ok()?.Append(&sec).ok()?;
        let pub_ = BluetoothLEAdvertisementPublisher::Create(&adv).ok()?;
        if extended {
            let _ = pub_.SetUseExtendedAdvertisement(true);
        }
        let lbl = label.to_string();
        let _ = pub_.StatusChanged(&TypedEventHandler::<
            BluetoothLEAdvertisementPublisher,
            BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
        >::new(move |_, e| {
            if let Some(e) = e {
                if let Ok(st) = e.Status() {
                    if st == BluetoothLEAdvertisementPublisherStatus::Started
                        || st == BluetoothLEAdvertisementPublisherStatus::Aborted
                    {
                        let err = e.Error().ok();
                        log(&format!("Quick Share BLE {lbl} status: {st:?} (err={err:?})"));
                    }
                }
            }
            Ok(())
        }));
        pub_.Start().ok()?;
        Some(pub_)
    }

    pub async fn run_radio_loop(
        state: Arc<Mutex<ConfigState>>,
        notify: Arc<tokio::sync::Notify>,
        stopped: Arc<AtomicBool>,
        token: String,
        on_peer: Arc<dyn Fn(QuickShareBlePeer) + Send + Sync>,
        on_nudge: Arc<dyn Fn() + Send + Sync>,
        log: Arc<dyn Fn(&str) + Send + Sync>,
    ) {
        let handles = Arc::new(Mutex::new(RadioHandles::default()));
        let gatt_cooldowns = Arc::new(Mutex::new(HashMap::<String, Instant>::new()));
        let gatt_inflight = Arc::new(Mutex::new(HashSet::<u32>::new()));
        let advert_gate = Arc::new(Mutex::new(QuickShareAdverts::default()));
        let gatt_sem = Arc::new(tokio::sync::Semaphore::new(2));
        let rt_handle = tokio::runtime::Handle::current();

        while !stopped.load(Ordering::Acquire) {
            tokio::select! {
                _ = notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
            if stopped.load(Ordering::Acquire) {
                break;
            }
            let snapshot = {
                let st = state.lock().unwrap();
                (
                    st.enabled && st.py_bt_rx_port > 0 && st.endpoint_id.is_some(),
                    st.discoverable,
                    st.looking,
                    st.radio_yield,
                    st.adv_version,
                    st.endpoint_id,
                    st.device_name.clone(),
                    st.shared_air,
                )
            };
            let (ready, disc_flag, look_flag, yield_flag, version, endpoint_id, name, shared_air) =
                snapshot;
            let discoverable = ready && disc_flag;
            let want_gatt = discoverable && !yield_flag;
            let want_scan = ready && !yield_flag && look_flag;

            {
                let mut h = handles.lock().unwrap();
                if !want_scan {
                    h.stop_watcher();
                    h.stop_fast_init();
                }
                if !want_gatt || h.published_version != Some(version) {
                    h.stop_gatt();
                }
                if !discoverable {
                    h.stop_rfcomm();
                }
                if !ready || (!want_scan && !discoverable) {
                    h.last_error = None;
                    continue;
                }
            }

            let state_c = state.clone();
            let handles_c = handles.clone();
            let token_c = token.clone();
            let on_peer_c = on_peer.clone();
            let on_nudge_c = on_nudge.clone();
            let log_c = log.clone();
            let gatt_cd = gatt_cooldowns.clone();
            let gatt_inf = gatt_inflight.clone();
            let gate_c = advert_gate.clone();
            let gatt_s = gatt_sem.clone();
            let stopped_c = stopped.clone();
            let rt_c = rt_handle.clone();

            let _ = tokio::task::spawn_blocking(move || {
                ensure_mta();
                let adapter = BluetoothAdapter::GetDefaultAsync()
                    .ok()
                    .and_then(|op| op.get().ok());
                let Some(adapter) = adapter else {
                    handles_c.lock().unwrap().stop_all();
                    return;
                };
                let radio_off = adapter
                    .GetRadioAsync()
                    .ok()
                    .and_then(|op| op.get().ok())
                    .and_then(|r| r.State().ok())
                    .is_some_and(|s| s == RadioState::Off || s == RadioState::Disabled);
                if radio_off {
                    let mut h = handles_c.lock().unwrap();
                    h.stop_all();
                    if h.last_error.as_deref() != Some("Quick Share Bluetooth radio unavailable") {
                        h.last_error = Some("Quick Share Bluetooth radio unavailable".into());
                        log_c("Quick Share Bluetooth radio unavailable");
                    }
                    return;
                }

                let ext_supported = adapter.IsExtendedAdvertisingSupported().unwrap_or(false);
                let bt_addr = adapter.BluetoothAddress().unwrap_or(0);
                {
                    let mut st = state_c.lock().unwrap();
                    st.local_bt_addr = bt_addr;
                    st.ext_adv_supported = ext_supported;
                }

                // Start scanner & Fast Init
                if want_scan {
                    let mut h = handles_c.lock().unwrap();
                    if h.watcher
                        .as_ref()
                        .and_then(|w| w.Status().ok())
                        != Some(BluetoothLEAdvertisementWatcherStatus::Started)
                    {
                        h.stop_watcher();
                        if let Ok(w) = BluetoothLEAdvertisementWatcher::new() {
                            let _ = w.SetScanningMode(BluetoothLEScanningMode::Active);
                            let _ = w.SetAllowExtendedAdvertisements(true);
                            let st_w = state_c.clone();
                            let h_w = handles_c.clone();
                            let peer_cb = on_peer_c.clone();
                            let nudge_cb = on_nudge_c.clone();
                            let log_w = log_c.clone();
                            let cd_w = gatt_cd.clone();
                            let inf_w = gatt_inf.clone();
                            let sem_w = gatt_s.clone();
                            let stp_w = stopped_c.clone();
                            let rt_w = rt_c.clone();
                            let _ = w.Received(&TypedEventHandler::<
                                BluetoothLEAdvertisementWatcher,
                                BluetoothLEAdvertisementReceivedEventArgs,
                            >::new(move |_, args| {
                                let Some(args) = args else { return Ok(()) };
                                let addr = args.BluetoothAddress().unwrap_or(0);
                                if addr == 0 {
                                    return Ok(());
                                }
                                let (active, local_addr, local_ext) = {
                                    let st = st_w.lock().unwrap();
                                    (
                                        !st.disposed && st.enabled && st.looking && !st.radio_yield,
                                        st.local_bt_addr,
                                        st.ext_adv_supported,
                                    )
                                };
                                if !active || addr == local_addr {
                                    return Ok(());
                                }
                                let Ok(adv) = args.Advertisement() else {
                                    return Ok(());
                                };
                                let Ok(sections) = adv.GetSectionsByType(0x16) else {
                                    return Ok(());
                                };
                                for sec in sections {
                                    let Ok(buf) = sec.Data() else { continue };
                                    let Ok(bytes) = bytes_from_buffer(&buf) else {
                                        continue;
                                    };
                                    if bytes.len() < 2 {
                                        continue;
                                    }
                                    let uuid16 = u16::from_le_bytes([bytes[0], bytes[1]]);
                                    if uuid16 == 0xFE2C {
                                        if bytes.len() >= 5
                                            && bytes[2] == 0xFC
                                            && bytes[3] == 0x12
                                            && bytes[4] == 0x8E
                                        {
                                            let mut hh = h_w.lock().unwrap();
                                            let now = Instant::now();
                                            if hh.last_fast_init_log.map_or(true, |t| {
                                                now.saturating_duration_since(t)
                                                    >= Duration::from_secs(15)
                                            }) {
                                                hh.last_fast_init_log = Some(now);
                                                log_w("Quick Share BLE Fast Initiation received (0xFE2C)");
                                            }
                                            drop(hh);
                                            nudge_cb();
                                        }
                                    } else if uuid16 == 0xFEF3 {
                                        let svc_data = &bytes[2..];
                                        if let Ok(peer) = try_parse_medium_advertisement(svc_data) {
                                            if is_public_rfcomm_peer(&peer) {
                                                peer_cb(peer);
                                            }
                                            continue;
                                        }
                                        let Some((slots, hash, peer_ext)) =
                                            try_parse_advertisement_header(svc_data)
                                        else {
                                            continue;
                                        };
                                        if !should_fetch_gatt_slots(local_ext, peer_ext) {
                                            continue;
                                        }
                                        let addr_type = args
                                            .BluetoothAddressType()
                                            .unwrap_or(BluetoothAddressType::Unspecified);
                                        let hdr_key = format!("hdr:{hash:08X}");
                                        let addr_key = format!("addr:{addr:012X}:{addr_type:?}");
                                        let now = Instant::now();
                                        {
                                            let cd = cd_w.lock().unwrap();
                                            if cd.get(&hdr_key).is_some_and(|&u| now < u)
                                                || cd.get(&addr_key).is_some_and(|&u| now < u)
                                            {
                                                continue;
                                            }
                                        }
                                        if !inf_w.lock().unwrap().insert(hash) {
                                            continue;
                                        }
                                        let peer_f = peer_cb.clone();
                                        let cd_f = cd_w.clone();
                                        let inf_f = inf_w.clone();
                                        let sem_f = sem_w.clone();
                                        let stp_f = stp_w.clone();
                                        let st_f = st_w.clone();
                                        rt_w.spawn(async move {
                                            fetch_gatt_slots(
                                                addr, addr_type, slots, hash, hdr_key, addr_key,
                                                sem_f, cd_f, inf_f, stp_f, st_f, peer_f,
                                            )
                                            .await;
                                        });
                                    }
                                }
                                Ok(())
                            }));
                            let log_stop = log_c.clone();
                            let _ = w.Stopped(&TypedEventHandler::<
                                BluetoothLEAdvertisementWatcher,
                                BluetoothLEAdvertisementWatcherStoppedEventArgs,
                            >::new(move |s, e| {
                                if let (Some(s), Some(e)) = (s, e) {
                                    log_stop(&format!(
                                        "Quick Share BLE scan stopped ({:?}, err={:?})",
                                        s.Status().ok(),
                                        e.Error().ok()
                                    ));
                                }
                                Ok(())
                            }));
                            if w.Start().is_ok() {
                                log_c("Quick Share BLE scan started (active, extended enabled)");
                                h.watcher = Some(w);
                            }
                        }
                    }
                    let active = h.fast_init_pub.as_ref().and_then(|p| p.Status().ok()).is_some_and(
                        |s| {
                            s == BluetoothLEAdvertisementPublisherStatus::Started
                                || s == BluetoothLEAdvertisementPublisherStatus::Waiting
                        },
                    );
                    let down = h.fast_init_pub.is_none();
                    if gate_c.lock().unwrap().fast_init.start_now(
                        Instant::now(),
                        shared_air,
                        down,
                        !down && !active,
                    ) {
                        h.stop_fast_init();
                        h.fast_init_pub = start_service_data_publisher(
                            0xFE2C,
                            &FAST_INIT_SERVICE_DATA,
                            false,
                            "Fast Initiation",
                            log_c.clone(),
                        );
                    }
                }

                // Ensure RFCOMM server
                if discoverable && handles_c.lock().unwrap().rfcomm.is_none() {
                    if let Ok(svc_id) = RfcommServiceId::FromUuid(NEARBY_SHARING_RFCOMM_UUID) {
                        if let Ok(provider) = RfcommServiceProvider::CreateAsync(&svc_id)
                            .and_then(|op| op.get())
                        {
                            if let Ok(listener) = StreamSocketListener::new() {
                                if let Ok(ctrl) = listener.Control() {
                                    let _ = ctrl.SetQualityOfService(SocketQualityOfService::LowLatency);
                                    let _ = ctrl.SetKeepAlive(true);
                                }
                                let st_acc = state_c.clone();
                                let tok_acc = token_c.clone();
                                let stp_acc = stopped_c.clone();
                                let log_acc = log_c.clone();
                                let rt_acc = rt_c.clone();
                                let _ = listener.ConnectionReceived(&TypedEventHandler::<
                                    StreamSocketListener,
                                    StreamSocketListenerConnectionReceivedEventArgs,
                                >::new(move |_, args| {
                                    let Some(args) = args else { return Ok(()) };
                                    let Ok(bt_sock) = args.Socket() else {
                                        return Ok(());
                                    };
                                    let remote_mac = bt_sock
                                        .Information()
                                        .ok()
                                        .and_then(|i| i.RemoteHostName().ok())
                                        .and_then(|h| h.RawName().ok())
                                        .and_then(|s| parse_mac(&s.to_string()))
                                        .map(format_mac)
                                        .unwrap_or_else(|| "unknown".to_string());
                                    log_acc(&format!("Quick Share BT RFCOMM accepted ({remote_mac})"));
                                    let py_port = {
                                        let st = st_acc.lock().unwrap();
                                        if st.enabled && !st.disposed {
                                            st.py_bt_rx_port
                                        } else {
                                            0
                                        }
                                    };
                                    if py_port == 0 {
                                        let _ = bt_sock.Close();
                                        return Ok(());
                                    }
                                    let tok = tok_acc.clone();
                                    let stp = stp_acc.clone();
                                    let lg = log_acc.clone();
                                    rt_acc.spawn(async move {
                                        let Ok(tcp) = TcpStream::connect(SocketAddr::from((
                                            [127, 0, 0, 1],
                                            py_port,
                                        )))
                                        .await
                                        else {
                                            let _ = bt_sock.Close();
                                            return;
                                        };
                                        let _ = tcp.set_nodelay(true);
                                        let (tcp_rx, mut tcp_tx) = tcp.into_split();
                                        let mac_field = if remote_mac == "unknown" {
                                            ""
                                        } else {
                                            remote_mac.as_str()
                                        };
                                        let hdr = format!(
                                            "{{\"bt_mac\":\"{mac_field}\",\"token\":\"{tok}\"}}\n"
                                        );
                                        if tcp_tx.write_all(hdr.as_bytes()).await.is_err() {
                                            let _ = bt_sock.Close();
                                            return;
                                        }
                                        pump_bidirectional(bt_sock, tcp_rx, tcp_tx, stp).await;
                                        lg(&format!("Quick Share BT RFCOMM closed ({remote_mac})"));
                                    });
                                    Ok(())
                                }));

                                let bound = provider
                                    .ServiceId()
                                    .and_then(|id| id.AsString())
                                    .and_then(|name| {
                                        listener
                                            .BindServiceNameWithProtectionLevelAsync(
                                                &name,
                                                SocketProtectionLevel::PlainSocket,
                                            )?
                                            .get()
                                    });
                                if bound.is_ok() {
                                    if let (Ok(sdp_w), Ok(attrs)) =
                                        (DataWriter::new(), provider.SdpRawAttributes())
                                    {
                                        let _ = sdp_w.WriteByte(0x25);
                                        let _ = sdp_w.WriteByte(SERVICE_ID_BYTES.len() as u8);
                                        let _ = sdp_w.WriteBytes(SERVICE_ID_BYTES);
                                        if let Ok(buf) = sdp_w.DetachBuffer() {
                                            let _ = attrs.Insert(0x0100, &buf);
                                        }
                                    }
                                    if provider
                                        .StartAdvertisingWithRadioDiscoverability(&listener, false)
                                        .is_ok()
                                    {
                                        let mut h = handles_c.lock().unwrap();
                                        h.rfcomm = Some(provider);
                                        h.rfcomm_listener = Some(listener);
                                        log_c(&format!(
                                            "Quick Share BT RFCOMM listening ({})",
                                            format_mac(bt_addr)
                                        ));
                                    }
                                }
                            }
                        }
                    }
                }

                // Ensure GATT + Extended advertising
                if want_gatt && handles_c.lock().unwrap().rfcomm.is_some() {
                    if let Some(ep) = endpoint_id {
                        let medium = build_medium_advertisement(&ep, &name, bt_addr);
                        let needs_gatt = {
                            let mut h = handles_c.lock().unwrap();
                            h.published_version = Some(version);
                            if h.medium_adv.is_none() {
                                h.medium_adv = Some(medium.clone());
                            }
                            if ext_supported {
                                let ext_active = h
                                    .ext_adv_pub
                                    .as_ref()
                                    .and_then(|p| p.Status().ok())
                                    .is_some_and(|s| {
                                        s == BluetoothLEAdvertisementPublisherStatus::Started
                                            || s == BluetoothLEAdvertisementPublisherStatus::Waiting
                                    });
                                let down = h.ext_adv_pub.is_none();
                                if gate_c.lock().unwrap().extended.start_now(
                                    Instant::now(),
                                    shared_air,
                                    down,
                                    !down && !ext_active,
                                ) {
                                    if let Some(p) = h.ext_adv_pub.take() {
                                        let _ = p.Stop();
                                    }
                                    h.ext_adv_pub = start_service_data_publisher(
                                        0xFEF3,
                                        &medium,
                                        true,
                                        "extended",
                                        log_c.clone(),
                                    );
                                }
                            }
                            h.gatt.is_none()
                        };
                        if needs_gatt {
                            if let Ok(res) =
                                GattServiceProvider::CreateAsync(COPRESENCE_UUID).and_then(|o| o.get())
                            {
                                if res.Error().ok() == Some(BluetoothError::Success) {
                                    if let Ok(provider) = res.ServiceProvider() {
                                        if let (Ok(svc), Ok(params), Ok(val_buf)) = (
                                            provider.Service(),
                                            GattLocalCharacteristicParameters::new(),
                                            buffer_from_bytes(&medium),
                                        ) {
                                            let _ = params.SetCharacteristicProperties(
                                                GattCharacteristicProperties::Read,
                                            );
                                            let _ = params
                                                .SetReadProtectionLevel(GattProtectionLevel::Plain);
                                            let _ = params.SetStaticValue(&val_buf);
                                            if svc
                                                .CreateCharacteristicAsync(slot_uuid(0), &params)
                                                .and_then(|o| o.get())
                                                .is_ok()
                                            {
                                                let mut h2 = handles_c.lock().unwrap();
                                                h2.gatt = Some(provider);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let h = handles_c.lock().unwrap();
                        let ext_started = h
                            .ext_adv_pub
                            .as_ref()
                            .and_then(|p| p.Status().ok())
                            == Some(BluetoothLEAdvertisementPublisherStatus::Started);
                        if let Some(gatt) = h.gatt.as_ref() {
                            if let Ok(st) = gatt.AdvertisementStatus() {
                                let aborted = st == GattServiceProviderAdvertisementStatus::Aborted;
                                let down = st == GattServiceProviderAdvertisementStatus::Created
                                    || st == GattServiceProviderAdvertisementStatus::Stopped;
                                if gate_c.lock().unwrap().gatt.start_now(
                                    Instant::now(),
                                    shared_air,
                                    down,
                                    aborted,
                                ) {
                                    if aborted {
                                        let _ = gatt.StopAdvertising();
                                    }
                                    if let Ok(p) = GattServiceProviderAdvertisingParameters::new() {
                                        let _ = p.SetIsConnectable(true);
                                        let _ = p.SetIsDiscoverable(true);
                                        let hdr = build_advertisement_header(&medium, ext_started);
                                        if let Ok(hbuf) = buffer_from_bytes(&hdr) {
                                            let _ = p.SetServiceData(&hbuf);
                                        }
                                        let _ = gatt.StartAdvertisingWithParameters(&p);
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }

        handles.lock().unwrap().stop_all();
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_gatt_slots(
        ble_addr: u64,
        addr_type: BluetoothAddressType,
        num_slots: usize,
        hash: u32,
        hdr_key: String,
        addr_key: String,
        sem: Arc<tokio::sync::Semaphore>,
        cooldowns: Arc<Mutex<HashMap<String, Instant>>>,
        inflight: Arc<Mutex<HashSet<u32>>>,
        stopped: Arc<AtomicBool>,
        state: Arc<Mutex<ConfigState>>,
        on_peer: Arc<dyn Fn(QuickShareBlePeer) + Send + Sync>,
    ) {
        let Ok(permit) = tokio::time::timeout(Duration::from_millis(1500), sem.acquire()).await
        else {
            inflight.lock().unwrap().remove(&hash);
            return;
        };
        let Ok(permit) = permit else {
            inflight.lock().unwrap().remove(&hash);
            return;
        };

        let any_read = tokio::task::spawn_blocking(move || -> bool {
            ensure_mta();
            if stopped.load(Ordering::Acquire) {
                return false;
            }
            let dev_op = match addr_type {
                BluetoothAddressType::Random | BluetoothAddressType::Public => {
                    BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                        ble_addr, addr_type,
                    )
                }
                _ => BluetoothLEDevice::FromBluetoothAddressAsync(ble_addr),
            };
            let Ok(dev) = dev_op.and_then(|o| o.get()) else {
                return false;
            };
            let mut svc_res = dev
                .GetGattServicesForUuidWithCacheModeAsync(
                    COPRESENCE_UUID,
                    BluetoothCacheMode::Cached,
                )
                .and_then(|o| o.get())
                .ok();
            if svc_res.as_ref().is_none_or(|r| {
                r.Status().ok() != Some(GattCommunicationStatus::Success)
                    || r.Services().ok().is_none_or(|s| s.Size().unwrap_or(0) == 0)
            }) {
                svc_res = dev
                    .GetGattServicesForUuidWithCacheModeAsync(
                        COPRESENCE_UUID,
                        BluetoothCacheMode::Uncached,
                    )
                    .and_then(|o| o.get())
                    .ok();
            }
            let Some(svc) = svc_res
                .and_then(|r| r.Services().ok())
                .and_then(|s| s.into_iter().next())
            else {
                return false;
            };
            let mut chars_res = svc
                .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Cached)
                .and_then(|o| o.get())
                .ok();
            if chars_res.as_ref().is_none_or(|r| {
                r.Status().ok() != Some(GattCommunicationStatus::Success)
                    || r.Characteristics().ok().is_none_or(|c| c.Size().unwrap_or(0) == 0)
            }) {
                chars_res = svc
                    .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)
                    .and_then(|o| o.get())
                    .ok();
            }
            let Some(chars) = chars_res.and_then(|r| r.Characteristics().ok()) else {
                return false;
            };
            let mut read_any = false;
            for slot in 0..num_slots.min(16) {
                let target = slot_uuid(slot as u8);
                let Some(ch) = chars.clone().into_iter().find(|c| c.Uuid().ok() == Some(target))
                else {
                    continue;
                };
                if ch.ProtectionLevel().ok() != Some(GattProtectionLevel::Plain) {
                    continue;
                }
                let Ok(val) = ch
                    .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)
                    .and_then(|o| o.get())
                else {
                    continue;
                };
                if val.Status().ok() != Some(GattCommunicationStatus::Success) {
                    continue;
                }
                let Ok(buf) = val.Value() else { continue };
                let Ok(raw) = bytes_from_buffer(&buf) else {
                    continue;
                };
                read_any = true;
                if let Ok(peer) = try_parse_medium_advertisement(&raw) {
                    if is_public_rfcomm_peer(&peer) {
                        let ok = {
                            let st = state.lock().unwrap();
                            !st.disposed && st.enabled && st.looking && !st.radio_yield
                        };
                        if ok {
                            on_peer(peer);
                        }
                    }
                }
            }
            read_any
        })
        .await
        .unwrap_or(false);

        let ttl = if any_read {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(30)
        };
        let until = Instant::now() + ttl;
        {
            let mut cd = cooldowns.lock().unwrap();
            if cd.len() > 256 {
                cd.clear();
            }
            cd.insert(hdr_key, until);
            if !any_read {
                cd.insert(addr_key, until);
            }
        }
        drop(permit);
        inflight.lock().unwrap().remove(&hash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medium_advertisement_and_header_roundtrip() {
        let ep = [0x11, 0x22, 0x33, 0x44];
        let mac = 0xAA_BB_CC_DD_EE_FFu64;
        let adv = build_medium_advertisement(&ep, "Test Laptop", mac);
        let peer = try_parse_medium_advertisement(&adv).expect("parse medium adv");
        assert_eq!(peer.endpoint_id_hex, "11223344");
        assert_eq!(peer.name, "Test Laptop");
        assert_eq!(peer.device_type, 3); // LAPTOP
        assert_eq!(peer.bt_mac, "AA:BB:CC:DD:EE:FF");
        assert!(is_public_rfcomm_peer(&peer));

        let hdr = build_advertisement_header(&adv, true);
        let (slots, _hash, ext) = try_parse_advertisement_header(&hdr).expect("parse hdr");
        assert_eq!(slots, 1);
        assert!(ext);
        assert!(!should_fetch_gatt_slots(true, true));
        assert!(should_fetch_gatt_slots(true, false));
        assert!(should_fetch_gatt_slots(false, true));
    }

    #[test]
    fn base64_encoded_header_parses() {
        let adv = build_medium_advertisement(&[1, 2, 3, 4], "PC", 0x112233445566);
        let hdr = build_advertisement_header(&adv, false);
        let b64 = B64.encode(hdr);
        assert_eq!(b64.len(), 20);
        let (slots, _, ext) = try_parse_advertisement_header(b64.as_bytes()).unwrap();
        assert_eq!(slots, 1);
        assert!(!ext);
    }

    #[test]
    fn token_generation_and_constant_time_eq() {
        let t = generate_proxy_token();
        assert_eq!(t.len(), 32);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(constant_time_eq(&t, &t));
        assert!(!constant_time_eq(&t, "0000"));
    }
}
