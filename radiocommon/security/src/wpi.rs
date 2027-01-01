// SPDX-License-Identifier: GPL-2.0-only
//! WAPI privacy layer for three-address infrastructure data frames. The
//! station owns the link keys, packet numbers, replay windows and buffers.
use cbc_mac::{CbcMac, Mac};
use ofb::cipher::{KeyIvInit, StreamCipher};
use sm4::Sm4;
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

fn crypt(key: &[u8], iv: &[u8; 16], data: &mut [u8]) {
    let mut stream = ofb::Ofb::<Sm4>::new(key.into(), iv.into());
    stream.apply_keystream(data);
}

fn frame_tag(key: &[u8], iv: &[u8; 16], header: &[u8], slot: u8, body: &[u8]) -> [u8; 16] {
    // CBC-MAC over IV, padded pseudohdr and padded MSDU. WPI uses the
    // encrypted PN as its initial chaining value, not the raw packet number.
    let mut aad = [0u8; 48];
    aad[0] = header[0] & 0x8f;
    aad[1] = header[1] & 0xc7;
    aad[2..14].copy_from_slice(&header[4..16]);
    aad[14] = header[22] & 15;
    aad[16..22].copy_from_slice(&header[16..22]);
    let qos = header[0] & 0x80 != 0;
    let pos = if qos {
        aad[28..30].copy_from_slice(&header[24..26]);
        30
    } else {
        28
    };
    aad[pos] = slot;
    aad[pos + 2..pos + 4].copy_from_slice(&(body.len() as u16).to_be_bytes());
    let mut mac = <CbcMac<Sm4> as Mac>::new_from_slice(key).expect("16-byte WPI key");
    mac.update(iv);
    mac.update(&aad[..if qos { 48 } else { 32 }]);
    mac.update(body);
    mac.finalize().into_bytes().into()
}

// Input layout: 802.11 header | slot | reserved | PN[16] | data | MIC[16].
// WAI key announcements, unlike data frames, use a network-order IV.
fn protect(keys: &[u8; 32], frame: &mut [u8], h: usize, receive: bool) -> bool {
    if !matches!(h, 24 | 26 | 30) || frame.len() <= h + 34 || frame.len() > 65535
        || frame[0] & 0x0c != 8 || frame[1] & 0x40 == 0 || frame[1] & 3 == 3
        || frame[h] > 1 || frame[h + 1] != 0
    {
        return false;
    }
    let qos = frame[0] & 0x80 != 0;
    if h != if !qos { 24 } else if frame[1] & 0x80 == 0 { 26 } else { 30 } {
        return false;
    }
    let (header, payload) = frame.split_at_mut(h + 18);
    let mut iv = [0; 16];
    iv.copy_from_slice(&header[h + 2..]);
    iv.reverse();
    if receive {
        crypt(&keys[..16], &iv, payload);
    }
    let (body, tag) = payload.split_at_mut(payload.len() - 16);
    let expected = frame_tag(&keys[16..], &iv, header, header[h], body);
    if receive {
        let valid = bool::from(expected.as_slice().ct_eq(tag));
        if !valid {
            payload.zeroize();
        }
        return valid;
    }
    tag.copy_from_slice(&expected);
    crypt(&keys[..16], &iv, payload);
    true
}

/// # Safety
/// The non-overlapping key and mutable frame buffers must have 32 and len bytes.
#[no_mangle]
pub unsafe extern "C" fn neko_wpi_frame(
    keys: *const [u8; 32], frame: *mut u8, len: usize, h: usize, receive: i32,
) -> i32 {
    if keys.is_null() || frame.is_null() || len > 65535 || !matches!(receive, 0 | 1) {
        return 0;
    }
    let bytes = unsafe { core::slice::from_raw_parts_mut(frame, len) };
    protect(unsafe { &*keys }, bytes, h, receive != 0) as i32
}

/// # Safety
/// All three arguments must point to disjoint 16-byte buffers.
#[no_mangle]
pub unsafe extern "C" fn neko_wai_nmk(
    key: *const [u8; 16], iv: *const [u8; 16], nmk: *mut [u8; 16],
) -> i32 {
    if key.is_null() || iv.is_null() || nmk.is_null() {
        return 0;
    }
    unsafe { crypt(&*key, &*iv, &mut *nmk) };
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sm4_standard_block_and_wai_byte_order() {
        let key = [0x01,0x23,0x45,0x67,0x89,0xab,0xcd,0xef,0xfe,0xdc,0xba,0x98,0x76,0x54,0x32,0x10];
        let mut data = [0; 16];
        crypt(&key, &key, &mut data);
        assert_eq!(data, [0x68,0x1e,0xdf,0x34,0xd2,0x06,0x96,0x5e,0x86,0xb3,0xe9,0x4f,0x53,0x6e,0x42,0x46]);
    }

    #[test]
    fn wpi_frames_and_integrity() {
        let keys = core::array::from_fn(|i| i as u8);
        for h in [24usize, 26, 30] {
            for n in [1usize, 15, 16, 17, 1500] {
                let mut f = vec![0u8; h + 34 + n];
                f[0] = if h == 24 { 8 } else { 0x88 };
                f[1] = if h == 30 { 0xc2 } else { 0x42 };
                f[4..22].copy_from_slice(&core::array::from_fn::<_,18,_>(|i| i as u8 + 2));
                f[h + 2..h + 18].copy_from_slice(&core::array::from_fn::<_,16,_>(|i| i as u8 + 1));
                f[h + 18..h + 18 + n].fill(0x5a);
                let mut wire = f.clone();
                assert!(protect(&keys, &mut wire, h, false));
                // Independent OpenSSL SM4-CBC / SM4-OFB output for an unaligned MSDU.
                if n == 17 && h != 30 {
                    let expected = if h == 24 { [
                        0xf3, 0x60, 0xb7, 0x38, 0xec, 0x28, 0xf3, 0x25, 0xd4, 0xd9, 0xdb,
                        0x02, 0xe3, 0x58, 0x68, 0x67, 0xd0, 0xc1, 0x26, 0x81, 0x1d, 0x4a,
                        0x29, 0x6d, 0xd4, 0x96, 0x81, 0xea, 0xec, 0x7c, 0x7d, 0x8c, 0xd4,
                    ] } else { [
                        0xf3, 0x60, 0xb7, 0x38, 0xec, 0x28, 0xf3, 0x25, 0xd4, 0xd9, 0xdb,
                        0x02, 0xe3, 0x58, 0x68, 0x67, 0xd0, 0xac, 0xc9, 0x1c, 0xf1, 0x94,
                        0xae, 0xd1, 0x37, 0x24, 0x17, 0xe2, 0xf9, 0xcb, 0xec, 0xec, 0xf8,
                    ] };
                    assert_eq!(&wire[h + 18..], &expected);
                }
                for index in [4, 10, 16, h, h + 2, h + 18, wire.len() - 1] {
                    let mut bad = wire.clone();
                    bad[index] ^= 1;
                    assert!(!protect(&keys, &mut bad, h, true));
                    assert!(bad[h + 18..].iter().all(|b| *b == 0));
                }
                wire[1] ^= 8; // retry bit is not authenticated
                assert!(protect(&keys, &mut wire, h, true));
                assert_eq!(wire[h + 18..h + 18 + n], f[h + 18..h + 18 + n]);
            }
        }
    }
}
