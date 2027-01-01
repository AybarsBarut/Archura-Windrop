// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent};
use windrop_plugin_sdk::PluginLaunchOptions;
use public::{Mode, Pending};
use session::Session;
use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::Mutex,
};
use tokio::task::JoinSet;
use transfer::Job;

fn app_data(s: &str) -> Option<(String, u16, bool)> {
    let data = B64.decode(s.trim()).ok()?;
    if data.len() < 7 || matches!(data[2], 4 | 14 | 21) {
        return None;
    }
    let mut start = 7;
    if data.len() >= 9 && data[1] == 0x41 {
        start = 9
    } else {
        for (i, width) in [2, 2, 3].iter().enumerate() {
            if data[1] & (1 << i) != 0 {
                start += width
            }
        }
    }
    let mut b = data.get(start..)?;
    let mut name = String::new();
    let mut port = 0;
    let mut share = false;
    while b.len() >= 2 {
        let k = b[0];
        let n = b[1] as usize;
        let val = b.get(2..n + 2)?;
        match k {
            1 if (1..=4).contains(&n) => {
                share = val.last().is_some_and(|b| (*b & 0x80) != 0);
            }
            2 => name = String::from_utf8_lossy(val).to_string(),
            10 if n >= 3 && val[0] & 1 != 0 => port = u16::from_be_bytes([val[1], val[2]]),
            _ => {}
        }
        b = &b[n + 2..]
    }
    (port != 0).then_some((name, port, share))
}
struct Seen {
    ep: SocketAddrV4,
    name: String,
    shared: bool,
    medium: u16,
    leaf: Option<Arc<[u8]>>,
}
fn scan(local: Ipv4Addr, prefix: u8, seen: mpsc::Sender<Seen>) -> Result<()> {
    let mdns = ServiceDaemon::new()?;
    let result = browse(&mdns, local, prefix, seen);
    // Release the old daemon even if browse/stop_browse failed mid-cycle.
    let _ = mdns.shutdown();
    result
}

fn browse(mdns: &ServiceDaemon, local: Ipv4Addr, prefix: u8, seen: mpsc::Sender<Seen>) -> Result<()> {
    let mask = u32::MAX
        .checked_shl(32 - prefix.min(32) as u32)
        .unwrap_or(0);
    mdns.disable_interface(IfKind::All)?;
    mdns.enable_interface(IpAddr::V4(local))?;
    let kinds = ["_lyra-mdns._udp.local.", "_mi-connect._udp.local."];
    while !seen.is_closed() {
        let streams = [mdns.browse(kinds[0])?, mdns.browse(kinds[1])?];
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(15) && !seen.is_closed() {
            for rx in &streams {
                let info = match rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(ServiceEvent::ServiceResolved(info)) => info,
                    // A closed channel returns immediately on every receive.
                    // Leave this cycle so scan can shut down and back off.
                    Err(_) if rx.is_disconnected() => return Err("Lyra mDNS browse closed".into()),
                    Ok(_) | Err(_) => continue,
                };
                let Some((name, port, share)) =
                    info.get_property_val_str("AppData").and_then(app_data)
                else {
                    continue;
                };
                let medium = info
                    .get_property_val_str("MediumType")
                    .and_then(|v| v.trim().parse::<u16>().ok())
                    .filter(|v| matches!(v, 128 | 256))
                    .unwrap_or(128);
                for ip in info.get_addresses_v4() {
                    if ip == local
                        || ip.is_loopback()
                        || ip.is_unspecified()
                        || ip.is_multicast()
                        || ip.is_broadcast()
                        || (u32::from(ip) ^ u32::from(local)) & mask != 0
                    {
                        continue;
                    }
                    let _ = seen.try_send(Seen {
                        ep: SocketAddrV4::new(ip, port),
                        name: if name.is_empty() {
                            ip.to_string()
                        } else {
                            name.clone()
                        },
                        shared: share,
                        medium,
                        leaf: None,
                    });
                }
            }
        }
        for k in kinds {
            mdns.stop_browse(k)?
        }
    }
    Ok(())
}
pub(super) fn load(rx: bool) -> Result<Account> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA missing")?)
        .join("windrop");
    let sender = Account::load(root.join("xiaomi-account"))?;
    if !rx {
        return Ok(sender);
    }
    let dir = root.join("xiaomi-account-receive");
    let receiver = if dir.join("device.json").is_file() {
        Account::load(dir)
    } else {
        Err("register receive identity first".into())
    };
    select_receiver(sender, receiver)
}

