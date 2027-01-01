// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! ECDH P-256 key agreement, AES-256-CTR credential cipher, wire JSON models, and WebSocket framing.

use aes::Aes256;
use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use ctr::cipher::{KeyIvInit as _, StreamCipher as _};
use ctr::Ctr128BE;
use p256::ecdh::diffie_hellman;
use p256::elliptic_curve::rand_core::OsRng;
use p256::pkcs8::{DecodePublicKey as _, EncodePublicKey as _};
use p256::{PublicKey, SecretKey};
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::{uuid, Uuid};

pub const CHAR_P2P_UUID: Uuid = uuid!("00009953-0000-1000-8000-00805f9b34fb");
pub const AES_IV: [u8; 16] = *b"0102030405060708";
pub const PROTOCOL_VERSION: u32 = 1;
pub const STATUS_OK: i32 = 1;
pub const STATUS_ERROR: i32 = 2;
pub const STATUS_USER_REFUSE: i32 = 3;
pub const CATSHARE_COMPAT_VERSION: i32 = 1;

/// Ephemeral per-session ECDH P-256 keypair.
pub struct BleSecurity {
    secret: SecretKey,
    public: PublicKey,
}

impl Default for BleSecurity {
    fn default() -> Self {
        Self::new()
    }
}

impl BleSecurity {
    #[must_use]
    pub fn new() -> Self {
        let secret = SecretKey::random(&mut OsRng);
        let public = secret.public_key();
        Self { secret, public }
    }

    /// Base64-encoded X.509 SubjectPublicKeyInfo DER public key (`EC` P-256).
    #[must_use]
    pub fn encoded_public_key(&self) -> String {
        let der = self
            .public
            .to_public_key_der()
            .map(|doc| doc.as_bytes().to_vec())
            .unwrap_or_default();
        BASE64.encode(der)
    }

    /// Generate an ephemeral ECDH keypair whose shared secret with `peer_public_key_b64`
    /// has a non-zero leading byte, matching Android Java `TlsPremasterSecret`.
    pub fn new_compatible_with_peer(
        peer_public_key_b64: &str,
    ) -> std::result::Result<(Self, SessionCipher), String> {
        let der = BASE64
            .decode(peer_public_key_b64.trim())
            .map_err(|e| format!("invalid base64 public key: {e}"))?;
        let peer_pub =
            PublicKey::from_public_key_der(&der).map_err(|e| format!("invalid EC key: {e}"))?;
        for _ in 0..8 {
            let candidate = Self::new();
            let shared =
                diffie_hellman(candidate.secret.to_nonzero_scalar(), peer_pub.as_affine());
            let shared_bytes: &[u8] = shared.raw_secret_bytes().as_ref();
            let key: [u8; 32] = shared_bytes
                .try_into()
                .map_err(|_| "invalid AES-256 key length".to_owned())?;
            if key[0] != 0 {
                return Ok((candidate, SessionCipher { key }));
            }
        }
        let fallback = Self::new();
        let cipher = fallback.derive_session_cipher(peer_public_key_b64)?;
        Ok((fallback, cipher))
    }

    /// Derive an AES-256-CTR [`SessionCipher`] from the peer's Base64 SPKI public key.
    pub fn derive_session_cipher(
        &self,
        peer_public_key_b64: &str,
    ) -> std::result::Result<SessionCipher, String> {
        let der = BASE64
            .decode(peer_public_key_b64.trim())
            .map_err(|e| format!("invalid base64 public key: {e}"))?;
        let peer_pub =
            PublicKey::from_public_key_der(&der).map_err(|e| format!("invalid EC key: {e}"))?;
        let shared = diffie_hellman(self.secret.to_nonzero_scalar(), peer_pub.as_affine());
        let shared_bytes: &[u8] = shared.raw_secret_bytes().as_ref();
        let key: [u8; 32] = shared_bytes
            .try_into()
            .map_err(|_| "invalid AES-256 key length".to_owned())?;
        Ok(SessionCipher { key })
    }
}

/// AES-256-CTR cipher with MTA's fixed IV (`b"0102030405060708"`).
#[derive(Clone)]
pub struct SessionCipher {
    key: [u8; 32],
}

impl SessionCipher {
    #[must_use]
    pub fn encrypt(&self, plaintext: &str) -> String {
        let mut buf = plaintext.as_bytes().to_vec();
        let mut cipher = Ctr128BE::<Aes256>::new(&self.key.into(), &AES_IV.into());
        cipher.apply_keystream(&mut buf);
        BASE64.encode(buf)
    }

