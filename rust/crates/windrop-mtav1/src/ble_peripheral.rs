// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Windows WinRT BLE GATT Server (`0x9955` / `0x9954` / `0x9953`) and MTA v1 discovery advertisements.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc::SyncSender, Arc, Mutex};
use std::time::{Duration, Instant};

use uuid::Uuid;
use windows::core::GUID;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristicProperties, GattLocalCharacteristicParameters, GattProtectionLevel,
    GattReadRequestedEventArgs, GattServiceProvider, GattServiceProviderAdvertisementStatus,
    GattServiceProviderAdvertisingParameters, GattWriteOption, GattWriteRequestedEventArgs,
};
use windows::Devices::Bluetooth::{BluetoothAdapter, BluetoothError};
use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Storage::Streams::{DataReader, DataWriter, IBuffer};

use windrop_transfer::adverts::{AdvertHealth, Recovery, ADVERTISERS};
use crate::crypto::{
    BleSecurity, DeviceInfo, P2pInfo, CATSHARE_COMPAT_VERSION, CHAR_P2P_UUID,
};
use crate::protocol::{
    discovery_frames, ADV_SERVICE_UUID, BRAND_FRAME_UUID16, SCAN_RESPONSE_UUID16,
    UUID_CHAR_9954_U128, UUID_SVC_9955_U128,
};

/// How long after its last request a phone may still be in the handshake.
const HANDSHAKE: Duration = Duration::from_secs(15);

struct AdvertisedProvider {
    label: &'static str,
    provider: GattServiceProvider,
    params: GattServiceProviderAdvertisingParameters,
    status_token: Option<EventRegistrationToken>,
}

impl AdvertisedProvider {
    fn status(&self) -> GattServiceProviderAdvertisementStatus {
        self.provider
            .AdvertisementStatus()
            .unwrap_or(GattServiceProviderAdvertisementStatus::Aborted)
    }

    /// The same provider again, so a GATT service keeps its characteristics.
    fn restart(&self) {
        eprintln!("mtav1: BLE {} stayed aborted; starting it again", self.label);
        let _ = self.provider.StopAdvertising();
        if let Err(e) = self.provider.StartAdvertisingWithParameters(&self.params) {
            eprintln!("mtav1: BLE {} restart: {e}", self.label);
        }
    }
}

impl Drop for AdvertisedProvider {
    fn drop(&mut self) {
        if let Some(tok) = self.status_token {
            let _ = self.provider.RemoveAdvertisementStatusChanged(tok);
        }
        let _ = self.provider.StopAdvertising();
    }
}

/// Active WinRT BLE GATT server and MTA v1 discovery advertisements. Stops on [`Drop`].
pub struct BlePeripheral {
    providers: [AdvertisedProvider; ADVERTISERS],
    aborts: Arc<AtomicU32>,
    last_request: Arc<Mutex<Option<Instant>>>,
    checked: Instant,
    seen: ([i32; ADVERTISERS], Instant),
    logged: Option<[i32; ADVERTISERS]>,
}

impl BlePeripheral {
    pub fn start(
        device_name: &str,
        local_mac: &str,
        busy: Arc<AtomicBool>,
        p2p_tx: SyncSender<P2pInfo>,
    ) -> Result<Self, String> {
        ensure_peripheral_role_supported()?;

        let security = Arc::new(BleSecurity::new());
        let (prefix, sr_bytes) = discovery_frames(device_name);
        let aborts = Arc::new(AtomicU32::new(0));
        let last_request = Arc::new(Mutex::new(None));
        let gatt_guard =
            setup_gatt_server(&security, local_mac, &busy, p2p_tx, &last_request, &aborts)?;

        let adv3331_params = GattServiceProviderAdvertisingParameters::new()
            .map_err(|e| format!("AdvParams(3331): {e}"))?;
        let _ = adv3331_params.SetIsConnectable(true);
        let _ = adv3331_params.SetIsDiscoverable(true);
        let adv3331 = start_provider(
            "0x3331",
            create_provider("0x3331", ADV_SERVICE_UUID)?,
            adv3331_params,
            &aborts,
        )?;

        let brand_adv = start_service_data_provider(
            "0x01FF",
            bluetooth_base_uuid128(BRAND_FRAME_UUID16),
            &prefix,
            &aborts,
        )?;

        let sr_adv = start_service_data_provider(
            "0xFFFF",
            bluetooth_base_uuid128(SCAN_RESPONSE_UUID16),
            &sr_bytes,
            &aborts,
        )?;

        eprintln!("mtav1: BLE peripheral started");
        Ok(Self {
            providers: [gatt_guard, adv3331, brand_adv, sr_adv],
            aborts,
            last_request,
            checked: Instant::now(),
            seen: ([-1; ADVERTISERS], Instant::now()),
            logged: None,
        })
    }

