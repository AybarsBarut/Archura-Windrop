// SPDX-License-Identifier: GPL-2.0-only
//! CLI entrypoint for the native AirDrop engine (shared by standalone
//! `windrop-airdrop` and the unified `windrop-engine` multi-call binary).

use crate::engine::{public, Events, Incoming, Settings, SettingsData, PROTOCOL};
use crate::identity;
use crate::looking::{Looking, Sending};
use crate::netif;
use crate::receiver::{
    valid_dir, valid_model, valid_name, valid_percent, Receiving, DEFAULT_FLAGS, DEFAULT_INTERFACE,
    DEFAULT_MAX_RECEIVE_PERCENT, DEFAULT_MODEL, DEFAULT_PORT,
};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::BufRead;
use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

const LINK_POLL: Duration = Duration::from_secs(1);
const BIND_RETRY: Duration = Duration::from_secs(5);

struct Args {
    name: String,
    model: String,
    dest: PathBuf,
    ask: bool,
    max_receive_percent: u64,
    iface: String,
    port: u16,
    flags: u32,
    keys: PathBuf,
    loopback: bool,
    peers: HashMap<String, (Ipv6Addr, u16)>,
    trace: bool,
}

fn default_host_name() -> String {
    let raw = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "windrop".into());
    let head = raw.split('.').next().unwrap_or("windrop");
    valid_name(head).unwrap_or_else(|_| "windrop".into())
}

fn parse_int_auto(text: &str) -> Result<u32, String> {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).map_err(|e| e.to_string())
    } else if let Some(oct) = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")) {
        u32::from_str_radix(oct, 8).map_err(|e| e.to_string())
    } else if let Some(bin) = t.strip_prefix("0b").or_else(|| t.strip_prefix("0B")) {
        u32::from_str_radix(bin, 2).map_err(|e| e.to_string())
    } else {
        t.parse::<u32>().map_err(|e| e.to_string())
    }
}

fn parse_fixed_peer(text: &str) -> Result<(String, (Ipv6Addr, u16)), String> {
    let (addr_part, port_part) = text
        .rsplit_once(':')
        .ok_or_else(|| "\"[address]:port\"".to_string())?;
    let clean = addr_part.trim_start_matches('[').trim_end_matches(']');
    let addr: Ipv6Addr = clean
        .parse()
        .map_err(|_| "\"[address]:port\"".to_string())?;
    let port: u16 = port_part
        .parse()
        .map_err(|_| "\"[address]:port\"".to_string())?;
    Ok((format!("{text}.fixed"), (addr, port)))
}

enum ParseOutcome {
    Help,
    Parsed(Args),
}

