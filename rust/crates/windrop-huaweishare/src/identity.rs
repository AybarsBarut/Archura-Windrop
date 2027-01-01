// SPDX-License-Identifier: GPL-3.0-only
//! This PC's RSA-2048 Huawei Share identity. Phones remember it after a
//! transfer; it is never a credential for a phone.
use crate::wire::bad;
use hmac::{Hmac, Mac};
use rsa::{
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding},
    traits::PublicKeyParts,
    Oaep, PrivateKey, PublicKey,
};
use sha1::Sha1;
use sha2::Sha256;
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
};

pub struct Identity {
    private: PrivateKey,
    /// SubjectPublicKeyInfo.
    pub public: Vec<u8>,
}

fn hmac(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any key size");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

/// The first 16 bytes of the key are the HMAC key for the whole.
pub fn key_hash(public: &[u8]) -> [u8; 32] {
    hmac(&public[..public.len().min(16)], public)
}

impl Identity {
    pub fn new(private: PrivateKey) -> io::Result<Self> {
        let public = private.to_public_key().to_public_key_der();
        let public = public.map_err(io::Error::other)?.into_vec();
        Ok(Self { private, public })
    }

    /// Takes a few seconds in a debug build.
    pub fn generate() -> io::Result<Self> {
        let key = PrivateKey::new(&mut rsa_rand::rng(), 2048);
        Self::new(key.map_err(io::Error::other)?)
    }

    /// The same file the Python worker used, so phones keep knowing this PC.
    pub fn default_path() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from);
        base.join("windrop").join("huawei").join("identity.pem")
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        if !path.is_file() {
            let made = Self::generate()?;
            if made.save(path)? {
                return Ok(made);
            }
        }
        if path.metadata()?.len() > 8192 {
            return Err(bad("the identity key is too large"));
        }
        let pem = std::fs::read_to_string(path)?;
        let key = PrivateKey::from_pkcs8_pem(&pem).map_err(|_| bad("unreadable identity key"))?;
        if key.size() != 256 {
            return Err(bad("the identity key must be RSA-2048"));
        }
        Self::new(key)
    }

    /// False when another process wrote one first.
    fn save(&self, path: &Path) -> io::Result<bool> {
        let pem = self.private.to_pkcs8_pem(LineEnding::LF);
        let pem = pem.map_err(io::Error::other)?;
        let folder = path.parent().ok_or_else(|| bad("no identity folder"))?;
        std::fs::create_dir_all(folder)?;
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        file.write_all(pem.as_bytes())?;
        match file.persist_noclobber(path) {
            Ok(_) => Ok(true),
            Err(_) if path.is_file() => Ok(false),
            Err(e) => Err(e.error),
        }
    }

    /// The name of this PC in the envelopes.
    pub fn device_hash(&self) -> [u8; 16] {
        let text = hex::encode_upper(&key_hash(&self.public)[..8]);
        text.as_bytes().try_into().expect("8 bytes are 16 digits")
    }
    /// What this PC advertises and answers with.
    pub fn udid(&self) -> String {
        hex::encode_upper(&key_hash(&self.public)[..6])
    }
    /// The same six bytes as little-endian words: what a sender opens with.
    pub fn sender_id(&self) -> String {
        let hash = key_hash(&self.public);
        hash[..6]
            .chunks(2)
            .map(|w| format!("{:02X}{:02X}", w[1], w[0]))
            .collect()
    }
    /// Stable 64-digit MetaNode ID.
    pub fn node_id(&self) -> String {
        let text = [b"anDrop META_NODE_ID\0", self.public.as_slice()].concat();
        hex::encode_upper(hmac(&self.public[..16], &text))
    }

    pub fn decrypt(&self, data: &[u8], sha1: bool) -> io::Result<Vec<u8>> {
        let rng = &mut rsa_rand::rng();
        if sha1 {
            self.private.decrypt_blinded(
                rng,
                Oaep::<rsa_sha2::Sha256, Sha1>::new_with_mgf_hash(),
                data,
            )
        } else {
            self.private
                .decrypt_blinded(rng, Oaep::<rsa_sha2::Sha256>::new(), data)
        }
        .map_err(|_| bad("the RSA message does not open"))
    }
}

/// OAEP always uses SHA-256; the negotiated version selects the mask function.
pub fn peer_key(der: &[u8]) -> io::Result<PublicKey> {
    PublicKey::from_public_key_der(der)
        .ok()
        .filter(|k| k.size() == 256)
        .ok_or_else(|| bad("unsupported peer key"))
}

pub fn encrypt(key: &PublicKey, data: &[u8], sha1: bool) -> io::Result<Vec<u8>> {
    if sha1 {
        key.encrypt(
            &mut rsa_rand::rng(),
            Oaep::<rsa_sha2::Sha256, Sha1>::new_with_mgf_hash(),
            data,
        )
    } else {
        key.encrypt(&mut rsa_rand::rng(), Oaep::<rsa_sha2::Sha256>::new(), data)
    }
    .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_survives_a_restart_and_matches_the_reference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("huawei").join("identity.pem");
        let first = Identity::load(&path).unwrap();
        assert_eq!(Identity::load(&path).unwrap().public, first.public);
        assert_eq!(first.device_hash()[..12], *first.udid().as_bytes());
        let swapped = first.sender_id();
        assert_eq!(swapped[..2], first.udid()[2..4]);
        assert_eq!(first.node_id().len(), 64);
        let public = peer_key(&first.public).unwrap();
        for sha1 in [false, true] {
            let sealed = encrypt(&public, b"key", sha1).unwrap();
            assert_eq!(first.decrypt(&sealed, sha1).unwrap(), b"key");
            assert!(first.decrypt(&sealed, !sha1).is_err());
        }
    }
}
