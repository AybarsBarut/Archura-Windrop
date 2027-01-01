// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_transfer::adverts::mta_v2_gate;
use protocol::{LinkKey, Session};
use std::{
    collections::HashMap,
    io::BufRead,
    sync::mpsc::{self, SyncSender},
};
use windows::{
    core::{IInspectable, GUID},
    Devices::Bluetooth::{
        Advertisement::*, BluetoothAddressType, BluetoothCacheMode, BluetoothLEDevice, GenericAttributeProfile::*,
    },
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter, IBuffer},
    Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED},
};
type W<T> = windows::core::Result<T>;
fn uuid(id: u16) -> GUID {
    GUID::from_u128(((id as u128) << 96) | 0x0000_1000_8000_0080_5f9b_34fb)
}
fn bytes(buf: &IBuffer) -> W<Vec<u8>> {
    let mut v = vec![0; buf.Length()? as usize];
    DataReader::FromBuffer(buf)?.ReadBytes(&mut v)?;
    Ok(v)
}
fn buffer(s: &str) -> W<IBuffer> {
    let w = DataWriter::new()?;
    w.WriteBytes(s.as_bytes())?;
    w.DetachBuffer()
}
fn notify(c: &GattLocalCharacteristic, s: &str) -> W<()> {
    c.NotifyValueAsync(&buffer(s)?)?.get()?;
    Ok(())
}

#[derive(Clone, Copy)]
struct PeerAddress {
    value: u64,
    kind: BluetoothAddressType,
}

impl PeerAddress {
    fn open(self) -> W<BluetoothLEDevice> {
        if self.kind != BluetoothAddressType::Unspecified {
            if let Ok(device) = BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                self.value, self.kind,
            ).and_then(|op| op.get()) {
                return Ok(device);
            }
        }
        BluetoothLEDevice::FromBluetoothAddressAsync(self.value)?.get()
    }
}

enum Input {
    Command(Value),
    Adv(PeerAddress, u16, String),
    Write(Value),
    Done(String),
    Quit,
}
fn scan(tx: SyncSender<Input>) -> W<BluetoothLEAdvertisementWatcher> {
    let watcher = BluetoothLEAdvertisementWatcher::new()?;
    watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
    watcher.Received(&TypedEventHandler::<
        BluetoothLEAdvertisementWatcher,
        BluetoothLEAdvertisementReceivedEventArgs,
    >::new(move |_, arg| {
        if let Some(e) = arg {
            let a = e.Advertisement()?;
            for section in a.GetSectionsByType(0x16)? {
                let b = bytes(&section.Data()?)?;
                if b.len() < 3 {
                    continue;
                }
                let id = u16::from_le_bytes([b[0], b[1]]);
                if id == 0x3333 || id == 0x3334 {
                    let text = String::from_utf8_lossy(&b[2..])
                        .trim_end_matches('\0')
                        .trim()
                        .to_owned();
                    if !text.is_empty() {
                        let address = PeerAddress {
                            value: e.BluetoothAddress()?,
                            kind: e.BluetoothAddressType().unwrap_or(BluetoothAddressType::Unspecified),
                        };
                        let _ = tx.try_send(Input::Adv(address, id, text));
                    }
                }
            }
        }
        Ok(())
    }))?;
    watcher.Start()?;
    Ok(watcher)
}

fn char_for(
    service: &GattLocalService,
    id: u16,
    flags: GattCharacteristicProperties,
) -> W<GattLocalCharacteristic> {
    let p = GattLocalCharacteristicParameters::new()?;
    p.SetCharacteristicProperties(flags)?;
    p.SetReadProtectionLevel(GattProtectionLevel::Plain)?;
    p.SetWriteProtectionLevel(GattProtectionLevel::Plain)?;
    service
        .CreateCharacteristicAsync(uuid(id), &p)?
        .get()?
        .Characteristic()
}
struct Ads {
    beacon: GattServiceProvider,
    server: GattServiceProvider,
    notify: GattLocalCharacteristic,
}
fn restart_advertising(aborted: bool, pending: bool, active: bool) -> bool {
    aborted && !pending && !active
}