// Match core's try_load_receive: only a type 21 sender can double as a receiver.
fn select_receiver(sender: Account, receiver: Result<Account>) -> Result<Account> {
    match receiver {
        Ok(account) if account.kind == 21 && account.uid == sender.uid => Ok(account),
        _ if sender.kind == 21 => Ok(sender),
        Ok(_) => Err("invalid receiver identity".into()),
        Err(err) => Err(err),
    }
}
const SETUP: Duration = Duration::from_secs(55);
async fn transmit(job: Job, endpoint: SocketAddrV4, paths: Vec<PathBuf>, leaf: Option<Arc<[u8]>>) -> Result<&'static str> {
    let mut account = load(false)?;
    account.expected_peer = leaf;
    let mut s = timeout(
        SETUP,
        Session::connect(account, job.local, endpoint, &job.name, false),
    )
    .await??;
    let media = timeout(SETUP, s.outbound()).await??;
    tokio::select! {r=job.send(media,paths)=>r,r=s.maintain()=>{r?;Err("Lyra ended".into())}}
}
#[derive(Debug)]
enum LanReport {
    Visibility(bool),
    Receiving,
}

async fn listen(
    job: &Job,
    ep: SocketAddrV4,
    account: Account,
    name: String,
    answer: watch::Receiver<Option<bool>>,
    status: mpsc::UnboundedSender<(String, SocketAddrV4, LanReport)>,
) -> Result<()> {
    let identity = account.receiver.clone().ok_or("missing receiver identity")?;
    let mut s = timeout(SETUP, Session::connect(account, job.local, ep, &name, true)).await??;
    let report = |visible| {
        let _ = status.send((job.id.clone(), ep, LanReport::Visibility(visible)));
    };
    let media = s.inbound(&report).await?;
    emit(json!({"event":"busy","id":job.id,"on":true}));
    // A transfer can start before BLE finishes. Keep the same media future
    // running when the pin arrives, without polling during file I/O.
    let transfer = async {
        tokio::select! {
            r = job.receive(media, answer) => r,
            r = s.maintain() => r.and_then(|_| Err("Lyra closed".into())),
        }
    };
    tokio::pin!(transfer);
    let result = tokio::select! {
        biased;
        pin = identity.wait_for_pin() => match pin {
            Ok(()) => {
                let _ = status.send((job.id.clone(), ep, LanReport::Receiving));
                transfer.await
            }
            Err(e) => Err(e),
        },
        r = &mut transfer => r,
    };
    match result {
        Ok(names) => emit(json!({"event":"stored","id":job.id,"folder":job.folder,"names":names})),
        Err(e) => emit(json!({"event":"lost","id":job.id,"reason":e.to_string()})),
    }
    Ok(())
}
struct Peer {
    ep: SocketAddrV4,
    name: String,
    medium: u16,
    seen: Option<Instant>,
    retry: Instant,
    began: Instant,
    waiting: bool,
    hidden: bool,
    leaf: watch::Sender<Option<Arc<[u8]>>>,
}
impl Peer {
    fn lan_report(
        &mut self,
        id: &str,
        job: &str,
        report: LanReport,
        maintained: &watch::Sender<HashSet<SocketAddrV4>>,
        now: Instant,
    ) -> Option<Value> {
        if maintained.send_if_modified(|active| active.insert(self.ep)) {
            eprintln!("Lyra LAN: maintenance started; receiver={job} report={report:?}");
        }
        // Receiving proves liveness, not that the share service is advertised.
        let LanReport::Visibility(visible) = report else {
            return None;
        };
        let event = self.service_update(id, visible, now)?;
        eprintln!("Lyra LAN: visibility changed; receiver={job} miLyraShare={visible}");
        Some(event)
    }

