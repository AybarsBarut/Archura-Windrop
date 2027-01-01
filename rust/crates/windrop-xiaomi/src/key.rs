// SPDX-License-Identifier: GPL-2.0-only
//! ShareMe QR control channel. The legacy cipher is a wire requirement, not a
//! sender identity or an integrity guarantee. Always obtain user consent.
use super::*;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use des::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyInit};
use num_bigint::{BigUint, RandBigInt};
use percent_encoding::{percent_decode_str, utf8_percent_encode, NON_ALPHANUMERIC};
const OID: &[u8] = &[42, 134, 72, 134, 247, 13, 1, 3, 1];

fn take<'a>(bytes: &mut &'a [u8], tag: u8) -> Result<&'a [u8]> {
    if bytes.len() < 2 || bytes[0] != tag {
        return Err("invalid DH tag".into());
    }
    let mut n = bytes[1] as usize;
    *bytes = &bytes[2..];
    if n >= 128 {
        let k = n - 128;
        if !(1..=2).contains(&k) || bytes.len() < k {
            return Err("invalid length".into());
        }
        n = bytes[..k].iter().fold(0, |s, x| s * 256 + *x as usize);
        *bytes = &bytes[k..];
    }
    if n > bytes.len() {
        return Err("truncated DH parameter".into());
    }
    let (v, rest) = bytes.split_at(n);
    *bytes = rest;
    Ok(v)
}
fn tlv(tag: u8, v: &[u8]) -> Vec<u8> {
    let n = v.len();
    let mut buf = match n {
        0..=127 => vec![tag, n as u8],
        128..=255 => vec![tag, 129, n as u8],
        _ => vec![tag, 130, (n >> 8) as u8, n as u8],
    };
    buf.extend_from_slice(v);
    buf
}
fn integer(n: &BigUint) -> Vec<u8> {
    let mut b = n.to_bytes_be();
    if b[0] & 128 != 0 {
        b.insert(0, 0)
    }
    tlv(2, &b)
}
fn public(y: &BigUint, p: &BigUint, g: &BigUint) -> String {
    let params = tlv(48, &[integer(p), integer(g)].concat());
    let alg = tlv(48, &[tlv(6, OID), params].concat());
    let bits = tlv(3, &[vec![0], integer(y)].concat());
    B64.encode(tlv(48, &[alg, bits].concat()))
}
fn exchange(encoded: &str) -> Result<(String, [u8; 8])> {
    if encoded.len() > 4096 {
        return Err("oversized DH key".into());
    }
    let data = B64.decode(encoded)?;
    let mut outer = take(&mut data.as_slice(), 48)?;
    let mut alg = take(&mut outer, 48)?;
    if take(&mut alg, 6)? != OID {
        return Err("unexpected key type".into());
    }
    let mut params = take(&mut alg, 48)?;
    let p = BigUint::from_bytes_be(take(&mut params, 2)?);
    let g = BigUint::from_bytes_be(take(&mut params, 2)?);
    let bits = take(&mut outer, 3)?;
    let mut body = bits.strip_prefix(&[0]).ok_or("bad DH bit string")?;
    let y = BigUint::from_bytes_be(take(&mut body, 2)?);
    let two = BigUint::from(2_u8);
    if !(256..=4096).contains(&p.bits())
        || !p.bit(0)
        || g < two
        || y < two
        || g > &p - &two
        || y > &p - &two
    {
        return Err("invalid DH group".into());
    }
    let private = rand::rngs::OsRng.gen_biguint_range(&two, &(&p - &two));
    let own = g.modpow(&private, &p);
    let shared = y.modpow(&private, &p);
    if own < two || shared < two {
        return Err("invalid DH agreement".into());
    }
    let mut buf = vec![0; (p.bits().div_ceil(8)) as usize];
    let raw = shared.to_bytes_be();
    let offset = buf.len() - raw.len();
    buf[offset..].copy_from_slice(&raw);
    Ok((public(&own, &p, &g), buf[..8].try_into()?))
}
pub fn params(iq: &Value) -> Result<Value> {
    Ok(serde_json::from_str(
        &percent_decode_str(iq["param"].as_str().ok_or("param required")?).decode_utf8()?,
    )?)
}
pub fn handshake(iq: &Value) -> Result<(Value, [u8; 8])> {
    let (pk, key) = exchange(params(iq)?["pk"].as_str().ok_or("pk required")?)?;
    let param = utf8_percent_encode(&json!({"pk":pk}).to_string(), NON_ALPHANUMERIC).to_string();
    Ok((
        json!({"iq":{"type":"set","xmlns":"http://www.xiaomi.com/midrop","action":"send_pk_ack","param":param,
    "profile":iq["profile"].as_i64().unwrap_or(1),"versionCode":iq["versionCode"].as_i64().unwrap_or(34805)}}),
        key,
    ))
}
pub fn encrypt(key: &[u8; 8], packet: &Value) -> String {
    B64.encode(
        ecb::Encryptor::<des::Des>::new(key.into())
            .encrypt_padded_vec_mut::<Pkcs7>(packet.to_string().as_bytes()),
    )
}
pub fn decrypt(key: &[u8; 8], packet: &str) -> Result<Value> {
    let raw = B64.decode(packet)?;
    let msg = ecb::Decryptor::<des::Des>::new(key.into())
        .decrypt_padded_vec_mut::<Pkcs7>(&raw)
        .map_err(|_| "invalid padding")?;
    Ok(serde_json::from_slice(&msg)?)
}
pub fn check() -> Result<()> {
    let p = BigUint::parse_bytes(
        b"ad2da572b49028ecd6e5ac40eeaf0d0a834805ba11e0aaee1357f8177a2190a3",
        16,
    )
    .unwrap();
    let g = BigUint::parse_bytes(
        b"5c6a17022bddf71c64b656da3896a97753af89782888653e6491031f19e46b70",
        16,
    )
    .unwrap();
    let (pk, key) = exchange(&public(&g, &p, &g))?;
    let data = B64.decode(pk)?;
    let mut outer = take(&mut data.as_slice(), 48)?;
    take(&mut outer, 48)?;
    let bits = take(&mut outer, 3)?;
    let bytes = BigUint::from_bytes_be(take(&mut &bits[1..], 2)?).to_bytes_be();
    let mut shared = [0u8; 32];
    shared[32 - bytes.len()..].copy_from_slice(&bytes);
    assert_eq!(key, shared[..8]);
    let ping = json!({"ping":{"id":"测试"}});
    assert_eq!(decrypt(&key, &encrypt(&key, &ping))?, ping);
    Ok(())
}
#[test]
fn known_group() {
    check().unwrap()
}