#[test]
fn an_aborted_advertiser_waits_for_an_idle_receiver() {
    assert!(restart_advertising(true, false, false));
    assert!(!restart_advertising(true, true, false));
    assert!(!restart_advertising(true, false, true));
    assert!(!restart_advertising(false, false, false));
}

impl Drop for Ads {
    fn drop(&mut self) {
        let _ = self.beacon.StopAdvertising();
        let _ = self.server.StopAdvertising();
    }
}
fn advertise(tx: SyncSender<Input>, state: Arc<Mutex<String>>) -> W<Ads> {
    if let Ok(pc) = std::env::var("COMPUTERNAME") {
        let len = pc.trim().chars().count();
        if len > 0 && len < 8 {
            eprintln!("MTA advertise: Windows COMPUTERNAME length ({len}) < 8; OPPO/OnePlus/realme phones drop 0x8881 beacons when LocalName < 8 chars");
        }
    }
    let beacon = GattServiceProvider::CreateAsync(uuid(0x8881))?
        .get()?
        .ServiceProvider()?;
    let server = GattServiceProvider::CreateAsync(uuid(0x9999))?
        .get()?
        .ServiceProvider()?;
    let service = server.Service()?;
    for id in [0x9898, 0x9998] {
        let c = char_for(&service, id, GattCharacteristicProperties::Read)?;
        let state = state.clone();
        c.ReadRequested(&TypedEventHandler::<
            GattLocalCharacteristic,
            GattReadRequestedEventArgs,
        >::new(move |_, args| {
            if let Some(e) = args {
                let d = e.GetDeferral()?;
                let result = (|| {
                    let r = e.GetRequestAsync()?.get()?;
                    let v = if id == 0x9898 {
                        state.lock().unwrap().clone()
                    } else {
                        String::new()
                    };
                    r.RespondWithValue(&buffer(&v)?)
                })();
                d.Complete()?;
                result?;
            }
            Ok(())
        }))?;
    }
    let w = char_for(
        &service,
        0x9896,
        GattCharacteristicProperties::Write | GattCharacteristicProperties::WriteWithoutResponse,
    )?;
    w.WriteRequested(&TypedEventHandler::<
        GattLocalCharacteristic,
        GattWriteRequestedEventArgs,
    >::new(move |_, args| {
        if let Some(e) = args {
            let d = e.GetDeferral()?;
            let result = (|| -> W<_> {
                let r = e.GetRequestAsync()?.get()?;
                let b = bytes(&r.Value()?)?;
                if r.Option()? == GattWriteOption::WriteWithResponse {
                    r.Respond()?
                }
                Ok(b)
            })();
            d.Complete()?;
            if let Ok(v) = serde_json::from_slice(&result?) {
                let _ = tx.try_send(Input::Write(v));
            }
        }
        Ok(())
    }))?;
    let n = char_for(&service, 0x9895, GattCharacteristicProperties::Notify)?;
    n.SubscribedClientsChanged(
        &TypedEventHandler::<GattLocalCharacteristic, IInspectable>::new(|c, _| {
            if let Some(c) = c {
                let _ = notify(c, "ready");
            }
            Ok(())
        }),
    )?;
    char_for(&service, 0x9984, GattCharacteristicProperties::Notify)?;
    let ads = Ads {
        beacon,
        server,
        notify: n,
    };
    for (p, visible) in [(&ads.server, false), (&ads.beacon, true)] {
        let a = GattServiceProviderAdvertisingParameters::new()?;
        a.SetIsConnectable(true)?;
        a.SetIsDiscoverable(visible)?;
        p.StartAdvertisingWithParameters(&a)?;
    }
    Ok(ads)
}

