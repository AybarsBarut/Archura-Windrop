// SPDX-License-Identifier: GPL-2.0-only
//! Windows same-account discovery. Never publish a radio hint or an
//! unverified address. Worker stdout is reserved for JSON events.
use std::net::{Ipv4Addr, SocketAddrV4};
use tokio::sync::watch;
mod frame;
mod network;
use super::Account;
use crate::lyra::runner::load;

use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{
    core::GUID,
    Devices::Bluetooth::Advertisement::{
        BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementWatcherStatus, BluetoothLEScanningMode,
    },
    Devices::Bluetooth::{
        BluetoothAddressType, BluetoothCacheMode, BluetoothLEDevice,
        GenericAttributeProfile::{
            GattCharacteristic, GattCharacteristicProperties as Props,
            GattClientCharacteristicConfigurationDescriptorValue as Cccd, GattCommunicationStatus,
            GattValueChangedEventArgs,
        },
    },
    Foundation::TypedEventHandler,
    Storage::Streams::DataReader,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

fn account_hint(uid: &str) -> [u8; 2] {
    let digest = Sha256::digest(uid.as_bytes());
    [digest[0], digest[1]]
}

// AD type 0x16 includes the LE service UUID. Lyra flags use network order.
// Layout reference: HyperClix transport/ble/scan.rs (MIT).
fn matches_phone(section: &[u8], hint: [u8; 2]) -> Option<bool> {
    let [0xc0, 0xfc, payload @ ..] = section else {
        return None;
    };
    let [hi, lo, 1, _, _, _, _, a, b, rest @ ..] = payload else {
        return None;
    };
    let flags = u16::from_be_bytes([*hi, *lo]);
    let extra = usize::from(flags & 2 != 0) * 2 + usize::from(flags & 4 != 0) * 3;
    if flags & 1 == 0 || rest.len() < extra {
        return None;
    }
    Some([*a, *b] == hint)
}

#[test]
fn fcc0_filter_layout() {
    let hint = account_hint("abc");
    assert_eq!(hint, [0xba, 0x78]);
    let mut frame = [0xc0, 0xfc, 2, 0x41, 1, 0, 0, 0, 0, 0xba, 0x78];
    for n in 0..frame.len() {
        assert_eq!(matches_phone(&frame[..n], hint), None);
    }
    assert_eq!(matches_phone(&frame, hint), Some(true));
    assert_eq!(matches_phone(&frame, [0x78, 0xba]), Some(false));
    frame[3] = 0x40;
    assert_eq!(matches_phone(&frame, hint), None);
    frame[3] = 7;
    assert_eq!(matches_phone(&frame, hint), None);
    let mut extended = frame.to_vec();
    extended.extend([0; 5]);
    assert_eq!(matches_phone(&extended, hint), Some(true));
    extended[4] = 21;
    assert_eq!(matches_phone(&extended, hint), None);
    extended[4] = 1;
    extended[0] = 0x66;
    assert_eq!(matches_phone(&extended, hint), None);
}

#[derive(Default)]
struct Candidate {
    endpoint: Option<(u64, BluetoothAddressType)>,
    ambiguous: bool,
    nearby: usize,
}

impl Candidate {
    fn observe(&mut self, addr: u64, kind: BluetoothAddressType, connectable: bool, rssi: i16) {
        if let Some(previous) = self.endpoint {
            if previous != (addr, kind) {
                self.ambiguous = true;
                return;
            }
        }
        self.endpoint = Some((addr, kind));
        if connectable && (-70..=0).contains(&rssi) {
            self.nearby += 1;
        }
    }

    fn unique(&self) -> Option<(u64, BluetoothAddressType)> {
        self.endpoint.filter(|(addr, kind)| {
            !self.ambiguous
                && self.nearby >= 2
                && *addr != 0
                && *kind != BluetoothAddressType::Unspecified
        })
    }
}

#[test]
fn require_one_repeated_nearby_candidate() {
    let mut c = Candidate::default();
    let kind = BluetoothAddressType::Random;
    c.observe(1, kind, false, -42);
    c.observe(1, kind, true, -85);
    c.observe(1, kind, true, -45);
    assert!(c.unique().is_none());
    c.observe(1, kind, true, -49);
    assert!(c.unique().is_some());
    c.observe(2, kind, true, -48);
    assert!(c.unique().is_none());
}

#[derive(Default)]
struct ScanState {
    candidate: Candidate,
    failed: bool,
}

impl ScanState {
    fn observe(
        &mut self,
        e: &BluetoothLEAdvertisementReceivedEventArgs,
        hint: [u8; 2],
    ) -> windows::core::Result<bool> {
        for section in e.Advertisement()?.GetSectionsByType(0x16)? {
            let reader = DataReader::FromBuffer(&section.Data()?)?;
            let mut header = [0u8; 16];
            let len = header.len().min(reader.UnconsumedBufferLength()? as usize);
            reader.ReadBytes(&mut header[..len])?;
            if matches_phone(&header[..len], hint) == Some(true) {
                self.candidate.observe(
                    e.BluetoothAddress()?,
                    e.BluetoothAddressType()?,
                    e.IsConnectable()?,
                    e.RawSignalStrengthInDBm()?,
                );
                return Ok(true);
            }
        }
        Ok(false)
    }
}

struct Runtime;
impl Runtime {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: initialize the scanning thread; the guard outlives the watcher.
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: balance the successful initialization on this same thread.
        unsafe {
            RoUninitialize();
        }
    }
}

