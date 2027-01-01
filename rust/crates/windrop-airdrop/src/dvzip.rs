// SPDX-License-Identifier: GPL-2.0-only
//! The body framing of an AirDrop upload: either one gzip stream (older
//! senders, OpenDrop) or DVZip blocks, each a 4-byte big-endian length whose
//! top bit marks a block stored as is, the others being zlib streams.
//!
//! The decoder is push-based and hands decoded bytes straight to a consumer.
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};

pub const BLOCK_BYTES: usize = 128 * 1024;
pub(crate) const SMALL_BLOCK_BYTES: usize = 64 * 1024;
pub const STORED: u32 = 0x8000_0000;

#[derive(Debug)]
pub struct DvzipError(pub String);
impl std::fmt::Display for DvzipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DvzipError {}

enum Mode {
    Sniff,
    Gzip(Box<Decompress>),
    Blocks,
}

/// Decodes a body as it arrives.
pub struct Decoder {
    mode: Mode,
    held: Vec<u8>,
    block_left: u32,
    block_stored: bool,
    inflater: Option<Box<Decompress>>,
    gzip_done: bool,
    out: Vec<u8>,
    /// Decoded bytes so far.
    pub decoded: u64,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Decoder {
            mode: Mode::Sniff,
            held: Vec::new(),
            block_left: 0,
            block_stored: false,
            inflater: None,
            gzip_done: false,
            out: vec![0; windrop_transfer::tuning::size("airdrop","dvzipRead")],
            decoded: 0,
        }
    }

    /// Whether the body so far ends on a whole stream or block.
    pub fn at_boundary(&self) -> bool {
        match self.mode {
            Mode::Sniff => self.held.is_empty(),
            Mode::Gzip(_) => self.gzip_done,
            Mode::Blocks => self.held.is_empty() && self.block_left == 0,
        }
    }

    pub fn feed<E: From<DvzipError>>(&mut self, mut data: &[u8], emit: &mut impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        if let Mode::Sniff = self.mode {
            let take = (2 - self.held.len()).min(data.len());
            self.held.extend_from_slice(&data[..take]);
            if self.held.len() < 2 { return Ok(()); }
            data = &data[take..];
            if self.held[..] == [0x1f, 0x8b] {
                self.mode = Mode::Gzip(Box::new(Decompress::new_gzip(15)));
                self.held.clear();
                self.feed(&[0x1f, 0x8b], emit)?;
            } else {
                // These two bytes are already the first half of the length.
                self.mode = Mode::Blocks;
            }
            if data.is_empty() { return Ok(()); }
        }
        match &mut self.mode {
            Mode::Gzip(z) => {
                if self.gzip_done && !data.is_empty() {
                    return Err(DvzipError("gzip body has trailing data".into()).into());
                }
                let done = inflate(z, data, &mut self.out, &mut self.decoded, emit)?;
                if done.1 {
                    if done.0 < data.len() {
                        return Err(DvzipError("gzip body has trailing data".into()).into());
                    }
                    self.gzip_done = true;
                }
                Ok(())
            }
            Mode::Blocks => self.blocks(data, emit),
            Mode::Sniff => unreachable!(),
        }
    }

    fn blocks<E: From<DvzipError>>(&mut self, mut data: &[u8], emit: &mut impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        while !data.is_empty() {
            if self.block_left == 0 {
                let need = 4 - self.held.len();
                let take = need.min(data.len());
                self.held.extend_from_slice(&data[..take]);
                data = &data[take..];
                if self.held.len() < 4 {
                    return Ok(());
                }
                let value = u32::from_be_bytes([self.held[0], self.held[1], self.held[2], self.held[3]]);
                self.held.clear();
                self.block_left = value & 0x7fff_ffff;
                self.block_stored = value & STORED != 0;
                // One independent zlib stream per compressed block. Reuse the
                // window, but never its dictionary or checksum between blocks.
                if !self.block_stored && self.block_left > 0 {
                    match &mut self.inflater {
                        Some(z) => z.reset(true),
                        None => self.inflater = Some(Box::new(Decompress::new(true))),
                    }
                }
                continue;
            }
            let take = (self.block_left as usize).min(data.len());
            let piece = &data[..take];
            data = &data[take..];
            self.block_left -= take as u32;
            if self.block_stored {
                self.decoded += piece.len() as u64;
                emit(piece)?;
            } else {
                let z = self.inflater.as_mut().unwrap();
                let (used, ended) = inflate(z, piece, &mut self.out, &mut self.decoded, emit)?;
                if ended && (used < piece.len() || self.block_left > 0) {
                    return Err(DvzipError("compressed block has trailing data".into()).into());
                }
                if self.block_left == 0 {
                    if !ended {
                        return Err(DvzipError("truncated compressed block".into()).into());
                    }
                }
            }
        }
        Ok(())
    }

    /// Check the body ended cleanly.
    pub fn finish(&self) -> Result<(), DvzipError> {
        match self.mode {
            Mode::Sniff if self.held.is_empty() => Ok(()),
            Mode::Sniff => Err(DvzipError("truncated body".into())),
            Mode::Gzip(_) if self.gzip_done => Ok(()),
            Mode::Gzip(_) => Err(DvzipError("truncated gzip body".into())),
            Mode::Blocks if !self.held.is_empty() => Err(DvzipError(format!("truncated DVZip block header: {} bytes", self.held.len()))),
            Mode::Blocks if self.block_left > 0 => Err(DvzipError(format!("truncated block: {} bytes missing", self.block_left))),
            Mode::Blocks => Ok(()),
        }
    }
}

