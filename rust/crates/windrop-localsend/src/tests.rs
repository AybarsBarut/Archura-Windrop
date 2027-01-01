// SPDX-License-Identifier: GPL-2.0-only
use crate::{
    http::{Body, Endpoint, Wire},
    selftest::temp,
    tls::Identity,
    *,
};
use rustls::pki_types::{pem::PemObject, CertificateDer};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::{IpAddr, Ipv4Addr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::mpsc::UnboundedReceiver,
    time::timeout,
};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const URL: &str = "https://example.invalid/link";
fn fixture() -> (Arc<Engine>, UnboundedReceiver<Value>) {
    Engine::new(
        Config::new("Test".into(), "unused".into()),
        Identity::load(None).unwrap(),
        0,
    )
}
async fn listener() -> TcpListener {
    TcpListener::bind((LOCAL, 0)).await.unwrap()
}
async fn terminal(rx: &mut UnboundedReceiver<Value>) -> Value {
    loop {
        let e = rx.recv().await.unwrap();
        if matches!(e["state"].as_str(), Some("failed" | "sent" | "declined")) {
            return e;
        }
    }
}
#[test]
#[cfg(unix)]
fn identity_repairs_permissions_on_reload() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp().unwrap();
    let path = dir.path().join("localsend-identity.pem");
    let mode = || fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    Identity::load(Some(dir.path())).unwrap();
    assert_eq!(mode(), 0o600);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    Identity::load(Some(dir.path())).unwrap();
    assert_eq!(mode(), 0o600);
}

#[test]
fn identity_persistence_and_pin() {
    let d = temp().unwrap();
    let first = Identity::load(Some(d.path())).unwrap();
    let second = Identity::load(Some(d.path())).unwrap();
    assert_eq!(first.fingerprint, second.fingerprint);
    let pem = fs::read(d.path().join("localsend-identity.pem")).unwrap();
    let cert = CertificateDer::from_pem_slice(&pem).unwrap();
    assert!(tls::matches_peer_certificate(
        &first.fingerprint.to_lowercase(),
        Some(&cert)
    ));
    assert!(!tls::matches_peer_certificate("wrong", Some(&cert)));
    assert!(!tls::matches_peer_certificate(&first.fingerprint, None));
}
#[test]
fn legacy_discovery_and_downgrade() {
    assert!(discovery::announces(&json!({"announcement":true})));
    assert!(discovery::announces(&json!({"announce":true})));
    assert!(!discovery::announces(
        &json!({"announce":false,"announcement":"true"})
    ));
    let (e, _) = fixture();
    e.remember(&json!({"fingerprint":"TEST","port":8000}), LOCAL)
        .unwrap();
    assert!(e
        .remember(
            &json!({"fingerprint":"test","protocol":"http","port":1234}),
            LOCAL
        )
        .is_none());
    assert_eq!(e.peers.lock().unwrap_or_else(|e| e.into_inner())["test"].endpoint.addr.port(), 8000);
    assert_eq!(
        http::get_receiver_base_url("[fe80::1%5]:53317".parse().unwrap(), true),
        "https://[fe80::1%5]:53317"
    );
}
#[tokio::test]
async fn send_only_still_expires_peers_without_a_tcp_listener() {
    let (engine, mut events) = fixture();
    engine.remember(&json!({"fingerprint":"Other"}), LOCAL).unwrap();
    assert_eq!(events.try_recv().unwrap()["event"], "peer");
    let server = tokio::spawn(engine.clone().run_with_clock(None, || {
        std::time::Instant::now() + Duration::from_secs(76)
    }));
    let gone = timeout(Duration::from_secs(3), events.recv()).await.unwrap().unwrap();
    assert_eq!(gone, json!({"event":"peer_gone","id":"ls:Other"}));
    engine.shutdown();
    server.await.unwrap();
}