const CONFLICT_WINDOW: Duration = Duration::from_secs(2);
const SCAN_LIMIT: Duration = Duration::from_secs(90);

// Keep the watcher live briefly after the second nearby sighting. Further
// sightings of the same address must not keep extending this deadline.
#[derive(Clone, Copy, PartialEq)]
enum ScanMode {
    First,
    Refresh,
}

#[derive(Default)]
struct ScanWindow {
    minimum: Duration,
    ready_at: Option<Duration>,
}

impl ScanWindow {
    fn remaining(&mut self, state: &ScanState, elapsed: Duration) -> Duration {
        if state.failed || state.candidate.ambiguous {
            return Duration::ZERO;
        }
        if state.candidate.unique().is_some() {
            self.ready_at
                .get_or_insert((elapsed + CONFLICT_WINDOW).max(self.minimum));
        }
        self.ready_at
            .unwrap_or(SCAN_LIMIT)
            .min(SCAN_LIMIT)
            .saturating_sub(elapsed)
    }

    fn ready(&self, elapsed: Duration) -> bool {
        self.ready_at
            .is_some_and(|at| at <= SCAN_LIMIT && at <= elapsed)
    }
}

fn scan(
    hint: [u8; 2],
    mode: ScanMode,
    stop: &watch::Receiver<bool>,
    lan_active: impl Fn() -> bool,
) -> windows::core::Result<Candidate> {
    let watcher = BluetoothLEAdvertisementWatcher::new()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Passive)?;
    watcher.SetAllowExtendedAdvertisements(true)?;
    let state = Arc::new(Mutex::new(ScanState::default()));
    let sink = state.clone();
    let (wake, events) = std::sync::mpsc::sync_channel(1);
    let token = watcher.Received(&TypedEventHandler::<
        BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementReceivedEventArgs,
    >::new(move |_, args| {
        if let Some(event) = args {
            let mut c = sink.lock().unwrap();
            match c.observe(event, hint) {
                Ok(false) => return Ok(()),
                Ok(true) => (),
                Err(_) => c.failed = true,
            }
            // Coalesce signals, not observations. Never block a WinRT callback.
            let _ = wake.try_send(());
        }
        Ok(())
    }))?;
    watcher.Start()?;
    let started = Instant::now();
    let mut window = ScanWindow {
        minimum: if mode == ScanMode::Refresh {
            Duration::from_secs(30)
        } else {
            Duration::ZERO
        },
        ready_at: None,
    };
    while !*stop.borrow() && stop.has_changed().is_ok() && !lan_active() {
        let remaining = window.remaining(&state.lock().unwrap(), started.elapsed());
        if remaining.is_zero() {
            break;
        }
        // Receive immediately on a match; bound shutdown latency when idle.
        if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) =
            events.recv_timeout(remaining.min(Duration::from_millis(100)))
        {
            break;
        }
    }
    let status = watcher.Status();
    let stopped = watcher.Stop();
    watcher.RemoveReceived(token)?;
    stopped?;
    let active = status? == BluetoothLEAdvertisementWatcherStatus::Started;
    let mut c = state.lock().unwrap();
    if !active
        || c.failed
        || lan_active()
        || *stop.borrow()
        || stop.has_changed().is_err()
        || !window.ready(started.elapsed())
    {
        return Ok(Candidate::default());
    }
    Ok(std::mem::take(&mut c.candidate))
}