    pub fn decrypt(&self, encoded_b64: &str) -> std::result::Result<String, String> {
        let mut buf = BASE64
            .decode(encoded_b64.trim())
            .map_err(|e| format!("invalid base64 ciphertext: {e}"))?;
        let mut cipher = Ctr128BE::<Aes256>::new(&self.key.into(), &AES_IV.into());
        cipher.apply_keystream(&mut buf);
        String::from_utf8(buf).map_err(|e| format!("decrypted payload is not UTF-8: {e}"))
    }
}

/// Peer GATT `CHAR_STATUS` JSON payload (`00009954`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub state: i32,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub mac: String,
    #[serde(rename = "catShare", default)]
    pub cat_share: Option<i32>,
}

/// Sender GATT `CHAR_P2P` JSON payload (`00009953`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct P2pInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub ssid: String,
    pub psk: String,
    #[serde(default)]
    pub mac: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freq: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(rename = "catShare", default, skip_serializing_if = "Option::is_none")]
    pub cat_share: Option<i32>,
}

/// Metadata summary of a transfer batch item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSpec {
    pub name: String,
    pub size: u64,
    pub mime_type: String,
    pub text_content: Option<String>,
}

/// `sendRequest` WebSocket payload sent by the sender.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendRequest {
    #[serde(default)]
    #[serde(alias = "task_id")]
    pub task_id: String,
    #[serde(default)]
    pub id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub file_name: String,
    pub mime_type: String,
    pub file_count: usize,
    pub total_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cat_share_text: Option<String>,
}

impl SendRequest {
    // MagicOS may send only id. Never invent a remote transfer identifier.
    pub fn normalize_ids(&mut self) -> bool {
        if self.task_id.trim().is_empty() {
            self.task_id.clone_from(&self.id);
        }
        if self.id.trim().is_empty() {
            self.id.clone_from(&self.task_id);
        }
        // The remote identifier is used verbatim in the HTTP request target.
        !self.task_id.is_empty()
            && self.task_id.len() <= 256
            && self.task_id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
    }
}

#[test]
fn honor_offer_accepts_either_id_but_not_missing_file_metadata() {
    let mut payload = serde_json::json!({
        "senderId":"a","senderName":"phone","fileName":"x","mimeType":"text/plain",
        "fileCount":1,"totalSize":4
    });
    let mut missing: SendRequest = serde_json::from_value(payload.clone()).unwrap();
    assert!(!missing.normalize_ids());
    for key in ["id", "taskId"] {
        let mut offer = payload.clone();
        offer[key] = serde_json::json!("42");
        let mut req: SendRequest = serde_json::from_value(offer).unwrap();
        assert!(req.normalize_ids());
        assert_eq!((&req.id[..], &req.task_id[..]), ("42", "42"));
    }
    payload.as_object_mut().unwrap().remove("totalSize");
    assert!(serde_json::from_value::<SendRequest>(payload).is_err());
}

/// `status` WebSocket payload (`type`: 1=ok, 2=error, 3=user refuse).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TransferStatus {
    #[serde(default, alias = "task_id")]
    pub task_id: String,
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type")]
    pub status_type: i32,
    #[serde(default)]
    pub reason: String,
}

/// Parsed MTA WebSocket message (`type:id:name?json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WsMessage {
    pub msg_type: String,
    pub id: u32,
    pub name: String,
    pub payload: Option<Value>,
}

impl WsMessage {
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let (head, json_part) = match text.split_once('?') {
            Some((h, j)) => (h, Some(j)),
            None => (text, None),
        };
        let mut parts = head.splitn(4, ':');
        let msg_type = parts.next()?.trim();
        let id_str = parts.next()?.trim();
        let name = parts.next()?.trim();
        if parts.next().is_some()
            || msg_type.is_empty()
            || name.is_empty()
            || !msg_type
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return None;
        }
        let id: u32 = id_str.parse().ok()?;
        let payload = match json_part {
            Some(j) if !j.is_empty() => Some(serde_json::from_str(j).ok()?),
            _ => None,
        };
        Some(Self {
            msg_type: msg_type.to_owned(),
            id,
            name: name.to_owned(),
            payload,
        })
    }

    #[must_use]
    pub fn serialize(&self) -> String {
        match &self.payload {
            Some(payload) => format!("{}:{}:{}?{}", self.msg_type, self.id, self.name, payload),
            None => format!("{}:{}:{}", self.msg_type, self.id, self.name),
        }
    }

    #[must_use]
    pub fn make_ack(&self, response_payload: Option<Value>) -> Self {
        Self {
            msg_type: "ack".to_owned(),
            id: self.id,
            name: self.name.clone(),
            payload: response_payload,
        }
    }
}

