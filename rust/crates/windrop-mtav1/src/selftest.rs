// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! Deterministic offline self-test for `windrop-mtav1`.

use crate::crypto::{BleSecurity, WsMessage};
use crate::protocol::{
    brand_name, is_v2_adv_service_data, MtaV1Accumulator, RawBleFrame, ADV_SERVICE_UUID,
    SCAN_RESPONSE_LEN,
};
use crate::transfer::{
    prepare_urls_zip, prepare_zip, receive_from_peer, ReceiveOutcome, SendOutcome, SenderServer,
};
use crate::Result;
use std::io::Read;
use std::sync::{atomic::AtomicBool, Arc};
use std::thread;
use std::time::{Duration, Instant};

pub fn run() -> Result<()> {
    let mut acc = MtaV1Accumulator::new();
    let t0 = Instant::now();

    let mut sr = vec![0u8; SCAN_RESPONSE_LEN];
    sr[8..10].copy_from_slice(&0x80F1u16.to_be_bytes());
    let name = b"vivo X200";
    sr[10..10 + name.len()].copy_from_slice(name);
    sr[SCAN_RESPONSE_LEN - 1] = 0x01;

    let prefix = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
    if acc
        .ingest(
            &RawBleFrame {
                ble_address: 0x1020_3040_5060,
                rssi: -60,
                local_name: None,
                service_uuids: &[ADV_SERVICE_UUID],
                service_data_16: &[(0x0116, &prefix)],
            },
            t0,
        )
        .is_some()
    {
        return Err("expected partial adv without scan response to wait".into());
    }

    let s = acc
        .ingest(
            &RawBleFrame {
                ble_address: 0x1020_3040_5060,
                rssi: -58,
                local_name: None,
                service_uuids: &[],
                service_data_16: &[(0xFFFF, &sr)],
            },
            t0 + Duration::from_millis(10),
        )
        .ok_or("expected merged vivo MTA v1 sighting")?;

    if s.peer_id != "mtav1:80f1" || s.name != "vivo X200" || s.brand != "vivo" || !s.supports_5ghz {
        return Err(format!("unexpected sighting: {s:?}").into());
    }
    if brand_name(81) != "Honor" || brand_name(50) != "Meizu" {
        return Err("brand mapping mismatch".into());
    }
    if !is_v2_adv_service_data(&[(0x3333, b"v2")]) || is_v2_adv_service_data(&[(0x0116, &prefix)]) {
        return Err("v2 service data check failed".into());
    }

    // Verify ECDH + AES-256-CTR roundtrip, WsMessage framing, and Stored ZIP bit-3=0 header.
    let bob = BleSecurity::new();
    let (alice, alice_cipher) = BleSecurity::new_compatible_with_peer(&bob.encoded_public_key())?;
    let bob_cipher = bob.derive_session_cipher(&alice.encoded_public_key())?;
    let encrypted = alice_cipher.encrypt("DIRECT-AB-123456");
    if bob_cipher.decrypt(&encrypted)? != "DIRECT-AB-123456" {
        return Err("ECDH AES-CTR roundtrip mismatch".into());
    }
    let parsed_ws = WsMessage::parse(r#"action:0:status?{"taskId":"1","type":1}"#)
        .ok_or("WsMessage parse failed")?;
    if parsed_ws.make_ack(None).serialize() != "ack:0:status" {
        return Err("WsMessage ack serialization mismatch".into());
    }
    let tmp_dir = tempfile::tempdir()?;
    let tmp_file = tmp_dir.path().join("selftest.txt");
    std::fs::write(&tmp_file, b"mtav1")?;
    let cancel = AtomicBool::new(false);
    let mut prep = prepare_zip(&[tmp_file], &cancel)?;
    let mut hdr = [0u8; 30];
    prep.file.read_exact(&mut hdr)?;
    if u16::from_le_bytes([hdr[6], hdr[7]]) & 0x0008 != 0 {
        return Err("Stored ZIP must not carry bit-3 data descriptor".into());
    }

    // Verify offline localhost SenderServer <-> receive_from_peer roundtrip.
    let save_dir = tempfile::tempdir()?;
    let send_file = tmp_dir.path().join("selftest.txt");
    let cancel_arc = Arc::new(AtomicBool::new(false));
    let prep_rt = prepare_zip(&[send_file], &cancel_arc)?;
    let server = SenderServer::start(
        "SelfTestPC".into(),
        "80f1".into(),
        prep_rt,
        &[],
        Arc::new(|ip| ip.is_loopback()),
        Arc::clone(&cancel_arc),
        Arc::new(|_, _| {}),
    )?;
    let port = server.port;
    let save_path = save_dir.path().to_path_buf();
    let cancel_rx = Arc::clone(&cancel_arc);
    let rx_thread = thread::spawn(move || {
        receive_from_peer(
            "127.0.0.1",
            port,
            &save_path,
            &cancel_rx,
            |offer| offer.file_name == "selftest.txt",
            |_, _| {},
        )
    });
    if server.wait_outcome(&cancel_arc, Duration::from_secs(10)) != SendOutcome::Done {
        return Err("loopback SenderServer did not finish with Done".into());
    }
    let rx_out = rx_thread
        .join()
        .map_err(|_| "loopback receiver panicked".to_owned())?
        .map_err(|e| e.to_string())?;
    if rx_out != ReceiveOutcome::Stored(vec!["selftest.txt".into()]) {
        return Err(format!("unexpected loopback receive outcome: {rx_out:?}").into());
    }

    // Verify offline localhost catShareText URL roundtrip.
    let url_sample = "https://example.com/mtav1";
    let url_save_dir = tempfile::tempdir()?;
    let url_cancel = Arc::new(AtomicBool::new(false));
    let url_prep = prepare_urls_zip(&[url_sample.to_owned()], &url_cancel)?;
    let url_server = SenderServer::start(
        "SelfTestPC".into(),
        "80f2".into(),
        url_prep,
        &[],
        Arc::new(|ip| ip.is_loopback()),
        Arc::clone(&url_cancel),
        Arc::new(|_, _| {}),
    )?;
    let url_port = url_server.port;
    let url_save_path = url_save_dir.path().to_path_buf();
    let url_cancel_rx = Arc::clone(&url_cancel);
    let url_rx_thread = thread::spawn(move || {
        receive_from_peer(
            "127.0.0.1",
            url_port,
            &url_save_path,
            &url_cancel_rx,
            |offer| offer.text_content.as_deref() == Some(url_sample),
            |_, _| {},
        )
    });
    if url_server.wait_outcome(&url_cancel, Duration::from_secs(10)) != SendOutcome::Done {
        return Err("loopback catShareText SenderServer did not finish with Done".into());
    }
    let url_rx_out = url_rx_thread
        .join()
        .map_err(|_| "loopback catShareText receiver panicked".to_owned())?
        .map_err(|e| e.to_string())?;
    if url_rx_out != ReceiveOutcome::Stored(vec!["sharedText.txt".into()]) {
        return Err(format!("unexpected catShareText receive outcome: {url_rx_out:?}").into());
    }
    let saved_text = std::fs::read_to_string(url_save_dir.path().join("sharedText.txt"))?;
    if saved_text != url_sample {
        return Err(format!("catShareText content mismatch: {saved_text:?}").into());
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn offline_selftest_passes() {
    run().unwrap();
}
