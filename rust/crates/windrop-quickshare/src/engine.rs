// SPDX-License-Identifier: GPL-2.0-only
//! Devices around, the one transfer in each direction, and the JSON events the
//! client sees.
use crate::{
    bt_proxy::{self, Proxy},
    lan::Lan,
    mdns::{self, Advert},
    nearby::{self, V1Frame},
    session::{self, bad, Session, Stream, Upgrade},
    transfer::{self, Payload, Sent, MAX_FILES},
};
use windrop_transfer::progress::{ProgressTracker, TransferCancellation};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, ErrorKind},
    net::{IpAddr, SocketAddr, SocketAddrV4},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, oneshot, watch, Notify},
    time::{sleep, timeout},
};

const LAN_TTL: Duration = Duration::from_secs(15);
const BLE_TTL: Duration = Duration::from_secs(20);
const LAN_LIMIT: Duration = Duration::from_secs(25);
const SEND_LIMIT: Duration = Duration::from_secs(50);
const BLUETOOTH_LIMIT: Duration = Duration::from_secs(60);
const BROWSE: Duration = Duration::from_secs(3);
const PROGRESS: Duration = Duration::from_millis(180);

pub struct Config {
    pub name: String,
    pub folder: PathBuf,
    pub endpoint_id: String,
}

#[derive(Default)]
struct Peer {
    name: String,
    kind: u8,
    lan: Option<(SocketAddrV4, Instant)>,
    bluetooth: Option<(String, Instant)>,
}
impl Peer {
    fn lan(&self) -> Option<SocketAddrV4> {
        self.lan.filter(|l| l.1.elapsed() <= LAN_TTL).map(|l| l.0)
    }
    fn mac(&self) -> Option<String> {
        let found = self.bluetooth.as_ref();
        found
            .filter(|b| b.1.elapsed() <= BLE_TTL)
            .map(|b| b.0.clone())
    }
    fn alive(&self) -> bool {
        self.lan().is_some() || self.mac().is_some()
    }
}

struct Job {
    id: String,
    stop: TransferCancellation,
    /// Present while an incoming offer is unanswered.
    decision: Option<oneshot::Sender<bool>>,
    accepted: bool,
    cancelled: bool,
}

#[derive(Default)]
struct State {
    peers: HashMap<String, Peer>,
    receiving: Option<Job>,
    sending: Option<Job>,
    proxy: Option<Proxy>,
}

pub struct Engine {
    config: Config,
    lan: Arc<Lan>,
    state: Mutex<State>,
    looking: watch::Sender<bool>,
    nudge: Notify,
    events: mpsc::UnboundedSender<Value>,
}

fn peer_key(endpoint_id: &[u8]) -> String {
    format!("qs:{}", hex::encode(endpoint_id))
}

impl Engine {
    pub fn new(config: Config, lan: Lan) -> (Arc<Self>, mpsc::UnboundedReceiver<Value>) {
        let (events, rx) = mpsc::unbounded_channel();
        let engine = Self {
            config,
            lan: Arc::new(lan),
            state: Mutex::default(),
            looking: watch::channel(false).0,
            nudge: Notify::new(),
            events,
        };
        (Arc::new(engine), rx)
    }

    pub fn lan(&self) -> &Lan {
        &self.lan
    }
    pub fn endpoint_id(&self) -> &str {
        &self.config.endpoint_id
    }

    pub fn emit(&self, event: &str, mut body: Value) {
        body["event"] = event.into();
        body["protocol"] = "quickshare".into();
        let _ = self.events.send(body);
    }

    pub fn set_proxy(&self, port: u16, token: &str) {
        self.state.lock().unwrap().proxy = Some(Proxy {
            port,
            token: token.into(),
        });
    }

    // ---- devices ----

    fn show(&self, key: &str, peer: &Peer) {
        if !*self.looking.borrow() {
            return;
        }
        let model = match peer.kind {
            mdns::TABLET => "Quick Share Tablet",
            _ => "Quick Share",
        };
        let mut body = json!({"id":key,"name":peer.name,"model":model});
        if let Some((address, _)) = peer.lan {
            body["address"] = address.ip().to_string().into();
        }
        self.emit("peer", body);
    }