// Service and characteristic UUIDs: HyperClix transport/ble/gatt/att.rs.
const SERVICES: [GUID; 2] = [
    GUID::from_u128(0x0000fcc0_0000_1000_8000_00805f9b34fb),
    GUID::from_u128(0x0000fcc0_36a2_11ea_8467_484d7e99a198),
];
const WRITE: GUID = GUID::from_u128(0x00000001_09da_4bed_9652_f507366fcfc5);
const NOTIFY: GUID = GUID::from_u128(0x00000002_09da_4bed_9652_f507366fcfc5);

fn read_cccd(
    ch: &GattCharacteristic,
    stop: &watch::Receiver<bool>,
) -> windows::core::Result<Option<Cccd>> {
    let state = setup(stop, async {
        gatt(ch.ReadClientCharacteristicConfigurationDescriptorAsync()?).await
    })?;
    let status = state.Status()?;
    if status != GattCommunicationStatus::Success {
        let code = state.ProtocolError().and_then(|v| v.Value()).ok();
        // ATT Read Not Permitted is distinct from Write Not Permitted.
        if status == GattCommunicationStatus::ProtocolError && code == Some(0x02) {
            return Ok(None);
        }
        return Err(windows::core::Error::new(
            windows::core::HRESULT(0x80004005u32 as i32),
            "CCCD read failed",
        ));
    }
    state
        .ClientCharacteristicConfigurationDescriptor()
        .map(Some)
}

// Run on the WinRT discovery thread. Start each read lazily so a pending
// quit also prevents the next enumeration from starting. Restoration after
// a write has its own shutdown budget and must never use this helper.
fn setup<T>(
    stop: &watch::Receiver<bool>,
    work: impl std::future::Future<Output = windows::core::Result<T>>,
) -> windows::core::Result<T> {
    let mut stop = stop.clone();
    tokio::runtime::Handle::current().block_on(async {
        tokio::select! {
            biased;
            _ = stop.wait_for(|quit| *quit) => Err(windows::core::Error::empty()),
            result = work => result,
        }
    })
}

// windows 0.58 operations are not Futures. Leaving a select branch must
// cancel an outstanding operation rather than block the discovery thread.
async fn gatt<T: windows::core::RuntimeType + 'static>(
    operation: windows::Foundation::IAsyncOperation<T>,
) -> windows::core::Result<T> {
    use windows::Foundation::{AsyncOperationCompletedHandler, IAsyncOperation};
    struct Pending<T: windows::core::RuntimeType + 'static>(IAsyncOperation<T>);
    impl<T: windows::core::RuntimeType + 'static> Drop for Pending<T> {
        fn drop(&mut self) {
            let _ = self.0.Cancel();
        }
    }
    let op = Pending(operation);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    op.0.SetCompleted(&AsyncOperationCompletedHandler::new(move |_, _| {
        let _ = tx.try_send(());
        Ok(())
    }))?;
    rx.recv().await.ok_or_else(windows::core::Error::empty)?;
    op.0.GetResults()
}

async fn set_cccd(ch: &GattCharacteristic, value: Cccd) -> super::Result<()> {
    let write = ch.WriteClientCharacteristicConfigurationDescriptorWithResultAsync(value)?;
    let status = gatt(write).await?.Status()?;
    super::ensure(
        status == GattCommunicationStatus::Success,
        "CCCD write failed",
    )?;
    let state = gatt(ch.ReadClientCharacteristicConfigurationDescriptorAsync()?).await?;
    super::ensure(
        state.Status()? == GattCommunicationStatus::Success
            && state.ClientCharacteristicConfigurationDescriptor()? == value,
        "CCCD readback failed",
    )
}

// BridgeWorker waits two seconds for quit. Stop the exchange immediately,
// but give the *same* restoration future time to finish even if quit arrived
// during its write or readback. Never start a second descriptor write on quit.
fn subscribed<T>(
    rt: &tokio::runtime::Runtime,
    mut stop: watch::Receiver<bool>,
    work: impl std::future::Future<Output = super::Result<T>>,
    restore: impl std::future::Future<Output = super::Result<()>>,
    remove: impl FnOnce() -> windows::core::Result<()>,
) -> super::Result<T> {
    use tokio::time::timeout;
    // Drop watch::Ref before the selected branch awaits cleanup; holding its
    // read lock would block any subsequent shutdown signal on the sender.
    async fn stopped(stop: &mut watch::Receiver<bool>) {
        drop(stop.wait_for(|quit| *quit).await);
    }
    let mut started = false;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rt.block_on(async {
            tokio::select! {
                biased;
                _ = stopped(&mut stop) => Err("discovery stopped".into()),
                result = timeout(Duration::from_secs(35), async {
                    started = true;
                    work.await
                }) => result?,
            }
        })
    }));
    if !started {
        remove()?;
        return Err("discovery stopped before subscription".into());
    }
    let restored = rt.block_on(async {
        let restore = timeout(Duration::from_secs(10), restore);
        tokio::pin!(restore);
        tokio::select! {
            result = &mut restore => result?,
            _ = stopped(&mut stop) =>
                timeout(Duration::from_millis(1700), restore).await??,
        }
    });
    let removed = remove();
    if restored.is_err() {
        eprintln!("Lyra BLE: CCCD restoration not confirmed");
    }
    restored?;
    removed?;
    eprintln!("Lyra BLE: CCCD restored and verified");
    result.map_err(|_| "BLE exchange panicked")?
}