    /// Recover advertisers that stay aborted. True: the caller must rebuild all.
    pub fn supervise(&mut self, health: &mut AdvertHealth, now: Instant, receiving: bool) -> bool {
        // The caller loops once per received advertisement.
        if now.saturating_duration_since(self.checked) < Duration::from_millis(500) {
            return false;
        }
        self.checked = now;
        let status: [_; ADVERTISERS] = std::array::from_fn(|i| self.providers[i].status());
        self.log_settled(now, status.map(|s| s.0));
        let in_use = receiving
            || self.last_request.lock().is_ok_and(|at| {
                at.is_some_and(|at| now.saturating_duration_since(at) < HANDSHAKE)
            });
        let aborted = status.map(|s| s == GattServiceProviderAdvertisementStatus::Aborted);
        match health.next(now, aborted, in_use) {
            Recovery::None => false,
            Recovery::Restart(i) => {
                self.providers[i].restart();
                false
            }
            Recovery::Rebuild => true,
        }
    }

    /// One line per lasting state, not one per event: Windows reshuffles the
    /// advertisers within milliseconds and used to fill the log with it.
    fn log_settled(&mut self, now: Instant, status: [i32; ADVERTISERS]) {
        if self.seen.0 != status {
            self.seen = (status, now);
        } else if self.logged != Some(status)
            && now.saturating_duration_since(self.seen.1) >= Duration::from_secs(3)
        {
            self.logged = Some(status);
            let list = self
                .providers
                .iter()
                .zip(status)
                .map(|(p, s)| format!("{}={}", p.label, status_name(s)))
                .collect::<Vec<_>>()
                .join(" ");
            eprintln!("mtav1: BLE advertisers {list} aborts={}", self.aborts.load(Ordering::Relaxed));
        }
    }
}

fn status_name(status: i32) -> &'static str {
    match GattServiceProviderAdvertisementStatus(status) {
        GattServiceProviderAdvertisementStatus::Created => "created",
        GattServiceProviderAdvertisementStatus::Stopped => "stopped",
        GattServiceProviderAdvertisementStatus::Started => "started",
        GattServiceProviderAdvertisementStatus::Aborted => "aborted",
        GattServiceProviderAdvertisementStatus::StartedWithoutAllAdvertisementData => "partial",
        _ => "unknown",
    }
}

fn ensure_peripheral_role_supported() -> Result<(), String> {
    let adapter = BluetoothAdapter::GetDefaultAsync()
        .map_err(|e| format!("BluetoothAdapter::GetDefaultAsync: {e}"))?
        .get()
        .map_err(|e| format!("BluetoothAdapter::GetDefaultAsync.get: {e}"))?;
    if adapter.IsLowEnergySupported() != Ok(true) {
        return Err("Bluetooth adapter does not support BLE".into());
    }
    if adapter.IsPeripheralRoleSupported() != Ok(true) {
        return Err("Bluetooth adapter does not support BLE Peripheral Role".into());
    }
    Ok(())
}

fn bluetooth_base_uuid128(uuid16: u16) -> Uuid {
    Uuid::from_fields(
        u32::from(uuid16),
        0x0000,
        0x1000,
        &[0x80, 0x00, 0x00, 0x80, 0x5f, 0x9b, 0x34, 0xfb],
    )
}

fn write_ibuffer(bytes: &[u8]) -> Result<IBuffer, String> {
    let writer = DataWriter::new().map_err(|e| format!("DataWriter::new: {e}"))?;
    writer
        .WriteBytes(bytes)
        .map_err(|e| format!("DataWriter::WriteBytes: {e}"))?;
    writer
        .DetachBuffer()
        .map_err(|e| format!("DataWriter::DetachBuffer: {e}"))
}

fn read_ibuffer(buf: &IBuffer) -> Result<Vec<u8>, String> {
    let len = buf.Length().map_err(|e| format!("IBuffer::Length: {e}"))? as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    let mut out = vec![0u8; len];
    DataReader::FromBuffer(buf)
        .and_then(|r| r.ReadBytes(&mut out))
        .map_err(|e| format!("DataReader::ReadBytes: {e}"))?;
    Ok(out)
}

fn create_provider(label: &'static str, uuid: Uuid) -> Result<GattServiceProvider, String> {
    let res = GattServiceProvider::CreateAsync(GUID::from_u128(uuid.as_u128()))
        .map_err(|e| format!("GattServiceProvider::CreateAsync({label}): {e}"))?
        .get()
        .map_err(|e| format!("GattServiceProvider::CreateAsync({label}).get: {e}"))?;
    let err = res
        .Error()
        .map_err(|e| format!("GattServiceProviderResult::Error({label}): {e}"))?;
    if err != BluetoothError::Success {
        return Err(format!("GattServiceProvider({label}) error: {err:?}"));
    }
    res.ServiceProvider()
        .map_err(|e| format!("ServiceProvider({label}): {e}"))
}

