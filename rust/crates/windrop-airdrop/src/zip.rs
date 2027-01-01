// SPDX-License-Identifier: GPL-2.0-only
//! The ZIP archives AirDrop carries when a file is 8 GiB or larger.
//!
//! Apple's sender looks at each file's size and, from 2^33 bytes on, sends the
//! whole transfer as `application/zip` in place of a cpio archive, whose size
//! field ends there. The writer lays the archive out as Apple's does: every
//! file deflated (in stored blocks, so nothing is compressed), its sizes after
//! the data, and all sizes and offsets kept modulo 2^32 with no ZIP64 records.
//!
//! The reader is push-based like the cpio one and calls the same sink.
use crate::cpio::{CpioError, Header, Sink, DIRECTORY_MODE, FILE_MODE, MAX_NAME_BYTES};
use crate::dvzip::{inflate, DvzipError};
use flate2::{Crc, Decompress};

pub const CONTENT_TYPE: &str = "application/zip";

const LOCAL: [u8; 4] = *b"PK\x03\x04";
const CENTRAL: [u8; 4] = *b"PK\x01\x02";
const DESCRIPTOR: [u8; 4] = *b"PK\x07\x08";
const END: [u8; 4] = *b"PK\x05\x06";
const END64: [u8; 4] = *b"PK\x06\x06";
const END64_LOCATOR: [u8; 4] = *b"PK\x06\x07";

const LOCAL_BYTES: u64 = 30;
const CENTRAL_BYTES: u64 = 46;
const DESCRIPTOR_BYTES: u64 = 16;
const END_BYTES: u64 = 22;
/// Apple's "UX" field: access time, modification time and, in the local header, the owner.
const UX: u16 = 0x5855;
const UX_LOCAL_BYTES: u64 = 4 + 12;
const UX_CENTRAL_BYTES: u64 = 4 + 8;
const DEFLATED: u16 = 8;
/// The sizes and the checksum follow the data.
const STREAMED: u16 = 8;
const ENCRYPTED: u16 = 1;
/// The largest deflate block stored as is, and what its header takes.
const STORED_BLOCK: usize = 65_535;
const STORED_HEADER: u64 = 5;


fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u32_at(b, at) as u64 | (u32_at(b, at + 4) as u64) << 32
}

fn bad(text: impl Into<String>) -> CpioError {
    CpioError(text.into())
}

/// The data of an extra field, by its ID.
fn extra(mut fields: &[u8], id: u16) -> Option<&[u8]> {
    while fields.len() >= 4 {
        let (found, len) = (u16_at(fields, 0), u16_at(fields, 2) as usize);
        let data = fields.get(4..4 + len)?;
        if found == id {
            return Some(data);
        }
        fields = &fields[4 + len..];
    }
    None
}

/// When the file was changed, from the fields Apple ("UX") or Info-ZIP ("UT") write.
fn modified(fields: &[u8]) -> u64 {
    if let Some(x) = extra(fields, UX).filter(|x| x.len() >= 8) {
        return u32_at(x, 4) as u64;
    }
    match extra(fields, 0x5455) {
        Some(x) if x.len() >= 5 && x[0] & 1 != 0 => u32_at(x, 1) as u64,
        _ => 0,
    }
}

enum Stage {
    /// Collect this many bytes of a record that starts with its signature.
    Signature,
    Record([u8; 4], usize),
    Stored(u64),
    Deflated(Box<Decompress>),
    /// Checksum and sizes after the data, with the 4 bytes of the next record.
    Descriptor(usize),
    Skip(u64),
    Done,
}

/// A push parser. `complete` once the end record is read.
pub struct Parser {
    stage: Stage,
    held: Vec<u8>,
    crc: Crc,
    size: u64,
    /// What the local header says, when the data is not followed by it.
    expected: Option<(u32, u64)>,
    out: Vec<u8>,
    /// Decoded bytes so far.
    pub decoded: u64,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    pub fn new() -> Self {
        Parser {
            stage: Stage::Signature,
            held: Vec::with_capacity(128),
            crc: Crc::new(),
            size: 0,
            expected: None,
            out: vec![0; windrop_transfer::tuning::size("airdrop","zipRead")],
            decoded: 0,
        }
    }