    fn service_update(&mut self, id: &str, visible: bool, now: Instant) -> Option<Value> {
        self.hidden = !visible;
        if !visible {
            return self.seen.take().map(|_| json!({"event":"peer_gone","id":id}));
        }
        if self.seen.replace(now).is_some() {
            return None;
        }
        Some(json!({"event":"peer","protocol":"xiaomi-lyra","id":id,"name":self.name,
                    "model":"Xiaomi HyperOS","address":self.ep.ip(),"discovery":"ble"}))
    }

    // A same-account offer may arrive over an authenticated receiver after
    // mDNS has expired. Keep this endpoint for one normal discovery interval
    // after an answered offer, not after a failed connect or a cancellation.
    fn receiver_finished(&mut self, now: Instant, answered: bool) -> bool {
        self.waiting = false;
        self.retry = if answered || now.duration_since(self.began) > Duration::from_secs(10) {
            now
        } else {
            now + Duration::from_secs(15)
        };
        answered && !self.hidden && self.seen.replace(now).is_none()
    }

    // Expire the radar entry once, not the live receiver. A later mDNS
    // announcement must reuse that receiver rather than starting a second one.
    fn expire(&mut self, now: Instant, maintained: bool) -> bool {
        // Once an offer starts, the same reader handles the transfer instead
        // of polling. Don't expire this live receiver on the discovery TTL.
        if maintained && self.waiting {
            return false;
        }
        if self
            .seen
            .is_some_and(|t| now.duration_since(t) > Duration::from_secs(65))
        {
            self.seen = None;
            return true;
        }
        false
    }
}
// Both transports use the existing endpoint key. An mDNS refresh must
// neither replace a verified identity nor start a second receiver.
fn register(peers: &mut HashMap<String, Peer>, mode: Mode, update: Seen, now: Instant) -> Option<Value> {
    let Seen { ep, name, shared, medium, leaf } = update;
    if mode == Mode::Everyone && (!shared || leaf.is_some()) {
        return None;
    }
    let id = format!("mlx:{ep}");
    if peers.len() >= 64 && !peers.contains_key(&id) {
        return None;
    }
    let peer = peers.entry(id.clone()).or_insert_with(|| Peer {
        ep, name: String::new(), medium, seen: None, retry: now, began: now,
        waiting: false, hidden: false, leaf: watch::channel(None).0,
    });
    let from_ble = leaf.is_some();
    let pinned = peer.leaf.borrow().clone();
    if let Some(verified) = leaf {
        match pinned.as_ref() {
            Some(expected) if expected != &verified => return None,
            None => { peer.leaf.send_replace(Some(verified)); }
            _ => {}
        }
    }
    if pinned.is_none() || from_ble {
        peer.name = name;
        peer.medium = medium;
    }
    // A delayed discovery result must not override a live service withdrawal.
    if peer.hidden && (peer.waiting || !from_ble) {
        return None;
    }
    peer.hidden = false;
    peer.seen = Some(now);
    let mut event = json!({"event":"peer","protocol":"xiaomi-lyra","id":id,"name":peer.name,
                "model":"Xiaomi HyperOS","address":ep.ip()});
    if from_ble {
        event["discovery"] = json!("ble");
    }
    Some(event)
}