/// Inflate `data`; returns how much input was used and whether the stream ended.
pub(crate) fn inflate<E: From<DvzipError>>(
    z: &mut Decompress,
    mut data: &[u8],
    out: &mut [u8],
    decoded: &mut u64,
    emit: &mut impl FnMut(&[u8]) -> Result<(), E>,
) -> Result<(usize, bool), E> {
    let total = data.len();
    loop {
        let before_in = z.total_in();
        let before_out = z.total_out();
        let status = z
            .decompress(data, out, FlushDecompress::None)
            .map_err(|e| DvzipError(format!("invalid compressed data: {e}")))?;
        let used = (z.total_in() - before_in) as usize;
        let made = (z.total_out() - before_out) as usize;
        data = &data[used..];
        if made > 0 {
            *decoded += made as u64;
            emit(&out[..made])?;
        }
        match status {
            Status::StreamEnd => return Ok((total - data.len(), true)),
            _ if data.is_empty() && made < out.len() => return Ok((total, false)),
            _ if used == 0 && made == 0 => return Ok((total - data.len(), false)),
            _ => {}
        }
    }
}

// The report's thresholds apply to independent blocks, not disk reads or
// HTTP writes. Times here are Windrop measurements: compare ns per input
// byte to ns per wire byte, using completed TLS writes (not remote ACKs).
#[derive(Default)]
struct Costs {
    blocks: u16,
    trials: u16,
    input: u64,
    output: u64,
    cpu_ns: u128,
    wire: u64,
    write_ns: u128,
    writes: u16,
}

impl Costs {
    fn trial(&mut self, input: usize, output: usize, ns: u128) {
        self.trials += 1;
        self.input += input as u64;
        self.output += output as u64;
        self.cpu_ns += ns;
    }

    fn poor_ratio(&self) -> bool {
        self.trials >= 11 && self.output * 5 > self.input * 4
    }

    fn cpu_bound(&self) -> bool {
        self.blocks >= 21 && self.writes >= 2 && self.write_ns != 0 &&
            self.cpu_ns * self.wire as u128 > 2 * self.write_ns * self.input as u128
    }
}

/// Cuts a stream into DVZip blocks, compressing a block only when that makes
/// it smaller, and skipping the attempt on sustained runs of media that do not
/// shrink (re-probing so a mixed archive still compresses).
pub struct Encoder {
    z: Compress,
    scratch: Vec<u8>,
    held: Vec<u8>,
    size: usize,
    costs: Costs,
    cpu_skip: u8,
    streak: u8,
    skip: u8,
}

impl Default for Encoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Encoder {
    pub fn new() -> Self {
        Self::sized(BLOCK_BYTES)
    }

    pub(crate) fn sized(size: usize) -> Self {
        debug_assert!(matches!(size, BLOCK_BYTES | SMALL_BLOCK_BYTES));
        Encoder {
            z: Compress::new(Compression::new(1), true),
            scratch: vec![0; size],
            held: Vec::with_capacity(size),
            size,
            costs: Costs::default(),
            cpu_skip: 0,
            streak: 0,
            skip: 0,
        }
    }

    pub(crate) fn written(&mut self, bytes: usize, elapsed: std::time::Duration) {
        if bytes > 0 && !elapsed.is_zero() {
            self.costs.wire += bytes as u64;
            self.costs.write_ns += elapsed.as_nanos();
            self.costs.writes = self.costs.writes.saturating_add(1);
        }
    }

