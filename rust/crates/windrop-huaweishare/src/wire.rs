// SPDX-License-Identifier: GPL-3.0-only
//! SoftBus frames, the seven-bit TLVs of the share protocol and its envelopes.
use aes_gcm::{
    aead::{generic_array::typenum::U16, AeadInPlace, KeyInit, Payload},
    aes::Aes256,
    Aes128Gcm, Aes256Gcm, AesGcm,
};
use rand::RngCore;
use serde_json::Value;
use std::{io, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

pub const MAGIC: u32 = 0xBABE_FACE;
pub const HEADER: usize = 24;
const LIMIT: u32 = 65536;
type Aes256Gcm16 = AesGcm<Aes256, U16>;

pub fn bad(text: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text.into())
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    rand::thread_rng().fill_bytes(&mut out);
    out
}

/// JSON as Python writes it: without spaces, non-ASCII characters escaped.
pub fn json(value: &Value) -> Vec<u8> {
    let mut out = String::new();
    for c in value.to_string().chars() {
        if c.is_ascii() {
            out.push(c);
            continue;
        }
        for unit in c.encode_utf16(&mut [0; 2]) {
            out.push_str(&format!("\\u{unit:04x}"));
        }
    }
    out.into_bytes()
}

/// Parses an object that may end in a C string terminator.
pub fn parse_json(data: &[u8]) -> io::Result<Value> {
    let end = data.iter().rposition(|b| *b != 0).map_or(0, |i| i + 1);
    let value: Value = serde_json::from_slice(&data[..end])?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(bad("expected a JSON object"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub magic: u32,
    pub module: u32,
    pub sequence: u64,
    pub flags: u32,
}

impl Header {
    pub fn new(module: u32, sequence: u64) -> Self {
        Self {
            magic: MAGIC,
            module,
            sequence,
            flags: 0,
        }
    }

    pub fn pack(&self, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER + payload.len());
        out.extend(self.magic.to_le_bytes());
        out.extend(self.module.to_le_bytes());
        out.extend(self.sequence.to_le_bytes());
        out.extend(self.flags.to_le_bytes());
        out.extend((payload.len() as u32).to_le_bytes());
        out.extend(payload);
        out
    }

    /// The header and the payload length it announces.
    fn unpack(data: &[u8]) -> Option<(Self, u32)> {
        let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
        let header = Self {
            magic: word(0)?,
            module: word(4)?,
            sequence: u64::from_le_bytes(data.get(8..16)?.try_into().ok()?),
            flags: word(16)?,
        };
        Some((header, word(20)?))
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub header: Header,
    pub payload: Vec<u8>,
}

pub async fn read_frame<R: AsyncRead + Unpin>(stream: &mut R, wait: Duration) -> io::Result<Frame> {
    let read = async {
        let mut raw = [0; HEADER];
        stream.read_exact(&mut raw).await?;
        let (header, size) = Header::unpack(&raw).ok_or_else(|| bad("invalid frame header"))?;
        if header.magic != MAGIC || size > LIMIT {
            return Err(bad("invalid frame header"));
        }
        let mut payload = vec![0; size as usize];
        stream.read_exact(&mut payload).await?;
        Ok(Frame { header, payload })
    };
    timeout(wait, read)
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

pub async fn write<W: AsyncWrite + Unpin>(stream: &mut W, data: &[u8]) -> io::Result<()> {
    timeout(Duration::from_secs(10), stream.write_all(data))
        .await
        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// Seven-bit groups, low first, with the top bit marking the last byte: the
/// opposite of protobuf.
pub fn varint(mut value: usize) -> Vec<u8> {
    debug_assert!(value < 1 << 28);
    let mut out = Vec::new();
    while value >= 128 {
        out.push((value & 127) as u8);
        value >>= 7;
    }
    out.push(value as u8 | 128);
    out
}

fn read_varint(data: &mut &[u8]) -> io::Result<usize> {
    let mut value = 0;
    for shift in (0..28).step_by(7) {
        let (byte, rest) = data.split_first().ok_or_else(|| bad("truncated varint"))?;
        *data = rest;
        value |= usize::from(byte & 127) << shift;
        if byte & 128 != 0 {
            return Ok(value);
        }
    }
    Err(bad("oversized varint"))
}

fn read_sized<'a>(data: &mut &'a [u8]) -> io::Result<&'a [u8]> {
    let size = read_varint(data)?;
    if size > data.len() {
        return Err(bad("truncated field"));
    }
    let (value, rest) = data.split_at(size);
    *data = rest;
    Ok(value)
}

pub fn tlv(tag: usize, value: &[u8]) -> Vec<u8> {
    let mut out = varint(tag);
    out.extend(varint(value.len()));
    out.extend(value);
    out
}

pub fn tlvs(mut data: &[u8]) -> io::Result<Vec<(usize, &[u8])>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        if out.len() >= 32 {
            return Err(bad("too many fields"));
        }
        let tag = read_varint(&mut data)?;
        out.push((tag, read_sized(&mut data)?));
    }
    Ok(out)
}

