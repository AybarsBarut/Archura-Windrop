// SPDX-License-Identifier: GPL-2.0-only
//! Two engines in one process: files over the LAN, then a link and files over a
//! stand-in for the client's Bluetooth relay, where the transfer has to move to
//! the LAN halfway.
use crate::{
    engine::{Config, Engine},
    lan::Lan,
    mdns::{Device, PHONE},
    session::bad,
    transfer::Payload,
};
use serde_json::{json, Value};
use std::{io, net::Ipv4Addr, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const PHONE_MAC: &str = "AA:BB:CC:DD:EE:01";

pub struct Side {
    pub engine: Arc<Engine>,
    pub events: mpsc::UnboundedReceiver<Value>,
    pub lan_port: u16,
    pub bluetooth_port: u16,
}

impl Side {
    pub async fn new(id: &str, name: &str, folder: &Path) -> io::Result<Self> {
        let config = Config {
            name: name.into(),
            folder: folder.into(),
            endpoint_id: id.into(),
        };
        let (engine, events) = Engine::new(config, Lan::loopback());
        let lan = TcpListener::bind("127.0.0.1:0").await?;
        let bluetooth = TcpListener::bind("127.0.0.1:0").await?;
        let lan_port = lan.local_addr()?.port();
        let bluetooth_port = bluetooth.local_addr()?.port();
        let here = std::net::SocketAddrV4::new(Ipv4Addr::LOCALHOST, lan_port);
        engine.lan().set_bound(vec![here]);
        tokio::spawn(engine.clone().serve_lan(lan));
        tokio::spawn(engine.clone().serve_bluetooth(bluetooth));
        Ok(Self {
            engine,
            events,
            lan_port,
            bluetooth_port,
        })
    }

    pub async fn expect(&mut self, what: impl Fn(&Value) -> bool) -> io::Result<Value> {
        let wait = async {
            while let Some(event) = self.events.recv().await {
                if what(&event) {
                    return Ok(event);
                }
                if event["state"] == "failed" || event["event"] == "lost" {
                    return Err(bad(format!("unexpected {event}")));
                }
            }
            Err(bad("the engine stopped"))
        };
        timeout(Duration::from_secs(20), wait)
            .await
            .map_err(|_| bad("timed out waiting for an event"))?
    }
}

/// Plays `QuickShareBluetooth.cs` on both PCs at once.
async fn relay(to: u16) -> io::Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut from = BufReader::new(tcp);
                let mut line = String::new();
                from.read_line(&mut line).await?;
                if line != format!("CONNECT {PHONE_MAC} {TOKEN}\n") {
                    return from.write_all(b"ERR unauthorized\n").await;
                }
                let mut into = TcpStream::connect(("127.0.0.1", to)).await?;
                let header = json!({"bt_mac":"AA:BB:CC:DD:EE:02","token":TOKEN});
                into.write_all(format!("{header}\n").as_bytes()).await?;
                from.write_all(b"OK\n").await?;
                tokio::io::copy_bidirectional(&mut from, &mut into).await?;
                io::Result::Ok(())
            });
        }
    });
    Ok(port)
}

async fn deliver(a: &mut Side, b: &mut Side, payload: Payload) -> io::Result<Vec<String>> {
    a.engine.send("job", "qs:42303032", payload);
    let asked = b.expect(|e| e["event"] == "asked").await?;
    let pin = a.expect(|e| e["event"] == "pin").await?;
    if asked["pin"] != pin["pin"] || asked["sender"] != "Desk" {
        return Err(bad(format!("{asked} does not match {pin}")));
    }
    b.engine
        .answer(asked["id"].as_str().unwrap_or_default(), true);
    let stored = b.expect(|e| e["event"] == "stored").await?;
    a.expect(|e| e["state"] == "sent").await?;
    a.expect(|e| e["event"] == "busy" && e["on"] == false)
        .await?;
    b.expect(|e| e["event"] == "busy" && e["on"] == false)
        .await?;
    let names = stored["names"].as_array().into_iter().flatten();
    Ok(names
        .filter_map(|n| n.as_str().map(str::to_owned))
        .collect())
}

pub async fn run() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let (from, to) = (dir.path().join("from"), dir.path().join("to"));
    std::fs::create_dir_all(&from)?;
    std::fs::create_dir_all(&to)?;
    let data: Vec<u8> = (0..3_000_001u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(from.join("照片.bin"), &data)?;
    std::fs::write(from.join("empty.txt"), [])?;
    let files = Payload::Files(vec![from.join("照片.bin"), from.join("empty.txt")]);
    let check = |names: &[String]| -> io::Result<()> {
        let same = names.len() == 2
            && std::fs::read(to.join(&names[0]))? == data
            && std::fs::read(to.join(&names[1]))?.is_empty();
        same.then_some(())
            .ok_or_else(|| bad("the stored files differ"))
    };

    let mut a = Side::new("A001", "Desk", &from).await?;
    let mut b = Side::new("B002", "Phone", &to).await?;
    let on_lan = Device {
        endpoint_id: *b"B002",
        name: "Phone".into(),
        kind: PHONE,
        address: Ipv4Addr::LOCALHOST,
        port: b.lan_port,
    };
    a.engine.found_lan(on_lan);
    check(&deliver(&mut a, &mut b, files.clone()).await?)?;

    // A fresh sender that only knows the Bluetooth address.
    let mut a = Side::new("A001", "Desk", &from).await?;
    a.engine.set_proxy(relay(b.bluetooth_port).await?, TOKEN);
    b.engine.set_proxy(1, TOKEN);
    a.engine
        .found_bluetooth("42303032", "Phone", PHONE, PHONE_MAC);
    let link = "https://example.com/?q=1".to_owned();
    let names = deliver(&mut a, &mut b, Payload::Urls(vec![link.clone()])).await?;
    if names != ["Quick Share link.txt"] || std::fs::read_to_string(to.join(&names[0]))? != link {
        return Err(bad("the stored link differs"));
    }
    check(&deliver(&mut a, &mut b, files).await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread")]
    async fn files_and_links_arrive_over_both_media() {
        run().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn declining_and_cancelling_reach_the_other_side() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.bin");
        std::fs::write(&file, vec![1; 100]).unwrap();
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let mut a = Side::new("A001", "Desk", dir.path()).await.unwrap();
        let mut b = Side::new("B002", "Phone", &out).await.unwrap();
        a.engine.found_lan(Device {
            endpoint_id: *b"B002",
            name: "Phone".into(),
            kind: PHONE,
            address: Ipv4Addr::LOCALHOST,
            port: b.lan_port,
        });
        let idle = |e: &Value| e["event"] == "busy" && e["on"] == false;

        a.engine
            .send("one", "qs:42303032", Payload::Files(vec![file.clone()]));
        let asked = b.expect(|e| e["event"] == "asked").await.unwrap();
        b.engine.answer(asked["id"].as_str().unwrap(), false);
        a.expect(|e| e["state"] == "declined").await.unwrap();
        let lost = b.expect(|e| e["event"] == "lost").await.unwrap();
        assert_eq!(lost["reason"], "cancelled");
        a.expect(idle).await.unwrap();
        b.expect(idle).await.unwrap();

        a.engine
            .send("two", "qs:42303032", Payload::Files(vec![file]));
        b.expect(|e| e["event"] == "asked").await.unwrap();
        a.engine.cancel("two");
        a.expect(|e| e["state"] == "cancelled").await.unwrap();
        b.expect(|e| e["event"] == "lost").await.unwrap();
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0);
    }
}
