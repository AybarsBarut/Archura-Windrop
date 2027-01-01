// SPDX-License-Identifier: GPL-2.0-only
//! UKEY2 (P256_SHA512) and the SecureMessage channel it keys, as in
//! google/ukey2 `ukey2_handshake.cc`, `d2d_crypto_ops.cc` and securemessage
//! `crypto_ops.cc`. The key schedule hashes the exact ClientInit and ServerInit
//! bytes seen on the wire, so those are never re-encoded.
use crate::proto::secure::*;
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::{
    ecdh::EphemeralSecret,
    elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint},
    EncodedPoint, PublicKey,
};
use prost::Message;
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256, Sha512};

const NEXT_PROTOCOL: &str = "AES_256_CBC-HMAC_SHA256";

type Result<T> = std::result::Result<T, String>;

fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; 32] {
    let mut out = [0; 32];
    Hkdf::<Sha256>::new(Some(salt), ikm)
        .expand(info, &mut out)
        .expect("32 bytes is a valid HKDF length");
    out
}

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    OsRng.fill_bytes(&mut out);
    out
}

/// The four digits both screens show (`to_four_digit_string`).
fn pin(auth: &[u8; 32]) -> String {
    let (mut hash, mut multiplier) = (0i32, 1i32);
    for b in auth {
        hash = (hash + i32::from(*b as i8) * multiplier) % 9973;
        multiplier = multiplier * 31 % 9973;
    }
    format!("{:04}", hash.abs())
}

/// Two's complement, one leading zero always present (`ExportEcP256Key`).
fn encode_coordinate(raw: &[u8]) -> Vec<u8> {
    let start = raw.iter().position(|b| *b != 0).unwrap_or(raw.len());
    let mut out = vec![0];
    out.extend_from_slice(&raw[start..]);
    out
}

fn decode_coordinate(raw: &[u8]) -> Result<[u8; 32]> {
    let start = raw.iter().position(|b| *b != 0).unwrap_or(raw.len());
    let digits = &raw[start..];
    if digits.len() > 32 {
        return Err("oversized P-256 coordinate".into());
    }
    let mut out = [0; 32];
    out[32 - digits.len()..].copy_from_slice(digits);
    Ok(out)
}

fn encode_key(key: &PublicKey) -> Vec<u8> {
    let point = key.to_encoded_point(false);
    let xy = &point.as_bytes()[1..];
    GenericPublicKey {
        kind: EC_P256,
        ec_p256: Some(EcP256PublicKey {
            x: encode_coordinate(&xy[..32]),
            y: encode_coordinate(&xy[32..]),
        }),
    }
    .encode_to_vec()
}

fn decode_key(raw: &[u8]) -> Result<PublicKey> {
    let key = GenericPublicKey::decode(raw).map_err(|_| "unreadable peer key")?;
    let ec = key
        .ec_p256
        .filter(|_| key.kind == EC_P256)
        .ok_or("peer key is not P-256")?;
    let point = EncodedPoint::from_affine_coordinates(
        &decode_coordinate(&ec.x)?.into(),
        &decode_coordinate(&ec.y)?.into(),
        false,
    );
    Option::from(PublicKey::from_encoded_point(&point)).ok_or("peer key is not on the curve".into())
}

fn wrap(kind: i32, data: Vec<u8>) -> Vec<u8> {
    Ukey2Message {
        message_type: Some(kind),
        message_data: Some(data),
    }
    .encode_to_vec()
}

fn unwrap(raw: &[u8], kind: i32) -> Result<Vec<u8>> {
    let msg = Ukey2Message::decode(raw).map_err(|_| "unreadable UKEY2 message")?;
    if msg.message_type != Some(kind) {
        return Err(format!(
            "expected UKEY2 message {kind}, got {:?}",
            msg.message_type
        ));
    }
    Ok(msg.message_data.unwrap_or_default())
}

/// Receiver side: built from the peer's ClientInit, finished with ClientFinished.
pub struct Server {
    secret: EphemeralSecret,
    commitment: Vec<u8>,
    transcript: Vec<u8>,
    pub server_init: Vec<u8>,
}