/// The reason the client shows for a phone whose receive service did not answer (#491).
fn service_failure(status: GattCommunicationStatus) -> &'static str {
    if status == GattCommunicationStatus::Success {
        // Connected, but the phone is not ready to receive.
        "mta_no_service"
    } else {
        "mta_unreachable"
    }
}
/// The phone's receive service. One attempt often fails while the phone is waking up.
fn receive_service(
    device: &BluetoothLEDevice,
    cache: BluetoothCacheMode,
    job: &Job,
) -> Result<GattDeviceService> {
    let mut reason = "";
    for attempt in 1..=3 {
        job.check()?;
        let found = device
            .GetGattServicesForUuidWithCacheModeAsync(uuid(0x9999), cache)?
            .get()?;
        let status = found.Status()?;
        if status == GattCommunicationStatus::Success {
            if let Some(service) = found.Services()?.into_iter().next() {
                return Ok(service);
            }
        }
        reason = service_failure(status);
        eprintln!("MTA send: receive service not found, attempt {attempt}: {reason} (GATT status {})", status.0);
        thread::sleep(Duration::from_millis(500));
    }
    Err(reason.into())
}

// Some phones advertise before both characteristics are readable (#629).
// Do not retry after negotiation starts: the receiver may already have acted.
fn pair_ready(status: GattCommunicationStatus, has_read: bool, has_write: bool) -> bool {
    status == GattCommunicationStatus::Success && has_read && has_write
}

#[test]
fn gatt_pair_must_be_complete_and_from_a_successful_query() {
    let ok = GattCommunicationStatus::Success;
    assert!(pair_ready(ok, true, true));
    assert!(!pair_ready(ok, true, false));
    assert!(!pair_ready(ok, false, true));
    assert!(!pair_ready(GattCommunicationStatus::Unreachable, true, true));
}

fn transmit(
    addr: PeerAddress,
    local: Ipv4Addr,
    name: String,
    paths: Vec<PathBuf>,
    job: Arc<Job>,
) -> Result<&'static str> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let device = addr.open()?;
    let session = GattSession::FromDeviceIdAsync(&device.BluetoothDeviceId()?)?.get()?;
    session.SetMaintainConnection(true)?;
    let cache = BluetoothCacheMode::Uncached;
    let service = receive_service(&device, cache, &job)?;
    let mut pair = None;
    let mut reason = "mta_no_service";
    for attempt in 0..3 {
        job.check()?;
        let result = service.GetCharacteristicsWithCacheModeAsync(cache)?.get()?;
        let status = result.Status()?;
        reason = service_failure(status);
        if status == GattCommunicationStatus::Success {
            let chars = result.Characteristics()?;
            let get = |id| chars.clone().into_iter().find(|c| c.Uuid().ok() == Some(uuid(id)));
            let (read, write) = (get(0x9897), get(0x9896));
            if pair_ready(status, read.is_some(), write.is_some()) {
                pair = read.zip(write);
                break;
            }
        } else if status != GattCommunicationStatus::Unreachable {
            break;
        }
        if attempt < 2 { thread::sleep(Duration::from_millis(350)); }
    }
    let (read, write) = pair.ok_or(reason)?;
    // A phone stays busy for a moment after a cancelled transfer.
    let until = Instant::now() + Duration::from_secs(6);
    let peer: Value = loop {
        job.check()?;
        let reply = read.ReadValueWithCacheModeAsync(cache)?.get()?;
        if reply.Status()? != GattCommunicationStatus::Success {
            return Err("GATT read failed".into());
        }
        let peer: Value = serde_json::from_slice(&bytes(&reply.Value()?)?)?;
        if peer["state"].as_i64().unwrap_or(0) == 0 || Instant::now() > until {
            break peer;
        }
        thread::sleep(Duration::from_millis(500));
    };
    let key = LinkKey::generate();
    let link = key.agree(&peer)?;
    let listener = (38771..=38779)
        .find_map(|p| TcpListener::bind((local, p)).ok())
        .ok_or("all MTA ports occupied")?;
    let offer = link
        .offer(SocketAddrV4::new(local, listener.local_addr()?.port()))
        .to_string();
    job.check()?;
    let init = key.init(&link, &name, paths.len(), lan::mime(&paths))?;
    if write
        .WriteValueWithOptionAsync(
            &buffer(&init.to_string())?,
            GattWriteOption::WriteWithResponse,
        )?
        .get()?
        != GattCommunicationStatus::Success
    {
        return Err("GATT write failed".into());
    }
    job.event(json!({"event":"send","state":"asking"}));
    let connected = AtomicBool::new(false);
    thread::scope(|scope| {
        let connected = &connected;
        let job = &job;
        scope.spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            let until = Instant::now() + Duration::from_secs(45);
            let mut failed = false;
            while Instant::now() < until {
                if connected.load(Ordering::Acquire) || job.check().is_err() {
                    break;
                }
                let result = (|| -> W<_> {
                    write
                        .WriteValueWithOptionAsync(
                            &buffer(&offer)?,
                            GattWriteOption::WriteWithResponse,
                        )?
                        .get()
                })();
                // One lost write must not leave the phone without our address.
                if !matches!(result, Ok(GattCommunicationStatus::Success)) && !failed {
                    failed = true;
                    eprintln!("MTA send: Bluetooth write failed, trying again");
                }
                thread::sleep(Duration::from_millis(450));
            }
        });
        let result = lan::serve(listener, job, &name, &paths, connected);
        connected.store(true, Ordering::Release);
        result
    })
}

