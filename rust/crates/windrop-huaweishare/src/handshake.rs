// SPDX-License-Identifier: GPL-3.0-only
//! From a TCP connection to a shared session key, in both roles, and the
//! messages of the file offer.
use crate::{
    files::Outgoing,
    identity::{encrypt, peer_key, Identity},
    wire::{
        bad, envelope, field, json, open12, open16, open_envelope, parse_json, random, read_frame,
        seal12, seal16, tlv, tlvs, unwrap, write, Frame, Header, Session, MAGIC, PLAIN, RSA,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::{collections::BTreeMap, io, net::Ipv4Addr, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    net::TcpStream,
};

const STEP: Duration = Duration::from_secs(8);
pub const PACKAGE: &str = "ohos.InterConnection.iShare";
const BUS: &str = "IShareEcologyAuthSession";

/// An object as SoftBus sends it: a C string.
pub fn object(value: Value) -> Vec<u8> {
    let mut out = json(&value);
    out.push(0);
    out
}

fn opening(id: &str) -> Vec<u8> {
    object(json!({
        "CODE": 4, "DEVICE_ID": id, "PEER_NETWORK_ID": id, "PKG_NAME": PACKAGE,
        "SRC_BUS_NAME": BUS, "DST_BUS_NAME": BUS, "REQ_ID": "0",
        "API_VERSION": 2, "MTU_SIZE": 39968, "ROUTE_TYPE": 2,
    }))
}

fn content(frame: &Frame, mode: u8) -> io::Result<&[u8]> {
    let content = open_envelope(&frame.payload)?;
    if frame.header.module != 9 || content.mode != mode {
        return Err(bad("unexpected handshake message"));
    }
    Ok(content.body)
}

/// The sender's half.
pub async fn connect(stream: &mut TcpStream, me: &Identity) -> io::Result<Session> {
    let mut step = "session opening";
    connect_inner(stream, me, &mut step)
        .await
        .map_err(|e| send_error(step, e))
}

// Only locally defined stage names and error kinds go to the diagnostic log.
// Keep the original cause in the transfer result, with the stage visible in the UI.
pub(crate) fn send_error(step: &'static str, error: io::Error) -> io::Error {
    eprintln!("Huawei Share send stopped at: {step} ({:?})", error.kind());
    io::Error::new(error.kind(), format!("{step}: {error}"))
}

async fn connect_inner(
    stream: &mut TcpStream,
    me: &Identity,
    step: &mut &'static str,
) -> io::Result<Session> {
    let device_hash = me.device_hash();
    let app = |mode, metadata: &[u8], body: &[u8], sequence| {
        Header::new(9, sequence).pack(&envelope(&device_hash, mode, metadata, body))
    };
    let hello = Header::new(8, 1).pack(&opening(&me.sender_id()));
    write(stream, &hello).await?;
    let opened = read_frame(stream, STEP).await?;
    let accepted = opened.header.module == 8 && opened.header.flags == 1;
    if !accepted || parse_json(&opened.payload)?["CODE"] != 4 {
        return Err(bad("the phone did not open a session"));
    }
    *step = "device capabilities";
    // The kind of computer phones are known to accept.
    let fields: [&[u8]; 4] = [b"1", b"1.0.0", b"15.0", b"AMD64"];
    let fields: Vec<u8> = (1..).zip(fields).flat_map(|(i, v)| tlv(i, v)).collect();
    write(stream, &app(PLAIN, b"", &tlv(2, &fields), 2)).await?;
    let answer = read_frame(stream, STEP).await?;
    let answer = tlvs(content(&answer, PLAIN)?)?;
    let Some(version) = field(&answer, 3) else {
        let says_busy = |v: &[u8]| v.to_ascii_lowercase().windows(4).any(|w| w == b"busy");
        let busy = answer.iter().any(|(_, v)| says_busy(v));
        return Err(bad(if busy {
            "the phone is busy"
        } else {
            "the phone did not answer the capabilities"
        }));
    };
    // The low bit of the version selects the mask function of OAEP.
    let version = field(&tlvs(version)?, 1).unwrap_or_default();
    let sha1 = match std::str::from_utf8(version) {
        Ok("") => false,
        Ok(v) => v.parse::<u32>().map_err(|_| bad("unsupported version"))? & 1 == 1,
        Err(_) => return Err(bad("unsupported version")),
    };

    *step = "peer key exchange";
    write(stream, &app(PLAIN, b"", &tlv(6, &tlv(1, &me.public)), 3)).await?;
    let answer = read_frame(stream, Duration::from_secs(15)).await?;
    let peer = peer_key(unwrap(unwrap(content(&answer, PLAIN)?, 6)?, 2)?)?;
    *step = "session confirmation";
    let (nonce, key) = (random::<16>(), random::<32>());
    let challenge = tlv(6, &tlv(3, &[&nonce[..], &key].concat()));
    let sealed = encrypt(&peer, &challenge, sha1)?;
    write(stream, &app(RSA, &tlv(1, &random::<8>()), &sealed, 4)).await?;
    let answer = read_frame(stream, STEP).await?;
    let answer = me.decrypt(content(&answer, RSA)?, sha1)?;
    let key = open16(&key, &nonce, unwrap(unwrap(&answer, 6)?, 4)?)?;
    let key = key.try_into();
    let key = key.map_err(|_| bad("unexpected session key size"))?;
    Ok(Session { device_hash, key })
}

#[derive(Debug)]
pub struct Offer {
    pub desktop_sender: bool,
    pub count: usize,
    pub total: u64,
}

/// The receiver's half, up to the offer.
pub async fn accept(stream: &mut TcpStream, me: &Identity) -> io::Result<(Session, Offer)> {
    let device_hash = me.device_hash();
    let app = |mode, metadata: &[u8], body: &[u8]| {
        Header::new(9, 0).pack(&envelope(&device_hash, mode, metadata, body))
    };
    let opened = read_frame(stream, Duration::from_secs(4)).await?;
    let request = parse_json(&opened.payload)?;
    if opened.header.module != 8 || request["CODE"] != 4 || request["DST_BUS_NAME"] != BUS {
        return Err(bad("unsupported session"));
    }
    let mut header = Header::new(8, 0);
    header.flags = 1;
    // Lower case, as Huawei's own software answers.
    let hello = header.pack(&opening(&me.udid().to_lowercase()));
    write(stream, &hello).await?;
    let request = read_frame(stream, STEP).await?;
    let caps = unwrap(content(&request, PLAIN)?, 2)?;
    // Desktop senders may wait for our MetaNode after LAN confirmation.
    // Only use this hint for ordering, not to authenticate the peer.
    let desktop_sender = tlvs(caps).is_ok_and(|fields| {
        field(&fields, 2) == Some(b"1.0.0")
            && matches!(
                field(&fields, 4),
                Some(b"AMD64" | b"x86_64" | b"arm64" | b"ARM64")
            )
    });
    write(stream, &app(PLAIN, b"", &tlv(3, &tlv(1, b"")))).await?;
    let request = read_frame(stream, STEP).await?;
    let peer = peer_key(unwrap(unwrap(content(&request, PLAIN)?, 6)?, 1)?)?;
    write(stream, &app(PLAIN, b"", &tlv(6, &tlv(2, &me.public)))).await?;

    let request = read_frame(stream, STEP).await?;
    let challenge = me.decrypt(content(&request, RSA)?, false)?;
    let challenge = unwrap(unwrap(&challenge, 6)?, 3)?;
    let (nonce, key) = challenge
        .split_first_chunk::<16>()
        .and_then(|(n, k)| Some((n, k.try_into().ok()?)))
        .ok_or_else(|| bad("invalid challenge"))?;
    let session = Session {
        device_hash,
        key: random(),
    };
    let sealed = tlv(6, &tlv(4, &seal16(key, nonce, &session.key)));
    let sealed = encrypt(&peer, &sealed, false)?;
    write(stream, &app(RSA, &tlv(1, &random::<8>()), &sealed)).await?;

    let request = read_frame(stream, STEP).await?;
    let offer = session.open_message(&request.payload)?;
    let fields = tlvs(unwrap(&offer, 7)?)?;
    Ok((session, parse_offer(&fields, desktop_sender)?))
}

// The sender repeats the count in field 6 and groups files by extension in
// field 7. Never log the group names or raw metadata, even on malformed input.
fn grouped_count(data: &[u8]) -> Option<u64> {
    let groups: BTreeMap<String, u64> = serde_json::from_slice(data).ok()?;
    groups.values().try_fold(0u64, |sum, &n| {
        if n == 0 { None } else { sum.checked_add(n) }
    })
}

fn parse_offer(fields: &[(usize, &[u8])], desktop_sender: bool) -> io::Result<Offer> {
    let number = |tag| {
        let text = std::str::from_utf8(field(fields, tag)?).ok()?;
        text.parse::<u64>().ok()
    };
    let (count, total) = number(3)
        .zip(number(4))
        .ok_or_else(|| bad("invalid offer"))?;
    let valid = |n: u64| (1..=crate::dfile::MAX_FILES as u64).contains(&n);
    let count = if valid(count) {
        count
    } else {
        // Some folder offers report zero in field 3 (#828). Only accept a
        // corroborated replacement; DFile still has to match count AND bytes.
        let repeated = number(6);
        let grouped = field(fields, 7).and_then(grouped_count);
        let unique = [3, 4, 6, 7].iter().all(|tag| {
            fields.iter().filter(|(t, _)| t == tag).count() == 1
        });
        match (repeated, grouped) {
            (Some(n), Some(sum)) if count == 0 && unique && valid(n) && n == sum => n,
            _ => {
                let tags: Vec<_> = fields.iter().map(|(t, _)| *t).collect();
                return Err(bad(format!(
                    "unsupported number of files (count={count}, total={total}, tags={tags:?}, repeated={repeated:?}, grouped={grouped:?})"
                )));
            }
        }
    };
    Ok(Offer {
        count: count as usize,
        total,
        desktop_sender,
    })
}

// ---- messages ----

const PHOTOS: [&str; 12] = [
    ".jpg", ".jpeg", ".jpe", ".png", ".heic", ".heif", ".avif", ".webp", ".gif", ".bmp", ".tif",
    ".tiff",
];

/// With its dot; empty for `Makefile` and `.profile`.
fn extension(name: &str) -> String {
    let dot = name.rfind('.').filter(|i| *i > 0 && i + 1 < name.len());
    dot.map_or_else(String::new, |i| name[i..].to_lowercase())
}

/// Type 1 is shown as pictures, 3 as files. Field 7 counts extensions; the names
/// come later.
pub fn offer(files: &[Outgoing], name: &str) -> Vec<u8> {
    let mut types = BTreeMap::<String, usize>::new();
    for file in files {
        *types.entry(extension(&file.name)).or_default() += 1;
    }
    let photos = types.keys().all(|e| PHOTOS.contains(&e.as_str()));
    let total: u64 = files.iter().map(|f| f.size).sum();
    let count = files.len().to_string();
    let fields = [
        (1, if photos { "1" } else { "3" }.into()),
        (2, name.as_bytes().to_vec()),
        (3, count.clone().into()),
        (4, total.to_string().into()),
        (5, b"0".to_vec()),
        (6, count.into()),
        (7, json(&json!(types))),
        (16, b"0".to_vec()),
    ];
    let fields = fields.iter().flat_map(|(tag, value)| tlv(*tag, value));
    tlv(7, &fields.collect::<Vec<u8>>())
}

pub fn preview(files: &[Outgoing]) -> Vec<u8> {
    let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
    let unknown = vec![-1; names.len()];
    let times = vec![""; names.len()];
    let dates = json!({"date_added": unknown, "date_taken": unknown, "detail_time": times});
    let mut body = tlv(11, names.join("|").as_bytes());
    body.extend(tlv(13, &json(&dates)));
    tlv(8, &body)
}

/// A one-word control such as `user_confirm`.
pub fn word(tag: usize, text: &str) -> Vec<u8> {
    tlv(1, &tlv(tag, text.as_bytes()))
}

/// True when the other side gave up or said no.
pub fn refused(body: &[u8]) -> bool {
    const WORDS: [&[u8]; 3] = [b"user_reject", b"receiverCancel", b"senderCancel"];
    let commands = tlvs(body).unwrap_or_default();
    commands
        .iter()
        .filter(|f| f.0 == 1)
        .flat_map(|f| tlvs(f.1).unwrap_or_default())
        .any(|(_, value)| WORDS.contains(&value))
}

pub fn logical(address: Ipv4Addr) -> Vec<u8> {
    tlv(10, &tlv(1, address.to_string().as_bytes()))
}

pub const META_INFO: u32 = 0xFFFF_0002;
pub const META_ACK: u32 = 0xFFFF_0008;
pub const META_ACK_TEXT: &[u8] = b"META_DEVICE_INFO_ACK\0";
pub const CHANNEL: u32 = 0xFFFF_0004;

pub fn meta(name: &str, node_id: &str) -> Value {
    json!({"DEVICE_NAME": name, "DEVICE_TYPE_ID": 12, "META_NODE_ID": node_id, "FLAG": 100})
}

pub fn verify_lan(address: Ipv4Addr, port: u16) -> Vec<u8> {
    let address = address.to_string();
    object(json!({"CODE": 3, "P2P_IP": address, "P2P_PORT": port, "PROTOCOL_TYPE": 4}))
}

pub fn port(value: &Value) -> io::Result<u16> {
    let port = value["P2P_PORT"].as_u64();
    port.and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p != 0)
        .ok_or_else(|| bad("invalid channel port"))
}

pub fn channel_key(value: &Value) -> io::Result<[u8; 32]> {
    let key = value["SESSION_KEY"].as_str();
    key.and_then(|k| STANDARD.decode(k).ok()?.try_into().ok())
        .ok_or_else(|| bad("invalid channel key"))
}

/// The byte channel has a shorter frame header than everything else.
pub fn bytes_frame(key: &[u8; 32], plain: &[u8]) -> Vec<u8> {
    let mut nonce = random::<12>();
    nonce[..4].fill(0); // the sequence number
    let sealed = seal12(key, nonce, plain);
    let mut out = MAGIC.to_le_bytes().to_vec();
    out.extend([0; 8]);
    out.extend((sealed.len() as u32).to_le_bytes());
    out.extend(sealed);
    out
}

/// Two photo thumbnails already exceed 64 KiB.
pub const PREVIEW_MTU: u64 = 64 << 20;

pub async fn read_bytes<R>(stream: &mut R, key: &[u8; 32]) -> io::Result<Vec<u8>>
where
    R: AsyncRead + Unpin,
{
    let mut head = [0; 16];
    stream.read_exact(&mut head).await?;
    let word = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let size = u64::from(word(12));
    if word(0) != MAGIC || word(8) != 0 || size > PREVIEW_MTU + 28 {
        return Err(bad("invalid byte channel frame"));
    }
    let mut sealed = Vec::new();
    if stream.take(size).read_to_end(&mut sealed).await? as u64 != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    open12(key, &sealed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_count_requires_matching_secondary_counts() {
        // Use the reported field order, with synthetic file metadata.
        let fields: &[(usize, &[u8])] = &[
            (2, b"private-device"), (3, b"0"), (4, b"15"), (5, b"0"),
            (6, b"3"), (7, br#"{".private":2,"":1}"#), (1, b"3"),
        ];
        let raw: Vec<_> = fields.iter().flat_map(|(t, v)| tlv(*t, v)).collect();
        let parsed = tlvs(&raw).unwrap();
        let offer = parse_offer(&parsed, false).unwrap();
        assert_eq!((offer.count, offer.total, offer.desktop_sender), (3, 15, false));
        let invalid: &[(usize, &[u8])] = &[
            (3, b"65536"), (3, b"bad"), (4, b"-1"), (6, b"4"),
            (6, b"0"), (7, b"{}"), (7, b"invalid"), (7, br#"{".private":0,"":3}"#),
            (7, br#"{"a":18446744073709551615,"b":4}"#),
        ];
        for &(tag, value) in invalid {
            let mut bad = fields.to_vec();
            bad.iter_mut().find(|f| f.0 == tag).unwrap().1 = value;
            let error = parse_offer(&bad, false).unwrap_err().to_string();
            assert!(!error.contains("private"));
        }
        for tag in [3, 4, 6, 7] {
            let mut changed = fields.to_vec();
            changed.retain(|f| f.0 != tag);
            assert!(parse_offer(&changed, false).is_err());
            let mut duplicate = fields.to_vec();
            duplicate.push((tag, b"0"));
            assert!(parse_offer(&duplicate, false).is_err());
        }
        assert!(parse_offer(&[(3, b"0"), (4, b"1"), (6, b"65536"), (7, br#"{"x":65536}"#)], false).is_err());
        assert_eq!(parse_offer(&[(3, b"2"), (4, b"0")], true).unwrap().count, 2);
    }

    #[test]
    fn offers_count_extensions_and_keep_photos_apart() {
        let offer = |names: &[&str]| {
            let file = |name: &&str| Outgoing {
                path: Default::default(),
                name: name.to_string(),
                size: 5,
            };
            let files: Vec<_> = names.iter().map(file).collect();
            let body = offer(&files, "PC");
            let fields = tlvs(unwrap(&body, 7).unwrap()).unwrap();
            let text = |tag| String::from_utf8_lossy(field(&fields, tag).unwrap()).into_owned();
            [text(1), text(3), text(4), text(7)]
        };
        let photos = offer(&["a.JPG", "b.png"]);
        assert_eq!(photos, ["1", "2", "10", r#"{".jpg":1,".png":1}"#]);
        let mixed = offer(&["a.jpg", "Makefile", "b.mp4"]);
        assert_eq!(mixed, ["3", "3", "15", r#"{"":1,".jpg":1,".mp4":1}"#]);
        assert!(refused(&word(1, "user_reject")));
        assert!(!refused(&word(1, "user_confirm")));
    }
}
