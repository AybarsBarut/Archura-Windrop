// SPDX-License-Identifier: GPL-2.0-only
//! Windows user-scoped TPM primitives for Apple ID Plus.

pub mod envelope;

#[cfg(windows)]
pub mod sealing;
#[cfg(windows)]
pub mod signing;

/// Versioned key-reference file in an AirDrop identity directory.
pub const KEY_REFERENCE: &str = "key.cng-tpm-v1";

/// A reference can name only a key belonging to our application namespace.
/// It never selects a provider or contains a path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyId(String);

impl KeyId {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let id = std::str::from_utf8(bytes).ok()?;
        (id.len() == 32
            && id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .then(|| Self(id.into()))
    }

    pub fn random() -> std::io::Result<Self> {
        use ring::rand::{SecureRandom, SystemRandom};
        let mut random = [0; 16];
        SystemRandom::new()
            .fill(&mut random)
            .map_err(|_| std::io::Error::other("secure random number generation failed"))?;
        Ok(Self(
            random
                .into_iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[cfg(windows)]
    fn windows_label(&self) -> Vec<u16> {
        format!("Windrop.AppleIdPlus.AirDrop.v1.{}\0", self.0)
            .encode_utf16()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_is_canonical_and_cannot_select_arbitrary_cng_keys() {
        let good = b"4f41fa4794e041db96ae5d4d7f45a40c";
        assert_eq!(KeyId::parse(good).unwrap().as_str().as_bytes(), good);
        for bad in [
            b"".as_slice(),
            b"..\\other-provider",
            b"4f41fa4794e041db96ae5d4d7f45a40c\n",
            b"4F41FA4794E041DB96AE5D4D7F45A40C",
            b"4f41fa4794e041db96ae5d4d7f45a40\0",
        ] {
            assert_eq!(KeyId::parse(bad), None);
        }
    }
}