// Only read_cccd's ATT Read Not Permitted maps to None. A busy descriptor,
// other ATT errors and failed enumeration must never trigger a write.
fn initial_cccd(
    mut enumerate: impl FnMut() -> windows::core::Result<bool>,
    mut read: impl FnMut() -> windows::core::Result<Option<Cccd>>,
    mut cancelled: impl FnMut(Duration) -> bool,
) -> windows::core::Result<Option<Cccd>> {
    for delay in [0, 150, 350] {
        if cancelled(Duration::from_millis(delay)) || !enumerate()? {
            return Ok(None);
        }
        if let Some(value) = read()? {
            return Ok(Some(value));
        }
    }
    Ok(None)
}

fn unique_cccd(
    ch: &GattCharacteristic,
    stop: &watch::Receiver<bool>,
) -> windows::core::Result<bool> {
    let found = setup(stop, async {
        gatt(ch.GetDescriptorsForUuidWithCacheModeAsync(
            GUID::from_u128(0x00002902_0000_1000_8000_00805f9b34fb),
            BluetoothCacheMode::Uncached,
        )?)
        .await
    })?;
    Ok(found.Status()? == GattCommunicationStatus::Success && found.Descriptors()?.Size()? == 1)
}

#[derive(Default)]
struct Notifications {
    receiver: frame::Receiver,
    failed: bool,
}

// LAN handoff always requires CCCD readback. Restore before propagating any subscription/readback error.
fn check_notify(
    ch: &GattCharacteristic,
    mtu: u16,
    account: Account,
    writer: &GattCharacteristic,
    context: &mut Context,
) -> windows::core::Result<bool> {
    if frame::capacity(mtu).is_err() || *context.stop.borrow() || context.lan_active() {
        return Ok(false);
    }
    // Resolve 0x2902 explicitly before the first dedicated read. Discovery
    // is not proof of state; still require None, Notify, then None.
    match initial_cccd(
        || unique_cccd(ch, &context.stop),
        || read_cccd(ch, &context.stop),
        |wait| interrupted(&context.stop, wait),
    )? {
        Some(Cccd::None) => {}
        Some(_) => {
            eprintln!("Lyra BLE: CCCD in use; no subscription");
            return Ok(false);
        }
        None => {
            eprintln!("Lyra BLE: CCCD unreadable; no subscription");
            return Ok(false);
        }
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| windows::core::Error::empty())?;
    let state = Arc::new(Mutex::new(Notifications::default()));
    let sink = state.clone();
    let (tx, incoming) = tokio::sync::mpsc::channel(16);
    let token = ch.ValueChanged(&TypedEventHandler::<
        GattCharacteristic,
        GattValueChangedEventArgs,
    >::new(move |_, args| {
        if let Some(e) = args {
            let mut s = sink.lock().unwrap();
            let bytes = e.CharacteristicValue().and_then(|buf| {
                let mut bytes = vec![0; buf.Length()? as usize];
                DataReader::FromBuffer(&buf)?.ReadBytes(&mut bytes)?;
                Ok(bytes)
            });
            match bytes
                .ok()
                .and_then(|b| s.receiver.feed(&b, std::time::Instant::now()).ok())
            {
                Some(Some(message)) => {
                    if tx.try_send(message).is_err() {
                        s.failed = true;
                    }
                }
                Some(None) => (),
                None => s.failed = true,
            }
        }
        Ok(())
    }))?;
    if *context.stop.borrow() || context.lan_active() {
        ch.RemoveValueChanged(token)?;
        return Ok(false);
    }
    let exchange = subscribed(
        &rt,
        context.stop.clone(),
        async {
            set_cccd(ch, Cccd::Notify).await?;
            network::exchange(account, writer, mtu, incoming, &context.name).await
        },
        set_cccd(ch, Cccd::None),
        || ch.RemoveValueChanged(token),
    );
    let response = match exchange {
        Ok(response) => response,
        Err(_) => {
            if !*context.stop.borrow() {
                eprintln!("Lyra BLE: subscription or exchange failed");
            }
            return Ok(false);
        }
    };
    if state.lock().unwrap().failed || *context.stop.borrow() || context.lan_active() {
        return Ok(false);
    }
    match rt.block_on(network::finish(response, context)) {
        Ok(handoff) => context.handoff = handoff,
        Err(_) => {
            eprintln!("Lyra BLE: network check failed");
            return Ok(false);
        }
    }
    Ok(true)
}