    /// Limit one pipeline slot to one complete compression block.
    pub(crate) fn room(&self) -> usize { self.size - self.held.len() }

    /// The next full stored block can go from the file straight into a
    /// recycled HTTP frame. Re-check structured data before publishing it.
    pub(crate) fn read_stored(&mut self, f: &mut impl std::io::Read, want: usize,
                              out: &mut Vec<u8>) -> std::io::Result<bool> {
        if !self.held.is_empty() || want != self.size || self.costs.blocks >= 501 ||
            (self.skip == 0 && self.cpu_skip == 0) {
            return Ok(false);
        }
        let at = out.len();
        out.extend_from_slice(&(STORED | want as u32).to_be_bytes());
        out.resize(at + 4 + want, 0);
        f.read_exact(&mut out[at+4..])?;
        if self.skip != 0 && Self::looks_structured(&out[at+4..]) {
            let input = out.split_off(at + 4);
            out.truncate(at);
            self.block(&input, out);
        } else {
            self.costs.blocks += 1;
            self.advance_skip();
        }
        Ok(true)
    }

    fn advance_skip(&mut self) {
        self.skip = self.skip.saturating_sub(1);
        self.cpu_skip = self.cpu_skip.saturating_sub(1);
        if self.skip == 0 && self.cpu_skip == 0 {
            self.costs = Costs::default();
        }
    }

    /// Low-alphabet bytes (metadata, text) are worth a try even mid-skip.
    fn looks_structured(block: &[u8]) -> bool {
        if block.len() < 256 {
            return false;
        }
        let mut set = 0u64;
        for start in [0, block.len() / 3, 2 * block.len() / 3, block.len() - 32] {
            for &b in &block[start..start + 32] {
                set |= 1u64 << (b & 63);
            }
        }
        set.count_ones() < 42
    }

    fn block(&mut self, block: &[u8], out: &mut Vec<u8>) {
        if self.costs.blocks >= 501 {
            self.costs = Costs::default();
            self.cpu_skip = 0;
            self.skip = 0;
            self.streak = 0;
        }
        self.costs.blocks += 1;
        if self.skip > 0 && Self::looks_structured(block) {
            self.skip = 0;
            self.streak = 0;
            self.costs = Costs::default();
        }
        let packed = if self.skip > 0 || self.cpu_skip > 0 {
            self.advance_skip();
            None
        } else {
            let started = std::time::Instant::now();
            self.z.reset();
            let limit = block.len().min(self.scratch.len());
            let r = self.z.compress(block, &mut self.scratch[..limit], FlushCompress::Finish);
            let n = self.z.total_out() as usize;
            let ok = matches!(r, Ok(Status::StreamEnd)) && n < block.len();
            self.costs.trial(block.len(), if ok { n } else { block.len() }, started.elapsed().as_nanos());
            if self.costs.poor_ratio() { self.skip = 32; }
            if self.costs.cpu_bound() { self.cpu_skip = 32; }
            if ok {
                self.streak = 0;
                Some(n)
            } else {
                self.streak = self.streak.saturating_add(1);
                if self.streak >= 4 {
                    self.skip = 32;
                }
                None
            }
        };
        match packed {
            Some(n) => {
                out.extend_from_slice(&(n as u32).to_be_bytes());
                out.extend_from_slice(&self.scratch[..n]);
            }
            None => {
                out.extend_from_slice(&(block.len() as u32 | STORED).to_be_bytes());
                out.extend_from_slice(block);
            }
        }
    }

    /// Take more of the stream; appends whole blocks to `out`.
    pub fn push(&mut self, mut data: &[u8], out: &mut Vec<u8>) {
        if !self.held.is_empty() {
            let take = (self.size - self.held.len()).min(data.len());
            self.held.extend_from_slice(&data[..take]);
            data = &data[take..];
            if self.held.len() < self.size {
                return;
            }
            let held = std::mem::take(&mut self.held);
            self.block(&held, out);
            self.held = held;
            self.held.clear();
        }
        while data.len() >= self.size {
            let (b, rest) = data.split_at(self.size);
            self.block(b, out);
            data = rest;
        }
        self.held.extend_from_slice(data);
    }

