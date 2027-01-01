// SPDX-License-Identifier: GPL-3.0-only
//! Standalone worker: only JSON Lines crosses the desktop process boundary.
use windrop_huaweishare::{
    discovery::{self, Net, Peer, MULTICAST, PORT},
    files,
    identity::Identity,
    receive, selftest, send,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{self, BufRead},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::{TcpStream, UdpSocket},
    sync::{mpsc, oneshot},
    task::JoinSet,
    time::{interval, timeout},
};
use uuid::Uuid;

fn emit(event: &str, mut data: Value) {
    data["event"] = event.into();
    data["protocol"] = "huawei".into();
    println!("{data}");
}
struct Host {
    me: Identity,
    name: String,
    folder: PathBuf,
    net: Net,
    port: u16,
}
struct Active {
    id: String,
    stop: oneshot::Sender<()>,
    answer: Option<oneshot::Sender<bool>>,
}
impl Host {
    async fn receive(
        &self,
        stream: TcpStream,
        phone: Ipv4Addr,
        sender: String,
        id: &str,
        answer: oneshot::Receiver<bool>,
        stop: oneshot::Receiver<()>,
    ) {
        let job = receive::Job {
            me: &self.me,
            name: &self.name,
            local: self.net.address,
            phone,
            folder: &self.folder,
        };
        let ask = |count: usize, total: u64| async move {
            emit(
                "asked",
                json!({"id":id,"sender":sender,"model":"Huawei","waits":true,"contact":false,"total":total,
        "files":vec![json!({"name":"","type":""});count.min(999)]}),
            );
            matches!(timeout(Duration::from_secs(45), answer).await, Ok(Ok(true)))
        };
        let progress = |done, total| emit("incoming", json!({"id":id,"done":done,"total":total}));
        match receive::receive(
            &job,
            stream,
            async {
                let _ = stop.await;
            },
            ask,
            progress,
        )
        .await
        {
            Ok(Some(paths)) => {
                let names: Vec<_> = paths
                    .iter()
                    .filter_map(|p| p.file_name())
                    .map(|s| s.to_string_lossy())
                    .collect();
                emit(
                    "stored",
                    json!({"id":id,"folder":self.folder,"names":names}),
                );
            }
            Ok(None) => emit("lost", json!({"id":id,"reason":"cancelled"})),
            Err(e) => emit("lost", json!({"id":id,"reason":e.to_string()})),
        }
    }
    async fn send(
        &self,
        peer: Peer,
        paths: Vec<PathBuf>,
        id: &str,
        stop: oneshot::Receiver<()>,
    ) -> io::Result<()> {
        let files = files::outgoing(&paths)?;
        let total: u64 = files.iter().map(|f| f.size).sum();
        let job = send::Job {
            me: &self.me,
            name: &self.name,
            local: self.net.address,
            to: SocketAddrV4::new(peer.host, peer.port),
            files: &files,
        };
        emit("send", json!({"id":id,"state":"asking"}));
        let progress = |done| {
            emit(
                "send",
                json!({"id":id,"state":"sending","done":done,"total":total}),
            )
        };
        match send::send(
            &job,
            async {
                let _ = stop.await;
            },
            progress,
        )
        .await?
        {
            send::Sent::Delivered => emit(
                "send",
                json!({"id":id,"state":"sent","done":total,"total":total,"allFilesSent":true}),
            ),
            send::Sent::Declined => emit("send", json!({"id":id,"state":"declined"})),
            send::Sent::Cancelled => failed(id, "cancelled"),
        }
        Ok(())
    }
    fn advert(&self, looking: bool) -> Vec<u8> {
        discovery::advertise(
            self.net.address,
            self.port,
            &self.me.udid(),
            &self.name,
            looking,
        )
    }
}
fn failed(id: &str, reason: &str) {
    emit("send", json!({"id":id,"state":"failed","reason":reason}))
}
fn socket(net: Net) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_nonblocking(true)?;
    s.set_broadcast(true)?;
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, PORT).into())?;
    s.set_multicast_if_v4(&net.address)?;
    s.join_multicast_v4(&MULTICAST, &net.address)?;
    UdpSocket::from_std(s.into())
}
fn commands() -> mpsc::Receiver<Value> {
    // A dedicated reader can be abandoned on quit; Tokio stdin would block runtime shutdown.
    let (tx, rx) = mpsc::channel(32);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v["do"] == "quit" || tx.blocking_send(v).is_err() {
                    break;
                }
            }
        }
    });
    rx
}
#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (mut name, mut folder, mut address, mut prefix) =
        ("windrop".to_string(), None, None, 24u8);
    while let Some(key) = args.next() {
        match key.as_str() {
            "--selftest" => {
                selftest::run().await?;
                println!("{}", json!({"huaweishare_selftest":"passed"}));
                return Ok(());
            }
            "--name" => name = args.next().ok_or("missing name")?,
            "--folder" => folder = args.next().map(PathBuf::from),
            "--address" => {
                address = Some(args.next().ok_or("missing address")?.parse::<Ipv4Addr>()?)
            }
            "--prefix" => prefix = args.next().ok_or("missing prefix")?.parse()?,
            _ => return Err("unexpected argument".into()),
        }
    }
    let address = address
        .filter(|a| a.is_private())
        .ok_or("a private LAN address is required")?;
    if !(1..=32).contains(&prefix) {
        return Err("invalid network prefix".into());
    }
    let net = Net { address, prefix };
    let folder = folder
        .filter(|p| p.is_absolute())
        .ok_or("absolute receive folder required")?;
    std::fs::create_dir_all(&folder)?;
    let me = Identity::load(&Identity::default_path())?;
    let listener = receive::listen(address).await?;
    let port = listener.local_addr()?.port();
    let host = Arc::new(Host {
        me,
        name,
        folder,
        net,
        port,
    });
    let udp = socket(net)?;
    let mut peers: HashMap<String, (Peer, Instant)> = HashMap::new();
    let mut active: Option<Active> = None;
    let mut transfers = JoinSet::new();
    let mut commands = commands();
    let (mut visible, mut looking) = (false, false);
    let mut timer = interval(Duration::from_secs(4));
    let mut buf = [0; 8193];
    let mut replies = HashMap::new();
    loop {
        tokio::select! {
        biased;
        Some(result)=transfers.join_next(), if !transfers.is_empty()=>{
            active=None;
            result?;
        }
        cmd=commands.recv()=>{
            let Some(cmd)=cmd else{break};
            let id=cmd["id"].as_str().unwrap_or_default();
            match cmd["do"].as_str().unwrap_or_default(){
            "buffers" => emit("buffer-status",windrop_huaweishare::tuning::command("huaweishare", &cmd)),
                "config"=>{visible=cmd["values"]["discoverable"]==true;timer.reset_immediately();}
                "look"=>{
                    looking=cmd["on"]==true;
                    if !looking {for key in peers.keys(){emit("peer_gone",json!({"id":key}));}}
                    else {for (key,(peer,_)) in &peers{show(key,peer)}}
                    timer.reset_immediately();
                }
                "answer"=>if let Some(job)=active.as_mut().filter(|a|a.id==id){
                    if let Some(tx)=job.answer.take(){let _=tx.send(cmd["accept"]==true);}
                }
                "cancel"=>if active.as_ref().is_some_and(|a|a.id==id){
                    if let Some(job)=active.take(){let _=job.stop.send(());}
                }
                "send"=>{
                    if !transfers.is_empty(){failed(id,"busy");continue;}
                    let key=cmd["peer"].as_str().unwrap_or_default();
                    let Some((peer,_))=peers.get(key).cloned() else {failed(id,"peer_gone");continue;};
                    let Ok(paths)=serde_json::from_value::<Vec<PathBuf>>(cmd["files"].clone()) else {failed(id,"invalid files");continue;};
                    let (stop,rx)=oneshot::channel();
                    let id=id.to_owned();
                    active=Some(Active{id:id.clone(),stop,answer:None});
                    let host=host.clone();
                    transfers.spawn(async move{if let Err(e)=host.send(peer,paths,&id,rx).await{failed(&id,&e.to_string())}});
                }
                _=>{}
            }
        }
        _=timer.tick()=>{
            peers.retain(|id,(_,last)|{
                let fresh=last.elapsed()<Duration::from_secs(20);
                if !fresh && looking{emit("peer_gone",json!({"id":id}));}
                fresh
            });
            replies.clear();
            if looking||visible{
                let data=host.advert(looking);
                for ip in [net.broadcast(),MULTICAST]{if let Err(e)=udp.send_to(&data,(ip,PORT)).await{eprintln!("discovery: {e}")}}
            }
        }
        incoming=listener.accept()=>{
            let (stream,addr)=incoming?;
            let SocketAddr::V4(addr)=addr else{continue};
            let phone=*addr.ip();
            if !visible||!net.admits(phone)||!transfers.is_empty(){continue;}
            let sender=peers.values().find(|(p,_)|p.host==phone).map(|(p,_)|p.name.clone()).unwrap_or_else(||"Huawei".into());
            let id=format!("hr:{}",Uuid::new_v4().simple());
            let (stop,rx)=oneshot::channel(); let (tx,answer)=oneshot::channel();
            active=Some(Active{id:id.clone(),stop,answer:Some(tx)});
            let host=host.clone();
            transfers.spawn(async move{host.receive(stream,phone,sender,&id,answer,rx).await;});
        }
        packet=udp.recv_from(&mut buf)=>{
            let (n,src)=packet?;
            let SocketAddr::V4(src)=src else{continue};
            if !visible&&!looking{continue;}
            let ip=*src.ip();
            let Ok(ad)=discovery::parse(&buf[..n],ip,&net) else{continue;};
            if let Some(token)=ad.confirm{let _=udp.send_to(&discovery::acknowledge(token),src).await;}
            if visible&&replies.len()<256&&replies.insert(ip,()).is_none(){
                let _=udp.send_to(&host.advert(false),(ip,PORT)).await;
            }
            let id=format!("hw:{}",ad.peer.id);
            if !peers.contains_key(&id)&&peers.len()>=256{continue;}
            if looking&&peers.get(&id).is_none_or(|(old,_)|old!=&ad.peer){show(&id,&ad.peer);}
            peers.insert(id,(ad.peer,Instant::now()));
        }
        }
    }
    if let Some(job) = active {
        let _ = job.stop.send(());
    }
    let _ = timeout(Duration::from_secs(2), transfers.join_next()).await;
    Ok(())
}
fn show(id: &str, p: &Peer) {
    emit(
        "peer",
        json!({"id":id,"name":p.name,"model":format!("{} {}",p.brand,p.kind)}),
    );
}