#[must_use]
pub fn make_version_negotiation(msg_id: u32, version: u32) -> WsMessage {
    WsMessage {
        msg_type: "action".to_owned(),
        id: msg_id,
        name: "versionNegotiation".to_owned(),
        payload: Some(json!({
            "version": version,
            "versions": [PROTOCOL_VERSION],
        })),
    }
}

#[must_use]
pub fn make_send_request(msg_id: u32, req: &SendRequest) -> WsMessage {
    WsMessage {
        msg_type: "action".to_owned(),
        id: msg_id,
        name: "sendRequest".to_owned(),
        payload: serde_json::to_value(req).ok(),
    }
}

#[must_use]
pub fn make_status(msg_id: u32, status: &TransferStatus) -> WsMessage {
    WsMessage {
        msg_type: "action".to_owned(),
        id: msg_id,
        name: "status".to_owned(),
        payload: serde_json::to_value(status).ok(),
    }
}

/// Generate a Wi-Fi Direct Spec §3.2.1 compliant `DIRECT-XX-YYYYYY` SSID.
#[must_use]
pub fn generate_random_ssid() -> String {
    const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut rng = rand::thread_rng();
    let mut pick = |len: usize| -> String {
        (0..len)
            .map(|_| char::from(CHARS[rng.gen_range(0..CHARS.len())]))
            .collect()
    };
    format!("DIRECT-{}-{}", pick(2), pick(6))
}

/// Generate an 8-character alphanumeric WPA2 passphrase.
#[must_use]
pub fn generate_random_psk() -> String {
    const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    let mut rng = rand::thread_rng();
    (0..8)
        .map(|_| char::from(CHARS[rng.gen_range(0..CHARS.len())]))
        .collect()
}

pub use crate::device_id::sender_id;

/// Android task identifiers are signed longs, carried as decimal strings.
#[must_use]
pub fn generate_task_id() -> String {
    rand::thread_rng().r#gen::<i64>().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecdh_and_aes_ctr_roundtrip_with_nonzero_leading_byte() {
        let bob = BleSecurity::new();
        let bob_pub = bob.encoded_public_key();
        assert_eq!(BASE64.decode(&bob_pub).unwrap().len(), 91);

        let (alice, alice_cipher) = BleSecurity::new_compatible_with_peer(&bob_pub).unwrap();
        assert_ne!(alice_cipher.key[0], 0);
        let bob_cipher = bob
            .derive_session_cipher(&alice.encoded_public_key())
            .unwrap();

        for sample in ["DIRECT-AB-123456", "Passw0rd", "9e:12:21:a1:1f:6d"] {
            let enc = alice_cipher.encrypt(sample);
            assert_eq!(bob_cipher.decrypt(&enc).unwrap(), sample);
        }
    }

    #[test]
    fn p2p_info_serializes_without_none_fields() {
        let plain = P2pInfo {
            id: Some("80f1".to_owned()),
            ssid: "DIRECT-AB-123456".to_owned(),
            psk: "Passw0rd".to_owned(),
            mac: "36:03:c8:3e:4d:2f".to_owned(),
            port: 8443,
            frequency: None,
            freq: None,
            key: None,
            cat_share: None,
        };
        let encoded = serde_json::to_string(&plain).unwrap();
        assert!(!encoded.contains("catShare"));
        assert!(!encoded.contains("\"key\""));
        assert!(!encoded.contains("frequency"));

        let compat = P2pInfo {
            cat_share: Some(CATSHARE_COMPAT_VERSION),
            ..plain
        };
        assert!(serde_json::to_string(&compat)
            .unwrap()
            .contains("\"catShare\":1"));
    }

    #[test]
    fn p2p_info_allows_missing_or_empty_mac() {
        let missing = r#"{"ssid":"DIRECT-AB-123456","psk":"Passw0rd","port":8443}"#;
        let parsed: P2pInfo = serde_json::from_str(missing).unwrap();
        assert_eq!(parsed.mac, "");
        assert_eq!(parsed.port, 8443);

        let empty = r#"{"ssid":"DIRECT-AB-123456","psk":"Passw0rd","mac":"","port":8443}"#;
        let parsed_empty: P2pInfo = serde_json::from_str(empty).unwrap();
        assert_eq!(parsed_empty.mac, "");
    }

    #[test]
    fn ws_message_parses_and_roundtrips() {
        let wire = r#"action:0:status?{"taskId":"123456","type":1}"#;
        let parsed = WsMessage::parse(wire).unwrap();
        assert_eq!(parsed.msg_type, "action");
        assert_eq!(parsed.id, 0);
        assert_eq!(parsed.name, "status");
        assert_eq!(parsed.payload.as_ref().unwrap()["type"], 1);
        assert_eq!(parsed.make_ack(None).serialize(), "ack:0:status");
    }
}