fn start_provider(
    label: &'static str,
    provider: GattServiceProvider,
    params: GattServiceProviderAdvertisingParameters,
    aborts: &Arc<AtomicU32>,
) -> Result<AdvertisedProvider, String> {
    let aborts = Arc::clone(aborts);
    let status_token = provider
        .AdvertisementStatusChanged(&TypedEventHandler::new(
            move |_sender,
                  args: &Option<
                windows::Devices::Bluetooth::GenericAttributeProfile::GattServiceProviderAdvertisementStatusChangedEventArgs,
            >| {
                if args.as_ref().and_then(|a| a.Status().ok())
                    == Some(GattServiceProviderAdvertisementStatus::Aborted)
                {
                    aborts.fetch_add(1, Ordering::Relaxed);
                }
                Ok(())
            },
        ))
        .ok();
    let adv = AdvertisedProvider {
        label,
        provider,
        params,
        status_token,
    };
    adv.provider
        .StartAdvertisingWithParameters(&adv.params)
        .map_err(|e| format!("StartAdvertisingWithParameters({label}): {e}"))?;
    Ok(adv)
}

fn start_service_data_provider(
    label: &'static str,
    uuid: Uuid,
    service_data: &[u8],
    aborts: &Arc<AtomicU32>,
) -> Result<AdvertisedProvider, String> {
    let provider = create_provider(label, uuid)?;
    let params = GattServiceProviderAdvertisingParameters::new()
        .map_err(|e| format!("AdvParams({label}): {e}"))?;
    let _ = params.SetIsConnectable(true);
    let _ = params.SetIsDiscoverable(false);
    params
        .SetServiceData(&write_ibuffer(service_data)?)
        .map_err(|e| format!("SetServiceData({label}): {e}"))?;
    start_provider(label, provider, params, aborts)
}

fn setup_gatt_server(
    security: &Arc<BleSecurity>,
    local_mac: &str,
    busy: &Arc<AtomicBool>,
    p2p_tx: SyncSender<P2pInfo>,
    last_request: &Arc<Mutex<Option<Instant>>>,
    aborts: &Arc<AtomicU32>,
) -> Result<AdvertisedProvider, String> {
    let gatt_provider = create_provider(
        "0x9955",
        Uuid::from_u128(UUID_SVC_9955_U128),
    )?;
    let service = gatt_provider
        .Service()
        .map_err(|e| format!("gatt_provider.Service: {e}"))?;

    let status_params = GattLocalCharacteristicParameters::new()
        .map_err(|e| format!("GattLocalCharacteristicParameters(STATUS): {e}"))?;
    status_params
        .SetCharacteristicProperties(GattCharacteristicProperties::Read)
        .map_err(|e| format!("SetCharacteristicProperties(Read): {e}"))?;
    status_params
        .SetReadProtectionLevel(GattProtectionLevel::Plain)
        .map_err(|e| format!("SetReadProtectionLevel: {e}"))?;
    let status_char = service
        .CreateCharacteristicAsync(GUID::from_u128(UUID_CHAR_9954_U128), &status_params)
        .map_err(|e| format!("CreateCharacteristicAsync(STATUS): {e}"))?
        .get()
        .map_err(|e| format!("CreateCharacteristicAsync(STATUS).get: {e}"))?
        .Characteristic()
        .map_err(|e| format!("STATUS Characteristic(): {e}"))?;

    let sec_read = Arc::clone(security);
    let mac_read = local_mac.to_owned();
    let busy_read = Arc::clone(busy);
    let read_at = Arc::clone(last_request);
    status_char
        .ReadRequested(&TypedEventHandler::new(
            move |_sender, args: &Option<GattReadRequestedEventArgs>| {
                note_request(&read_at);
                handle_status_read(args.as_ref(), &sec_read, &mac_read, &busy_read);
                Ok(())
            },
        ))
        .map_err(|e| format!("status_char.ReadRequested: {e}"))?;

    let p2p_params = GattLocalCharacteristicParameters::new()
        .map_err(|e| format!("GattLocalCharacteristicParameters(P2P): {e}"))?;
    p2p_params
        .SetCharacteristicProperties(
            GattCharacteristicProperties::Write
                | GattCharacteristicProperties::WriteWithoutResponse,
        )
        .map_err(|e| format!("SetCharacteristicProperties(Write): {e}"))?;
    p2p_params
        .SetWriteProtectionLevel(GattProtectionLevel::Plain)
        .map_err(|e| format!("SetWriteProtectionLevel: {e}"))?;
    let p2p_char = service
        .CreateCharacteristicAsync(GUID::from_u128(CHAR_P2P_UUID.as_u128()), &p2p_params)
        .map_err(|e| format!("CreateCharacteristicAsync(P2P): {e}"))?
        .get()
        .map_err(|e| format!("CreateCharacteristicAsync(P2P).get: {e}"))?
        .Characteristic()
        .map_err(|e| format!("P2P Characteristic(): {e}"))?;

    let sec_write = Arc::clone(security);
    let write_at = Arc::clone(last_request);
    p2p_char
        .WriteRequested(&TypedEventHandler::new(
            move |_sender, args: &Option<GattWriteRequestedEventArgs>| {
                note_request(&write_at);
                handle_p2p_write(args.as_ref(), &sec_write, &p2p_tx);
                Ok(())
            },
        ))
        .map_err(|e| format!("p2p_char.WriteRequested: {e}"))?;

    let gatt_adv = GattServiceProviderAdvertisingParameters::new()
        .map_err(|e| format!("GattServiceProviderAdvertisingParameters: {e}"))?;
    let _ = gatt_adv.SetIsConnectable(true);
    let _ = gatt_adv.SetIsDiscoverable(false);
    start_provider("0x9955", gatt_provider, gatt_adv, aborts)
}