pub async fn run(opts: PluginLaunchOptions) -> Result<()> {
    let local: Ipv4Addr = opts.address.parse()?;
    let mode = opts
        .extra_args
        .windows(2)
        .find(|w| w[0] == "--xiaomi-mode")
        .map(|w| Mode::parse(&w[1]))
        .unwrap_or(Mode::Account);
    let (seen, mut updates) = mpsc::channel(64);
    let (status, mut reports) = mpsc::unbounded_channel::<(String, SocketAddrV4, LanReport)>();
    let (maintained, _active) = watch::channel(HashSet::<SocketAddrV4>::new());
    let prefix = opts.prefix;
    #[cfg(windows)]
    let ble = (mode == Mode::Account && local.is_private() && (1..=30).contains(&prefix)).then(|| {
        let (stop, shutdown) = watch::channel(false);
        let sender = seen.clone();
        let name = opts.device_name.clone();
        let worker = tokio::task::spawn_blocking(move || {
            session::ble::discover((local, prefix), name, shutdown, _active, |peer| {
                sender.blocking_send(Seen {
                    ep: peer.ep, name: peer.name, shared: false, medium: 128, leaf: Some(peer.leaf),
                }).is_ok()
            });
        });
        (stop, worker)
    });
    std::thread::spawn(move || {
        while !seen.is_closed() {
            match scan(local, prefix, seen.clone()) {
                Ok(()) => break,
                Err(e) => eprintln!("Lyra mDNS: {e}; retrying in 5 s"),
            }
            std::thread::sleep(Duration::from_secs(5));
        }
    });
    let (input, mut commands) = mpsc::channel(32);
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if input.blocking_send(v).is_err() {
                    break;
                }
            }
        }
    });
    let mut peers = HashMap::<String, Peer>::new();
    let jobs = Arc::new(Mutex::new(HashMap::<String, Pending>::new()));
    let public_listener = if mode == Mode::Everyone {
        let jobs = jobs.clone();
        let name = opts.device_name.clone();
        let folder: PathBuf = opts.save_folder.clone().into();
        let (stop, mut stop_rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            loop {
                if *stop_rx.borrow() {
                    break;
                }
                if let Err(e) = public::listen(
                    local,
                    prefix,
                    name.clone(),
                    folder.clone(),
                    jobs.clone(),
                    stop_rx.clone(),
                )
                .await
                {
                    eprintln!("Lyra public listener: {e}");
                }
                if *stop_rx.borrow() {
                    break;
                }
                tokio::select! {
                    _ = sleep(Duration::from_secs(1)) => {}
                    _ = stop_rx.changed() => break,
                }
            }
        });
        Some((stop, task))
    } else {
        None
    };
    let mut tasks = JoinSet::<(String, String, bool)>::new();
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
           Some(update)=updates.recv()=>{
               if let Some(event) = register(&mut peers, mode, update, Instant::now()) {
                   emit(event);
               }
           },
           Some((job,ep,report))=reports.recv()=>{
               // A completed receiver may still have a queued update.
               if !jobs.lock().unwrap().contains_key(&job) { continue; }
               let id = format!("mlx:{ep}");
               if let Some(p) = peers.get_mut(&id) {
                   if let Some(event) = p.lan_report(&id, &job, report, &maintained, Instant::now()) {
                       emit(event);
                   }
               }
           },
           Some(task)=tasks.join_next()=>{
               let (id,peer,answered)=task?;
               jobs.lock().unwrap().remove(&id);
               if let Some(p)=peers.get_mut(&peer){
                   if maintained.send_if_modified(|active| active.remove(&p.ep)) {
                       eprintln!("Lyra LAN: maintenance stopped; receiver={id}");
                   }
                   if p.receiver_finished(Instant::now(),answered) {
                       emit(json!({"event":"peer","protocol":"xiaomi-lyra","id":peer,"name":p.name,
                                   "model":"Xiaomi HyperOS","address":p.ep.ip()}));
                   }
               }
           },
           _=tick.tick()=>{
               peers.retain(|id,p|{
                   if p.expire(Instant::now(), maintained.borrow().contains(&p.ep)) {
                       eprintln!("Lyra: peer expired after discovery timeout");
                       emit(json!({"event":"peer_gone","id":id}));
                   }
                   p.seen.is_some() || p.waiting
               });
               if mode == Mode::Account {
               for (peer,p) in &mut peers{
                   if p.waiting||p.retry>Instant::now()||tasks.len()>=12{continue}
                   let Ok(mut account)=load(true) else{
                       break
                   };
                   account.receiver=Some(Arc::new(auth::ReceiverIdentity::new(p.leaf.subscribe())));
                   p.waiting=true;p.began=Instant::now();
                   let id=format!("xlyra:{}",uuid::Uuid::new_v4());
                   let job=Job{id:id.clone(),local,peer:*p.ep.ip(),name:p.name.clone(),folder:opts.save_folder.clone().into()};
                   let (answer,decision)=watch::channel(None);let (cancel,mut stop)=watch::channel(false);
                   jobs.lock().unwrap().insert(id.clone(),Pending{answer,cancel,incoming:true});
                   let ep=p.ep;let name=opts.device_name.clone();let peer=peer.clone();
                   let status = status.clone();
                   tasks.spawn(async move{
                       let outcome=decision.clone();
                       let answered=tokio::select!{
                           r=listen(&job,ep,account,name,decision,status)=>match r {
                               Ok(())=>outcome.borrow().is_some(),
                               Err(e)=>{eprintln!("Lyra receiver {id}: {e}");false}
                           },
                           _=stop.changed()=>{
                               emit(json!({"event":"lost","id":id,"reason":"cancelled"}));
                               false
                           }
                       };
                       emit(json!({"event":"busy","id":id,"on":false}));
                       (id,peer,answered)
                   });
               }
               }
           },
           command=commands.recv()=>{
               let Some(v)=command else{break};
               let id=v["id"].as_str().unwrap_or_default().to_owned();
               match v["do"].as_str().unwrap_or_default(){
            "buffers" => emit(windrop_transfer::tuning::command("xiaomi-lyra", &v)),
                   "quit"=>break,
                   "answer"=>{
                       let pending=jobs.lock().unwrap();
                       if let Some(job)=pending.get(&id){job.answer.send_if_modified(|state|{if state.is_some(){false}else{*state=Some(v["accept"]==true);true}});}
                   },
                   "cancel"=>{
                       let pending=jobs.lock().unwrap();
                       if let Some(job)=pending.get(&id){let _=job.cancel.send(true);}
                   },
                   "send"=>{
                       let paths=serde_json::from_value::<Vec<PathBuf>>(v["files"].clone()).unwrap_or_default();
                       let peer=peers.get(v["peer"].as_str().unwrap_or_default());
                       let mut available=jobs.lock().unwrap();
                       let Some(p)=peer.filter(|p|p.seen.is_some()&&!paths.is_empty()&&!available.contains_key(&id)&&tasks.len()<24) else{
                           emit(json!({"event":"send","id":id,"state":"failed","reason":"Lyra peer or files unavailable"}));continue
                       };
                       let ep=p.ep;let medium=p.medium;let leaf=p.leaf.borrow().clone();let job=Job{id:id.clone(),local,peer:*ep.ip(),name:opts.device_name.clone(),folder:PathBuf::new()};
                       let (cancel,mut stop)=watch::channel(false);
                       available.insert(id.clone(),Pending{cancel,answer:watch::channel(None).0,incoming:false});
                       drop(available);
                       tasks.spawn(async move{
                           emit(json!({"event":"send","id":id,"state":"asking"}));
                           let result: Result<&'static str>=tokio::select!{
                               r=async {
                                   match mode {
                                       Mode::Everyone => public::transmit(job,ep,paths,medium).await,
                                       Mode::Account => transmit(job,ep,paths,leaf).await,
                                   }
                               } => r,
                               _=stop.changed()=>Ok("cancelled")
                           };
                           match result{
                               Ok(state)=>emit(json!({"event":"send","id":id,"state":state})),
                               Err(e)=>emit(json!({"event":"send","id":id,"state":"failed","reason":e.to_string()}))
                           }
                           (id,String::new(),false)
                       });
                   },
                   _=>{}
               }
           }
        }
    }
    updates.close();
    #[cfg(windows)]
    if let Some((stop, _)) = &ble {
        let _ = stop.send(true);
    }
    // Stop authenticated receivers without waiting for radio cleanup.
    tasks.shutdown().await;
    #[cfg(windows)]
    if let Some((_, worker)) = ble {
        let _ = worker.await;
    }
    if let Some((stop, task)) = public_listener {
        let _ = stop.send(true);
        let _ = task.await;
    }
    let lost: Vec<String> = jobs
        .lock()
        .unwrap()
        .iter()
        .filter(|(_, job)| job.incoming)
        .map(|(id, _)| id.clone())
        .collect();
    for id in lost {
        emit(json!({"event":"lost","id":id,"reason":"worker stopped"}));
    }
    jobs.lock().unwrap().clear();
    Ok(())
}
#[test]
fn answered_account_offer_refreshes_an_expired_peer_only_once() {
    let now = Instant::now();
    let mut p = Peer {
        ep: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1234),
        name: String::new(),
        medium: 128,
        seen: Some(now),
        retry: now,
        began: now,
        waiting: true,
        hidden: false,
        leaf: watch::channel(None).0,
    };
    let later = now + Duration::from_secs(80);
    assert!(p.expire(later, false));
    assert!(p.receiver_finished(later, true));
    assert!(!p.waiting && p.retry == later);
    assert!(!p.expire(later + Duration::from_secs(65), false));
    assert!(p.expire(later + Duration::from_secs(66), false));
    assert!(!p.receiver_finished(later + Duration::from_secs(67), false));
    assert!(p.seen.is_none());
}

