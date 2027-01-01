// SPDX-License-Identifier: GPL-2.0-only
//! Canonical constants for the WinDropService control pipe (`\\.\pipe\windrop`)
//! and ECDSA P-256 signature verification shared across the client store and service radio plugins.

use base64::Engine as _;
use p256::ecdsa::{signature::Verifier, DerSignature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;

/// Session-local, per-user instance shared by the GUI and the Clash watcher.
pub fn clash_watcher_mutex(sid: &str) -> String {
    format!(r"Local\Windrop.FlClashLink.{sid}")
}

pub const CONTROL_PIPE_NAME: &str = "windrop";
pub const CONTROL_PIPE_PATH: &str = r"\\.\pipe\windrop";

/// ECDSA P-256 public keys (SubjectPublicKeyInfo, base64) trusted to sign official
/// store indexes and reviewed radio plugin manifests. One valid signature suffices.
pub const OFFICIAL_STORE_PUBLIC_KEYS: &[&str] = &[
    "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAELKLEF5nUI+qxa132QWpPheErEKl4fkqoe2fqhUFYxwthDmu3IM+UP0CGRWC28ccovWd0yhnaxON3QGFP/9/Cng==",
    "MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE1UzFpMABlE+j2FHIALNuPZeaLXCZsj6r4LvBCQxCLdllUkIVLJOi3NZNyUkKP5BBgX7HwUGbtGhKFJwkqlCO8A==",
];

pub mod commands {
    pub const STATUS: &str = "status";
    pub const CLIENT_OPEN: &str = "client-open";
    pub const CLIENT_QUIT: &str = "client-quit";
    pub const WAKE: &str = "wake";
    pub const PANEL_VISIBLE: &str = "panel-visible";
    pub const TOUCH: &str = "touch";
    pub const TRANSFER_DONE: &str = "transfer-done";
    pub const HOLD_RADIO: &str = "hold-radio";
    pub const STOP: &str = "stop";
    pub const MODE: &str = "mode";
    pub const FAST_UNLOCK: &str = "fast-unlock";
    pub const COEX_PLAN: &str = "coex-plan";
    pub const PIN_CHANNEL: &str = "pin-channel";
    pub const HIGH_THROUGHPUT: &str = "high-throughput";
    pub const DATA_PLANE_ACCEL: &str = "data-plane-accel";
    pub const STATION_WIFI6: &str = "station-wifi6";
    pub const KEEP_WINDOWS_MAC: &str = "keep-windows-mac";
    pub const QUICK_RELEASE_ONDEMAND: &str = "quick-release-ondemand";
    pub const IDLE_SECONDS: &str = "idle-seconds";
    pub const CARDS: &str = "cards";
    pub const CARD_MANUAL: &str = "card-manual";
    pub const WIFI_SCAN: &str = "wifi-scan";
    pub const WIFI_CONNECT: &str = "wifi-connect";
    pub const WIFI_DISCONNECT: &str = "wifi-disconnect";
    pub const WIFI_FORGET: &str = "wifi-forget";
    pub const WIFI_CATEGORY: &str = "wifi-category";
    pub const WIFI_AUTO: &str = "wifi-auto";
    pub const LOGS: &str = "logs";
}

pub mod events {
    pub const STATE: &str = "state";
    pub const LOG: &str = "log";
    pub const CLIENT_QUIT: &str = "client-quit";
    pub const CARDS: &str = "cards";
    pub const CARD_MANUAL: &str = "card-manual";
    pub const WIFI_CONNECT: &str = "wifi-connect";
}

/// Verifies that `signatures` (one base64 RFC 3279 DER ECDSA-SHA256 signature per line,
/// checking up to 8 non-empty lines) contains a valid signature over `data` from at least
/// one SubjectPublicKeyInfo base64 key in `public_keys` (defaults to `OFFICIAL_STORE_PUBLIC_KEYS`).
pub fn verify_ecdsa_p256(data: &[u8], signatures: &str, public_keys: Option<&[&str]>) -> bool {
    let keys = public_keys.unwrap_or(OFFICIAL_STORE_PUBLIC_KEYS);
    let sig_lines: Vec<&str> = signatures
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(8)
        .collect();
    if sig_lines.is_empty() {
        return false;
    }

    let b64 = base64::engine::general_purpose::STANDARD;
    for key_b64 in keys {
        let Ok(spki_der) = b64.decode(key_b64.trim()) else {
            continue;
        };
        let Ok(verifying_key) = VerifyingKey::from_public_key_der(&spki_der) else {
            continue;
        };
        for sig_b64 in &sig_lines {
            let Ok(sig_der) = b64.decode(sig_b64) else {
                continue;
            };
            let Ok(sig) = DerSignature::from_bytes(&sig_der) else {
                continue;
            };
            if verifying_key.verify(data, &sig).is_ok() {
                return true;
            }
        }
    }
    false
}

/// Computes lowercase hex SHA-256 of arbitrary bytes.
pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Computes lowercase hex SHA-256 of a file on disk.
pub fn sha256_file(path: &std::path::Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED: &[u8] = b"windrop-store selftest\n";
    const PRIMARY_SIG: &str =
        "MEUCIQDbCc/SNFMUBy93+EqKf35LV8oSpFMGAFp2QIftCKoh3AIgONigVMAWqDK5Au2Wsq31Da77pBNI3d9iSLPSpIMefWo=";
    const BACKUP_SIG: &str =
        "MEQCICAmL4FVQfJy/NJ05DNxB2SQ6lZm3ZJ65oRb9OviH3ElAiASX0ZkEOIgK7mu7qvJgwv7BvYZZTbDhRbaGZU/lt/g4w==";

    #[test]
    fn verifies_official_primary_and_backup_signatures() {
        assert!(verify_ecdsa_p256(SIGNED, PRIMARY_SIG, None));
        assert!(verify_ecdsa_p256(SIGNED, BACKUP_SIG, None));
        assert!(verify_ecdsa_p256(
            SIGNED,
            &format!("bm90IGEgc2lnbmF0dXJl\n{BACKUP_SIG}\n"),
            None
        ));
    }

    #[test]
    fn rejects_tampered_payload_or_untrusted_key() {
        assert!(!verify_ecdsa_p256(
            b"windrop-store selftesT\n",
            PRIMARY_SIG,
            None
        ));
        assert!(!verify_ecdsa_p256(SIGNED, "bm90IGEgc2lnbmF0dXJl", None));
        assert!(!verify_ecdsa_p256(
            SIGNED,
            BACKUP_SIG,
            Some(&[OFFICIAL_STORE_PUBLIC_KEYS[0]])
        ));
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