/// The value of the only field, which must have this tag.
pub fn unwrap(data: &[u8], tag: usize) -> io::Result<&[u8]> {
    match tlvs(data)?.as_slice() {
        [(found, value)] if *found == tag => Ok(value),
        _ => Err(bad("unexpected field")),
    }
}

pub fn field<'a>(fields: &[(usize, &'a [u8])], tag: usize) -> Option<&'a [u8]> {
    fields.iter().find(|f| f.0 == tag).map(|f| f.1)
}

/// How the body of an envelope is protected.
pub const PLAIN: u8 = 0;
pub const AES: u8 = 2;
pub const RSA: u8 = 3;

pub fn envelope(device_hash: &[u8; 16], mode: u8, metadata: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = device_hash.to_vec();
    out.extend([0x81, 0xe5, 0x80 | mode]); // version 1, protocol 101
    out.extend(varint(metadata.len()));
    out.extend(metadata);
    out.extend(varint(body.len()));
    out.extend(body);
    out
}

pub struct Envelope<'a> {
    pub mode: u8,
    pub metadata: &'a [u8],
    pub body: &'a [u8],
}

pub fn open_envelope(payload: &[u8]) -> io::Result<Envelope<'_>> {
    let mut rest = payload.get(16..).ok_or_else(|| bad("truncated envelope"))?;
    if (read_varint(&mut rest)?, read_varint(&mut rest)?) != (1, 101) {
        return Err(bad("unsupported envelope"));
    }
    let mode = read_varint(&mut rest)? as u8;
    let metadata = read_sized(&mut rest)?;
    let body = read_sized(&mut rest)?;
    if !rest.is_empty() {
        return Err(bad("invalid envelope length"));
    }
    Ok(Envelope {
        mode,
        metadata,
        body,
    })
}

macro_rules! seal {
    ($cipher:ty, $key:expr, $nonce:expr, $aad:expr, $data:expr) => {{
        let mut out = $data.to_vec();
        let cipher = <$cipher>::new_from_slice($key).expect("key size");
        cipher
            .encrypt_in_place($nonce.into(), $aad, &mut out)
            .expect("in-memory encryption");
        out
    }};
}
macro_rules! open {
    ($cipher:ty, $key:expr, $nonce:expr, $aad:expr, $data:expr) => {{
        use aes_gcm::aead::Aead;
        let cipher = <$cipher>::new_from_slice($key).expect("key size");
        let payload = Payload {
            msg: $data,
            aad: $aad,
        };
        cipher
            .decrypt($nonce.into(), payload)
            .map_err(|_| bad("integrity check failed"))
    }};
}

pub type Key = [u8; 32];

/// Application messages carry a 16-byte nonce.
pub fn seal16(key: &Key, nonce: &[u8; 16], data: &[u8]) -> Vec<u8> {
    seal!(Aes256Gcm16, key, nonce, b"", data)
}
pub fn open16(key: &Key, nonce: &[u8; 16], data: &[u8]) -> io::Result<Vec<u8>> {
    open!(Aes256Gcm16, key, nonce, b"", data)
}

/// Channel messages: the 12-byte nonce comes first.
pub fn seal12(key: &Key, nonce: [u8; 12], data: &[u8]) -> Vec<u8> {
    let mut out = nonce.to_vec();
    out.extend(seal!(Aes256Gcm, key, &nonce, b"", data));
    out
}
pub fn open12(key: &Key, data: &[u8]) -> io::Result<Vec<u8>> {
    let (nonce, sealed) = data
        .split_first_chunk::<12>()
        .ok_or_else(|| bad("truncated channel frame"))?;
    open!(Aes256Gcm, key, nonce, b"", sealed)
}