#[test]
fn a_missed_advertisement_keeps_the_receiver() {
    let now = Instant::now();
    let mut peer = Peer {
        ep: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1234),
        name: String::new(),
        medium: 128,
        seen: Some(now),
        retry: now,
        began: now,
        waiting: true,
        hidden: false,
        leaf: watch::channel(None).0,
    };
    assert!(!peer.expire(now + Duration::from_secs(65), false));
    let later = now + Duration::from_secs(66);
    assert!(!peer.expire(later, true));
    assert!(peer.expire(later, false));
    assert!(peer.waiting && peer.seen.is_none());
    assert!(!peer.expire(later, false));
    peer.seen = Some(later);
    assert!(peer.waiting && !peer.expire(later, false));
}

#[test]
fn advertisement() {
    let data="AkEBU4pAH7A2AAnZP7cFBwEHFiAKAwGl5gECASAjACMCu/8CHnVzZXItMDAwNDLnmoRYaWFvbWkgMTcgUHJvIE1heCYAJgUEIOC5XA==";
    assert_eq!(
        app_data(data).map(|(name, port, _)| (name, port)),
        Some(("user-00042的Xiaomi 17 Pro Max".into(), 42470))
    );
    assert!(app_data(&data[..42]).is_none())
}

#[test]
fn public_advertisement_is_discoverable() {
    let mut ad = public::advertisement([1, 2, 3, 4], 5000, "Neko PC");
    // The PC's own advertisement uses device type 21; phones use 1/2.
    ad[2] = 1;
    assert_eq!(
        app_data(&B64.encode(ad)),
        Some(("Neko PC".into(), 5000, true))
    );
}