fn parse_args(raw_args: &[String]) -> Result<ParseOutcome, String> {
    let mut name = default_host_name();
    let mut model = DEFAULT_MODEL.to_string();
    let mut outdir = "~/Downloads".to_string();
    let mut ask = true;
    let mut max_receive_percent = DEFAULT_MAX_RECEIVE_PERCENT;
    let mut iface = DEFAULT_INTERFACE.to_string();
    let mut port = DEFAULT_PORT;
    let mut flags = DEFAULT_FLAGS;
    let mut keys = identity::default_keys_dir();
    let mut loopback = false;
    let mut peers = HashMap::new();
    let mut trace = false;

    let mut it = raw_args.iter();
    while let Some(arg) = it.next() {
        let mut next_val = |flag: &str| -> Result<String, String> {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag}: missing value"))
        };
        match arg.as_str() {
            "--name" => name = valid_name(&next_val("--name")?)?,
            "--model" => model = valid_model(&next_val("--model")?)?,
            "--outdir" => outdir = next_val("--outdir")?,
            "--take-all" => ask = false,
            "--max-receive-percent" => {
                let v: u64 = next_val("--max-receive-percent")?
                    .parse()
                    .map_err(|_| "--max-receive-percent: invalid integer".to_string())?;
                max_receive_percent = valid_percent(v)?;
            }
            "--iface" => iface = next_val("--iface")?,
            "--port" => {
                port = next_val("--port")?
                    .parse()
                    .map_err(|_| "--port: invalid port".to_string())?;
            }
            "--flags" => flags = parse_int_auto(&next_val("--flags")?)?,
            "--keys" => keys = PathBuf::from(next_val("--keys")?),
            "--loopback" => loopback = true,
            "--peer" => {
                let (k, v) = parse_fixed_peer(&next_val("--peer")?)?;
                peers.insert(k, v);
            }
            "--trace" => trace = true,
            "-h" | "--help" => {
                println!(
                    "Usage: windrop-airdrop [--name NAME] [--model MODEL] [--outdir DIR] [--take-all] [--max-receive-percent N] [--iface IFACE] [--port PORT] [--flags FLAGS] [--keys DIR] [--loopback] [--peer [ADDR]:PORT] [--trace]"
                );
                return Ok(ParseOutcome::Help);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    let dest = valid_dir(&outdir).map_err(|e| format!("--outdir: {e}"))?;
    Ok(ParseOutcome::Parsed(Args {
        name,
        model,
        dest,
        ask,
        max_receive_percent,
        iface,
        port,
        flags,
        keys,
        loopback,
        peers,
        trace,
    }))
}

fn find_link(loopback: bool, alias: &str) -> Option<(u32, Ipv6Addr)> {
    if loopback {
        return Some((0, Ipv6Addr::LOCALHOST));
    }
    let idx = netif::interface_index(alias)?;
    let addr = netif::link_local_address(idx)?;
    Some((idx, addr))
}

// During a hot address rotation Windows can return no link-local address for
// a single poll. Do not send a goodbye or close an /Ask on that one sample.
// A real index/address change is still handled immediately.
type Link = (u32, Ipv6Addr);
fn observed_link(current: Option<Link>, found: Option<Link>, missing: &mut bool) -> Option<Link> {
    let first_miss = found.is_none() && !*missing;
    *missing = found.is_none();
    if first_miss {
        current
    } else {
        found
    }
}

#[test]
fn single_missing_poll_does_not_drop_a_live_receiver() {
    let a = Some((2, Ipv6Addr::LOCALHOST));
    let b = Some((3, Ipv6Addr::LOCALHOST));
    let mut missing = false;
    assert_eq!(observed_link(None, a, &mut missing), a);
    assert_eq!(observed_link(a, None, &mut missing), a);
    assert_eq!(observed_link(a, b, &mut missing), b);
    assert_eq!(observed_link(b, None, &mut missing), b);
    assert_eq!(observed_link(b, None, &mut missing), None);
    assert_eq!(observed_link(None, b, &mut missing), b);
}

fn apply_set(cmd: &Map<String, Value>, settings: &Settings, events: &Events) {
    let mut refused = Map::new();
    let pub_val = {
        let mut s = settings.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = cmd.get("name") {
            let raw = v
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string());
            match valid_name(raw.trim()) {
                Ok(n) => s.name = n,
                Err(e) => {
                    refused.insert("name".into(), Value::String(e));
                }
            }
        }
        if let Some(v) = cmd.get("folder") {
            let raw = v
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| v.to_string());
            match valid_dir(&raw) {
                Ok(d) => s.dest = d,
                Err(e) => {
                    refused.insert("folder".into(), Value::String(e));
                }
            }
        }
        if let Some(v) = cmd.get("ask") {
            if let Some(b) = v.as_bool() {
                s.ask = b;
            }
        }
        if let Some(v) = cmd.get("preserveTimestamps") {
            if let Some(b) = v.as_bool() {
                s.preserve_timestamps = b;
            }
        }
        public(&s)
    };
    let mut fields = Map::new();
    fields.insert("refused".into(), Value::Object(refused));
    if let Value::Object(m) = pub_val {
        fields.extend(m);
    }
    events.say("settings", Value::Object(fields));
}