    pub fn complete(&self) -> bool {
        matches!(self.stage, Stage::Done)
    }

    pub fn feed<S: Sink>(&mut self, mut data: &[u8], sink: &mut S) -> Result<(), S::Error>
    where
        S::Error: From<DvzipError>,
    {
        while !data.is_empty() {
            match &mut self.stage {
                Stage::Done => return Ok(()),
                Stage::Skip(left) => {
                    let step = (*left).min(data.len() as u64);
                    data = &data[step as usize..];
                    *left -= step;
                    if *left == 0 {
                        self.stage = Stage::Signature;
                    }
                }
                Stage::Stored(left) => {
                    let step = (*left).min(data.len() as u64) as usize;
                    let (piece, rest) = data.split_at(step);
                    data = rest;
                    *left -= step as u64;
                    let ended = *left == 0;
                    self.crc.update(piece);
                    self.size += step as u64;
                    self.decoded += step as u64;
                    sink.data(piece)?;
                    if ended {
                        self.data_ended(sink)?;
                    }
                }
                Stage::Deflated(z) => {
                    let (crc, size) = (&mut self.crc, &mut self.size);
                    let (used, ended) = inflate::<S::Error>(z, data, &mut self.out, &mut self.decoded, &mut |plain| {
                        crc.update(plain);
                        *size += plain.len() as u64;
                        sink.data(plain)
                    })?;
                    data = &data[used..];
                    if ended {
                        self.data_ended(sink)?;
                    } else if used == 0 {
                        return Err(bad("invalid compressed data").into());
                    }
                }
                Stage::Signature | Stage::Record(..) | Stage::Descriptor(_) => {
                    let want = match self.stage {
                        Stage::Record(_, n) | Stage::Descriptor(n) => n,
                        _ => 4,
                    };
                    let take = (want - self.held.len()).min(data.len());
                    self.held.extend_from_slice(&data[..take]);
                    data = &data[take..];
                    if self.held.len() == want {
                        self.collected(sink)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// A whole record, or enough of one to know how long it is, is in `held`.
    fn collected<S: Sink>(&mut self, sink: &mut S) -> Result<(), S::Error> {
        match self.stage {
            Stage::Signature => {
                let sig = [self.held[0], self.held[1], self.held[2], self.held[3]];
                let bytes = match sig {
                    LOCAL => LOCAL_BYTES,
                    CENTRAL => CENTRAL_BYTES,
                    END => END_BYTES,
                    END64 => 12,
                    END64_LOCATOR => 20,
                    _ => return Err(bad(format!("unsupported zip record {sig:02x?}")).into()),
                };
                self.stage = Stage::Record(sig, bytes as usize);
                Ok(())
            }
            Stage::Record(LOCAL, have) => self.local(have, sink),
            Stage::Record(sig, _) => {
                let h = &self.held;
                let left = match sig {
                    CENTRAL => u16_at(h, 28) as u64 + u16_at(h, 30) as u64 + u16_at(h, 32) as u64,
                    END64 => u64_at(h, 4),
                    END => u16_at(h, 20) as u64,
                    _ => 0,
                };
                self.held.clear();
                // Apple's end record has no comment; nothing after one matters.
                self.stage = match (sig, left) {
                    (END, _) => Stage::Done,
                    (_, 0) => Stage::Signature,
                    _ => Stage::Skip(left),
                };
                Ok(())
            }
            Stage::Descriptor(have) => self.descriptor(have),
            _ => Ok(()),
        }
    }

    fn local<S: Sink>(&mut self, have: usize, sink: &mut S) -> Result<(), S::Error> {
        let h = &self.held;
        let (flags, method) = (u16_at(h, 6), u16_at(h, 8));
        let (name_bytes, extra_bytes) = (u16_at(h, 26) as usize, u16_at(h, 28) as usize);
        let whole = LOCAL_BYTES as usize + name_bytes + extra_bytes;
        if have < whole {
            if name_bytes == 0 || name_bytes > MAX_NAME_BYTES {
                return Err(bad(format!("invalid name length {name_bytes}")).into());
            }
            self.stage = Stage::Record(LOCAL, whole);
            return Ok(());
        }
        if flags & ENCRYPTED != 0 {
            return Err(bad("encrypted zip archive").into());
        }
        let (name, fields) = h[LOCAL_BYTES as usize..].split_at(name_bytes);
        let pathname = String::from_utf8_lossy(name).into_owned();
        let streamed = flags & STREAMED != 0;
        let (mut packed, mut size) = (u32_at(h, 18) as u64, u32_at(h, 22) as u64);
        if let Some(x) = extra(fields, 1) {
            // ZIP64: the sizes that do not fit, the original one first.
            let mut x = x.chunks(8).filter(|c| c.len() == 8).map(|c| u64_at(c, 0));
            for field in [&mut size, &mut packed] {
                if *field == u32::MAX as u64 {
                    *field = x.next().ok_or_else(|| bad("truncated zip64 sizes"))?;
                }
            }
        }
        let mode = if pathname.ends_with('/') { DIRECTORY_MODE } else { FILE_MODE };
        let header = Header {
            pathname: pathname.trim_end_matches('/').to_string(),
            size: if streamed { 0 } else { size },
            mode,
            mtime: modified(fields),
        };
        self.expected = (!streamed).then(|| (u32_at(h, 14), size));
        self.held.clear();
        self.crc.reset();
        self.size = 0;
        sink.entry(&header)?;
        match method {
            0 if !streamed && packed > 0 => self.stage = Stage::Stored(packed),
            // A folder, or an empty file.
            0 if packed == 0 && size == 0 => {
                sink.entry_end()?;
                self.stage = if streamed && mode == FILE_MODE { Stage::Descriptor(20) } else { Stage::Signature };
            }
            DEFLATED => self.stage = Stage::Deflated(Box::new(Decompress::new(false))),
            _ => return Err(bad(format!("unsupported zip method {method}")).into()),
        }
        Ok(())
    }

    fn data_ended<S: Sink>(&mut self, sink: &mut S) -> Result<(), S::Error> {
        self.stage = match self.expected {
            Some((crc, size)) => {
                if self.crc.sum() != crc || self.size != size {
                    return Err(bad("a file in the zip archive is damaged").into());
                }
                Stage::Signature
            }
            None => Stage::Descriptor(DESCRIPTOR_BYTES as usize + 4),
        };
        sink.entry_end()
    }

    /// The sizes are 32-bit numbers in Apple's archives and 64-bit ones in
    /// ZIP64; the record that must follow tells which.
    fn descriptor<E: From<CpioError>>(&mut self, have: usize) -> Result<(), E> {
        let h = &self.held;
        let next = [h[have - 4], h[have - 3], h[have - 2], h[have - 1]];
        let follows = next == LOCAL || next == CENTRAL;
        let long = have != DESCRIPTOR_BYTES as usize + 4;
        let size = if long { u64_at(h, 16) } else { u32_at(h, 12) as u64 };
        let expected = if long { self.size } else { self.size & u32::MAX as u64 };
        if h[..4] == DESCRIPTOR && follows && size == expected && u32_at(h, 4) == self.crc.sum() {
            self.held.clear();
            self.held.extend_from_slice(&next);
            // The next record's signature is here already.
            self.stage = Stage::Record(next, if next == LOCAL { LOCAL_BYTES } else { CENTRAL_BYTES } as usize);
            return Ok(());
        }
        if long {
            return Err(bad("a file in the zip archive is damaged").into());
        }
        self.stage = Stage::Descriptor(28);
        Ok(())
    }
}

fn stored_bytes(size: u64) -> u64 {
    size + size.div_ceil(STORED_BLOCK as u64).max(1) * STORED_HEADER
}

/// How many bytes an archive of files with these names and sizes takes.
pub fn archive_length<'a>(members: impl IntoIterator<Item = (&'a str, u64)>) -> u64 {
    members
        .into_iter()
        .map(|(name, size)| {
            let name = name.len() as u64;
            LOCAL_BYTES + name + UX_LOCAL_BYTES + stored_bytes(size) + DESCRIPTOR_BYTES + CENTRAL_BYTES + name + UX_CENTRAL_BYTES
        })
        .sum::<u64>()
        + END_BYTES
}

/// MS-DOS time and date of a moment; readers use the UX field.
fn dos_time(mtime: u64) -> (u16, u16) {
    let (days, secs) = ((mtime / 86_400) as i64, (mtime % 86_400) as u32);
    // Civil date from days since 1970 (proleptic Gregorian, years from March).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u16;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u16;
    let year = yoe + era * 400 + i64::from(month <= 2);
    if !(1980..=2107).contains(&year) {
        return (0, 0x21);
    }
    let time = (secs / 3600) << 11 | (secs / 60 % 60) << 5 | (secs % 60 / 2);
    (time as u16, (year - 1980) as u16 * 512 + month * 32 + day)
}

/// Writes an archive piece by piece: `member`, its data, and so on, `finish`.
#[derive(Default)]
pub struct Writer {
    written: u64,
    central: Vec<u8>,
    count: u16,
    current: Option<Member>,
}

struct Member {
    name: String,
    offset: u64,
    mtime: u64,
    size: u64,
    left: u64,
    /// Bytes of a block that is not full yet.
    held: Vec<u8>,
    crc: Crc,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append one file's header; its `size` bytes must follow through `data`.
    pub fn member(&mut self, out: &mut Vec<u8>, name: &str, size: u64, mtime: u64) -> Result<(), CpioError> {
        if name.is_empty() || name.len() > MAX_NAME_BYTES {
            return Err(bad(format!("invalid name length {}", name.len())));
        }
        if self.count == u16::MAX {
            return Err(bad("too many files for a zip archive"));
        }
        let before = out.len();
        let (time, date) = dos_time(mtime);
        let stamp = (mtime as u32).to_le_bytes();
        out.extend_from_slice(&LOCAL);
        for field in [20u16, STREAMED, DEFLATED, time, date] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(&[0; 12]);
        for field in [name.len() as u16, UX_LOCAL_BYTES as u16] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(name.as_bytes());
        for field in [UX, 12] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(&stamp);
        out.extend_from_slice(&stamp);
        out.extend_from_slice(&[0xf5, 1, 0, 0]);
        self.current = Some(Member { name: name.into(), offset: self.written, mtime, size, left: size, held: Vec::new(), crc: Crc::new() });
        self.written += (out.len() - before) as u64;
        if size == 0 {
            self.block(&[], out);
        }
        Ok(())
    }

    /// Append some of the current file's bytes. Only whole blocks go out until
    /// the file ends, so `archive_length` holds however the bytes arrive.
    pub fn data(&mut self, mut bytes: &[u8], out: &mut Vec<u8>) {
        let Some(m) = self.current.as_mut() else { return };
        let left = m.left;
        let mut held = std::mem::take(&mut m.held);
        if !held.is_empty() {
            let take = (STORED_BLOCK - held.len()).min(bytes.len());
            held.extend_from_slice(&bytes[..take]);
            bytes = &bytes[take..];
            if held.len() == STORED_BLOCK || held.len() as u64 == left {
                self.block(&held, out);
                held.clear();
            }
        }
        while let Some(m) = self.current.as_ref() {
            if bytes.len() < STORED_BLOCK && (bytes.is_empty() || bytes.len() as u64 != m.left) {
                break;
            }
            let (piece, rest) = bytes.split_at(bytes.len().min(STORED_BLOCK));
            self.block(piece, out);
            bytes = rest;
        }
        if let Some(m) = self.current.as_mut() {
            held.extend_from_slice(bytes);
            m.held = held;
        }
    }

    fn block(&mut self, piece: &[u8], out: &mut Vec<u8>) {
        let Some(m) = self.current.as_mut() else { return };
        let before = out.len();
        m.left -= piece.len() as u64;
        m.crc.update(piece);
        out.push(u8::from(m.left == 0));
        let len = piece.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(piece);
        self.written += (out.len() - before) as u64;
        if m.left == 0 {
            self.close(out);
        }
    }

    fn close(&mut self, out: &mut Vec<u8>) {
        let Some(m) = self.current.take() else { return };
        let packed = self.written - m.offset - LOCAL_BYTES - m.name.len() as u64 - UX_LOCAL_BYTES;
        let sums = [m.crc.sum(), packed as u32, m.size as u32];
        out.extend_from_slice(&DESCRIPTOR);
        for field in sums {
            out.extend_from_slice(&field.to_le_bytes());
        }
        self.written += DESCRIPTOR_BYTES;
        self.count += 1;

        let (time, date) = dos_time(m.mtime);
        let c = &mut self.central;
        c.extend_from_slice(&CENTRAL);
        // Made on Unix, which is what gives the file mode below its meaning.
        for field in [0x0315u16, 20, STREAMED, DEFLATED, time, date] {
            c.extend_from_slice(&field.to_le_bytes());
        }
        for field in sums {
            c.extend_from_slice(&field.to_le_bytes());
        }
        for field in [m.name.len() as u16, UX_CENTRAL_BYTES as u16, 0, 0, 0] {
            c.extend_from_slice(&field.to_le_bytes());
        }
        c.extend_from_slice(&(FILE_MODE << 16).to_le_bytes());
        c.extend_from_slice(&(m.offset as u32).to_le_bytes());
        c.extend_from_slice(m.name.as_bytes());
        for field in [UX, 8] {
            c.extend_from_slice(&field.to_le_bytes());
        }
        c.extend_from_slice(&(m.mtime as u32).to_le_bytes());
        c.extend_from_slice(&(m.mtime as u32).to_le_bytes());
    }

    /// Append the list of files and the end record.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        let offset = self.written as u32;
        out.extend_from_slice(&self.central);
        out.extend_from_slice(&END);
        for field in [0, 0, self.count, self.count] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(&(self.central.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        self.written += self.central.len() as u64 + END_BYTES;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use base64::Engine;

    #[derive(Debug)]
    #[allow(dead_code)]
    struct Failure(String);
    impl From<CpioError> for Failure {
        fn from(e: CpioError) -> Self {
            Failure(e.0)
        }
    }
    impl From<DvzipError> for Failure {
        fn from(e: DvzipError) -> Self {
            Failure(e.0)
        }
    }

    #[derive(Default)]
    struct Collect(Vec<(Header, Vec<u8>)>);
    impl Sink for Collect {
        type Error = Failure;
        fn entry(&mut self, h: &Header) -> Result<(), Failure> {
            self.0.push((h.clone(), Vec::new()));
            Ok(())
        }
        fn data(&mut self, b: &[u8]) -> Result<(), Failure> {
            self.0.last_mut().unwrap().1.extend_from_slice(b);
            Ok(())
        }
        fn entry_end(&mut self) -> Result<(), Failure> {
            Ok(())
        }
    }

    fn read(archive: &[u8], step: usize) -> Result<Collect, Failure> {
        let (mut p, mut c) = (Parser::new(), Collect::default());
        for piece in archive.chunks(step) {
            p.feed(piece, &mut c)?;
        }
        if p.complete() { Ok(c) } else { Err(Failure("truncated".into())) }
    }

    /// Made by macOS 26's own archive copier, the one AirDrop uses.
    pub(crate) fn from_apple() -> Vec<u8> {
        let text = "\
        UEsDBAoAAAAAANcajV0AAAAAAAAAAAAAAAAFABAAZW1wdHlVWAwAhQ8ea4UPHmv1AQAAUEsDBBQACAAIANcajV0AAAAAAAAAAAAAAAANABAA5L\
        it5paHIMOpLnR4dFVYDACFDx5rhQ8ea/UBAAABAgD9/2NuUEsHCMRmA6UHAAAAAgAAAFBLAwQKAAAAAADXGo1duvfrwQUAAAAFAAAABAAAAGxp\
        bmthLnR4dFBLAwQUAAgACACDGCJaAAAAAAAAAAAAAAAABQAQAGEudHh0VVgMACUCdmclAnZn9QEAAAEFAPr/aGVsbG9QSwcIhqYQNgoAAAAFAA\
        AAUEsDBBQACAAIAIMYIloAAAAAAAAAAAAAAAAHABAALl9hLnR4dFVYDAAlAnZnJQJ2Z/UBAAABnwBg/wAFFgcAAgAATWFjIE9TIFggICAgICAg\
        IAACAAAACQAAADIAAABtAAAAAgAAAJ8AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAEFUVFIAAAAAAAAAnwAAAJwAAAADAA\
        AAAAAAAAAAAAAAAAAAAQAAAJwAAAADAAAYY29tLmFwcGxlLm1ldGFkYXRhOnRlc3QAAGFiY1BLBwhraZcbpAAAAJ8AAABQSwMECgAAAAAA1xqN\
        XQAAAAAAAAAAAAAAAAQAEABkaXIvVVgMAIUPHmuFDx5r9QEAAFBLAwQUAAgACACDGCJaAAAAAAAAAAAAAAAACQAQAGRpci9iLnR4dFVYDAAlAn\
        ZnJQJ2Z/UBAAABBgD5/2luc2lkZVBLBwi08v66CwAAAAYAAABQSwECFQMKAAAAAADXGo1dAAAAAAAAAAAAAAAABQAMAAAAAAAAAABApIEAAAAA\
        ZW1wdHlVWAgAhQ8ea4UPHmtQSwECFQMUAAgACADXGo1dxGYDpQcAAAACAAAADQAMAAAAAAAAAABApIEzAAAA5Lit5paHIMOpLnR4dFVYCACFDx\
        5rhQ8ea1BLAQIVAwoAAAAAANcajV269+vBBQAAAAUAAAAEAAAAAAAAAAAAAEDtoYUAAABsaW5rUEsBAhUDFAAIAAgAgxgiWoamEDYKAAAABQAA\
        AAUADAAAAAAAAAAAQKSBrAAAAGEudHh0VVgIACUCdmclAnZnUEsBAhUDFAAIAAgAgxgiWmtplxukAAAAnwAAAAcADAAAAAAAAAAAQKSB+QAAAC\
        5fYS50eHRVWAgAJQJ2ZyUCdmdQSwECFQMKAAAAAADXGo1dAAAAAAAAAAAAAAAABAAMAAAAAAAAAABA7UHiAQAAZGlyL1VYCACFDx5rhQ8ea1BL\
        AQIVAxQACAAIAIMYIlq08v66CwAAAAYAAAAJAAwAAAAAAAAAAECkgRQCAABkaXIvYi50eHRVWAgAJQJ2ZyUCdmdQSwUGAAAAAAcABwC5AQAAZg\
        IAAAAA";
        base64::engine::general_purpose::STANDARD.decode(text).unwrap()
    }

    fn pack(files: &[(&str, &[u8], u64)], step: usize) -> Vec<u8> {
        let (mut w, mut out) = (Writer::new(), Vec::new());
        for (name, data, mtime) in files {
            w.member(&mut out, name, data.len() as u64, *mtime).unwrap();
            for piece in data.chunks(step) {
                w.data(piece, &mut out);
            }
        }
        w.finish(&mut out);
        out
    }

    #[test]
    fn reads_an_archive_apple_made() {
        let archive = from_apple();
        for step in [1, 7, archive.len()] {
            let got = read(&archive, step).unwrap().0;
            let names: Vec<_> = got.iter().map(|(h, d)| (h.pathname.as_str(), h.is_file(), d.len())).collect();
            assert_eq!(
                names,
                [("empty", true, 0), ("中文 é.txt", true, 2), ("link", true, 5), ("a.txt", true, 5), ("._a.txt", true, 159),
                 ("dir", false, 0), ("dir/b.txt", true, 6)]
            );
            assert_eq!(got[3].1, b"hello");
            assert_eq!(got[3].0.mtime, 1_735_787_045);
        }
    }

    #[test]
    fn writes_what_it_foretells_and_reads_it_back() {
        let big: Vec<u8> = (0..300_000u32).map(|i| (i * 7 / 3) as u8).collect();
        let exact = vec![5u8; STORED_BLOCK * 2];
        let files: [(&str, &[u8], u64); 4] = [("一.bin", &big, 1_700_000_000), ("empty", b"", 9), ("exact", &exact, 0), ("z.txt", b"last", 1)];
        let whole = pack(&files, usize::MAX);
        assert_eq!(whole.len() as u64, archive_length(files.map(|(n, d, _)| (n, d.len() as u64))));
        for step in [1, 4096, STORED_BLOCK - 1, STORED_BLOCK, 100_000] {
            assert!(pack(&files, step) == whole, "step {step}");
            let got = read(&whole, step).unwrap().0;
            assert_eq!(got.len(), files.len());
            for ((h, data), (name, want, mtime)) in got.iter().zip(&files) {
                assert!(h.pathname == *name && h.mtime == *mtime && data == want, "{name} step {step}");
            }
        }
    }

    #[test]
    fn refuses_damage_and_truncation() {
        let whole = pack(&[("a", b"some data in a file", 1)], 64);
        for cut in 0..whole.len() {
            assert!(read(&whole[..cut], 16).is_err(), "cut at {cut}");
        }
        let mut damaged = whole.clone();
        let at = damaged.windows(4).position(|w| w == b"some").unwrap();
        damaged[at] ^= 1;
        assert!(read(&damaged, 16).is_err());
        assert!(read(b"070707 not a zip at all.........", 16).is_err());
    }

    #[test]
    fn reads_plain_stored_members_and_zip64_sizes() {
        let data = b"stored as is";
        let mut crc = Crc::new();
        crc.update(data);
        // Sizes up front, in a ZIP64 field.
        let mut a = Vec::from(LOCAL);
        for f in [45u16, 0, 0, 0, 0x21] {
            a.extend_from_slice(&f.to_le_bytes());
        }
        a.extend_from_slice(&crc.sum().to_le_bytes());
        a.extend_from_slice(&[0xff; 8]);
        a.extend_from_slice(&[1, 0, 20, 0, b'x', 1, 0, 16, 0]);
        a.extend_from_slice(&(data.len() as u64).to_le_bytes());
        a.extend_from_slice(&(data.len() as u64).to_le_bytes());
        a.extend_from_slice(data);
        a.extend_from_slice(&END);
        a.extend_from_slice(&[0; 18]);
        let got = read(&a, 5).unwrap().0;
        assert_eq!((got[0].0.size, got[0].1.as_slice()), (12, &data[..]));

        // A descriptor with 64-bit sizes.
        let mut b = pack(&[("y", data, 0)], 64);
        let at = b.windows(4).position(|w| w == DESCRIPTOR).unwrap();
        let sizes: Vec<u8> = [17u64, 12].iter().flat_map(|n| n.to_le_bytes()).collect();
        b.splice(at + 8..at + 16, sizes);
        assert_eq!(read(&b, 3).unwrap().0[0].1, data);
    }

    #[test]
    fn dos_dates() {
        assert_eq!(dos_time(1_735_787_045), (3 << 11 | 4 << 5 | 2, 45 << 9 | 1 << 5 | 2));
        assert_eq!(dos_time(0), (0, 0x21));
    }
}
