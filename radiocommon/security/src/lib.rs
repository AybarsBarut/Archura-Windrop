// SPDX-License-Identifier: GPL-2.0-only
//! Station authentication primitives. No network, disk, or credential storage.
#![cfg_attr(not(test), no_std)]

mod wpi;

use hkdf::Hkdf;
use p256::{
    elliptic_curve::{
        bigint::U256,
        hash2curve::{FromOkm, MapToCurve},
        ops::ReduceNonZero,
        sec1::ToEncodedPoint,
    },
    FieldElement, ProjectivePoint, Scalar,
};
use sha2::Sha256;
use zeroize::Zeroize;

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    extern "C" {
        fn abort() -> !;
    }
    unsafe { abort() }
}

// IEEE 802.11 SAE hash-to-element, group 19. This uses SAE's two distinct
// HKDF labels, not the generic hash_to_curve message expander.
fn password_element(
    ssid: &[u8],
    password: &[u8],
    own: &[u8; 6],
    peer: &[u8; 6],
) -> Option<[u8; 64]> {
    if !(1..=32).contains(&ssid.len()) || password.is_empty() || own == peer {
        return None;
    }
    let seed = Hkdf::<Sha256>::new(Some(ssid), password);
    let map = |label: &[u8]| -> Option<ProjectivePoint> {
        let mut okm = [0u8; 48];
        seed.expand(label, &mut okm).ok()?;
        let point = FieldElement::from_okm((&okm).into()).map_to_curve();
        okm.zeroize();
        Some(point)
    };
    let pt = map(b"SAE Hash to Element u1 P1")? + map(b"SAE Hash to Element u2 P2")?;
    let (high, low) = if own > peer { (own, peer) } else { (peer, own) };
    let mut pair = [0u8; 12];
    pair[..6].copy_from_slice(high);
    pair[6..].copy_from_slice(low);
    let (hash, _) = Hkdf::<Sha256>::extract(None, &pair);
    let factor = <Scalar as ReduceNonZero<U256>>::reduce_nonzero_bytes(&hash);
    let encoded = (pt * factor).to_affine().to_encoded_point(false);
    encoded.as_bytes().get(1..)?.try_into().ok()
}

/// # Safety
/// The input buffers must be readable for the specified byte counts, each
/// address must contain six bytes and out must be a separate 64-byte buffer.
#[no_mangle]
pub unsafe extern "C" fn neko_sae_h2e_19(
    ssid: *const u8,
    ssid_len: usize,
    password: *const u8,
    password_len: usize,
    own: *const [u8; 6],
    peer: *const [u8; 6],
    out: *mut [u8; 64],
) -> i32 {
    if out.is_null() { return 0; }
    unsafe { out.write([0; 64]); }
    if ssid.is_null() || password.is_null() || own.is_null() || peer.is_null()
        || ssid_len > 32 || password_len > 63
    {
        return 0;
    }
    let result = unsafe {
        password_element(
            core::slice::from_raw_parts(ssid, ssid_len),
            core::slice::from_raw_parts(password, password_len),
            &*own,
            &*peer,
        )
    };
    if let Some(mut value) = result {
        unsafe { out.write(value); }
        value.zeroize();
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostap_group_19_vector() {
        // hostap common_module_tests.c, sae_tests: PWE after deriving PT
        // from the concatenation of the example password and identifier.
        let a = [0x00, 0x09, 0x5b, 0x66, 0xec, 0x1e];
        let b = [0x00, 0x0b, 0x6b, 0xd9, 0x02, 0x46];
        let pw = b"mekmitasdigoatpsk4internet";
        let expected = [
            0xc9,0x30,0x49,0xb9,0xe6,0x40,0x00,0xf8,0x48,0x20,0x16,0x49,0xe9,0x99,0xf2,0xb5,
            0xc2,0x2d,0xea,0x69,0xb5,0x63,0x2c,0x9d,0xf4,0xd6,0x33,0xb8,0xaa,0x1f,0x6c,0x1e,
            0x73,0x63,0x4e,0x94,0xb5,0x3d,0x82,0xe7,0x38,0x3a,0x8d,0x25,0x81,0x99,0xd9,0xdc,
            0x1a,0x5e,0xe8,0x26,0x9d,0x06,0x03,0x82,0xcc,0xbf,0x33,0xe6,0x14,0xff,0x59,0xa0,
        ];
        assert_eq!(password_element(b"byteme", pw, &a, &b), Some(expected));
        assert_eq!(password_element(b"byteme", pw, &b, &a), Some(expected));
        assert_ne!(password_element(b"other", pw, &a, &b), Some(expected));
        assert_eq!(password_element(b"", pw, &a, &b), None);
        assert_eq!(password_element(b"byteme", pw, &a, &a), None);
    }
}