#[cfg(test)]
mod discovery_tests {
    use super::*;

    fn identity(uid: &str, kind: u64, id: &str) -> Account {
        let mut account = Account::fixture();
        account.uid = uid.into();
        account.kind = kind;
        account.full = id.into();
        account
    }

    #[test]
    fn receiver_prefers_matching_registration_even_for_type_21_sender() {
        for kind in [4, 21] {
            let sender = identity("current", kind, "sender");
            let receiver = identity("current", 21, "receiver");
            assert_eq!(select_receiver(sender, Ok(receiver)).unwrap().full, "receiver");
        }
    }

    #[test]
    fn receiver_falls_back_only_to_type_21_sender() {
        for kind in [4, 21] {
            for receiver in [
                Err("unreadable receiver".into()),
                Ok(identity("previous", 21, "stale")),
                Ok(identity("current", 4, "wrong type")),
            ] {
                let selected = select_receiver(identity("current", kind, "sender"), receiver);
                if kind == 21 {
                    assert_eq!(selected.unwrap().full, "sender");
                } else {
                    assert!(selected.is_err());
                }
            }
        }
    }

    fn update(leaf: Option<u8>) -> Seen {
        Seen {
            ep: SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 3), 1234),
            name: if leaf.is_some() { "phone" } else { "mdns" }.into(),
            medium: 128,
            shared: false,
            leaf: leaf.map(|b| Arc::from([b])),
        }
    }

    #[test]
    fn transfer_before_first_poll_holds_radar_without_overriding_visibility() {
        let mut peers = HashMap::new();
        let now = Instant::now();
        let id = "mlx:192.168.1.3:1234";
        register(&mut peers, Mode::Account, update(Some(1)), now).unwrap();
        let p = peers.get_mut(id).unwrap();
        p.waiting = true;
        let (tx, active) = watch::channel(HashSet::new());
        assert!(p.lan_report(id, "rx", LanReport::Receiving, &tx, now).is_none());
        let later = now + Duration::from_secs(90);
        assert!(!p.expire(later, active.borrow().contains(&p.ep)));
        assert!(p.service_update(id, false, later).is_some());
        assert!(p.lan_report(id, "rx", LanReport::Receiving, &tx, later).is_none());
        assert!(p.hidden && p.seen.is_none());
    }

    #[tokio::test]
    async fn only_a_matching_receiver_can_take_over() {
        let (tx, rx) = watch::channel(None);
        let mdns = auth::ReceiverIdentity::new(rx);
        mdns.verify(&[1]).unwrap();
        tx.send_replace(Some(Arc::from([2])));
        assert!(mdns.wait_for_pin().await.is_err());
        assert!(mdns.verify(&[1]).is_err());
        let early = auth::ReceiverIdentity::new(tx.subscribe());
        assert!(early.verify(&[1]).is_err());
        let matching = auth::ReceiverIdentity::new(tx.subscribe());
        matching.verify(&[2]).unwrap();
        matching.wait_for_pin().await.unwrap();
        assert!(matching.verify(&[1]).is_err());
    }

    #[tokio::test]
    async fn both_sources_share_one_receiver_and_expiry() {
        let mut peers = HashMap::new();
        let now = Instant::now();
        let id = "mlx:192.168.1.3:1234";
        let first = register(&mut peers, Mode::Account, update(None), now).unwrap();
        assert_eq!(first["id"], id);
        peers.get_mut(id).unwrap().waiting = true;
        let receiver = auth::ReceiverIdentity::new(peers[id].leaf.subscribe());
        receiver.verify(&[1]).unwrap();
        let upgrade = receiver.wait_for_pin();
        tokio::pin!(upgrade);
        assert!(timeout(Duration::from_millis(10), &mut upgrade).await.is_err());
        let second = register(&mut peers, Mode::Account, update(Some(1)), now).unwrap();
        timeout(Duration::from_secs(1), upgrade).await.unwrap().unwrap();
        assert_eq!(second["id"], id);
        assert_eq!(second["discovery"], "ble");
        let later = now + Duration::from_secs(30);
        let refresh = register(&mut peers, Mode::Account, update(None), later).unwrap();
        assert_eq!(refresh["name"], "phone");
        assert_eq!(peers.len(), 1);
        assert!(register(&mut peers, Mode::Account, update(Some(2)), later).is_none());
        let p = peers.get_mut(id).unwrap();
        assert!(p.waiting);
        assert_eq!(p.leaf.borrow().as_deref(), Some(&[1][..]));
        assert!(!p.expire(now + Duration::from_secs(66), false));
        assert!(p.expire(later + Duration::from_secs(66), false));
    }

    #[test]
    fn lan_withdrawal_hides_once_without_dropping_the_receiver() {
        let mut peers = HashMap::new();
        let now = Instant::now();
        let id = "mlx:192.168.1.3:1234";
        register(&mut peers, Mode::Account, update(Some(1)), now).unwrap();
        let p = peers.get_mut(id).unwrap();
        p.waiting = true;
        let later = now + Duration::from_secs(60);
        assert!(p.service_update(id, true, later).is_none());
        assert!(!p.expire(now + Duration::from_secs(70), false));
        let gone = p.service_update(id, false, later).unwrap();
        assert_eq!(gone, json!({"event":"peer_gone","id":id}));
        assert!(p.service_update(id, false, later).is_none());
        assert!(p.waiting && p.seen.is_none());
        for source in [None, Some(1)] {
            assert!(register(&mut peers, Mode::Account, update(source), later).is_none());
        }
        let p = peers.get_mut(id).unwrap();
        let back = p.service_update(id, true, later).unwrap();
        assert_eq!(back["event"], "peer");
        assert_eq!(back["id"], id);
        assert_eq!(back["name"], "phone");
        assert!(p.waiting && p.seen.is_some());
        assert!(p.service_update(id, true, later).is_none());
        p.service_update(id, false, later).unwrap();
        assert!(!p.receiver_finished(later, true));
        assert!(p.seen.is_none() && !p.waiting);
    }

    #[test]
    fn everyone_uses_only_public_mdns() {
        let mut peers = HashMap::new();
        let now = Instant::now();
        assert!(register(&mut peers, Mode::Everyone, update(Some(1)), now).is_none());
        assert!(register(&mut peers, Mode::Everyone, update(None), now).is_none());
        let mut public = update(None);
        public.shared = true;
        assert!(register(&mut peers, Mode::Everyone, public, now).is_some());
    }
}
