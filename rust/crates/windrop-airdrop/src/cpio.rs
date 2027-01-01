// SPDX-License-Identifier: GPL-2.0-only
//! The cpio archives AirDrop carries: the portable ASCII format (070707) and
//! the two "new ASCII" formats (070701, 070702) are read, the portable one is
//! written.
//!
//! Reading is push-based: bytes are fed as they come off the wire (already
//! decompressed) and the parser calls back into a sink, so nothing is ever
//! buffered to a temporary file.

pub const TRAILER: &str = "TRAILER!!!";
pub const MAX_NAME_BYTES: usize = 4096;
pub const RECORD_BYTES: u64 = 512;
pub const FILE_MODE: u32 = 0o100644;
pub const DIRECTORY_MODE: u32 = 0o040755;
const PORTABLE_MAGIC: &[u8; 6] = b"070707";
/// The size field has 11 octal digits: the largest member is one byte under 8 GiB.
pub const MAX_PORTABLE_BYTES: u64 = 8u64.pow(11) - 1;

#[derive(Debug)]
pub struct CpioError(pub String);

impl std::fmt::Display for CpioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CpioError {}

/// One member's header.
#[derive(Debug, Clone)]
pub struct Header {
    pub pathname: String,
    pub size: u64,
    pub mode: u32,
    pub mtime: u64,
}

impl Header {
    pub fn is_file(&self) -> bool {
        self.mode & 0o170000 == 0o100000
    }
}

/// What the parser tells about the archive as it goes.
pub trait Sink {
    type Error: From<CpioError>;
    fn entry(&mut self, header: &Header) -> Result<(), Self::Error>;
    fn data(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
    fn entry_end(&mut self) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy)]
enum Layout {
    Portable,
    NewAscii,
}

impl Layout {
    fn rest_bytes(self) -> usize {
        match self {
            Layout::Portable => 70,
            Layout::NewAscii => 104,
        }
    }
    fn header_bytes(self) -> u64 {
        6 + self.rest_bytes() as u64
    }
    fn padding(self, length: u64) -> u64 {
        match self {
            Layout::Portable => 0,
            Layout::NewAscii => (4 - length % 4) % 4,
        }
    }
}

fn number(field: &[u8], base: u32) -> Result<u64, CpioError> {
    let text = std::str::from_utf8(field).map_err(|_| CpioError("invalid header field".into()))?;
    u64::from_str_radix(text.trim(), base).map_err(|_| CpioError(format!("invalid header field {text:?}")))
}

enum Stage {
    Magic,
    Rest(Layout),
    Name(Layout, u64, u32, u64, usize),
    HeadPad(u64, u64, Layout),
    Data(u64, Layout, u64),
    DataPad(u64),
    Trailer,
}

/// A push parser. `complete` once the trailer is read and the last 512-byte
/// record is filled.
pub struct Parser {
    stage: Stage,
    held: Vec<u8>,
    consumed: u64,
    trailer_seen: bool,
    members: u64,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

impl Parser {
    pub fn new() -> Self {
        Parser { stage: Stage::Magic, held: Vec::with_capacity(128), consumed: 0, trailer_seen: false, members: 0 }
    }

    pub fn complete(&self) -> bool {
        self.trailer_seen && self.consumed.is_multiple_of(RECORD_BYTES)
    }

    pub fn trailer_seen(&self) -> bool {
        self.trailer_seen
    }

    pub fn members(&self) -> u64 {
        self.members
    }

    /// Bytes of the archive consumed so far.
    pub fn consumed(&self) -> u64 {
        self.consumed
    }

    fn want(&self) -> usize {
        match self.stage {
            Stage::Magic => 6,
            Stage::Rest(l) => l.rest_bytes(),
            Stage::Name(_, _, _, _, n) => n,
            _ => 0,
        }
    }