struct Pending {
    session: Session,
    sender: String,
    at: Instant,
}
struct Receiver {
    key: LinkKey,
    state: Arc<Mutex<String>>,
    pending: Option<Pending>,
    active: Option<String>,
}
impl Receiver {
    fn reset(&mut self) -> Result<()> {
        self.pending = None;
        self.active = None;
        self.key = LinkKey::generate();
        *self.state.lock().unwrap() = self.key.state(false)?.to_string();
        Ok(())
    }
    fn write(
        &mut self,
        v: Value,
        n: &GattLocalCharacteristic,
        local: Ipv4Addr,
        prefix: u8,
    ) -> Result<Option<(SocketAddrV4, String)>> {
        if self.active.is_some() {
            return Ok(None);
        }
        if v.get("key").is_some() {
            if self.pending.is_some() {
                notify(n, "3")?;
                return Ok(None);
            }
            let session = self.key.agree(&v)?;
            let sender = session
                .decrypt(&v["device_name"])
                .unwrap_or_else(|_| "Android".into());
            self.pending = Some(Pending {
                session,
                sender,
                at: Instant::now(),
            });
            *self.state.lock().unwrap() = self.key.state(true)?.to_string();
            println!("{}", json!({"event":"mta_handshake"}));
            notify(n, "6")?;
            return Ok(None);
        }
        let Some(pending) = self.pending.as_ref() else {
            return Ok(None);
        };
        let addr = pending.session.route(&v, local, prefix)?;
        if v.get("wlan").is_some() {
            let ok = json!({"wlan":"wlan","wlan_accept":true,"ip":pending.session.encrypt(&local.to_string())});
            notify(n, &ok.to_string())?;
        }
        let p = self.pending.take().unwrap();
        Ok(Some((addr, p.sender)))
    }
}

