// SPDX-License-Identifier: GPL-2.0-only
//! ShareMe QR phone-to-PC. Line-delimited send_pk, encrypted send_files2,
//! and HTTP downloads restricted to the transport peer after approval.
use super::*;
use md5::{Digest, Md5};
use windrop_transfer::{
    atomic::{AsyncAtomicTempFile, AtomicTempFile},
    names::sanitize_incoming_name,
};
use std::{
    collections::HashMap,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpSocket, TcpStream},
    sync::watch,
    time::timeout,
};

type Jobs = Arc<Mutex<HashMap<String, watch::Sender<Option<bool>>>>>;
const IDLE: Duration = Duration::from_secs(60);
fn allowed(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_link_local()
        || ip.is_loopback()
        || ip.octets()[0] == 100 && (64..=127).contains(&ip.octets()[1])
}

fn target(ip: Ipv4Addr, uri: &str) -> Result<(u16, String)> {
    if uri.len() > 8192
        || uri
            .bytes()
            .any(|b| b <= 32 || b == 127 || b == b'\\' || b == b'#')
    {
        return Err("invalid file URL".into());
    }
    let (authority, path) = uri.split_once("://").map_or_else(
        || Ok::<_, &str>((uri, false)),
        |(scheme, s)| {
            if scheme == "http" {
                Ok((s, true))
            } else {
                Err("HTTP only")
            }
        },
    )?;
    let (host, tail) = authority.split_once('/').unwrap_or((authority, ""));
    let (addr, port) = host.split_once(':').unwrap_or((host, "80"));
    if (path && addr.parse::<Ipv4Addr>()? != ip)
        || (!path && (!addr.is_empty() || !uri.starts_with(':')))
    {
        return Err("file URL must use the sender address".into());
    }
    let port = port.parse::<u16>()?;
    if port == 0 {
        return Err("invalid port".into());
    }
    Ok((port, format!("/{tail}")))
}
#[test]
fn peer_only() {
    let ip = Ipv4Addr::LOCALHOST;
    assert_eq!(
        target(ip, ":8181/a%20b").unwrap(),
        (8181, "/a%20b".to_owned())
    );
    assert!(target(ip, "http://127.0.0.1/test").is_ok());
    for uri in [
        "http://127.0.0.2/",
        "https://127.0.0.1/",
        "http://a@127.0.0.1/",
        ":90/a\r\nHost: x",
        ":0/x",
        "//1.1.1.1/",
    ] {
        assert!(target(ip, uri).is_err())
    }
}
struct Item {
    name: String,
    size: u64,
    md5: String,
    mime: String,
    port: u16,
    path: String,
}
fn files(ip: Ipv4Addr, params: &Value) -> Result<Vec<Item>> {
    let list = params["list"]
        .as_array()
        .filter(|v| v.len() <= 10000)
        .ok_or("invalid file count")?;
    let mut out = Vec::new();
    for v in list {
        if v["is_dir"] == true {
            continue;
        }
        let (port, path) = target(ip, v["uri"].as_str().ok_or("file URL missing")?)?;
        let name = sanitize_incoming_name(
            v["name"]
                .as_str()
                .filter(|n| !n.is_empty())
                .unwrap_or("xiaomi-file"),
        );
        out.push(Item {
            name,
            port,
            path,
            size: v["sze"].as_u64().unwrap_or_default(),
            md5: v["md5"].as_str().unwrap_or_default().into(),
            mime: v["type"].as_str().unwrap_or_default().into(),
        });
    }
    if out.is_empty() {
        return Err("empty file list".into());
    }
    Ok(out)
}
async fn header(reader: &mut BufReader<TcpStream>) -> Result<Option<u64>> {
    let mut left = 32768;
    let mut length = None;
    let mut first = true;
    while left > 0 {
        let mut line = String::new();
        let n = (&mut *reader).take(left).read_line(&mut line).await?;
        if !line.ends_with("\r\n") {
            return Err("invalid HTTP headers".into());
        }
        left -= n as u64;
        if first {
            if !line.starts_with("HTTP/") || line.split_whitespace().nth(1) != Some("200") {
                return Err("download refused".into());
            }
            first = false;
            continue;
        }
        if line == "\r\n" {
            return Ok(length);
        }
        let (k, v) = line.split_once(':').ok_or("bad HTTP header")?;
        if k.trim().eq_ignore_ascii_case("content-length") {
            let len = v.trim().parse::<u64>()?;
            if length.replace(len).is_some_and(|old| old != len) {
                return Err("conflicting lengths".into());
            }
        }
        if k.trim().eq_ignore_ascii_case("transfer-encoding") {
            return Err("unexpected transfer encoding".into());
        }
    }
    Err("headers too large".into())
}

