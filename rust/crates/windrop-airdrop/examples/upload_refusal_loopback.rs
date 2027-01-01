// SPDX-License-Identifier: GPL-2.0-only
//! Standalone worker fixture for the desktop upload_refusal_loopback test.
//! Keep the production sender and its stdin/stdout protocol. Only the peer
//! is scripted, so no Apple hardware, network adapter or account is needed.
use windrop_airdrop::{cli, extract::Extractor, http, identity};
use std::{env, fs, path::Path, process::ExitCode, time::Duration};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

const IDLE: Duration = Duration::from_secs(15);
const LIMIT: u64 = 32 * 1024 * 1024;

async fn receive(listener: TcpListener, tls: TlsAcceptor) -> std::convert::Infallible {
    if env::args_os().any(|arg| arg == "--panic-receiver") {
        panic!("injected loopback receiver failure");
    }
    let mut peer = plist::Dictionary::new();
    peer.insert("ReceiverComputerName".into(), "Loopback receiver".into());
    peer.insert(
        "ReceiverFeatureFlags".into(),
        plist::Value::Integer(4u64.into()),
    );
    let mut reply = Vec::new();
    plist::to_writer_binary(&mut reply, &peer).unwrap();
    let mut responses = [413, 507, 204, 408, 504, 200].into_iter();
    let mut early = None;
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        let mut conn = http::Conn::new(tls.accept(socket).await.unwrap());
        let request = conn.read_head(IDLE).await.unwrap().unwrap();
        assert_eq!(request.first, "POST");
        assert!(matches!(request.second.as_str(), "/Discover" | "/Ask"));
        conn.read_small_body(&request, 1024 * 1024, IDLE)
            .await
            .unwrap();
        conn.respond(200, &[("Content-Length", reply.len().to_string())], &reply)
            .await
            .unwrap();
        if request.second == "/Discover" {
            continue;
        }

        let upload = conn.read_head(IDLE).await.unwrap().unwrap();
        assert_eq!(upload.first, "POST");
        assert_eq!(upload.second, "/Upload");
        assert_eq!(upload.header("transfer-encoding"), Some("chunked"));
        assert_eq!(upload.header("content-type"), Some("application/zip"));
        let status = responses.next().expect("unexpected extra /Upload");
        if status == 413 {
            // Stop reading at the first chunk. Keep the socket open until
            // the next upload so a TCP reset cannot mask the HTTP error.
            let line = conn
                .read_line(http::MAX_CHUNK_LINE_BYTES, IDLE)
                .await
                .unwrap();
            assert!(http::chunk_size(&line).unwrap() > 0);
        } else {
            drop(early.take());
            let body = conn.read_small_body(&upload, LIMIT, IDLE).await.unwrap();
            if status == 200 {
                let mut extractor = Extractor::new_zip(Path::new("received"), LIMIT, false);
                extractor.feed(&body).unwrap();
                assert_eq!(extractor.finish().unwrap().len(), 1);
            }
        }
        eprintln!("Loopback receiver replying to /Upload with HTTP {status}");
        if status == 204 {
            conn.respond(status, &[], &[]).await.unwrap();
        } else {
            conn.respond(status, &[("Content-Length", "0".into())], &[])
                .await
                .unwrap();
        }
        if status == 413 {
            early = Some(conn);
        }
    }
}

fn main() -> ExitCode {
    // The test copies this fixture into its private application directory.
    assert!(env::current_exe()
        .unwrap()
        .ends_with("windrop-airdrop.exe"));
    env::remove_var("WINDROP_IDENTITY");
    env::remove_var("WINDROP_REQUIRE_TPM_IDENTITY");
    env::remove_var("WINDROP_BLE_STANDBY");
    fs::create_dir("received").unwrap();
    let tls = TlsAcceptor::from(identity::server_config(Path::new("receiver-keys")).unwrap());
    let server = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let listener = server.block_on(TcpListener::bind("[::1]:0")).unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let receiver = server.spawn(receive(listener, tls));
    let args = vec![
        "--loopback".into(),
        "--peer".into(),
        addr,
        "--port".into(),
        "0".into(),
        "--keys".into(),
        "sender-keys".into(),
        "--outdir".into(),
        "received".into(),
        "--name".into(),
        "Loopback sender".into(),
    ];
    let sender = server.spawn_blocking(move || cli::run_from_args(args));
    server.block_on(async {
        tokio::select! {
            // Only the sender can finish normally. A simultaneous peer panic
            // must still fail the test even when the sender is ready to quit.
            biased;
            result = receiver => {
                // The CLI can still be blocked on stdin.
                eprintln!("Loopback receiver exited unexpectedly: {}", result.unwrap_err());
                std::process::exit(1);
            }
            code = sender => code.expect("loopback sender panicked"),
        }
    })
}