pub fn run_from_args(raw_args: Vec<String>) -> ExitCode {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("windrop-airdrop: failed to start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = rt.block_on(run_async(raw_args));
    log::logger().flush();
    code
}

async fn run_async(raw_args: Vec<String>) -> ExitCode {
    if raw_args.first().map(String::as_str) == Some("--selftest") {
        return match selftest().await {
            Ok(()) => {
                println!("windrop-airdrop selftest ok");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("windrop-airdrop selftest failed: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let args = match parse_args(&raw_args) {
        Ok(ParseOutcome::Help) => return ExitCode::SUCCESS,
        Ok(ParseOutcome::Parsed(a)) => a,
        Err(e) => {
            eprintln!("windrop-airdrop: {e}");
            return ExitCode::from(2);
        }
    };
    if std::env::current_exe().is_ok_and(|exe| exe.with_file_name("lan-share-only").is_file()) {
        eprintln!("AirDrop unavailable on this adapter");
        return ExitCode::FAILURE;
    }
    crate::common::logger::init(args.trace);
    identity::log_apple();
    let events = Events::stdout();

    let server_tls = match identity::server_config(&args.keys) {
        Ok(cfg) => cfg,
        Err(e) => {
            events.say(
                "fatal",
                json!({"reason": "no_certificate", "detail": e.to_string()}),
            );
            return ExitCode::from(2);
        }
    };
    let client_tls = match identity::client_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            events.say(
                "fatal",
                json!({"reason": "no_certificate", "detail": e.to_string()}),
            );
            return ExitCode::from(2);
        }
    };

    let preserve_timestamps = std::env::var("WINDROP_PRESERVE_TIMESTAMPS").as_deref() != Ok("0");
    let media_mode = crate::receiver::MediaMode::parse(
        std::env::var("WINDROP_MEDIA_MODE").as_deref().unwrap_or(""),
    );

    let settings = Arc::new(Mutex::new(SettingsData {
        name: args.name,
        model: args.model,
        dest: args.dest,
        ask: args.ask,
        port: args.port,
        flags: args.flags,
        max_receive_percent: args.max_receive_percent,
        interface_index: 0,
        preserve_timestamps,
        media_mode,
    }));

    let incoming = Incoming::new(events.clone(), settings.clone());
    let receiving = Arc::new(tokio::sync::Mutex::new(Receiving::new(
        events.clone(),
        settings.clone(),
        incoming.clone(),
        server_tls,
        args.loopback,
    )));
    let fixed = args.loopback.then_some(args.peers);
    let looking = Arc::new(tokio::sync::Mutex::new(Looking::new(
        events.clone(),
        client_tls.clone(),
        incoming.clone(),
        fixed,
    )));
    let sending = Sending::new(
        events.clone(),
        settings.clone(),
        looking.clone(),
        client_tls,
    );

    let ready_fields = {
        let s = settings.lock().unwrap_or_else(|e| e.into_inner());
        let mut m = Map::new();
        m.insert("protocol".into(), json!(PROTOCOL));
        if let Value::Object(p) = public(&s) {
            m.extend(p);
        }
        Value::Object(m)
    };
    events.say("ready", ready_fields);

    let scope_cell = Arc::new(Mutex::new(Option::<u32>::None));
    let (stop_tx, mut stop_rx) = watch::channel(false);

    let link_task = {
        let events = events.clone();
        let receiving = receiving.clone();
        let looking = looking.clone();
        let scope_cell = scope_cell.clone();
        let iface = args.iface.clone();
        let loopback = args.loopback;
        tokio::spawn(async move {
            let subscription = (!loopback).then(netif::subscribe).flatten();
            let mut last_tick = std::time::SystemTime::now();
            let mut current: Option<(u32, Ipv6Addr)> = None;
            let mut next_bind = Instant::now();
            let mut missing = false;
            loop {
                if *stop_rx.borrow() {
                    break;
                }
                let resumed = last_tick.elapsed().map_or(true, |d| d > Duration::from_secs(15));
                last_tick = std::time::SystemTime::now();
                let found = observed_link(current, find_link(loopback, &iface), &mut missing);
                if resumed && found == current && found.is_some() {
                    looking.lock().await.resumed();
                    next_bind = Instant::now();
                }
                if let (Some((idx, addr)), Some((cur_idx, _))) = (found, current) {
                    if idx == cur_idx && found != current {
                        looking.lock().await.local_address_changed(addr);
                        let kept = receiving.lock().await.update_address(idx, addr);
                        if kept || !receiving.lock().await.active() {
                            current = found;
                            if !kept {
                                next_bind = Instant::now();
                            }
                        }
                    }
                }
                if found != current {
                    receiving.lock().await.stop(None).await;
                    let new_scope = found.map(|(idx, _)| idx);
                    *scope_cell.lock().unwrap_or_else(|e| e.into_inner()) = new_scope;
                    looking.lock().await.link(new_scope).await;
                    current = found;
                    next_bind = Instant::now();
                    events.say("link", json!({"up": found.is_some()}));
                }
                if let Some((idx, addr)) = found {
                    let is_active = receiving.lock().await.active();
                    if !is_active && Instant::now() >= next_bind {
                        next_bind = Instant::now() + BIND_RETRY;
                        receiving.lock().await.start(idx, addr);
                    }
                }
                let poll = if subscription.is_some() && current.is_some() && !missing {
                    Duration::from_secs(3)
                } else { LINK_POLL };
                tokio::select! {
                    _ = tokio::time::sleep(poll) => {}
                    _ = netif::changed(), if subscription.is_some() => {
                        tokio::time::sleep(Duration::from_millis(75)).await;
                    }
                    _ = stop_rx.changed() => break,
                }
            }
        })
    };

    let (line_tx, mut line_rx) = mpsc::channel::<String>(64);
    std::thread::Builder::new()
        .name("stdin".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                match line {
                    Ok(l) => {
                        if line_tx.blocking_send(l).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        })
        .expect("spawn stdin reader");

    while let Some(line) = line_rx.recv().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd: Map<String, Value> = match serde_json::from_str::<Value>(trimmed) {
            Ok(Value::Object(m)) => m,
            _ => {
                events.say(
                    "error",
                    json!({"reason": "a command is one JSON object a line"}),
                );
                continue;
            }
        };
        let action = cmd.get("do").and_then(|v| v.as_str()).unwrap_or("");
        match action {
            "quit" => break,
            "buffers" => events.say(
                "buffer-status",
                windrop_transfer::tuning::command("airdrop", &Value::Object(cmd)),
            ),
            "look" => {
                let on = cmd.get("on").and_then(|v| v.as_bool()).unwrap_or(false);
                looking.lock().await.look(on).await;
            }
            "send" => {
                let id = cmd
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let peer = cmd
                    .get("peer")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let files: Vec<String> = cmd
                    .get("files")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let urls: Vec<String> = cmd
                    .get("urls")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let icon = crate::sender::file_icon(cmd.get("icon").and_then(|v| v.as_str()));
                let scope = *scope_cell.lock().unwrap_or_else(|e| e.into_inner());
                sending
                    .start(
                        id,
                        peer,
                        files,
                        scope,
                        (!urls.is_empty()).then_some(urls),
                        icon,
                    )
                    .await;
            }
            "cancel" => {
                let id = cmd.get("id").and_then(|v| v.as_str()).unwrap_or("");
                sending.cancel(id);
                incoming.cancel(id);
            }
            "answer" => {
                let id = cmd.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let accept = cmd.get("accept").and_then(|v| v.as_bool()).unwrap_or(false);
                incoming.answer(id, accept);
            }
            "set" => apply_set(&cmd, &settings, &events),
            "service_state" => {
                let keep = cmd
                    .get("keepBleBeaconDuringTransfer")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                looking.lock().await.set_keep_beacon_during_transfer(keep);
            }
            _ => {
                events.say(
                    "error",
                    json!({"reason": format!("unknown command {action:?}")}),
                );
            }
        }
        if events.closed.load(Ordering::Relaxed) {
            break;
        }
    }

    let _ = stop_tx.send(true);
    let mut link_task = link_task;
    if tokio::time::timeout(Duration::from_secs(2), &mut link_task).await.is_err() {
        link_task.abort();
        let _ = link_task.await;
    }
    looking.lock().await.look(false).await;
    receiving.lock().await.stop(None).await;
    events.drain().await;
    ExitCode::SUCCESS
}

/// Offline checks for the installer build: the self-signed identity is made
/// (Windows CNG on Windows), stored, reused, and serves a TLS handshake to the
/// sender's own client configuration. No network beyond loopback, no radio.
async fn selftest() -> Result<(), String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let dir =
        std::env::temp_dir().join(format!("windrop-airdrop-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let result = async {
        let (made, _) = identity::self_signed(&dir).map_err(|e| format!("make identity: {e}"))?;
        let (again, _) = identity::self_signed(&dir).map_err(|e| format!("reuse identity: {e}"))?;
        if made != again {
            return Err("the stored identity was not reused".to_string());
        }
        let server = identity::server_config(&dir).map_err(|e| format!("server config: {e}"))?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("bind: {e}"))?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let accept = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.map_err(|e| e.to_string())?;
            let mut tls = tokio_rustls::TlsAcceptor::from(server)
                .accept(tcp)
                .await
                .map_err(|e| e.to_string())?;
            let mut buf = [0u8; 4];
            tls.read_exact(&mut buf).await.map_err(|e| e.to_string())?;
            tls.write_all(&buf).await.map_err(|e| e.to_string())?;
            tls.shutdown().await.map_err(|e| e.to_string())
        });
        let tcp = tokio::net::TcpStream::connect(addr)
            .await
            .map_err(|e| format!("connect: {e}"))?;
        let name =
            rustls::pki_types::ServerName::try_from("selftest.local").map_err(|e| e.to_string())?;
        let client = identity::client_config().map_err(|e| format!("client config: {e}"))?;
        let mut tls = tokio_rustls::TlsConnector::from(client)
            .connect(name, tcp)
            .await
            .map_err(|e| format!("handshake: {e}"))?;
        tls.write_all(b"neko").await.map_err(|e| e.to_string())?;
        let mut back = [0u8; 4];
        tls.read_exact(&mut back).await.map_err(|e| e.to_string())?;
        if &back != b"neko" {
            return Err("TLS echo mismatch".to_string());
        }
        tokio::time::timeout(Duration::from_secs(10), accept)
            .await
            .map_err(|_| "TLS server timed out".to_string())?
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("server side: {e}"))?;
        Ok(())
    }
    .await;
    let _ = std::fs::remove_dir_all(&dir);
    result
}