#[tokio::test]
async fn duplicate_send_does_not_change_discovery() {
    let (engine, mut events) = fixture();
    engine.sends.lock().unwrap().insert("test".into(), engine.stop.child());
    engine.send_urls("test", "ls:missing", &[URL.into()]).await.unwrap();
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn missing_selector_repairs_roster_before_rediscovery() {
    for selector in ["ls:Other", "pinned:ls:Other"] {
        let (engine, mut events) = fixture();
        let send = engine.send_urls("test", selector, &[URL.into()]);
        engine.remember(&json!({"fingerprint":"Other"}), LOCAL).unwrap();
        send.await.unwrap();
        let mut discoveries = Vec::new();
        let mut failed = false;
        while let Ok(event) = events.try_recv() {
            if event["event"] == "send" {
                failed = event["state"] == "failed" && event["reason"] == "peer_gone";
            } else {
                assert_eq!(event["id"], "ls:Other");
                discoveries.push(event["event"].clone());
            }
        }
        assert!(failed);
        assert_eq!(discoveries, ["peer_gone", "peer"]);
    }
}

#[tokio::test]
async fn linked_pinned_selector_rejects_plain_http_before_connecting() {
    let (sender,mut events)=fixture();
    let fp="a".repeat(64);
    sender.remember(&json!({"fingerprint":fp,"protocol":"http"}),LOCAL).unwrap();
    sender.send_urls("test",&format!("pinned:ls:{fp}"),&[URL.into()]).await.unwrap();
    assert_eq!(events.try_recv().unwrap()["event"], "peer");
    let failed = events.try_recv().unwrap();
    assert_eq!(failed["event"], "send");
    assert_eq!(failed["reason"], "peer_gone");
    assert!(events.try_recv().is_err());
}
#[tokio::test]
async fn wrong_pin_never_falls_back() {
    timeout(Duration::from_secs(6),async{
 for fallback in [false,true]{
 let server=listener().await;
 let (sender,mut events)=fixture();
 sender.remember(&json!({"fingerprint":"bad","port":server.local_addr().unwrap().port(),"protocol":if fallback{"http"}else{"https"}}),LOCAL);
 let task=sender.send_urls("test","ls:bad",&[URL.into()]);
 if fallback{assert_eq!(server.accept().await.unwrap().0.read_u8().await.unwrap(),b'P')}
 let id=Identity::load(None).unwrap();
 let tcp=server.accept().await.unwrap().0;
 assert!(id.server.accept(tcp).await.is_err());
 task.await.unwrap();
 assert_eq!(terminal(&mut events).await["reason"],Error::PeerCertificateMismatch.to_string());
 assert!(timeout(Duration::from_millis(50),server.accept()).await.is_err());
 }
 }).await.unwrap()
}

async fn read_request(server: &TcpListener) -> (Wire, String, Vec<u8>) {
    let mut w: Wire = BufReader::new(Box::new(server.accept().await.unwrap().0));
    let (head, mut body) = Body::head(&mut w).await.unwrap();
    let bytes = body.collect(&mut w, 1 << 20).await.unwrap();
    (w, head.split_whitespace().nth(1).unwrap().into(), bytes)
}
#[derive(PartialEq, Copy, Clone, Debug)]
enum Case {
    Partial,
    Direct,
    Declined,
    BeforeSession,
    Cancel,
    FileCancel,
    Timeout,
    Reject,
    MissingFile,
    Uploaded,
}
#[tokio::test]
async fn sender_transactions() {
    use Case::*;
    for case in [
        Partial,
        Direct,
        Declined,
        BeforeSession,
        Cancel,
        FileCancel,
        Timeout,
        Reject,
        MissingFile,
        Uploaded,
    ] {
        timeout(Duration::from_secs(7), transaction(case))
            .await
            .expect("transaction stalled");
    }
}
async fn transaction(case: Case) {
    use Case::*;
    let root = temp().unwrap();
    let server = listener().await;
    let (sender, mut events) = fixture();
    let port = server.local_addr().unwrap().port();
    let fallback = case == Cancel;
    sender.remember(
        &json!({"port":port,"fingerprint":"remote","protocol":if fallback{"https"}else{"http"}}),
        LOCAL,
    );
    let path = root.path().join("two.txt");
    let task = if matches!(case, Partial | MissingFile | FileCancel) {
        let skipped = root.path().join("skip.txt");
        fs::write(&skipped, "skip this").unwrap();
        fs::write(&path, "accepted file").unwrap();
        sender.send_files(
            "send",
            "ls:remote",
            &[skipped.display().to_string(), path.display().to_string()],
        )
    } else {
        sender.send_urls("send", "remote", &[URL.into()])
    };
    if fallback {
        assert_eq!(
            server.accept().await.unwrap().0.read_u8().await.unwrap(),
            0x16
        )
    }
    let (mut prepare, target, data) = read_request(&server).await;
    assert_eq!(target, "/api/localsend/v2/prepare-upload");
    let v: Value = serde_json::from_slice(&data).unwrap();
    let (id, item) = v["files"].as_object().unwrap().iter().next_back().unwrap();
    if !matches!(case, Partial | MissingFile | FileCancel) {
        assert_eq!(item["preview"], URL)
    }
    match case {
        Direct | Declined => http::reply(
            &mut prepare,
            if case == Direct { 204 } else { 403 },
            Value::Null,
        )
        .await
        .unwrap(),
        BeforeSession => sender.cancel("send"),
        _ => {
            if case == MissingFile {
                fs::remove_file(path).unwrap()
            }
            http::reply(
                &mut prepare,
                200,
                json!({"sessionId":"session+id&1","files":{(id):"tok en"}}),
            )
            .await
            .unwrap();
            let mut upload = None;
            if case != MissingFile {
                let (mut w, target, bytes) = read_request(&server).await;
                assert_eq!(target,format!("/api/localsend/v2/upload?sessionId=session%2Bid%261&fileId={id}&token=tok%20en"));
                assert_eq!(
                    bytes,
                    if matches!(case, Partial | FileCancel) {
                        "accepted file"
                    } else {
                        URL
                    }
                    .as_bytes()
                );
                match case {
                    Partial | Uploaded => http::reply(&mut w, 200, Value::Null).await.unwrap(),
                    Reject => http::reply(&mut w, 422, Value::Null).await.unwrap(),
                    _ => {
                        upload = Some(w);
                        sender.remember(&json!({"fingerprint":"remote","port":1}), LOCAL);
                        sender.cancel("send")
                    }
                }
            }
            if !matches!(case, Partial | Uploaded) {
                let (mut w, target, _) = read_request(&server).await;
                assert_eq!(
                    target,
                    "/api/localsend/v2/cancel?sessionId=session%2Bid%261"
                );
                assert!(!task.is_finished());
                if case == Timeout {
                    let start = std::time::Instant::now();
                    while !task.is_finished() {
                        tokio::time::sleep(Duration::from_millis(10)).await
                    }
                    assert!(start.elapsed() >= Duration::from_secs(2))
                } else {
                    http::reply(&mut w, 500, Value::Null).await.unwrap()
                }
            }
            drop(upload);
        }
    }
    task.await.unwrap();
    let result = terminal(&mut events).await;
    match case {
        Partial => {
            assert_eq!(result["sentItems"], json!([1]));
            assert_eq!(result["allFilesSent"], false);
            assert_eq!(result["done"], 13);
            assert_eq!(result["total"], 13)
        }
        Direct | Uploaded => assert_eq!(result["state"], "sent"),
        Declined => assert_eq!(result["state"], "declined"),
        Reject => assert_eq!(result["reason"], "upload link: HTTP 422"),
        MissingFile => assert_eq!(result["state"], "failed"),
        _ => assert_eq!(result["reason"], "cancelled"),
    }
}

#[tokio::test]
async fn chunked_hash_retry_and_lock() {
    timeout(Duration::from_secs(8), chunked_upload())
        .await
        .unwrap();
}

async fn chunked_upload() {
    let d = temp().unwrap();
    let (e, mut events) = fixture();
    let mut config = Config::new("Rx".into(), d.path().into());
    config.take_all = true;
    e.configure(config);
    let server = listener().await;
    let endpoint = Endpoint {
        addr: server.local_addr().unwrap(),
        https: false,
        fingerprint: "plain".into(),
    };
    let task = tokio::spawn(e.clone().serve(server));
    let prepare=json!({"files":{"f":{"fileName":"../aux.txt","size":3,"sha256":hex::encode_upper(Sha256::digest(b"abc"))}}}).to_string();
    let post = || endpoint.post(&e.identity, "prepare-upload", prepare.as_bytes());
    let (status, reply) = post().await.unwrap();
    assert_eq!(status, 200);
    assert_eq!(post().await.unwrap().0, 409);
    let session = reply["sessionId"].as_str().unwrap();
    let token = reply["files"]["f"].as_str().unwrap();
    let path = format!("upload?sessionId={session}&fileId=f&token={token}");
    let mut w = endpoint
        .open(&e.identity, &path, 3, "text/plain")
        .await
        .unwrap();
    w.write_all(b"a").await.unwrap();
    while d.path().read_dir().unwrap().count() == 0 {
        tokio::task::yield_now().await
    }
    assert_eq!(
        endpoint.post(&e.identity, &path, b"abc").await.unwrap().0,
        409
    );
    w.write_all(b"xx").await.unwrap();
    assert_eq!(http::response(&mut w).await.unwrap().0, 422);
    assert_eq!(d.path().read_dir().unwrap().count(), 0);
    let mut chunk: Wire = BufReader::new(Box::new(
        tokio::net::TcpStream::connect(endpoint.addr).await.unwrap(),
    ));
    chunk.write_all(format!("POST /api/localsend/v1/{path} HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n1;extension=ok\r\na\r\n2\r\nbc\r\n0\r\nX-Test: yes\r\n\r\n").as_bytes()).await.unwrap();
    assert_eq!(http::response(&mut chunk).await.unwrap().0, 200);
    assert_eq!(fs::read(d.path().join("_aux.txt")).unwrap(), b"abc");
    while events.recv().await.unwrap()["event"] != "stored" {}
    e.shutdown();
    task.await.unwrap()
}

#[tokio::test]
async fn file_after_https_fallback() {
    timeout(Duration::from_secs(8), https_fallback())
        .await
        .unwrap()
}
async fn https_fallback() {
    let dir = temp().unwrap();
    let server = listener().await;
    let addr = server.local_addr().unwrap();
    let (sender, mut events) = fixture();
    let mut cfg = Config::new("receiver".into(), dir.path().join("out"));
    cfg.take_all = true;
    let (receiver, _) = Engine::new(cfg, Identity::load(None).unwrap(), addr.port());
    let mut info = receiver.info(true);
    info["protocol"] = json!("http");
    let peer = sender.remember(&info, LOCAL).unwrap();
    let source = dir.path().join("test.bin");
    fs::write(&source, b"hello").unwrap();
    let sending = sender.send_files(
        "fallback",
        &peer.fingerprint,
        &[source.display().to_string()],
    );
    // Close the initial HTTP connection without sending any status.
    assert_eq!(
        server.accept().await.unwrap().0.read_u8().await.unwrap(),
        b'P'
    );
    let task = tokio::spawn(receiver.clone().serve(server));
    sending.await.unwrap();
    assert_eq!(terminal(&mut events).await["state"], "sent");
    assert_eq!(fs::read(dir.path().join("out/test.bin")).unwrap(), b"hello");
    receiver.shutdown();
    task.await.unwrap()
}
#[tokio::test]
async fn rejects_short_and_oversized_uploads() {
    let dir = temp().unwrap();
    let server = listener().await;
    let addr = server.local_addr().unwrap();
    let mut cfg = Config::new("receiver".into(), dir.path().into());
    cfg.take_all = true;
    let (receiver, mut events) = Engine::new(cfg, Identity::load(None).unwrap(), addr.port());
    let task = tokio::spawn(receiver.clone().serve(server));
    let peer = Endpoint {
        addr,
        https: true,
        fingerprint: receiver.identity.fingerprint.clone(),
    };
    for bytes in [b"x".as_slice(), b"xyz"] {
        let (_, reply) = peer
            .post(
                &receiver.identity,
                "prepare-upload",
                br#"{"files":{"id":{"size":2}}}"#,
            )
            .await
            .unwrap();
        let path = format!(
            "upload?sessionId={}&fileId=id&token={}",
            reply["sessionId"].as_str().unwrap(),
            reply["files"]["id"].as_str().unwrap()
        );
        assert_eq!(
            peer.post(&receiver.identity, &path, bytes).await.unwrap().0,
            500
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let mut lost = 0;
        while let Ok(e) = events.try_recv() {
            if e["event"] == "lost" {
                lost += 1
            }
        }
        assert_eq!(lost, 1)
    }
    receiver.shutdown();
    task.await.unwrap()
}
