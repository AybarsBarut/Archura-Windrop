// SPDX-License-Identifier: GPL-2.0-only
//! Authenticated credential envelope; the platform backend protects only the
//! random data key. This module doesn't choose a platform or offer a fallback.

use ring::{
    aead,
    rand::{SecureRandom, SystemRandom},
};
use std::io;
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"WINDROP-TPC-1\0";
const KEY_LIMIT: usize = 4096;
const DATA_LIMIT: usize = 1024 * 1024;
const TAG_LEN: usize = 16;

type DataKey = Zeroizing<[u8; 32]>;

/// An implementation must bind recoverability to both the Windows user and
/// the local TPM. The envelope itself provides neither property.
pub trait SealDataKey {
    fn seal(&self, key: &[u8; 32]) -> io::Result<Vec<u8>>;
    fn unseal(&self, blob: &[u8]) -> io::Result<DataKey>;
}

/// Fixed purposes prevent authenticated cross-file substitution.
#[derive(Clone, Copy)]
#[repr(u8)]
pub enum Purpose {
    Session = 1,
    AirDropToken,
    ContactsToken,
    ContactsAppPassword,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid TPM credential envelope",
    )
}

fn cipher(key: &DataKey) -> io::Result<aead::LessSafeKey> {
    aead::UnboundKey::new(&aead::AES_256_GCM, key.as_ref())
        .map(aead::LessSafeKey::new)
        .map_err(|_| invalid())
}

pub fn protect(
    backend: &impl SealDataKey,
    purpose: Purpose,
    plaintext: &[u8],
) -> io::Result<Vec<u8>> {
    if plaintext.len() > DATA_LIMIT {
        return Err(invalid());
    }
    let mut key = DataKey::new([0; 32]);
    let mut nonce = [0; 12];
    let rng = SystemRandom::new();
    rng.fill(key.as_mut())
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| io::Error::other("secure random number generation failed"))?;
    let blob = backend.seal(&key)?;
    if blob.is_empty() || blob.len() > KEY_LIMIT {
        return Err(invalid());
    }
    let mut envelope = MAGIC.to_vec();
    envelope.push(purpose as u8);
    envelope.extend_from_slice(&(blob.len() as u16).to_le_bytes());
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&blob);
    let mut data = Zeroizing::new(plaintext.to_vec());
    let tag = cipher(&key)?
        .seal_in_place_separate_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(&envelope),
            data.as_mut_slice(),
        )
        .map_err(|_| invalid())?;
    envelope.extend_from_slice(&data);
    envelope.extend_from_slice(tag.as_ref());
    Ok(envelope)
}

pub fn unprotect(
    backend: &impl SealDataKey,
    purpose: Purpose,
    envelope: &[u8],
) -> io::Result<Zeroizing<Vec<u8>>> {
    let rest = envelope.strip_prefix(MAGIC).ok_or_else(invalid)?;
    let [kind, size_lo, size_hi, rest @ ..] = rest else {
        return Err(invalid());
    };
    if *kind != purpose as u8 {
        return Err(invalid());
    }
    let size = u16::from_le_bytes([*size_lo, *size_hi]) as usize;
    let (nonce, rest) = rest.split_at_checked(12).ok_or_else(invalid)?;
    let (blob, ciphertext) = rest.split_at_checked(size).ok_or_else(invalid)?;
    if !(1..=KEY_LIMIT).contains(&blob.len())
        || !(TAG_LEN..=DATA_LIMIT + TAG_LEN).contains(&ciphertext.len())
    {
        return Err(invalid());
    }
    let key = backend.unseal(blob)?;
    let mut data = Zeroizing::new(ciphertext.to_vec());
    let header = &envelope[..envelope.len() - ciphertext.len()];
    let len = cipher(&key)?
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?,
            aead::Aad::from(header),
            &mut data,
        )
        .map_err(|_| invalid())?
        .len();
    data.truncate(len);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test only envelope serialization, authentication and limits. This
    // fake intentionally does NOT claim to exercise hardware or DPAPI.
    struct TestSeal;
    impl SealDataKey for TestSeal {
        fn seal(&self, key: &[u8; 32]) -> io::Result<Vec<u8>> {
            Ok(key.to_vec())
        }
        fn unseal(&self, blob: &[u8]) -> io::Result<DataKey> {
            Ok(DataKey::new(blob.try_into().map_err(|_| invalid())?))
        }
    }

    #[test]
    fn authenticated_roundtrip_rejects_tampering_and_cross_purpose_reads() {
        let envelope = protect(&TestSeal, Purpose::Session, b"test secret").unwrap();
        assert_eq!(
            &*unprotect(&TestSeal, Purpose::Session, &envelope).unwrap(),
            b"test secret"
        );
        assert!(unprotect(&TestSeal, Purpose::AirDropToken, &envelope).is_err());
        for idx in 0..envelope.len() {
            let mut damaged = envelope.clone();
            damaged[idx] ^= 0x80;
            assert!(unprotect(&TestSeal, Purpose::Session, &damaged).is_err());
            assert!(unprotect(&TestSeal, Purpose::Session, &envelope[..idx]).is_err());
        }
    }

    #[test]
    fn protects_empty_values_but_rejects_oversize_input() {
        let envelope = protect(&TestSeal, Purpose::Session, b"").unwrap();
        assert!(unprotect(&TestSeal, Purpose::Session, &envelope)
            .unwrap()
            .is_empty());
        assert!(protect(&TestSeal, Purpose::Session, &vec![0; DATA_LIMIT + 1]).is_err());
    }
}