/// DFile uses the first half of its key and puts the nonce last.
pub fn seal_dfile(key: &Key, data: &[u8]) -> Vec<u8> {
    let nonce = random::<12>();
    let mut out = seal!(Aes128Gcm, &key[..16], &nonce, &[b'A'; 64], data);
    out.extend(nonce);
    out
}
pub fn open_dfile(key: &Key, data: &[u8]) -> io::Result<Vec<u8>> {
    let (sealed, nonce) = data
        .split_last_chunk::<12>()
        .ok_or_else(|| bad("truncated DFile frame"))?;
    open!(Aes128Gcm, &key[..16], nonce, &[b'A'; 64], sealed)
}

/// What both sides know after the handshake.
#[derive(Clone)]
pub struct Session {
    pub device_hash: [u8; 16],
    pub key: Key,
}

impl Session {
    /// An application message without its frame header.
    pub fn message(&self, body: &[u8]) -> Vec<u8> {
        let nonce = random::<16>();
        let sealed = seal16(&self.key, &nonce, body);
        envelope(&self.device_hash, AES, &tlv(1, &nonce), &sealed)
    }

    pub fn open_message(&self, payload: &[u8]) -> io::Result<Vec<u8>> {
        let sealed = open_envelope(payload)?;
        if sealed.mode != AES {
            return Err(bad("expected an encrypted message"));
        }
        let nonce = unwrap(sealed.metadata, 1)?;
        if let Ok(nonce) = nonce.try_into() {
            open16(&self.key, nonce, sealed.body)
        } else if nonce.len() == 12 {
            open12(&self.key, &[nonce, sealed.body].concat())
        } else {
            Err(bad("unexpected nonce size"))
        }
    }

    /// An application message in a frame.
    pub fn app(&self, body: &[u8], sequence: u64) -> Vec<u8> {
        Header::new(9, sequence).pack(&self.message(body))
    }

    /// A SoftBus channel message without the outer frame.
    pub fn inner(&self, header: Header, plain: &[u8]) -> Vec<u8> {
        header.pack(&seal12(&self.key, random(), plain))
    }
    pub fn channel(&self, header: Header, plain: &[u8], sequence: u64) -> Vec<u8> {
        Header::new(21, sequence).pack(&self.inner(header, plain))
    }

    pub fn open_inner(&self, data: &[u8]) -> io::Result<(Header, Vec<u8>)> {
        let (header, size) = Header::unpack(data).ok_or_else(|| bad("truncated channel frame"))?;
        if size as usize != data.len() - HEADER {
            return Err(bad("invalid channel length"));
        }
        Ok((header, open12(&self.key, &data[HEADER..])?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_end_with_the_marked_byte() {
        assert_eq!(varint(0), [0x80]);
        assert_eq!(varint(101), [0xe5]);
        assert_eq!(varint(300), [0x2c, 0x82]);
        let mut data: &[u8] = &[0x2c, 0x82, 7];
        assert_eq!((read_varint(&mut data).unwrap(), data), (300, &[7][..]));
        assert!(read_varint(&mut &[1, 1, 1, 1, 0x81][..]).is_err());
        assert!(
            tlvs(&[0x81, 0x85, 1]).is_err(),
            "field longer than the data"
        );
    }

    #[test]
    fn messages_are_authenticated() {
        let session = Session {
            device_hash: *b"0123456789ABCDEF",
            key: [7; 32],
        };
        let mut sealed = session.message(b"hello");
        assert_eq!(session.open_message(&sealed).unwrap(), b"hello");
        *sealed.last_mut().unwrap() ^= 1;
        assert!(session.open_message(&sealed).is_err());
        let inner = session.inner(Header::new(6, 9), b"x");
        let (header, plain) = session.open_inner(&inner).unwrap();
        assert_eq!((header, plain.as_slice()), (Header::new(6, 9), &b"x"[..]));
    }

    #[test]
    fn json_is_ascii() {
        let value = serde_json::json!({"a":"中😀"});
        assert_eq!(json(&value), br#"{"a":"\u4e2d\ud83d\ude00"}"#);
        assert_eq!(parse_json(b"{\"a\":1}\0").unwrap()["a"], 1);
        assert!(parse_json(b"[]").is_err());
    }
}