fn note_request(at: &Mutex<Option<Instant>>) {
    if let Ok(mut at) = at.lock() {
        *at = Some(Instant::now());
    }
}

fn handle_status_read(
    args: Option<&GattReadRequestedEventArgs>,
    security: &BleSecurity,
    local_mac: &str,
    busy: &AtomicBool,
) {
    let Some(args) = args else {
        return;
    };
    let deferral = args.GetDeferral().ok();
    if let Some(req) = args.GetRequestAsync().ok().and_then(|op| op.get().ok()) {
        let info = DeviceInfo {
            state: i32::from(busy.load(Ordering::Acquire)),
            key: Some(security.encoded_public_key()),
            mac: local_mac.to_owned(),
            cat_share: Some(CATSHARE_COMPAT_VERSION),
        };
        let payload = serde_json::to_vec(&info).unwrap_or_default();
        let offset = req.Offset().unwrap_or(0) as usize;
        if offset == 0 {
            eprintln!("mtav1: BLE CHAR_STATUS read (state={})", info.state);
        }
        let slice = payload.get(offset..).unwrap_or(&[]);
        if let Ok(buf) = write_ibuffer(slice) {
            let _ = req.RespondWithValue(&buf);
        }
    }
    if let Some(d) = deferral {
        let _ = d.Complete();
    }
}

fn handle_p2p_write(
    args: Option<&GattWriteRequestedEventArgs>,
    security: &BleSecurity,
    p2p_tx: &SyncSender<P2pInfo>,
) {
    let Some(args) = args else {
        return;
    };
    let deferral = args.GetDeferral().ok();
    if let Some(req) = args.GetRequestAsync().ok().and_then(|op| op.get().ok()) {
        let raw = req.Value().ok().and_then(|b| read_ibuffer(&b).ok());
        if req.Option().ok() == Some(GattWriteOption::WriteWithResponse) {
            let _ = req.Respond();
        }
        if let Some(bytes) = raw {
            match decode_and_decrypt_p2p(&bytes, security) {
                Ok(p2p) => {
                    eprintln!(
                        "mtav1: BLE CHAR_P2P write ssid_len={} port={}",
                        p2p.ssid.len(), p2p.port
                    );
                    if let Err(e) = p2p_tx.try_send(p2p) {
                        eprintln!("mtav1: dropping CHAR_P2P event while queue busy: {e}");
                    }
                }
                Err(e) => {
                    eprintln!("mtav1: ignoring invalid CHAR_P2P payload: {e}");
                }
            }
        }
    }
    if let Some(d) = deferral {
        let _ = d.Complete();
    }
}

pub(crate) fn decode_and_decrypt_p2p(raw: &[u8], security: &BleSecurity) -> Result<P2pInfo, String> {
    let mut info: P2pInfo =
        serde_json::from_slice(raw).map_err(|e| format!("parse P2pInfo: {e}"))?;
    if let Some(peer_key) = info.key.as_deref() {
        if !peer_key.trim().is_empty() {
            let cipher = security.derive_session_cipher(peer_key)?;
            info.ssid = cipher.decrypt(&info.ssid)?;
            info.psk = cipher.decrypt(&info.psk)?;
            if !info.mac.trim().is_empty() {
                info.mac = cipher.decrypt(&info.mac)?;
            }
        }
    }
    if info.port == 0 {
        return Err("P2pInfo port must be non-zero".into());
    }
    if info.ssid.is_empty()
        || info.ssid.len() > 32
        || info.ssid.chars().any(|c| c.is_control())
    {
        return Err("P2pInfo ssid is empty or invalid".into());
    }
    if !(8..=63).contains(&info.psk.len()) || info.psk.chars().any(char::is_control) {
        return Err("invalid group passphrase".into());
    }
    Ok(info)
}