pub fn run_with_args(args: &[String]) -> Result<()> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
    let opts = windrop_plugin_sdk::PluginLaunchOptions::parse(args);
    let local: Ipv4Addr = opts.address.parse()?;
    if !local.is_private() {
        return Err("MTA requires a private LAN".into());
    }
    let (tx, rx) = mpsc::sync_channel(512);
    let input = tx.clone();
    thread::spawn(move || {
        for line in io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(v) = serde_json::from_str(&line) {
                if input.send(Input::Command(v)).is_err() {
                    return;
                }
            }
        }
        let _ = input.send(Input::Quit);
    });
    let mut watcher: Option<BluetoothLEAdvertisementWatcher> = None;
    let mut ads: Option<Ads> = None;
    let mut recv = Receiver {
        key: LinkKey::generate(),
        state: Arc::default(),
        pending: None,
        active: None,
    };
    recv.reset()?;
    let mut jobs: HashMap<String, Arc<Job>> = HashMap::new();
    let mut peers = HashMap::<String, (PeerAddress, Instant)>::new();
    let mut parts = HashMap::<(u64, i32), (String, String, Instant)>::new();
    let (mut looking, mut visible, mut paused) = (false, false, false);
    let mut retry = Instant::now();
    let mut health_check = Instant::now();
    let mut advert_gate = mta_v2_gate();
    loop {
        let now = Instant::now();
        // WinRT can retain an aborted watcher/provider after Bluetooth recovers.
        // Check at a fixed cadence, not on every advertisement (#629).
        if !paused && now >= health_check {
            health_check = now + Duration::from_secs(4);
            if looking && watcher.as_ref().is_some_and(|w| {
                matches!(w.Status(), Ok(BluetoothLEAdvertisementWatcherStatus::Aborted
                    | BluetoothLEAdvertisementWatcherStatus::Stopped))
            }) {
                watcher = None;
                parts.clear();
                eprintln!("MTA scan: restarting stopped watcher");
            }
            let aborted = visible && ads.as_ref().is_some_and(|a| {
                [&a.beacon, &a.server].iter().any(|p| {
                    p.AdvertisementStatus() == Ok(GattServiceProviderAdvertisementStatus::Aborted)
                })
            });
            // Each start interrupts the other advertisers, so repeated ones back off (#735).
            let restart =
                restart_advertising(aborted, recv.pending.is_some(), recv.active.is_some());
            if advert_gate.observe(now, restart) {
                ads = None;
                eprintln!("MTA advertise: restarting aborted provider");
            }
        }
        if (!looking || paused) && watcher.is_some() {
            let _ = watcher.take().unwrap().Stop();
            parts.clear();
            for (id, _) in peers.drain() {
                println!("{}", json!({"event":"peer_gone","id":id}))
            }
        }
        if (!visible || paused) && ads.is_some() {
            ads = None;
            if recv.active.is_none() {
                recv.reset()?
            }
        }
        if recv
            .pending
            .as_ref()
            .is_some_and(|p| p.at.elapsed() > Duration::from_secs(8))
        {
            recv.reset()?
        }
        if !paused && now >= retry {
            if looking && watcher.is_none() {
                match scan(tx.clone()) {
                    Ok(w) => watcher = Some(w),
                    Err(e) => eprintln!("MTA scan: {e}"),
                }
            }
            if visible && ads.is_none() {
                match advertise(tx.clone(), recv.state.clone()) {
                    Ok(a) => ads = Some(a),
                    Err(e) => eprintln!("MTA advertise: {e}"),
                }
            }
            if (looking && watcher.is_none()) || (visible && ads.is_none()) {
                retry = now + Duration::from_secs(4)
            }
        }
        parts.retain(|_, p| p.2.elapsed() < Duration::from_secs(14));
        peers.retain(|id, (_, at)| {
            let keep = at.elapsed() < Duration::from_secs(14);
            if !keep {
                println!("{}", json!({"event":"peer_gone","id":id}))
            }
            keep
        });
        match rx.recv_timeout(Duration::from_millis(500)) {
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) | Ok(Input::Quit) => break,
            Ok(Input::Adv(address, kind, text)) if watcher.is_some() => {
                let p = parts
                    .entry((address.value, address.kind.0))
                    .or_insert_with(|| (String::new(), String::new(), Instant::now()));
                if kind == 0x3333 {
                    p.0 = text
                } else {
                    p.1 = text
                }
                p.2 = Instant::now();
                if p.1.is_empty() {
                    continue;
                }
                let Some((id, model)) = protocol::peer(&p.0, &p.1) else {
                    continue;
                };
                if peers
                    .insert(id.clone(), (address, Instant::now()))
                    .is_none()
                {
                    println!(
                        "{}",
                        json!({"event":"peer","id":id,"name":p.1,"model":model})
                    );
                }
            }
            Ok(Input::Write(v)) if ads.is_some() => {
                let n = &ads.as_ref().unwrap().notify;
                let (addr, sender) = match recv.write(v, n, local, opts.prefix) {
                    Ok(Some(pair)) => pair,
                    Ok(None) => continue,
                    Err(e) => {
                        eprintln!("MTA route: {e}");
                        let _ = notify(n, "cancel");
                        recv.reset()?;
                        continue;
                    }
                };
                let id = format!("mr:{}", uuid::Uuid::new_v4().simple());
                let job = Arc::new(Job {
                    id: id.clone(),
                    ..Default::default()
                });
                jobs.insert(id.clone(), job.clone());
                recv.active = Some(id.clone());
                job.event(json!({"event":"busy","on":true}));
                let dest = PathBuf::from(&opts.save_folder);
                let tx = tx.clone();
                let n = n.clone();
                thread::spawn(move || {
                    match lan::receive(addr,&job,&sender,&dest){
 Ok(true)=>{},
 Ok(false)=>{let _=unsafe{RoInitialize(RO_INIT_MULTITHREADED)};let _=notify(&n,"3");job.event(json!({"event":"lost","reason":"declined"}))},
 Err(e)=>job.event(json!({"event":"lost","rxStage":*job.rx_stage.lock().unwrap(),
     "reason":if job.check().is_err(){"cancelled".into()}else{e.to_string()}}))
 }
                    let _ = tx.send(Input::Done(id));
                });
            }
            Ok(Input::Done(id)) => {
                if let Some(job) = jobs.remove(&id) {
                    job.event(json!({"event":"busy","on":false}))
                }
                if recv.active.as_ref() == Some(&id) {
                    recv.reset()?
                }
            }
            Ok(Input::Command(v)) => {
                let id = v["id"].as_str().unwrap_or_default().to_owned();
                match v["do"].as_str().unwrap_or_default() {
            "buffers" => println!("{}", windrop_transfer::tuning::command("mta", &v)),
                    "config" => visible = v["values"]["discoverable"] == true,
                    "look" => looking = v["on"] == true,
                    "radio_yield" => paused = v["on"] == true,
                    "quit" => break,
                    "answer" => {
                        if let Some(j) = jobs.get(&id) {
                            *j.answer.lock().unwrap() = Some(v["accept"] == true)
                        }
                    }
                    "cancel" => {
                        if let Some(j) = jobs.get(&id) {
                            j.cancel()
                        }
                    }
                    "send" => {
                        let peer = peers.get(v["peer"].as_str().unwrap_or_default()).copied();
                        let paths = serde_json::from_value::<Vec<PathBuf>>(v["files"].clone())
                            .unwrap_or_default();
                        let job = Arc::new(Job {
                            id: id.clone(),
                            ..Default::default()
                        });
                        if peer.is_none() || paths.is_empty() || jobs.contains_key(&id) {
                            job.event(json!({"event":"send","state":"failed","reason":"MTA peer or files unavailable"}));
                            continue;
                        }
                        jobs.insert(id.clone(), job.clone());
                        job.event(json!({"event":"busy","on":true}));
                        let name = opts.device_name.clone();
                        let tx = tx.clone();
                        let addr = peer.unwrap().0;
                        thread::spawn(move || {
                            match transmit(addr,local,name,paths,job.clone()){
 Ok(state)=>job.event(json!({"event":"send","state":state})),
 Err(e)=>job.event(json!({"event":"send","state":if job.check().is_err(){"cancelled"}else{"failed"},"reason":e.to_string()}))
 }
                            let _ = tx.send(Input::Done(id));
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    if let Some(w) = watcher {
        let _ = w.Stop();
    }
    for job in jobs.values() {
        job.cancel()
    }
    Ok(())
}

#[test]
fn a_missing_service_names_its_cause() {
    assert_eq!(service_failure(GattCommunicationStatus::Success), "mta_no_service");
    assert_eq!(service_failure(GattCommunicationStatus::Unreachable), "mta_unreachable");
}