impl Server {
    pub fn new(client_init: &[u8]) -> Result<Self> {
        let init = ClientInit::decode(unwrap(client_init, CLIENT_INIT)?.as_slice())
            .map_err(|_| "unreadable ClientInit")?;
        if init.version != Some(1) || init.random.as_ref().map(Vec::len) != Some(32) {
            return Err("unsupported ClientInit".into());
        }
        if init.next_protocol.as_deref() != Some(NEXT_PROTOCOL) {
            return Err("unsupported UKEY2 next protocol".into());
        }
        let commitment = init
            .cipher_commitments
            .into_iter()
            .find(|c| c.handshake_cipher == Some(P256_SHA512))
            .and_then(|c| c.commitment)
            .ok_or("ClientInit has no P256_SHA512 commitment")?;
        let secret = EphemeralSecret::random(&mut OsRng);
        let server_init = wrap(
            SERVER_INIT,
            ServerInit {
                version: Some(1),
                random: Some(random::<32>().to_vec()),
                handshake_cipher: Some(P256_SHA512),
                public_key: Some(encode_key(&secret.public_key())),
            }
            .encode_to_vec(),
        );
        Ok(Self {
            secret,
            commitment,
            transcript: [client_init, &server_init].concat(),
            server_init,
        })
    }

    pub fn finish(self, client_finished: &[u8]) -> Result<(SecureChannel, String)> {
        if Sha512::digest(client_finished)[..] != self.commitment[..] {
            return Err("ClientFinished does not match its commitment".into());
        }
        let msg = ClientFinished::decode(unwrap(client_finished, CLIENT_FINISH)?.as_slice())
            .map_err(|_| "unreadable ClientFinished")?;
        let peer = decode_key(&msg.public_key.unwrap_or_default())?;
        Ok(agree(&self.secret, &peer, &self.transcript, true))
    }
}

/// Sender side. ClientFinished is fixed first: ClientInit commits to its hash.
pub struct Client {
    secret: EphemeralSecret,
    pub client_init: Vec<u8>,
    pub client_finished: Vec<u8>,
}

impl Default for Client {
    fn default() -> Self {
        let secret = EphemeralSecret::random(&mut OsRng);
        let client_finished = wrap(
            CLIENT_FINISH,
            ClientFinished {
                public_key: Some(encode_key(&secret.public_key())),
            }
            .encode_to_vec(),
        );
        let client_init = wrap(
            CLIENT_INIT,
            ClientInit {
                version: Some(1),
                random: Some(random::<32>().to_vec()),
                cipher_commitments: vec![CipherCommitment {
                    handshake_cipher: Some(P256_SHA512),
                    commitment: Some(Sha512::digest(&client_finished).to_vec()),
                }],
                next_protocol: Some(NEXT_PROTOCOL.into()),
            }
            .encode_to_vec(),
        );
        Self {
            secret,
            client_init,
            client_finished,
        }
    }
}

impl Client {
    pub fn finish(&self, server_init: &[u8]) -> Result<(SecureChannel, String)> {
        let init = ServerInit::decode(unwrap(server_init, SERVER_INIT)?.as_slice())
            .map_err(|_| "unreadable ServerInit")?;
        if init.version != Some(1)
            || init.random.as_ref().map(Vec::len) != Some(32)
            || init.handshake_cipher != Some(P256_SHA512)
        {
            return Err("unsupported ServerInit".into());
        }
        let peer = decode_key(&init.public_key.unwrap_or_default())?;
        let transcript = [self.client_init.as_slice(), server_init].concat();
        Ok(agree(&self.secret, &peer, &transcript, false))
    }
}

fn agree(
    secret: &EphemeralSecret,
    peer: &PublicKey,
    transcript: &[u8],
    server: bool,
) -> (SecureChannel, String) {
    let x = secret.diffie_hellman(peer);
    let shared: [u8; 32] = Sha256::digest(x.raw_secret_bytes()).into();
    derive(&shared, transcript, server)
}

fn derive(shared: &[u8; 32], transcript: &[u8], server: bool) -> (SecureChannel, String) {
    let auth = hkdf(b"UKEY2 v1 auth", shared, transcript);
    let next = hkdf(b"UKEY2 v1 next", shared, transcript);
    let d2d_salt = Sha256::digest(b"D2D");
    let client_key = hkdf(&d2d_salt, &next, b"client");
    let server_key = hkdf(&d2d_salt, &next, b"server");
    let (own, peer) = if server {
        (server_key, client_key)
    } else {
        (client_key, server_key)
    };
    let salt = Sha256::digest(b"SecureMessage");
    let channel = SecureChannel {
        encrypt: hkdf(&salt, &own, b"ENC:2"),
        sign: hkdf(&salt, &own, b"SIG:1"),
        decrypt: hkdf(&salt, &peer, b"ENC:2"),
        verify: hkdf(&salt, &peer, b"SIG:1"),
        sent: 0,
        received: 0,
    };
    (channel, pin(&auth))
}

/// AES-256-CBC then HMAC-SHA256, one counter per direction.
pub struct SecureChannel {
    encrypt: [u8; 32],
    sign: [u8; 32],
    decrypt: [u8; 32],
    verify: [u8; 32],
    sent: i32,
    received: i32,
}