async fn download(
    local: Ipv4Addr,
    ip: Ipv4Addr,
    file: &Item,
    folder: &Path,
    mut progress: impl FnMut(u64),
) -> Result<AtomicTempFile> {
    let wait = Duration::from_secs(15);
    let sock = TcpSocket::new_v4()?;
    if !local.is_unspecified() {
        sock.bind(std::net::SocketAddrV4::new(local, 0).into())?;
        let _ = windrop_transfer::netif::pin_unicast_if_v4(&sock, local);
    }
    let mut tcp = timeout(wait, sock.connect(std::net::SocketAddrV4::new(ip, file.port).into())).await??;
    let req = format!(
        "GET {} HTTP/1.0\r\nHost: {ip}:{}\r\nConnection: close\r\n\r\n",
        file.path, file.port
    );
    timeout(wait, tcp.write_all(req.as_bytes())).await??;
    let mut reader = BufReader::new(tcp);
    let length = timeout(wait, header(&mut reader)).await??;
    if file.size != 0 && length.is_some_and(|n| n != file.size) {
        return Err("length mismatch".into());
    }
    let limit = if file.size == 0 {
        length.ok_or("missing size")?
    } else {
        file.size
    };
    let mut stage = AsyncAtomicTempFile::new(folder, limit, false).await?;
    let mut hash = Md5::new();
    let mut buf = vec![0; windrop_transfer::tuning::size("xiaomi", "download")];
    progress(0);
    loop {
        let n = timeout(IDLE, reader.read(&mut buf)).await??;
        if n == 0 {
            break;
        }
        stage.write_all(&buf[..n]).await?;
        hash.update(&buf[..n]);
        progress(stage.bytes_written());
    }
    if stage.bytes_written() != limit {
        return Err("truncated file".into());
    }
    if !file.md5.is_empty() && !hex::encode(hash.finalize()).eq_ignore_ascii_case(&file.md5) {
        return Err("MD5 mismatch".into());
    }
    Ok(stage.finish().await?)
}
async fn batch(
    local: Ipv4Addr,
    ip: Ipv4Addr,
    items: &[Item],
    folder: &Path,
    id: &str,
    total: u64,
) -> Result<Vec<String>> {
    tokio::fs::create_dir_all(folder).await?;
    let mut done = 0;
    let mut staged = Vec::new();
    for f in items {
        let stage=download(local,ip,f,folder,|n|println!("{}",json!({"event":"incoming","id":id,"peer":ip,"address":ip,"done":done+n,"total":total}))).await?;
        done += stage.bytes_written();
        staged.push((stage, &f.name));
    }
    staged
        .into_iter()
        .map(|(stage, name)| {
            Ok(stage
                .commit(name)?
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned())
        })
        .collect()
}
async fn line<R: AsyncRead + Unpin>(reader: &mut BufReader<R>) -> Result<String> {
    let mut s = String::new();
    let len = reader.take(8 * 1024 * 1024).read_line(&mut s).await?;
    if len == 0 || !s.ends_with('\n') {
        return Err("peer disconnected or line too large".into());
    }
    Ok(s.trim().trim_matches('\0').to_owned())
}
struct Pending {
    jobs: Jobs,
    id: String,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.jobs.lock().unwrap().remove(&self.id);
        println!("{}", json!({"event":"busy","id":self.id,"on":false}));
    }
}
async fn handle(socket: TcpStream, ip: Ipv4Addr, folder: PathBuf, jobs: Jobs) -> Result<()> {
    let local = match socket.local_addr() {
        Ok(std::net::SocketAddr::V4(a)) => *a.ip(),
        _ => Ipv4Addr::UNSPECIFIED,
    };
    let (rx, mut tx) = socket.into_split();
    let mut rx = BufReader::new(rx);
    let hello: Value = serde_json::from_str(&timeout(IDLE, line(&mut rx)).await??)?;
    let iq = &hello["iq"];
    if iq["action"] != "send_pk" {
        return Err("send_pk expected".into());
    }
    let sender: String = iq["from"]
        .as_str()
        .unwrap_or("Xiaomi")
        .chars()
        .filter(|c| !c.is_control())
        .take(96)
        .collect();
    let (ack, key) = key::handshake(iq)?;
    tx.write_all(format!("{ack}\n").as_bytes()).await?;
    let mut packet = async |initial: bool| -> Result<Value> {
        loop {
            let raw = if initial {
                timeout(IDLE, line(&mut rx)).await??
            } else {
                line(&mut rx).await?
            };
            let v = key::decrypt(&key, &raw)?;
            if let Some(ping) = v.get("ping") {
                let pong = key::encrypt(&key, &json!({"pong":{"type":"pong","id":ping["id"]}}));
                tx.write_all(format!("{pong}\n").as_bytes()).await?;
            } else if v["iq"]["action"] == "send_files2" {
                return key::params(&v["iq"]);
            }
        }
    };
    let items = files(ip, &packet(true).await?)?;
    let total = items
        .iter()
        .try_fold(0u64, |s, f| s.checked_add(f.size))
        .ok_or("invalid total")?;
    let id = format!("xr:{}", uuid::Uuid::new_v4().simple());
    let (signal, mut decision) = watch::channel(None);
    jobs.lock().unwrap().insert(id.clone(), signal);
    let _pending = Pending {
        jobs,
        id: id.clone(),
    };
    let list: Vec<_> = items
        .iter()
        .take(1000)
        .map(|f| json!({"name":f.name,"type":f.mime,"size":f.size}))
        .collect();
    println!("{}", json!({"event":"busy","id":id,"on":true}));
    println!(
        "{}",
        json!({"event":"asked","id":id,"sender":sender,"model":"Xiaomi HyperOS","peer":ip,"address":ip,"files":list,"total":total,"waits":true})
    );
    let receive = async {
        timeout(Duration::from_secs(600), decision.changed()).await??;
        if *decision.borrow_and_update() != Some(true) {
            return Err("declined".into());
        }
        tokio::select! {
        biased;
        _=decision.wait_for(|v|*v==Some(false))=>Err("cancelled".into()),
        result=batch(local,ip,&items,&folder,&id,total)=>result
        }
    };
    let outcome = tokio::select! {
    result=receive=>result,
    _=packet(false)=>Err("control connection closed".into())
    };
    match outcome {
        Ok(names) => println!(
            "{}",
            json!({"event":"stored","id":id,"folder":folder,"names":names})
        ),
        Err(e) => println!("{}", json!({"event":"lost","id":id,"reason":e.to_string()})),
    }
    Ok(())
}
pub async fn run(ip: Ipv4Addr, folder: PathBuf) -> Result<()> {
    if !allowed(ip) {
        return Err("private IPv4 required".into());
    }
    let mut listener = None;
    for port in 38181..=38200 {
        if let Ok(l) = TcpListener::bind((ip, port)).await {
            listener = Some(l);
            break;
        }
    }
    let listener = listener.ok_or("no free Xiaomi Share port")?;
    println!(
        "{}",
        json!({"event":"pairing_ready","address":ip,"port":listener.local_addr()?.port()})
    );
    let jobs = Jobs::default();
    let mut tasks = tokio::task::JoinSet::new();
    let (input, mut commands) = tokio::sync::mpsc::channel(32);
    std::thread::spawn(move || {
        use std::io::BufRead;
        for line in std::io::stdin()
            .lock()
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Ok(command) = serde_json::from_str::<Value>(&line) {
                if input.blocking_send(command).is_err() {
                    break;
                }
            }
        }
    });
    loop {
        tokio::select! {
        Some(_)=tasks.join_next()=>{},
        conn=listener.accept(),if tasks.len()<32=>{
        let (socket,peer)=conn?;
        let std::net::IpAddr::V4(peer)=peer.ip() else {continue};
        if !allowed(peer){continue}
        let dir=folder.clone();let table=jobs.clone();
        tasks.spawn(async move{if let Err(e)=handle(socket,peer,dir,table).await{eprintln!("Xiaomi QR: {e}")}});
        }
        cmd=commands.recv()=>{
        let Some(v)=cmd else {break};
        let id=v["id"].as_str().unwrap_or_default();
        match v["do"].as_str().unwrap_or_default(){
            "buffers" => println!("{}", windrop_transfer::tuning::command("xiaomi", &v)),
        "quit"=>break,
        "cancel"|"answer"=>if let Some(job)=jobs.lock().unwrap().get(id){
        let accept=v["do"]=="answer"&&v["accept"]==true;
        job.send_if_modified(|state|{if state.is_none()||!accept{*state=Some(accept);true}else{false}});
        },
        "send"=>println!("{}",json!({"event":"send","id":id,"state":"failed","reason":"QR pairing is receive-only"})),
        _=>{}
        }
        }
        }
    }
    tasks.shutdown().await;
    Ok(())
}