    pub fn found_bluetooth(&self, endpoint_id: &str, name: &str, kind: u8, mac: &str) {
        let name = mdns::peer_name(name);
        let (Ok(id), Some(mac)) = (hex::decode(endpoint_id), bt_proxy::mac(mac)) else {
            return;
        };
        if id.len() != 4 || id == self.config.endpoint_id.as_bytes() || name.is_empty() {
            return;
        }
        let key = peer_key(&id);
        let mut state = self.state.lock().unwrap();
        let peer = state.peers.entry(key.clone()).or_default();
        (peer.name, peer.kind) = (name, kind);
        peer.bluetooth = Some((mac, Instant::now()));
        self.show(&key, peer);
    }

    pub fn found_lan(&self, device: mdns::Device) {
        let name = mdns::peer_name(&device.name);
        let own = device.endpoint_id == self.config.endpoint_id.as_bytes();
        if own || name.is_empty() || device.port == 0 || !self.lan.permitted(device.address) {
            return;
        }
        let key = peer_key(&device.endpoint_id);
        let address = SocketAddrV4::new(device.address, device.port);
        let mut state = self.state.lock().unwrap();
        let peer = state.peers.entry(key.clone()).or_default();
        (peer.name, peer.kind) = (name, device.kind);
        peer.lan = Some((address, Instant::now()));
        self.show(&key, peer);
    }

    fn sweep(&self) {
        self.state.lock().unwrap().peers.retain(|key, peer| {
            let alive = peer.alive();
            if !alive {
                self.emit("peer_gone", json!({"id":key}));
            }
            alive
        });
    }

    pub fn look(&self, on: bool) {
        if self.looking.send_replace(on) || !on {
            return;
        }
        self.nudge();
        self.sweep();
        for (key, peer) in &self.state.lock().unwrap().peers {
            self.show(key, peer);
        }
    }

    /// Announces at once: a phone nearby has started looking.
    pub fn nudge(&self) {
        self.nudge.notify_one();
    }

    pub async fn discover(self: Arc<Self>) {
        let mut looking = self.looking.subscribe();
        loop {
            if looking.wait_for(|on| *on).await.is_err() {
                return;
            }
            let nets = self.lan.advertised();
            if nets.is_empty() {
                sleep(BROWSE).await;
            }
            let searches = nets
                .into_iter()
                .map(|net| tokio::task::spawn_blocking(move || mdns::browse(net.address, BROWSE)));
            for search in searches.collect::<Vec<_>>() {
                match search.await {
                    Ok(Ok(devices)) => devices.into_iter().for_each(|d| self.found_lan(d)),
                    Ok(Err(e)) => eprintln!("Quick Share search: {e}"),
                    Err(_) => {}
                }
            }
            self.sweep();
            sleep(Duration::from_secs(1)).await;
        }
    }

    /// Keeps the PC visible: a burst when it starts and when someone looks, then
    /// regularly.
    pub async fn announce(self: Arc<Self>, port: u16, on: Vec<std::net::Ipv4Addr>) {
        let mut adverts = Vec::new();
        for address in on {
            let (id, name) = (&self.config.endpoint_id, &self.config.name);
            match Advert::new(address, port, id, name) {
                Ok(advert) => adverts.push(advert),
                Err(e) => eprintln!("Quick Share announce {address}: {e}"),
            }
        }
        if adverts.is_empty() {
            return;
        }
        let mut burst = 0;
        loop {
            for advert in &adverts {
                if let Err(e) = advert.announce() {
                    eprintln!("Quick Share announce: {e}");
                }
            }
            let wait = match burst {
                0 => 1500,
                1 => 3000,
                _ if *self.looking.borrow() => 3000,
                _ => 30_000,
            };
            burst += 1;
            if timeout(Duration::from_millis(wait), self.nudge.notified())
                .await
                .is_ok()
            {
                burst = 0;
            }
        }
    }

    // ---- answers ----

    pub fn answer(&self, id: &str, accept: bool) {
        let mut state = self.state.lock().unwrap();
        let job = state.receiving.as_mut().filter(|j| j.id == id);
        if let Some((job, decision)) = job.and_then(|j| j.decision.take().map(|d| (j, d))) {
            job.accepted = accept;
            let _ = decision.send(accept);
        }
    }