    pub fn feed<S: Sink>(&mut self, mut data: &[u8], sink: &mut S) -> Result<(), S::Error> {
        self.consumed += data.len() as u64;
        while !data.is_empty() {
            match self.stage {
                Stage::Trailer => return Ok(()),
                Stage::HeadPad(left, size, layout) => {
                    let step = left.min(data.len() as u64);
                    data = &data[step as usize..];
                    if left == step {
                        self.start_data(size, layout, sink)?;
                    } else {
                        self.stage = Stage::HeadPad(left - step, size, layout);
                    }
                }
                Stage::Data(left, layout, size) => {
                    let step = left.min(data.len() as u64) as usize;
                    sink.data(&data[..step])?;
                    data = &data[step..];
                    let left = left - step as u64;
                    if left == 0 {
                        sink.entry_end()?;
                        let pad = layout.padding(size);
                        self.stage = if pad == 0 { Stage::Magic } else { Stage::DataPad(pad) };
                    } else {
                        self.stage = Stage::Data(left, layout, size);
                    }
                }
                Stage::DataPad(left) => {
                    let step = left.min(data.len() as u64);
                    data = &data[step as usize..];
                    self.stage = if left == step { Stage::Magic } else { Stage::DataPad(left - step) };
                }
                _ => {
                    let want = self.want();
                    let take = (want - self.held.len()).min(data.len());
                    self.held.extend_from_slice(&data[..take]);
                    data = &data[take..];
                    if self.held.len() == want {
                        let held = std::mem::take(&mut self.held);
                        self.step(&held, sink)?;
                        self.held = held;
                        self.held.clear();
                    }
                }
            }
        }
        Ok(())
    }

    fn step<S: Sink>(&mut self, held: &[u8], sink: &mut S) -> Result<(), S::Error> {
        match self.stage {
            Stage::Magic => {
                let layout = match held {
                    b"070707" => Layout::Portable,
                    b"070701" | b"070702" => Layout::NewAscii,
                    _ => return Err(CpioError(format!("unsupported cpio magic {:?}", String::from_utf8_lossy(held))).into()),
                };
                self.stage = Stage::Rest(layout);
            }
            Stage::Rest(layout) => {
                let (mode, name_bytes, size, mtime) = match layout {
                    Layout::Portable => (
                        number(&held[12..18], 8)?,
                        number(&held[53..59], 8)?,
                        number(&held[59..70], 8)?,
                        number(&held[42..53], 8)?,
                    ),
                    Layout::NewAscii => (
                        number(&held[8..16], 16)?,
                        number(&held[88..96], 16)?,
                        number(&held[48..56], 16)?,
                        number(&held[40..48], 16)?,
                    ),
                };
                if name_bytes == 0 || name_bytes as usize > MAX_NAME_BYTES {
                    return Err(CpioError(format!("invalid name length {name_bytes}")).into());
                }
                self.stage = Stage::Name(layout, size, mode as u32, mtime, name_bytes as usize);
            }
            Stage::Name(layout, size, mode, mtime, name_bytes) => {
                let raw = held.split(|&b| b == 0).next().unwrap_or(held);
                let name = String::from_utf8_lossy(raw).into_owned();
                let head_pad = layout.padding(layout.header_bytes() + name_bytes as u64);
                if name == TRAILER {
                    self.trailer_seen = true;
                    self.stage = Stage::Trailer;
                    return Ok(());
                }
                self.members += 1;
                sink.entry(&Header { pathname: name, size, mode, mtime })?;
                if head_pad > 0 {
                    self.stage = Stage::HeadPad(head_pad, size, layout);
                } else {
                    self.start_data(size, layout, sink)?;
                }
                return Ok(());
            }
            _ => {}
        }
        Ok(())
    }
}

impl Parser {
    fn start_data<S: Sink>(&mut self, size: u64, layout: Layout, sink: &mut S) -> Result<(), S::Error> {
        if size == 0 {
            sink.entry_end()?;
            let pad = layout.padding(0);
            self.stage = if pad == 0 { Stage::Magic } else { Stage::DataPad(pad) };
        } else {
            self.stage = Stage::Data(size, layout, size);
        }
        Ok(())
    }
}

fn portable_header(out: &mut Vec<u8>, name: &str, number: u64, mode: u32, size: u64, mtime: u64) -> Result<(), CpioError> {
    let raw_len = name.len() + 1;
    if raw_len > MAX_NAME_BYTES {
        return Err(CpioError(format!("invalid name length {raw_len}")));
    }
    if size > MAX_PORTABLE_BYTES {
        return Err(CpioError(format!("{name} is too large for a cpio archive")));
    }
    out.extend_from_slice(PORTABLE_MAGIC);
    // Device, inode, mode, owner, group, links, device type, time, sizes.
    for field in [0u64, number & 0o777777, mode as u64, 0, 0, 1, 0] {
        out.extend_from_slice(format!("{field:06o}").as_bytes());
    }
    out.extend_from_slice(format!("{:011o}{:06o}{:011o}", mtime & 0o77777777777, raw_len, size).as_bytes());
    out.extend_from_slice(name.as_bytes());
    out.push(0);
    Ok(())
}

pub fn header_len(name: &str) -> u64 {
    76 + name.len() as u64 + 1
}

/// How many bytes a portable archive of members with these names and sizes takes.
pub fn archive_length<'a>(members: impl IntoIterator<Item = (&'a str, u64)>) -> u64 {
    let mut written: u64 = members.into_iter().map(|(n, s)| header_len(n) + s).sum();
    written += header_len(TRAILER);
    written + (RECORD_BYTES - written % RECORD_BYTES) % RECORD_BYTES
}