// Close even on failure. The original error wins, but a failed close still blocks publication.
fn after_close<T>(
    result: windows::core::Result<T>,
    closed: windows::core::Result<()>,
) -> windows::core::Result<T> {
    let value = result?;
    closed?;
    Ok(value)
}

fn inspect(
    device: &BluetoothLEDevice,
    context: &mut Context,
    account: Account,
) -> windows::core::Result<bool> {
    for id in &SERVICES {
        let result = setup(&context.stop, async {
            gatt(
                device
                    .GetGattServicesForUuidWithCacheModeAsync(*id, BluetoothCacheMode::Uncached)?,
            )
            .await
        })?;
        let status = result.Status()?;
        if status != GattCommunicationStatus::Success {
            continue;
        }
        for service in result.Services()? {
            let chars = setup(&context.stop, async {
                gatt(service.GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)?)
                    .await
            })?;
            let status = chars.Status()?;
            let mut writer = None;
            let mut command = false;
            let mut notify = None;
            if status == GattCommunicationStatus::Success {
                for item in chars.Characteristics()? {
                    let props = item.CharacteristicProperties()?;
                    let id = item.Uuid()?;
                    if id == WRITE {
                        command |= props.contains(Props::WriteWithoutResponse);
                        if props.contains(Props::Write) {
                            writer = Some(item);
                        }
                    } else if id == NOTIFY && props.contains(Props::Notify) {
                        notify = Some(item);
                    }
                }
            }
            if let Some(ch) = notify.filter(|_| writer.is_some() || command) {
                // Do not fall through to a different service on a command-only transport.
                let Some(writer) = writer else {
                    service.Close()?;
                    return Ok(false);
                };
                let result = service
                    .Session()
                    .and_then(|session| session.MaxPduSize())
                    .and_then(|mtu| check_notify(&ch, mtu, account, &writer, context));
                return after_close(result, service.Close());
            }
            service.Close()?;
        }
    }
    Ok(false)
}

struct Context {
    network: (Ipv4Addr, u8),
    name: String,
    stop: watch::Receiver<bool>,
    handoff: Handoff<Verified>,
    // A replacement receiver may take over while the next scan is in flight.
    last_peer: Option<(SocketAddrV4, Maintained)>,
}

impl Context {
    fn lan_active(&self) -> bool {
        self.last_peer
            .as_ref()
            .is_some_and(|(ep, active)| active.borrow().contains(ep))
    }
}

enum Handoff<T> {
    Skipped,
    AwaitingLan,
    Ready(T),
}

pub(in crate::lyra) struct Verified {
    pub ep: SocketAddrV4,
    pub name: String,
    pub leaf: Arc<[u8]>,
}

fn interrupted(stop: &watch::Receiver<bool>, duration: Duration) -> bool {
    let start = Instant::now();
    loop {
        if *stop.borrow() || stop.has_changed().is_err() {
            return true;
        }
        let remaining = duration.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return false;
        }
        std::thread::sleep(remaining.min(Duration::from_millis(100)));
    }
}

// WinRT messages can contain device details. Only report a fixed stage and HRESULT.
fn discovery_error(stage: &'static str) -> impl FnOnce(windows::core::Error) -> String {
    move |error| {
        format!(
            "discovery failed at {stage} (HRESULT 0x{:08X})",
            error.code().0
        )
    }
}

fn attempt(context: &mut Context, account: Account, mode: ScanMode) -> Result<bool, String> {
    let candidate = scan(account_hint(&account.uid), mode, &context.stop, || {
        context.lan_active()
    })
    .map_err(discovery_error("scan"))?;
    let Some((addr, kind)) = candidate.unique() else {
        return Ok(false);
    };
    let device = setup(&context.stop, async {
        gatt(BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(addr, kind)?)
            .await
    })
    .map_err(discovery_error("device setup"))?;
    let result = inspect(&device, context, account);
    after_close(result, device.Close()).map_err(discovery_error("GATT"))
}

