// SPDX-License-Identifier: GPL-2.0-only
//! Lyra BLE bootstrap framing, independent of the Windows GATT transport.
//! Wire reference: HyperClix transport/ble/frame.rs (MIT).
use std::time::{Duration, Instant};

const HEADER: usize = 8;
const FIRST: u8 = 0x80;
const LAST: u8 = 0x40;
const CRC: u8 = 0x20;
// These limits apply to BLE bootstrap messages, not transferred files.
const LIMIT: usize = 64 * 1024;
const DEADLINE: Duration = Duration::from_secs(10);

pub fn capacity(mtu: u16) -> Result<usize, &'static str> {
    if mtu < 23 {
        return Err("invalid ATT MTU");
    }
    Ok(usize::from(mtu.min(483)) - 3 - HEADER)
}

pub fn fragment(mtu: u16, id: u16, payload: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let size = capacity(mtu)?;
    if payload.len() > LIMIT {
        return Err("bootstrap message too large");
    }
    let count = payload.len().div_ceil(size).max(1);
    let mut frames = Vec::with_capacity(count);
    for n in 0..count {
        let start = n * size;
        let part = &payload[start..payload.len().min(start + size)];
        let len = HEADER + part.len();
        let mut frame = Vec::with_capacity(len);
        frame.extend([0x55, 0xaa]);
        frame.extend((((len as u16) << 4) | HEADER as u16).to_be_bytes());
        frame.extend(id.to_be_bytes());
        frame.push(n as u8);
        let mut flags = 0;
        if n == 0 {
            flags |= FIRST;
        }
        if n + 1 == count {
            flags |= LAST;
        }
        frame.push(flags);
        frame.extend_from_slice(part);
        frames.push(frame);
    }
    Ok(frames)
}

// IEEE CRC-32 for optional incoming trailers; no additional test dependency.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 != 0 { 0xedb88320 } else { 0 };
        }
    }
    !crc
}

struct Partial {
    started: Instant,
    id: u16,
    next: u8,
    data: Vec<u8>,
}

#[derive(Default)]
pub struct Receiver(Option<Partial>);

impl Receiver {
    pub fn feed(&mut self, frame: &[u8], now: Instant) -> Result<Option<Vec<u8>>, &'static str> {
        // A rejected packet discards the partial message, never splice across a gap.
        let pending = self
            .0
            .take()
            .filter(|p| now.duration_since(p.started) < DEADLINE);
        let [0x55, 0xaa, h, l, a, b, seq, flags, ..] = *frame else {
            return Err("header");
        };
        let sizes = u16::from_be_bytes([h, l]) as usize;
        if sizes >> 4 != frame.len() {
            return Err("length");
        }
        let offset = sizes & 15;
        let end = frame.len() - if flags & CRC != 0 { 4 } else { 0 };
        if offset < HEADER || offset > end {
            return Err("bounds");
        }
        if flags & CRC != 0 && crc32(&frame[..end]).to_be_bytes() != frame[end..] {
            return Err("CRC");
        }
        match flags & 3 {
            0 => (),
            1 => {
                self.0 = pending;
                return Ok(None);
            }
            _ => return Err("kind"),
        }
        let id = u16::from_be_bytes([a, b]);
        let mut p = if flags & FIRST != 0 {
            Partial {
                started: now,
                id,
                next: seq,
                data: Vec::new(),
            }
        } else {
            pending.ok_or("no current message")?
        };
        if p.id != id || p.next != seq {
            return Err("sequence");
        }
        if p.data.len() + end - offset > LIMIT {
            return Err("oversize");
        }
        p.data.extend_from_slice(&frame[offset..end]);
        p.next = seq.wrapping_add(1);
        if flags & LAST != 0 {
            return Ok(Some(p.data));
        }
        self.0 = Some(p);
        Ok(None)
    }
}

#[test]
fn wire_and_mtu_boundaries() {
    assert_eq!(
        fragment(23, 0x1234, &[7]).unwrap()[0],
        [0x55, 0xaa, 0, 0x98, 0x12, 0x34, 0, 0xc0, 7]
    );
    assert!(capacity(22).is_err());
    assert_eq!(capacity(517), Ok(472));
    assert!(fragment(247, 0, &vec![0; LIMIT + 1]).is_err());
    for mtu in [23, 247, 483, 517] {
        for len in [0, 12, 13, 472, 473, 4096, LIMIT] {
            let data: Vec<_> = (0..len).map(|v| v as u8).collect();
            let mut rx = Receiver::default();
            let frames = fragment(mtu, 65535, &data).unwrap();
            for (i, f) in frames.iter().enumerate() {
                assert!(f.len() <= usize::from(mtu.min(483)) - 3);
                let result = rx.feed(f, Instant::now()).unwrap();
                assert_eq!(
                    result.as_deref(),
                    (i + 1 == frames.len()).then_some(data.as_slice())
                );
            }
        }
    }
}

#[test]
fn reject_gaps_timeouts_and_bad_lengths() {
    let t = Instant::now();
    let mut rx = Receiver::default();
    let f = fragment(23, 7, &[1; 25]).unwrap();
    for n in 0..f[0].len() {
        assert!(rx.feed(&f[0][..n], t).is_err());
    }
    rx.feed(&f[0], t).unwrap();
    assert!(rx.feed(&f[2], t).is_err());
    assert!(rx.feed(&f[1], t).is_err());
    rx.feed(&f[0], t).unwrap();
    assert!(rx.feed(&f[1], t + DEADLINE).is_err());
    rx.feed(&f[0], t).unwrap();
    let mut wrong = f[1].clone();
    wrong[5] ^= 1;
    assert!(rx.feed(&wrong, t).is_err());
    rx.feed(&f[0], t).unwrap();
    rx.feed(&[0x55, 0xaa, 0, 0x88, 0, 0, 0, 1], t).unwrap();
    rx.feed(&f[1], t).unwrap();
    assert_eq!(rx.feed(&f[2], t).unwrap().unwrap(), [1; 25]);
}

#[test]
fn optional_trailer() {
    assert_eq!(crc32(b"123456789"), 0xcbf43926);
    let mut f = vec![0x55, 0xaa, 0, 0xd8, 0, 1, 0, 0xe0, 42];
    f.extend(crc32(&f).to_be_bytes());
    let mut rx = Receiver::default();
    let t = Instant::now();
    assert_eq!(rx.feed(&f, t), Ok(Some(vec![42])));
    f[8] ^= 1;
    assert_eq!(rx.feed(&f, t), Err("CRC"));
    f[3] = 0xda;
    assert_eq!(rx.feed(&f, t), Err("bounds"));
}
