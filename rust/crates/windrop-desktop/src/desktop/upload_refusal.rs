// SPDX-License-Identifier: GPL-2.0-only
//! Exercise both desktop clients through Core's real child process and event path.
use super::*;
use windrop_contracts::service_protocol::sha256_file;
use windrop_core::persistence::AppPaths;
use std::{fs, time::Duration};
use tokio::sync::broadcast;

async fn next_event(
    events: &mut broadcast::Receiver<Value>,
    tr: &mut Transfers,
    core: &CoreRuntime,
) -> Value {
    loop {
        let frame = events.recv().await.unwrap();
        match field(&frame, "event") {
            "protocol.failed" | "protocol.stopped" => panic!("worker failed: {frame}"),
            "protocol.log" => eprintln!("{}", frame["data"]["line"]),
            "protocol.event" => {
                tr.event(core, &frame).unwrap();
                return frame["data"].clone();
            }
            _ => {}
        }
    }
}

fn install_fixture(root: &Path) -> PathBuf {
    let fixture =
        std::env::var_os("WINDROP_TEST_AIRDROP_LOOPBACK").expect("missing loopback fixture");
    let worker = root.join("windrop-airdrop.exe");
    fs::copy(fixture, &worker).unwrap();
    worker
}

#[tokio::test]
#[ignore = "set WINDROP_TEST_AIRDROP_LOOPBACK to the fixture executable (see verify.yml)"]
async fn upload_refusal_loopback_receiver_panic_fails_worker() {
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let mut child = tokio::process::Command::new(install_fixture(temp.path()))
        .current_dir(temp.path())
        .arg("--panic-receiver")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // Keep stdin open so EOF cannot make the sender exit before the panic.
    let _stdin = child.stdin.take().unwrap();
    let output = tokio::time::timeout(Duration::from_secs(15), child.wait_with_output())
        .await
        .expect("receiver panic left the worker running")
        .unwrap();
    let log = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{log}");
    assert!(log.contains("injected loopback receiver failure"), "{log}");
    assert!(
        log.contains("Loopback receiver exited unexpectedly"),
        "{log}"
    );
}

#[tokio::test]
#[ignore = "set WINDROP_TEST_AIRDROP_LOOPBACK to the fixture executable (see verify.yml)"]
async fn upload_refusal_loopback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    install_fixture(root);

    // Larger than the sender's socket budget so the first response arrives
    // during the upload even on a fast loopback connection.
    const SIZE: usize = 16 * 1024 * 1024;
    let source = root.join("payload.bin");
    let received = root.join("received/payload.bin");
    fs::write(&source, vec![0x5a; SIZE]).unwrap();
    let core = CoreRuntime::new(AppPaths::new(root, root), vec![]);
    let mut events = core.subscribe();
    let mut tr = Transfers::default();
    core.protocol(
        "protocol.start",
        &json!({"protocol":"airdrop","folder":root}),
    )
    .unwrap();
    core.protocol("protocol.look", &json!({"protocol":"airdrop","on":true}))
        .unwrap();

    let result = tokio::time::timeout(Duration::from_secs(60), async {
        while tr.peers.is_empty() {
            next_event(&mut events, &mut tr, &core).await;
        }
        let target = tr.peers[0].id.clone();
        assert!(target.starts_with("airdrop:"));

        for (i, status) in [413, 507, 204, 408, 504, 200].into_iter().enumerate() {
            tr.send(
                &core,
                vec![source.to_string_lossy().into_owned()],
                vec![target.clone()],
            )
            .unwrap();
            assert!(tr.has_air_work() && !tr.finished());
            let id = tr.outgoing.keys().next().unwrap().clone();
            let mut accepted = false;
            let mut finishing = false;
            let terminal = loop {
                let msg = next_event(&mut events, &mut tr, &core).await;
                if msg["event"] != "send" {
                    continue;
                }
                assert_eq!(msg["id"], id);
                match field(&msg, "state") {
                    "asking" => {}
                    "sending" => {
                        accepted = true;
                        assert!(tr.radio_activity().0);
                    }
                    "finishing" => finishing = true,
                    _ => break msg,
                }
            };
            eprintln!("Loopback /Upload HTTP {status}: {terminal}");
            assert!(accepted);
            assert_eq!(finishing, status != 413);
            assert_eq!(
                terminal["phase"],
                if status == 413 { "upload" } else { "receipt" }
            );
            let submitted = terminal["submitted"].as_u64().unwrap();
            if status == 413 {
                assert!(submitted < SIZE as u64);
            } else {
                assert_eq!(submitted, SIZE as u64);
            }
            assert_eq!(terminal["confirmed"], status == 200);
            assert!(tr.finished() && !tr.has_air_work() && !tr.radio_activity().0);
            assert_eq!(tr.peers[0].id, target);
            assert!(!tr.peers[0].busy);
            let history = core.history();
            assert_eq!(history.len(), i + 1);
            if status == 200 {
                assert_eq!(terminal["state"], "sent");
                assert_eq!(tr.peers[0].state, "sent");
                assert_eq!(history[0].status, "done");
                assert_eq!(
                    sha256_file(&source).unwrap(),
                    sha256_file(&received).unwrap()
                );
            } else {
                let (reason, key) = match status {
                    413 | 507 => ("upload_refused", "send.notDelivered"),
                    204 | 408 | 504 => {
                        assert_eq!(terminal["detail"], format!("final /Upload HTTP {status}"));
                        ("unconfirmed", "send.unconfirmed")
                    }
                    _ => unreachable!(),
                };
                assert_eq!(terminal["state"], "failed");
                assert_eq!(terminal["reason"], reason);
                assert_eq!(tr.outcomes[&target], L::t("send.failed") + &L::t(key));
                assert_eq!(tr.peers[0].state, "failed");
                assert_eq!(history[0].status, "failed");
                assert_eq!(history[0].error, reason);
                assert!(!received.exists());
            }
        }
    })
    .await;
    core.shutdown().await;
    result.expect("AirDrop loopback timed out");
}