impl SecureChannel {
    pub fn seal(&mut self, frame: Vec<u8>) -> Vec<u8> {
        self.sent += 1;
        let plain = DeviceToDeviceMessage {
            message: Some(frame),
            sequence_number: Some(self.sent),
        }
        .encode_to_vec();
        let iv = random::<16>();
        let body = cbc::Encryptor::<aes::Aes256>::new(&self.encrypt.into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(&plain);
        let metadata = GcmMetadata {
            kind: DEVICE_TO_DEVICE_MESSAGE,
            version: Some(1),
        };
        let header_and_body = HeaderAndBody {
            header: Header {
                signature_scheme: HMAC_SHA256,
                encryption_scheme: AES_256_CBC,
                iv: Some(iv.to_vec()),
                public_metadata: Some(metadata.encode_to_vec()),
            },
            body,
        }
        .encode_to_vec();
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.sign).expect("any HMAC key length");
        mac.update(&header_and_body);
        SecureMessage {
            header_and_body,
            signature: mac.finalize().into_bytes().to_vec(),
        }
        .encode_to_vec()
    }

    pub fn open(&mut self, raw: &[u8]) -> Result<Vec<u8>> {
        let msg = SecureMessage::decode(raw).map_err(|_| "unreadable SecureMessage")?;
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.verify).expect("any HMAC key length");
        mac.update(&msg.header_and_body);
        mac.verify_slice(&msg.signature)
            .map_err(|_| "HMAC verification failed")?;
        let inner = HeaderAndBody::decode(msg.header_and_body.as_slice())
            .map_err(|_| "unreadable SecureMessage body")?;
        let iv: [u8; 16] = inner
            .header
            .iv
            .unwrap_or_default()
            .try_into()
            .map_err(|_| "bad SecureMessage IV")?;
        let plain = cbc::Decryptor::<aes::Aes256>::new(&self.decrypt.into(), &iv.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&inner.body)
            .map_err(|_| "bad SecureMessage padding")?;
        let d2d = DeviceToDeviceMessage::decode(plain.as_slice())
            .map_err(|_| "unreadable device message")?;
        // The counter only ever rises: an older one is a replayed frame.
        let sequence = d2d.sequence_number.unwrap_or_default();
        if sequence <= self.received {
            return Err("replayed Quick Share frame".into());
        }
        self.received = sequence;
        Ok(d2d.message.unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    include!("ukey2_reference.rs");

    fn pair() -> (SecureChannel, SecureChannel) {
        let client = Client::default();
        let server = Server::new(&client.client_init).unwrap();
        let (tx, client_pin) = client.finish(&server.server_init).unwrap();
        let (rx, server_pin) = server.finish(&client.client_finished).unwrap();
        assert_eq!(client_pin, server_pin);
        assert!(client_pin.len() == 4 && client_pin.bytes().all(|b| b.is_ascii_digit()));
        (tx, rx)
    }

    #[test]
    fn both_roles_agree_and_frames_are_ordered_and_authenticated() {
        let (mut a, mut b) = pair();
        let first = a.seal(b"one".to_vec());
        let second = a.seal(b"two".to_vec());
        assert_eq!(b.open(&first).unwrap(), b"one");
        assert_eq!(b.open(&second).unwrap(), b"two");
        assert!(b.open(&first).is_err(), "replay accepted");
        let mut forged = a.seal(b"three".to_vec());
        let last = forged.len() - 1;
        forged[last] ^= 1;
        assert!(b.open(&forged).is_err());
        assert_eq!(a.open(&b.seal(vec![7; 70_000])).unwrap(), vec![7; 70_000]);
    }

    #[test]
    fn a_changed_client_finished_breaks_the_commitment() {
        let client = Client::default();
        let server = Server::new(&client.client_init).unwrap();
        assert!(server.finish(&Client::default().client_finished).is_err());
    }

    #[test]
    fn key_schedule_matches_the_reference() {
        let (server, pin) = derive(&[0x11; 32], b"client-initserver-init", true);
        assert_eq!(pin, REFERENCE_PIN);
        let keys = [server.encrypt, server.sign, server.decrypt, server.verify];
        assert_eq!(keys.map(hex::encode), REFERENCE_KEYS);
    }

    #[test]
    fn coordinates_keep_one_leading_zero() {
        let mut raw = [0xff; 32];
        assert_eq!(encode_coordinate(&raw).len(), 33);
        raw[0] = 0;
        raw[1] = 0x7f;
        let short = encode_coordinate(&raw);
        assert_eq!((short.len(), short[0], short[1]), (32, 0, 0x7f));
        assert_eq!(decode_coordinate(&short).unwrap(), raw);
        assert!(decode_coordinate(&[1; 33]).is_err());
    }
}