type Maintained = watch::Receiver<std::collections::HashSet<SocketAddrV4>>;

// Wait on signals rather than waking up the radio while LAN owns this peer.
async fn after_publish(
    ep: SocketAddrV4,
    maintained: &mut Maintained,
    stop: &mut watch::Receiver<bool>,
) -> Option<ScanMode> {
    tokio::select! {
        _ = stop.changed() => None,
        result = async {
            let ready = maintained.wait_for(|set| set.contains(&ep));
            match tokio::time::timeout(Duration::from_secs(15), ready).await {
                Err(_) => {
                    eprintln!("Lyra BLE: LAN takeover pending; continuing discovery");
                    return Some(ScanMode::Refresh);
                }
                Ok(Err(_)) => return None,
                Ok(Ok(_)) => {}
            }
            eprintln!("Lyra BLE: discovery paused for LAN maintenance");
            maintained.wait_for(|set| !set.contains(&ep)).await.ok()?;
            eprintln!("Lyra BLE: LAN maintenance ended; resuming discovery");
            Some(ScanMode::First)
        } => result,
    }
}

#[derive(Default)]
struct Backoff {
    awaiting_lan: bool,
    step: usize,
}

impl Backoff {
    fn next(&mut self, awaiting_lan: bool) -> Duration {
        let schedule = if awaiting_lan {
            [5, 5, 10, 15]
        } else {
            [10, 20, 40, 60]
        };
        if self.awaiting_lan != awaiting_lan {
            self.step = 0;
            self.awaiting_lan = awaiting_lan;
        }
        let delay = schedule[self.step];
        self.step = (self.step + 1).min(schedule.len() - 1);
        Duration::from_secs(delay)
    }
}

