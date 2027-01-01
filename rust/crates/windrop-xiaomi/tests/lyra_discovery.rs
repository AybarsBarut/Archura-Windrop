// SPDX-License-Identifier: GPL-2.0-only
//! Exercise the real worker and JSON protocol; never issue send or accept.
#![cfg(windows)]
use windrop_core::{
    networking::{select_xiaomi_network, LanAddress},
    persistence::{AppPaths, SettingsRepository},
};
use serde_json::Value;
use std::{net::SocketAddrV4, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    time::timeout,
};

#[tokio::test]
#[ignore = "own phone only: real BLE subscription, LAN authentication and peer event"]
async fn account_peer() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        std::env::var("WINDROP_TEST_LYRA_DISCOVERY").as_deref(),
        Ok("1")
    );
    run_worker(Check::Discovery).await
}

#[tokio::test]
#[ignore = "own phone only: quit the real worker during BLE authentication"]
async fn quit_during_ble() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(std::env::var("WINDROP_TEST_LYRA_QUIT").as_deref(), Ok("1"));
    run_worker(Check::Quit).await
}

#[tokio::test]
#[ignore = "own phone only: toggle Mi Share off and on when prompted"]
async fn lan_maintenance() -> Result<(), Box<dyn std::error::Error>> {
    assert_eq!(
        std::env::var("WINDROP_TEST_LYRA_MAINTENANCE").as_deref(),
        Ok("1")
    );
    run_worker(Check::Maintenance).await
}

#[derive(PartialEq)]
enum Check {
    Discovery,
    Quit,
    Maintenance,
}

async fn run_worker(check: Check) -> Result<(), Box<dyn std::error::Error>> {
    let settings = SettingsRepository(AppPaths::discover()?.settings).load()?;
    let (ip, prefix) =
        select_xiaomi_network(&LanAddress::live_candidates(), &settings.xiaomi_interface)
            .ok_or("no Xiaomi network")?;
    let folder = tempfile::tempdir()?;
    let mut worker = Command::new(env!("CARGO_BIN_EXE_windrop-xiaomi"))
        .args([
            "--lyra",
            "--xiaomi-mode",
            "account",
            "--address",
            &ip.to_string(),
            "--prefix",
            &prefix.to_string(),
            "--name",
            "Windrop",
            "--folder",
        ])
        .arg(folder.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut events = BufReader::new(worker.stdout.take().unwrap()).lines();
    let mut logs = BufReader::new(worker.stderr.take().unwrap()).lines();
    let result = timeout(Duration::from_secs(210), async {
        // stdout (radar events) and stderr (LAN reports) can arrive in either order.
        let mut peer = None;
        let mut receiver = None;
        let mut radar = None;
        let mut lan = None;
        let mut expected = [true, false, true].into_iter();
        let mut next = expected.next();
        loop {
            tokio::select! {
                line = events.next_line() => {
                    let line = line?.ok_or("worker stopped")?;
                    let v: Value = serde_json::from_str(&line)?;
                    if v["event"] == "asked" { return Err("unexpected incoming offer".into()); }
                    if v["event"] == "peer" && v["discovery"] == "ble" {
                        if check == Check::Quit { return Err("missed the subscription window".into()); }
                        let ep: SocketAddrV4 = v["id"].as_str().and_then(|s|s.strip_prefix("mlx:"))
                            .ok_or("bad peer id")?.parse().map_err(|_| "invalid endpoint")?;
                        if v["protocol"] != "xiaomi-lyra" || v["address"] != ep.ip().to_string()
                            || ep.port() == 0 || v["name"].as_str().unwrap_or("").is_empty() {
                            return Err("invalid peer event".into());
                        }
                        if check == Check::Discovery { return Ok::<_, Box<dyn std::error::Error>>(()); }
                        if *peer.get_or_insert(ep) != ep { return Err("BLE peer changed".into()); }
                        radar = Some(true);
                    } else if v["event"] == "peer_gone"
                        && peer.is_some_and(|ep| v["id"] == format!("mlx:{ep}")) {
                        radar = Some(false);
                    }
                }
                line = logs.next_line() => {
                    let line = line?.ok_or("log closed")?;
                    if line.starts_with("Lyra BLE:") {
                        eprintln!("{line}");
                        if check == Check::Quit && line.contains("starting account authentication") {
                            return Ok(());
                        }
                        if line.contains("no verified peer") || line.starts_with("Lyra BLE: discovery failed") {
                            return Err(line.into());
                        }
                    } else if check == Check::Maintenance {
                        if let Some(start) = line.strip_prefix("Lyra LAN: maintenance started; receiver=") {
                            let id = start.strip_suffix(" report=Visibility(true)")
                                .ok_or("LAN did not start with Mi Share visible")?;
                            if receiver.replace(id.to_owned()).is_some() {
                                return Err("LAN receiver restarted".into());
                            }
                            lan = Some(true);
                        } else if let Some(change) = line.strip_prefix("Lyra LAN: visibility changed; receiver=") {
                            let (id, visible) = change.split_once(" miLyraShare=").ok_or("bad visibility report")?;
                            if receiver.as_deref() != Some(id) { return Err("LAN receiver changed".into()); }
                            lan = Some(visible.parse()?);
                        } else if line.starts_with("Lyra LAN: maintenance stopped") {
                            return Err("LAN maintenance stopped".into());
                        }
                    }
                }
            }
            if radar == next && lan == next {
                next = expected.next();
                match next {
                    Some(false) => eprintln!("LAN ready: turn Mi Share OFF now"),
                    Some(true) => eprintln!("Peer hidden: turn Mi Share ON now (same account only)"),
                    None => return Ok(()),
                }
            }
        }
    }).await;
    let quit = std::time::Instant::now();
    let sent = worker
        .stdin
        .take()
        .unwrap()
        .write_all(b"{\"do\":\"quit\"}\n")
        .await;
    // Always allow cleanup, but report the original failure before any shutdown errors.
    let exit = timeout(Duration::from_secs(12), worker.wait()).await;
    let elapsed = quit.elapsed();
    result??;
    sent?;
    assert!(exit??.success());
    assert_eq!(std::fs::read_dir(folder.path())?.count(), 0);
    if check == Check::Quit {
        let mut verified = false;
        while let Some(line) = logs.next_line().await? {
            if line.contains("account authenticated") {
                return Err("quit arrived too late".into());
            }
            if line.contains("CCCD restored and verified") {
                verified = true;
            }
        }
        assert!(verified, "no confirmed CCCD restoration after quit");
        while let Some(line) = events.next_line().await? {
            let event: Value = serde_json::from_str(&line)?;
            assert_ne!(event["discovery"], "ble");
        }
        println!(
            "CCCD restored and verified; quit in {} ms",
            elapsed.as_millis()
        );
    } else {
        println!("BLE peer event OK; worker quit cleanly; no files received");
    }
    assert!(
        elapsed < Duration::from_secs(2),
        "slow shutdown: {elapsed:?}"
    );
    Ok(())
}