/// Writes a portable archive piece by piece.
pub struct Writer {
    written: u64,
    number: u64,
}

impl Default for Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Writer {
    pub fn new() -> Self {
        Writer { written: 0, number: 0 }
    }

    /// Append one member's header; its `size` bytes of data must follow.
    pub fn member(&mut self, out: &mut Vec<u8>, name: &str, mode: u32, size: u64, mtime: u64) -> Result<(), CpioError> {
        self.number += 1;
        let before = out.len();
        portable_header(out, name, self.number, mode, size, mtime)?;
        self.written += (out.len() - before) as u64 + size;
        Ok(())
    }

    /// Append the trailer and its padding.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), CpioError> {
        let before = out.len();
        portable_header(out, TRAILER, 0, 0, 0, 0)?;
        self.written += (out.len() - before) as u64;
        let pad = (RECORD_BYTES - self.written % RECORD_BYTES) % RECORD_BYTES;
        out.resize(out.len() + pad as usize, 0);
        self.written += pad;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Collect(Vec<(Header, Vec<u8>)>);
    impl Sink for Collect {
        type Error = CpioError;
        fn entry(&mut self, h: &Header) -> Result<(), CpioError> {
            self.0.push((h.clone(), Vec::new()));
            Ok(())
        }
        fn data(&mut self, b: &[u8]) -> Result<(), CpioError> {
            self.0.last_mut().unwrap().1.extend_from_slice(b);
            Ok(())
        }
        fn entry_end(&mut self) -> Result<(), CpioError> {
            Ok(())
        }
    }

    #[test]
    fn round_trip_byte_by_byte() {
        let mut w = Writer::new();
        let mut out = Vec::new();
        w.member(&mut out, ".", DIRECTORY_MODE, 0, 1).unwrap();
        w.member(&mut out, "./a.txt", FILE_MODE, 5, 1_700_000_000).unwrap();
        out.extend_from_slice(b"hello");
        w.member(&mut out, "./b", FILE_MODE, 0, 0).unwrap();
        w.finish(&mut out).unwrap();
        assert_eq!(out.len() as u64, archive_length([(".", 0), ("./a.txt", 5), ("./b", 0)]));
        let mut p = Parser::new();
        let mut c = Collect::default();
        for b in &out {
            p.feed(std::slice::from_ref(b), &mut c).unwrap();
        }
        assert!(p.complete());
        assert_eq!(c.0.len(), 3);
        assert_eq!(c.0[1].0.pathname, "./a.txt");
        assert_eq!(c.0[1].0.mtime, 1_700_000_000);
        assert!(c.0[1].0.is_file());
        assert_eq!(c.0[1].1, b"hello");
    }

    #[test]
    fn newc() {
        // A newc archive written by GNU cpio: "x" holding "ab".
        fn hdr(name: &str, mode: u32, size: usize) -> Vec<u8> {
            let mut h = format!("070701{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}{:08X}",
                1, mode, 0, 0, 1, 5, size, 0, 0, 0, 0, name.len() + 1, 0).into_bytes();
            h.extend_from_slice(name.as_bytes());
            h.push(0);
            while h.len() % 4 != 0 { h.push(0); }
            h
        }
        let mut a = hdr("x", 0o100644, 2);
        a.extend_from_slice(b"ab\0\0");
        a.extend(hdr(TRAILER, 0, 0));
        while !a.len().is_multiple_of(512) { a.push(0); }
        let mut p = Parser::new();
        let mut c = Collect::default();
        p.feed(&a, &mut c).unwrap();
        assert!(p.complete());
        assert_eq!(c.0[0].1, b"ab");
        assert_eq!(c.0[0].0.mtime, 5);
    }
}
