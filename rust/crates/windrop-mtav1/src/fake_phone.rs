// SPDX-License-Identifier: GPL-2.0-only
//! A phone made of our own protocol code, so a send can be tested without one.
//! Bluetooth and Wi-Fi Direct are replaced by calls and loopback. Everything
//! else is what a real send uses.

use super::*;
use crate::ble_peripheral::decode_and_decrypt_p2p;
use std::thread::JoinHandle;

struct FakePhone {
    keys: BleSecurity,
    /// Senders it has seen. It only remembers a new one and does not join (MTA-rs 4.3).
    known: HashSet<String>,
    never_joins: bool,
    writes: u32,
    folder: PathBuf,
    download: Option<JoinHandle<ReceiveOutcome>>,
}

impl FakePhone {
    fn new(folder: PathBuf) -> Self {
        Self {
            keys: BleSecurity::new(),
            known: HashSet::new(),
            never_joins: false,
            writes: 0,
            folder,
            download: None,
        }
    }

    /// Characteristic 9954.
    fn status(&self) -> DeviceInfo {
        DeviceInfo {
            state: i32::from(self.download.is_some()),
            key: Some(self.keys.encoded_public_key()),
            mac: "02:00:00:00:00:01".into(),
            cat_share: Some(CATSHARE_COMPAT_VERSION),
        }
    }

    /// Characteristic 9953.
    fn write(&mut self, bytes: &[u8]) {
        self.writes += 1;
        let group = decode_and_decrypt_p2p(bytes, &self.keys).unwrap();
        let first_contact = self.known.insert(group.id.unwrap());
        if first_contact || self.never_joins {
            return;
        }
        let folder = self.folder.clone();
        self.download = Some(thread::spawn(move || {
            let cancel = AtomicBool::new(false);
            receive_from_peer("127.0.0.1", group.port, &folder, &cancel, |_| true, |_, _| {}).unwrap()
        }));
    }
}

/// The part of `run_send_job` that follows the creation of the group.
fn send(phone: &Mutex<FakePhone>, file: PathBuf) -> SendOutcome {
    let cancel = Arc::new(AtomicBool::new(false));
    let server = SenderServer::start(
        "PC".into(),
        sender_id(),
        prepare_zip(&[file], &cancel).unwrap(),
        &[],
        Arc::new(|ip| ip.is_loopback()),
        Arc::clone(&cancel),
        Arc::new(|_, _| {}),
    )
    .unwrap();
    let offer = GroupOffer {
        ssid: generate_random_ssid(),
        psk: generate_random_psk(),
        mac: "02:00:00:00:00:02".into(),
        port: server.port,
        freq: Some(5180),
    };
    let write = || {
        let mut phone = phone.lock().unwrap();
        if let Ok((bytes, _)) = build_p2p_payload(&phone.status(), &offer) {
            phone.write(&bytes);
        }
    };
    write();
    deliver(
        &server,
        &cancel,
        Duration::from_secs(5),
        OfferResend::every(Duration::from_millis(200), Instant::now()),
        &AtomicBool::new(false),
        || phone.lock().unwrap().download.is_some(),
        (),
        |(), _| write(),
    )
}

#[test]
fn a_phone_that_never_saw_this_pc_still_gets_the_file() {
    let from = tempfile::tempdir().unwrap();
    let to = tempfile::tempdir().unwrap();
    let phone = Mutex::new(FakePhone::new(to.path().to_path_buf()));
    // The first send needs a second offer. The next one is known at once,
    // because the PC keeps its id.
    for (name, writes) in [("first.bin", 2), ("second.bin", 1)] {
        let data = name.repeat(20_000).into_bytes();
        std::fs::write(from.path().join(name), &data).unwrap();
        assert_eq!(send(&phone, from.path().join(name)), SendOutcome::Done);
        let mut phone = phone.lock().unwrap();
        let stored = phone.download.take().unwrap().join().unwrap();
        assert_eq!(stored, ReceiveOutcome::Stored(vec![name.into()]));
        assert_eq!(std::fs::read(to.path().join(name)).unwrap(), data);
        assert_eq!(std::mem::take(&mut phone.writes), writes, "{name}");
    }
}

#[test]
fn a_phone_that_ignores_every_offer_is_not_asked_forever() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    std::fs::write(&file, b"a").unwrap();
    let mut phone = FakePhone::new(dir.path().to_path_buf());
    phone.never_joins = true;
    let phone = Mutex::new(phone);
    assert_eq!(send(&phone, file), SendOutcome::Failed(crate::offer_resend::NEVER_JOINED.into()));
    assert_eq!(phone.lock().unwrap().writes, 7);
}
