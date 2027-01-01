// SPDX-License-Identifier: GPL-2.0-only
//! Exercise real TLS, file I/O and a deliberately stalled upload on loopback.
use crate::{
    http::{escape, Endpoint},
    tls::Identity,
    Config, Engine, Error, Result,
};
use windrop_transfer::time::FileTimestamps;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io, path::Path, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    net::TcpListener,
    sync::mpsc::UnboundedReceiver,
    time::{sleep, timeout},
};

#[cfg(not(test))]
fn temp() -> io::Result<tempfile::TempDir> {
    tempfile::tempdir().or_else(|_| tempfile::tempdir_in(std::env::current_dir()?))
}

#[cfg(test)]
pub(crate) fn temp() -> io::Result<tempfile::TempDir> {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp");
    fs::create_dir_all(&base)?;
    tempfile::tempdir_in(base)
}
async fn event(rx: &mut UnboundedReceiver<Value>, name: &str) -> Result<Value> {
    while let Some(e) = rx.recv().await {
        if e["state"] == "failed" {
            return Err(Error::Protocol(e.to_string()));
        }
        if e["event"] == name || e["state"] == name {
            return Ok(e);
        }
    }
    Err(Error::Protocol("event channel closed".into()))
}
fn check(ok: bool, text: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Protocol(text.into()))
    }
}
pub async fn run() -> Result<()> {
    timeout(Duration::from_secs(25), verify())
        .await
        .map_err(|_| Error::Protocol("loopback timed out".into()))?
}
async fn verify() -> Result<()> {
    let tmp = temp()?;
    let root = tmp.path();
    let dest = root.join("drop");
    let mut cfg = Config::new("Receiver".into(), dest.clone());
    cfg.take_all = true;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (rx, mut received) = Engine::new(cfg, Identity::load(None)?, addr.port());
    let server = tokio::spawn(rx.clone().serve(listener));
    let (tx, mut sent) = Engine::new(
        Config::new("Sender".into(), root.into()),
        Identity::load(None)?,
        0,
    );
    let peer = tx.remember(&rx.info(true), addr.ip()).unwrap();
    let wrong = Endpoint {
        fingerprint: tx.identity.fingerprint.clone(),
        ..peer.clone()
    };
    check(
        matches!(
            wrong.post(&tx.identity, "register", b"{}").await,
            Err(Error::PeerCertificateMismatch)
        ),
        "wrong certificate accepted",
    )?;
    let files = [root.join("first.txt"), root.join("second.bin")];
    let when = FileTimestamps::parse_iso_utc("2022-03-18T01:02:03.456Z").unwrap();
    for (i, path) in files.iter().enumerate() {
        fs::write(path, vec![i as u8; 17 + i * 1024 * 1024])?;
        check(
            FileTimestamps::set_file_times_utc(path, when, when, when),
            "source timestamp",
        )?;
    }
    let paths = files.map(|p| p.to_string_lossy().into_owned());
    tx.send_files("batch", &peer.fingerprint, &paths)
        .await
        .map_err(io::Error::other)?;
    check(
        event(&mut sent, "sent").await?["allFilesSent"] == true,
        "partial send",
    )?;
    event(&mut received, "stored").await?;
    for path in &paths {
        let saved = dest.join(Path::new(path).file_name().unwrap());
        check(
            Sha256::digest(fs::read(path)?) == Sha256::digest(fs::read(&saved)?),
            "hash mismatch",
        )?;
        check(saved.metadata()?.modified()? == when, "timestamp mismatch")?;
    }
    let prepare = json!({"files":{"x":{"fileName":"cancel.bin","size":4096}}});
    let (code, reply) = peer
        .post(
            &tx.identity,
            "prepare-upload",
            prepare.to_string().as_bytes(),
        )
        .await?;
    check(code == 200, "prepare failed")?;
    let sid = escape(reply["sessionId"].as_str().unwrap());
    let token = escape(reply["files"]["x"].as_str().unwrap());
    let mut wire = peer
        .open(
            &tx.identity,
            &format!("upload?sessionId={sid}&fileId=x&token={token}"),
            4096,
            "application/octet-stream",
        )
        .await?;
    wire.write_all(&[1; 1024]).await?;
    wire.flush().await?;
    let part = || -> io::Result<bool> {
        Ok(fs::read_dir(&dest)?
            .flatten()
            .any(|p| p.path().extension().is_some_and(|s| s == "part")))
    };
    while !part()? {
        sleep(Duration::from_millis(5)).await
    }
    peer.post(&tx.identity, &format!("cancel?sessionId={sid}"), &[])
        .await?;
    event(&mut received, "lost").await?;
    while part()? {
        sleep(Duration::from_millis(5)).await
    }
    check(!dest.join("cancel.bin").exists(), "partial file published")?;
    tx.send_files("retry", &peer.fingerprint, &paths[..1])
        .await
        .map_err(io::Error::other)?;
    event(&mut sent, "sent").await?;
    event(&mut received, "stored").await?;
    check(dest.join("first (1).txt").is_file(), "recovery failed")?;
    rx.shutdown();
    server.await.map_err(io::Error::other)?;
    Ok(())
}
#[cfg(test)]
#[tokio::test]
async fn loopback() {
    run().await.unwrap()
}