pub(in crate::lyra) fn discover(
    network: (Ipv4Addr, u8),
    name: String,
    stop: watch::Receiver<bool>,
    maintained: Maintained,
    publish: impl Fn(Verified) -> bool,
) {
    let mut context = Context {
        network,
        name,
        stop,
        handoff: Handoff::Skipped,
        last_peer: None,
    };
    let mut retry = Backoff::default();
    let mut mode = ScanMode::First;
    // windows-rs caches the watcher's activation factory across scans. Keep
    // this blocking thread's WinRT apartment alive across LAN handoffs too.
    let mut runtime = None;
    let mut published = false;
    while !*context.stop.borrow() {
        if let Some((ep, active)) = &mut context.last_peer {
            if published || active.borrow().contains(ep) {
                // Also pause when LAN recovered during scanning or backoff.
                let Some(next) = tokio::runtime::Handle::current().block_on(after_publish(
                    *ep,
                    active,
                    &mut context.stop,
                )) else {
                    break;
                };
                mode = next;
                published = false;
                retry = Backoff::default();
            }
        }
        let Ok(account) = load(false) else {
            if interrupted(&context.stop, Duration::from_secs(30)) {
                break;
            }
            continue;
        };
        let result = (|| {
            if runtime.is_none() {
                runtime = Some(Runtime::start().map_err(discovery_error("WinRT initialization"))?);
            }
            attempt(&mut context, account, mode)
        })();
        if *context.stop.borrow() {
            break;
        }
        // Never use an intermediate result if CCCD restoration or cleanup failed.
        let handoff = std::mem::replace(&mut context.handoff, Handoff::Skipped);
        if context.lan_active() {
            continue;
        }
        match (result, handoff) {
            (Ok(true), Handoff::Ready(peer)) => {
                eprintln!("Lyra BLE: same device verified over LAN; publishing peer");
                let ep = peer.ep;
                if !publish(peer) {
                    break;
                }
                context.last_peer = Some((ep, maintained.clone()));
                published = true;
            }
            other => {
                let (reason, offline) = match &other {
                    (Err(error), _) => (error.as_str(), false),
                    (Ok(true), Handoff::AwaitingLan) => ("authenticated; waiting for LAN", true),
                    _ => ("no verified peer this round", false),
                };
                let delay = retry.next(offline);
                eprintln!("Lyra BLE: {reason}; retry in {}s", delay.as_secs());
                mode = ScanMode::First;
                if interrupted(&context.stop, delay) {
                    break;
                }
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Duration as D;

    #[test]
    fn close_failure_blocks_success_but_preserves_the_original_error() {
        use windows::core::{Error, HRESULT};
        let failed = || Error::new(HRESULT(0x80004005u32 as i32), "operation failed");
        let closed = || Error::new(HRESULT(0x80070005u32 as i32), "close failed");
        let error = after_close::<bool>(Err(failed()), Err(closed())).unwrap_err();
        assert_eq!(error.code(), failed().code());
        assert_eq!(
            after_close(Ok(true), Err(closed())).unwrap_err().code(),
            closed().code()
        );
        assert!(after_close(Ok(true), Ok(())).unwrap());
    }

    #[test]
    fn discovery_diagnostic_omits_the_winrt_message() {
        use windows::core::{Error, HRESULT};
        let error = Error::new(HRESULT(0x80070005u32 as i32), "private device details");
        assert_eq!(
            discovery_error("scan")(error),
            "discovery failed at scan (HRESULT 0x80070005)"
        );
    }

    #[test]
    fn authenticated_offline_retries_are_bounded_and_reset_on_change() {
        let mut retry = Backoff::default();
        for (offline, expected) in [
            (false, [10, 20, 40, 60, 60]),
            (true, [5, 5, 10, 15, 15]),
            (false, [10, 20, 40, 60, 60]),
        ] {
            for seconds in expected {
                assert_eq!(retry.next(offline), D::from_secs(seconds));
            }
        }
    }

    #[test]
    fn rescan_stops_only_for_the_last_verified_endpoint() {
        let ep = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
        let (tx, active) = watch::channel(std::collections::HashSet::new());
        let (_stop, stop) = watch::channel(false);
        let ctx = Context {
            network: (Ipv4Addr::LOCALHOST, 24),
            name: String::new(),
            stop,
            handoff: Handoff::Skipped,
            last_peer: Some((ep, active)),
        };
        tx.send_replace(std::collections::HashSet::from([SocketAddrV4::new(
            Ipv4Addr::LOCALHOST,
            2,
        )]));
        assert!(!ctx.lan_active());
        tx.send_replace(std::collections::HashSet::from([ep]));
        assert!(ctx.lan_active());
        tx.send_replace(Default::default());
        assert!(!ctx.lan_active());
    }

    #[tokio::test]
    async fn lan_ownership_suspends_ble_until_disconnect_or_shutdown() {
        let ep = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);
        let (tx, mut active) = watch::channel(std::collections::HashSet::from([ep]));
        let (end, mut stop) = watch::channel(false);
        for shutdown in [false, true] {
            tx.send_replace(std::collections::HashSet::from([ep]));
            let wait = after_publish(ep, &mut active, &mut stop);
            tokio::pin!(wait);
            assert!(tokio::time::timeout(D::from_millis(20), &mut wait)
                .await
                .is_err());
            if shutdown {
                end.send(true).unwrap();
            } else {
                tx.send_replace(Default::default());
            }
            let mode = tokio::time::timeout(D::from_secs(1), wait).await.unwrap();
            assert!(if shutdown {
                mode.is_none()
            } else {
                mode == Some(ScanMode::First)
            });
        }
    }

    #[test]
    fn second_sighting_starts_one_conflict_window() {
        let mut c = ScanState::default();
        let mut w = ScanWindow::default();
        let kind = BluetoothAddressType::Random;
        c.candidate.observe(1, kind, true, -45);
        assert_eq!(
            w.remaining(&c, D::from_secs(1)),
            SCAN_LIMIT - D::from_secs(1)
        );
        c.candidate.observe(1, kind, true, -45);
        assert_eq!(w.remaining(&c, D::from_secs(4)), CONFLICT_WINDOW);
        c.candidate.observe(1, kind, true, -45);
        assert_eq!(w.remaining(&c, D::from_secs(5)), D::from_secs(1));
        assert!(!w.ready(D::from_secs(5)));
        assert!(w.ready(D::from_secs(6)));
        let mut refresh = ScanWindow {
            minimum: D::from_secs(30),
            ready_at: None,
        };
        assert_eq!(refresh.remaining(&c, D::from_secs(4)), D::from_secs(26));
        c.candidate.observe(2, kind, true, -45);
        assert_eq!(w.remaining(&c, D::from_secs(5)), D::ZERO);
        assert!(c.candidate.unique().is_none());
    }

    #[test]
    fn late_match_cannot_skip_conflict_window() {
        let mut c = ScanState::default();
        let mut w = ScanWindow::default();
        for _ in 0..2 {
            c.candidate
                .observe(1, BluetoothAddressType::Random, true, -50);
        }
        assert_eq!(
            w.remaining(&c, SCAN_LIMIT - D::from_secs(1)),
            D::from_secs(1)
        );
        assert!(!w.ready(SCAN_LIMIT + D::from_secs(2)));
    }

    #[tokio::test]
    async fn quit_cancels_pending_setup_and_skips_the_next_read() {
        let (tx, stop) = watch::channel(false);
        let (started, ready) = tokio::sync::oneshot::channel();
        let (reply, pending) = tokio::sync::oneshot::channel::<()>();
        let worker = tokio::task::spawn_blocking(move || {
            assert_eq!(setup(&stop, async { Ok(42) }).unwrap(), 42);
            let result = setup(&stop, async {
                started.send(()).unwrap();
                pending.await.map_err(|_| windows::core::Error::empty())
            });
            assert!(result.is_err());
            assert!(setup::<()>(&stop, async { panic!("started after quit") }).is_err());
        });
        ready.await.unwrap();
        tx.send(true).unwrap();
        tokio::time::timeout(D::from_secs(1), worker)
            .await
            .unwrap()
            .unwrap();
        assert!(reply.is_closed());
    }

    #[test]
    fn quit_before_subscription_only_detaches_handler() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (_tx, stop) = watch::channel(true);
        let mut removed = false;
        let result = subscribed::<()>(&rt, stop, async { panic!() }, async { panic!() }, || {
            removed = true;
            Ok(())
        });
        assert!(removed && result.is_err());
    }

    #[test]
    fn quit_during_exchange_or_restore_finishes_cleanup_once() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        for during_exchange in [true, false] {
            let (tx, stop) = watch::channel(false);
            let steps = std::cell::RefCell::new(Vec::new());
            let result = subscribed(
                &rt,
                stop,
                async {
                    steps.borrow_mut().push("enabled");
                    if during_exchange {
                        tx.send(true).unwrap();
                        std::future::pending::<()>().await;
                    }
                    Ok(())
                },
                async {
                    steps.borrow_mut().push("disable");
                    tx.send_replace(true);
                    tokio::time::sleep(D::from_millis(5)).await;
                    steps.borrow_mut().push("readback");
                    Ok(())
                },
                || {
                    steps.borrow_mut().push("remove");
                    Ok(())
                },
            );
            assert_eq!(result.is_err(), during_exchange);
            assert_eq!(
                steps.into_inner(),
                ["enabled", "disable", "readback", "remove"]
            );
        }
    }

    #[test]
    fn stalled_restore_still_removes_handler_within_worker_grace() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (tx, stop) = watch::channel(false);
        let mut removed = false;
        let start = Instant::now();
        let result = subscribed::<()>(
            &rt,
            stop,
            async {
                tx.send(true).unwrap();
                std::future::pending().await
            },
            std::future::pending(),
            || {
                removed = true;
                Ok(())
            },
        );
        assert!(result.unwrap_err().is::<tokio::time::error::Elapsed>());
        assert!(removed && start.elapsed() < D::from_secs(2));
    }

    #[test]
    fn failed_restoration_discards_successful_exchange() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let (_tx, stop) = watch::channel(false);
        let mut removed = false;
        let result = subscribed(
            &rt,
            stop,
            async { Ok(42) },
            async { Err("readback failed".into()) },
            || {
                removed = true;
                Ok(())
            },
        );
        assert!(removed && result.is_err());
    }

    #[test]
    fn cccd_retries_only_read_not_permitted() {
        let mut enumerations = 0;
        let mut replies = [None, Some(Cccd::None)].into_iter();
        let v = initial_cccd(
            || {
                enumerations += 1;
                Ok(true)
            },
            || Ok(replies.next().unwrap()),
            |_| false,
        )
        .unwrap();
        assert_eq!((enumerations, v), (2, Some(Cccd::None)));
        let mut reads = 0;
        assert_eq!(
            initial_cccd(
                || Ok(true),
                || {
                    reads += 1;
                    Ok(None)
                },
                |_| false
            )
            .unwrap(),
            None
        );
        assert_eq!(reads, 3);
        let mut busy = [Some(Cccd::Notify)].into_iter();
        assert_eq!(
            initial_cccd(|| Ok(true), || Ok(busy.next().unwrap()), |_| false).unwrap(),
            Some(Cccd::Notify)
        );
        assert!(initial_cccd(
            || Ok(true),
            || Err(windows::core::Error::empty()),
            |_| false
        )
        .is_err());
        assert_eq!(
            initial_cccd(|| Ok(false), || panic!(), |_| false).unwrap(),
            None
        );
        assert_eq!(
            initial_cccd(|| panic!(), || panic!(), |_| true).unwrap(),
            None
        );
    }
}
