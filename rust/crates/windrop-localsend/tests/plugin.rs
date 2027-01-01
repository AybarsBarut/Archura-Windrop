// SPDX-License-Identifier: GPL-2.0-only
//! Launch two actual NPP-User processes. Discovery input is unicast to
//! loopback, so the test does not depend on a router forwarding multicast.
use serde_json::{json, Value};
use std::{fs, io, path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{TcpListener, TcpStream, UdpSocket},
    process::{Child, ChildStdout, Command},
    time::{sleep, timeout},
};

struct Plugin {
    child: Child,
    events: Lines<BufReader<ChildStdout>>,
    port: u16,
}
impl Plugin {
    async fn start(dir: &Path, name: &str, avoid: Option<u16>) -> Self {
        // Windows can exclude different port ranges for UDP and TCP. Hold the
        // UDP socket while probing TCP, then release both before spawning.
        let port = loop {
            if let Ok(udp) = UdpSocket::bind("0.0.0.0:0").await {
                let addr = udp.local_addr().unwrap();
                if Some(addr.port()) != avoid && TcpListener::bind(addr).await.is_ok() {
                    break addr.port();
                }
            }
            sleep(Duration::from_millis(10)).await;
        };
        let mut child = Command::new(env!("CARGO_BIN_EXE_windrop-localsend"))
            .args(["--name", name, "--port", &port.to_string(), "--data"])
            .arg(dir.join(name))
            .arg("--outdir")
            .arg(dir.join("default"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let events = BufReader::new(child.stdout.take().unwrap()).lines();
        Self {
            child,
            events,
            port,
        }
    }
    async fn info(&self) -> Value {
        let tcp = loop {
            match TcpStream::connect(("127.0.0.1", self.port)).await {
                Ok(tcp) => break tcp,
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                    sleep(Duration::from_millis(20)).await
                }
                Err(e) => panic!("{e}"),
            }
        };
        let mut w = BufReader::new(tcp);
        w.write_all(b"GET /api/localsend/v2/info HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
        let mut line = String::new();
        while line != "\r\n" {
            line.clear();
            assert_ne!(w.read_line(&mut line).await.unwrap(), 0);
        }
        line.clear();
        w.read_line(&mut line).await.unwrap();
        let mut v: Value = serde_json::from_str(&line).unwrap();
        v["port"] = json!(self.port);
        v["protocol"] = json!("https");
        v["announcement"] = json!(true);
        v
    }
    async fn command(&mut self, v: Value) {
        let data = format!("{v}\n");
        self.child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(data.as_bytes())
            .await
            .unwrap()
    }
    async fn event(&mut self, want: &str) -> Value {
        loop {
            let line = self.events.next_line().await.unwrap().expect("early exit");
            let e: Value = serde_json::from_str(&line).unwrap();
            assert_ne!(e["state"], "failed", "{e}");
            if e["event"] == want || e["state"] == want {
                return e;
            }
        }
    }
    async fn quit(mut self) {
        self.command(json!({"do":"quit"})).await;
        // Child::wait normally closes stdin. Keep it open to test quit without EOF.
        let _stdin = self.child.stdin.take().unwrap();
        assert!(self.child.wait().await.unwrap().success());
    }
}
#[tokio::test]
async fn plugin_round_trip() {
    timeout(Duration::from_secs(15), round_trip())
        .await
        .unwrap()
}
async fn round_trip() {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp");
    fs::create_dir_all(&base).unwrap();
    let root = tempfile::tempdir_in(&base).unwrap();
    let folder = root.path().join("configured");
    let mut a = Plugin::start(root.path(), "Alice", None).await;
    let mut b = Plugin::start(root.path(), "Bob", Some(a.port)).await;
    a.info().await;
    let info = b.info().await;
    a.command(json!({"do":"look","on":true})).await;
    b.command(json!({"do":"config","values":{"saveFolder":folder}}))
        .await;
    let udp = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    udp.send_to(info.to_string().as_bytes(), ("127.0.0.1", a.port))
        .await
        .unwrap();
    let peer = a.event("peer").await;
    assert_eq!(peer["name"], "Bob");
    assert_eq!(b.event("peer").await["name"], "Alice");
    let url = "https://example.invalid/link";
    a.command(json!({"do":"send_urls","id":"s1","peer":peer["id"],"urls":[url]}))
        .await;
    let ask = b.event("asked").await;
    assert_eq!(ask["sender"], "Alice");
    b.command(json!({"do":"answer","id":ask["id"],"accept":true}))
        .await;
    assert_eq!(a.event("sent").await["allFilesSent"], true);
    let stored = b.event("stored").await;
    assert_eq!(
        fs::read_to_string(folder.join(stored["names"][0].as_str().unwrap())).unwrap(),
        url
    );
    a.quit().await;
    b.quit().await;
}