    /// Flush the last partial block.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        if !self.held.is_empty() {
            let held = std::mem::take(&mut self.held);
            self.block(&held, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_stored_read_keeps_mixed_content_order() {
        let mut enc = Encoder::new();
        enc.skip = 32;
        let media = (0..BLOCK_BYTES).map(|k| k as u8).collect::<Vec<_>>();
        let text = vec![b'a'; BLOCK_BYTES];
        let mut bytes = Vec::new();
        assert!(enc.read_stored(&mut media.as_slice(), BLOCK_BYTES, &mut bytes).unwrap());
        assert_eq!(bytes.len(), BLOCK_BYTES + 4);
        assert!(enc.read_stored(&mut text.as_slice(), BLOCK_BYTES, &mut bytes).unwrap());
        assert!(bytes.len() < BLOCK_BYTES + 4096);
        assert_eq!(decode(&bytes, 53), [media, text].concat());
    }

    #[test]
    fn ratio_and_time_gates_are_strict() {
        let mut c = Costs::default();
        for _ in 0..10 { c.trial(100, 80, 200); }
        assert!(!c.poor_ratio());
        c.trial(100, 80, 200);
        assert!(!c.poor_ratio());
        c.output += 1;
        assert!(c.poor_ratio());
        c.wire = 100;
        c.writes = 2;
        c.write_ns = 100;
        c.blocks = 21;
        assert!(!c.cpu_bound());
        c.cpu_ns += 1;
        assert!(c.cpu_bound());
        c.blocks = 20;
        assert!(!c.cpu_bound());
    }

    #[test]
    fn recovers_at_window_limit_and_after_media() {
        let mut enc = Encoder::new();
        enc.costs.blocks = 501;
        enc.cpu_skip = 30;
        let mut wire = Vec::new();
        let plain = vec![42; BLOCK_BYTES];
        enc.push(&plain, &mut wire);
        assert_eq!(enc.costs.blocks, 1);
        assert_eq!(enc.cpu_skip, 0);
        enc.skip = 32;
        enc.push(&plain, &mut wire);
        assert_eq!(enc.skip, 0);
        assert!(wire.len() < plain.len());
        assert_eq!(decode(&wire, 1), plain.repeat(2));
    }

    fn decode(body: &[u8], step: usize) -> Vec<u8> {
        let mut d = Decoder::new();
        let mut out = Vec::new();
        for piece in body.chunks(step) {
            d.feed::<DvzipError>(piece, &mut |b| {
                out.extend_from_slice(b);
                Ok(())
            })
            .unwrap();
        }
        d.finish().unwrap();
        assert!(d.at_boundary());
        out
    }

    #[test]
    fn blocks_round_trip() {
        let mut data = Vec::new();
        for i in 0..300_000u32 {
            data.extend_from_slice(&(i % 251).to_le_bytes()[..1]);
        }
        // Incompressible tail.
        let mut x = 12345u64;
        for _ in 0..400_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            data.push(x as u8);
        }
        let mut e = Encoder::new();
        let mut body = Vec::new();
        for piece in data.chunks(7777) {
            e.push(piece, &mut body);
        }
        e.finish(&mut body);
        assert!(body.len() < data.len() + 64);
        for step in [1, 3, 4096, 1 << 20] {
            assert_eq!(decode(&body, step), data);
        }
    }

    #[test]
    fn independent_compressed_blocks_with_stored_gap_and_bad_checksum() {
        let mut enc = Encoder::new();
        let mut bytes = Vec::new();
        enc.push(&[1; BLOCK_BYTES], &mut bytes);
        let first_end = bytes.len();
        bytes.extend_from_slice(&(STORED | 3).to_be_bytes());
        bytes.extend_from_slice(b"xyz");
        enc.push(&[9; BLOCK_BYTES], &mut bytes);
        enc.finish(&mut bytes);
        assert!(first_end < BLOCK_BYTES && bytes.len() < BLOCK_BYTES);
        let expected = [&[1; BLOCK_BYTES][..], b"xyz", &[9; BLOCK_BYTES]].concat();
        assert_eq!(decode(&bytes, 7), expected);
        let mut d = Decoder::new();
        d.feed::<DvzipError>(&bytes[..first_end], &mut |_| Ok(())).unwrap();
        assert!(d.at_boundary());
        *bytes.last_mut().unwrap() ^= 1;
        assert!(d.feed::<DvzipError>(&bytes[first_end..], &mut |_| Ok(())).is_err());
    }

    #[test]
    fn gzip() {
        use std::io::Write;
        let mut g = flate2::write::GzEncoder::new(Vec::new(), Compression::default());
        g.write_all(b"hello hello hello").unwrap();
        let body = g.finish().unwrap();
        assert_eq!(decode(&body, 1), b"hello hello hello");
    }
}