    pub fn cancel(&self, id: &str) {
        let mut state = self.state.lock().unwrap();
        let State {
            receiving, sending, ..
        } = &mut *state;
        for job in [receiving, sending].into_iter().flatten() {
            if job.id == id {
                job.cancelled = true;
                match job.decision.take() {
                    // An open offer is declined, so the phone learns about it.
                    Some(decision) => drop(decision.send(false)),
                    None => job.stop.cancel(),
                }
            }
        }
    }

    // ---- receiving ----

    pub async fn serve_lan(self: Arc<Self>, listener: TcpListener) {
        loop {
            match listener.accept().await {
                Ok((tcp, from)) => {
                    tokio::spawn(self.clone().lan_connection(tcp, from));
                }
                Err(e) => {
                    eprintln!("Quick Share listener: {e}");
                    sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }

    async fn lan_connection(self: Arc<Self>, tcp: TcpStream, from: SocketAddr) {
        let IpAddr::V4(ip) = from.ip() else { return };
        let mut stream = Stream::lan(tcp);
        let first = match first_frame(&mut stream, Duration::from_secs(10)).await {
            Ok(first) => first,
            // Windows checks that the port answers before it lists the PC.
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return,
            Err(e) => return eprintln!("Quick Share LAN ({from}): {e}"),
        };
        if let Some(upgrade) = first.bandwidth_upgrade {
            let intro = upgrade.introduction.unwrap_or_default();
            let introduced = upgrade.event == Some(nearby::CLIENT_INTRODUCTION);
            if !introduced || !self.lan.deliver(stream, intro) {
                eprintln!("Quick Share LAN ({from}): no transfer is waiting for this connection");
            }
            return;
        }
        if !self.lan.permitted(ip) {
            return eprintln!("Quick Share LAN ({from}): not on this PC's network");
        }
        let known = |p: &Peer| p.lan.is_some_and(|l| *l.0.ip() == ip);
        self.incoming(stream, first, LAN_LIMIT, false, known).await;
    }

    pub async fn serve_bluetooth(self: Arc<Self>, listener: TcpListener) {
        while let Ok((tcp, _)) = listener.accept().await {
            let engine = self.clone();
            tokio::spawn(async move {
                if let Err(e) = engine.bluetooth_connection(tcp).await {
                    eprintln!("Quick Share Bluetooth: {e}");
                }
            });
        }
    }

    async fn bluetooth_connection(self: Arc<Self>, mut tcp: TcpStream) -> io::Result<()> {
        let token = self
            .state
            .lock()
            .unwrap()
            .proxy
            .as_ref()
            .map(|p| p.token.clone());
        let mac = bt_proxy::accept(&mut tcp, &token.unwrap_or_default()).await?;
        let mut stream = Stream::bluetooth(tcp);
        let first = first_frame(&mut stream, BLUETOOTH_LIMIT).await?;
        let known = |p: &Peer| {
            let seen = p.bluetooth.as_ref();
            !mac.is_empty() && seen.is_some_and(|b| b.0 == mac)
        };
        self.incoming(stream, first, BLUETOOTH_LIMIT, true, known)
            .await;
        Ok(())
    }

    async fn incoming(
        &self,
        stream: Stream,
        first: V1Frame,
        limit: Duration,
        bluetooth: bool,
        known: impl Fn(&Peer) -> bool,
    ) {
        let Some(request) = first.connection_request else {
            return eprintln!("Quick Share: the first frame is not a ConnectionRequest");
        };
        let endpoint_id = request.endpoint_id.clone().unwrap_or_default();
        let info = request.endpoint_info.as_deref().unwrap_or_default();
        let own_name = mdns::parse_endpoint_info(info).map(|(_, name)| mdns::peer_name(&name));
        let (tx, decision) = oneshot::channel();
        let id = format!("qr:{}", uuid::Uuid::new_v4().simple());
        let stop = TransferCancellation::new();
        let (peer, sender) = {
            let mut state = self.state.lock().unwrap();
            if state.receiving.is_some() {
                return eprintln!("Quick Share: busy with another incoming transfer");
            }
            state.receiving = Some(Job {
                id: id.clone(),
                stop: stop.clone(),
                decision: Some(tx),
                accepted: false,
                cancelled: false,
            });
            let key = peer_key(endpoint_id.as_bytes());
            let seen = state.peers.get_key_value(&key);
            let seen = seen.or_else(|| state.peers.iter().find(|(_, p)| known(p)));
            (
                seen.map(|(key, _)| key.clone()),
                seen.map(|(_, p)| p.name.clone()).or(own_name),
            )
        };
        let sender = sender.filter(|s| !s.is_empty());
        let sender = sender.unwrap_or_else(|| "Quick Share".into());
        self.emit("busy", json!({"id":id,"on":true}));

        let total = Mutex::new(None::<ProgressTracker>);
        let started = Instant::now();
        let work = async {
            let mut stream = stream;
            let (keys, pin) = session::accept(&mut stream, limit).await?;
            let upgrade = bluetooth
                .then(|| Upgrade::new(&self.config.endpoint_id, &endpoint_id, self.lan.clone()));
            let mut session = Session::new(stream, keys, limit, upgrade);
            if request.mediums.contains(&nearby::WIFI_LAN) {
                session.offer_lan().await?;
            }
            let asked = |offer: &transfer::Offer| {
                *total.lock().unwrap() =
                    Some(ProgressTracker::with_interval(offer.total, PROGRESS));
                self.emit(
                    "asked",
                    json!({"id":id,"sender":sender,"model":"Quick Share","waits":true,"pin":pin,
                        "files":offer.names,"total":offer.total,"peer":peer}),
                );
            };
            let progress = |done| {
                let mut total = total.lock().unwrap();
                if let Some(now) = total.as_mut().and_then(|t| t.update(done)) {
                    let body = json!({"id":id,"done":now.done,"total":now.total,"peer":peer});
                    self.emit("incoming", body);
                }
            };
            let folder = &self.config.folder;
            let stored = transfer::receive(&mut session, folder, decision, asked, progress).await?;
            let medium = session.medium();
            session.finish();
            io::Result::Ok((stored, medium))
        };
        let result = tokio::select! {
            result = work => result,
            _ = stop.cancelled() => Err(ErrorKind::ConnectionAborted.into()),
        };

        let job = self.state.lock().unwrap().receiving.take();
        let (accepted, cancelled) = job.map_or((false, false), |j| (j.accepted, j.cancelled));
        let offered = total.lock().unwrap().is_some();
        match result {
            Ok((Some(files), medium)) => {
                eprintln!(
                    "Quick Share received {} file(s) over {medium} in {:.1} s",
                    files.len(),
                    started.elapsed().as_secs_f32()
                );
                let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
                let names: Vec<_> = files.iter().filter_map(name).collect();
                let folder = self.config.folder.to_string_lossy();
                self.emit("stored", json!({"id":id,"folder":folder,"names":names}));
            }
            other => {
                if let (Err(e), false) = (&other, cancelled) {
                    eprintln!("Quick Share receive: {e}");
                }
                if offered {
                    let by_user = cancelled || other.is_ok() && !accepted;
                    let reason = if by_user { "cancelled" } else { "Quick Share" };
                    self.emit("lost", json!({"id":id,"reason":reason}));
                }
            }
        }
        self.emit("busy", json!({"id":id,"on":false}));
    }

    // ---- sending ----

    pub fn send(self: &Arc<Self>, id: &str, peer: &str, payload: Payload) {
        let mut state = self.state.lock().unwrap();
        let count = match &payload {
            Payload::Files(files) => files.len(),
            Payload::Urls(urls) => urls.len(),
        };
        let target = state
            .peers
            .get(peer)
            .filter(|p| p.alive() && state.sending.is_none() && (1..=MAX_FILES).contains(&count));
        let Some((lan, mac)) = target.map(|p| (p.lan(), p.mac())) else {
            let body = json!({"id":id,"state":"failed","reason":"Quick Share"});
            return self.emit("send", body);
        };
        let stop = TransferCancellation::new();
        state.sending = Some(Job {
            id: id.into(),
            stop: stop.clone(),
            decision: None,
            accepted: true,
            cancelled: false,
        });
        let bluetooth = state.proxy.clone().zip(mac);
        drop(state);
        let (engine, id, peer) = (self.clone(), id.to_owned(), peer.to_owned());
        tokio::spawn(async move {
            engine.emit("busy", json!({"id":id,"on":true}));
            let result = tokio::select! {
                result = engine.outgoing(&id, &peer, lan, bluetooth, &payload) => result,
                _ = stop.cancelled() => Ok(Sent::Cancelled),
            };
            engine.state.lock().unwrap().sending = None;
            let (state, reason) = match result {
                Ok(Sent::Delivered) => ("sent", ""),
                Ok(Sent::Declined) => ("declined", ""),
                Ok(Sent::Cancelled) => ("cancelled", ""),
                Err(e) => {
                    eprintln!("Quick Share send: {e}");
                    ("failed", "Quick Share")
                }
            };
            engine.emit("send", json!({"id":id,"state":state,"reason":reason}));
            engine.emit("busy", json!({"id":id,"on":false}));
        });
    }

    async fn outgoing(
        &self,
        id: &str,
        peer: &str,
        lan: Option<SocketAddrV4>,
        bluetooth: Option<(Proxy, String)>,
        payload: &Payload,
    ) -> io::Result<Sent> {
        if let Some(address) = lan {
            let opened = async {
                let mut stream = self.lan.connect(address, Duration::from_secs(10)).await?;
                let mediums = vec![nearby::WIFI_LAN];
                let (keys, pin) = self.introduce(&mut stream, mediums, SEND_LIMIT).await?;
                io::Result::Ok((Session::new(stream, keys, SEND_LIMIT, None), pin))
            };
            match opened.await {
                Ok((session, pin)) => return self.transmit(id, session, &pin, payload).await,
                Err(e) if bluetooth.is_none() => return Err(e),
                Err(e) => eprintln!("Quick Share LAN: {e}; trying Bluetooth"),
            }
        }
        let (proxy, mac) = bluetooth.ok_or_else(|| bad("the device is out of reach"))?;
        let mut stream = Stream::bluetooth(bt_proxy::dial(&proxy, &mac).await?);
        // With the LAN in the list the phone offers to continue there.
        let files = matches!(payload, Payload::Files(_));
        let mut mediums = vec![nearby::BLUETOOTH];
        if files && !self.lan.nets().is_empty() {
            mediums.insert(0, nearby::WIFI_LAN);
        }
        let (keys, pin) = self
            .introduce(&mut stream, mediums, BLUETOOTH_LIMIT)
            .await?;
        let other = hex::decode(&peer[3..]).unwrap_or_default();
        let other = String::from_utf8_lossy(&other);
        let upgrade = Upgrade::new(&self.config.endpoint_id, &other, self.lan.clone());
        let session = Session::new(stream, keys, BLUETOOTH_LIMIT, Some(upgrade));
        self.transmit(id, session, &pin, payload).await
    }

    async fn introduce(
        &self,
        stream: &mut Stream,
        mediums: Vec<i32>,
        limit: Duration,
    ) -> io::Result<(crate::ukey2::SecureChannel, String)> {
        let info = mdns::endpoint_info(&self.config.name, mdns::LAPTOP);
        session::connect(stream, &self.config.endpoint_id, &info, mediums, limit).await
    }

    async fn transmit(
        &self,
        id: &str,
        mut session: Session,
        pin: &str,
        payload: &Payload,
    ) -> io::Result<Sent> {
        self.emit("pin", json!({"id":id,"pin":pin}));
        let mut shown = None::<ProgressTracker>;
        let progress = |done, total| {
            let tracker =
                shown.get_or_insert_with(|| ProgressTracker::with_interval(total, PROGRESS));
            let due = tracker.update(done);
            if let Some(now) = due.or_else(|| (done == total).then(|| tracker.snapshot())) {
                let body = json!({"id":id,"state":"sending","done":now.done,"total":now.total});
                self.emit("send", body);
            }
        };
        let sent = transfer::send(&mut session, payload, progress).await?;
        eprintln!("Quick Share send over {}: {sent:?}", session.medium());
        session.finish();
        Ok(sent)
    }
}

async fn first_frame(stream: &mut Stream, limit: Duration) -> io::Result<V1Frame> {
    let raw = stream.frame(limit).await?;
    nearby::parse(&raw).ok_or_else(|| bad("not a Nearby frame"))
}
