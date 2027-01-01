// SPDX-License-Identifier: GPL-2.0-only
//! Storing an upload as it arrives: wire bytes -> DVZip/gzip decoder -> cpio
//! parser (or the ZIP parser, for files of 8 GiB and more) -> files in the
//! receive folder, in one pass with no temporary file.
//! Every step is bounded, since the bytes come from whoever is in radio range.
use crate::cpio::{self, CpioError, Header};
use crate::dvzip::{Decoder, DvzipError};
use crate::zip;
use crate::common::{disk, names, store, time, GIB, KIB, MIB};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

pub const MAX_ARCHIVE_MEMBERS: u64 = 20_000;
pub const MIN_FREE_BYTES: u64 = GIB;
const DISK_CHECK_INTERVAL: u64 = 16 * MIB;
const MAX_APPLEDOUBLE_BYTES: u64 = 64 * KIB;
const APPLEDOUBLE_MAGIC_V2: &[u8] = b"\x00\x05\x16\x07\x00\x02\x00\x00";
const APPLEDOUBLE_EPOCH_OFFSET: f64 = 946_684_800.0;
pub const LIVE_PHOTO_FOLDER_SUFFIX: &str = ".pvt";
const LIVE_PHOTO_METADATA: &str = "metadata.plist";

#[derive(Debug)]
pub enum StoreError {
    /// A size or count limit (HTTP 413).
    Limit(String),
    /// The archive cannot be read (HTTP 422).
    Invalid(String),
    /// Writing failed (HTTP 507).
    Io(std::io::Error),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Limit(s) => f.write_str(s),
            StoreError::Invalid(s) => write!(f, "upload is not a valid bounded archive: {s}"),
            StoreError::Io(e) => write!(f, "storage failed: {e}"),
        }
    }
}

impl From<CpioError> for StoreError {
    fn from(e: CpioError) -> Self {
        StoreError::Invalid(e.0)
    }
}
impl From<DvzipError> for StoreError {
    fn from(e: DvzipError) -> Self {
        StoreError::Invalid(e.0)
    }
}
impl From<std::io::Error> for StoreError {
    fn from(e: std::io::Error) -> Self {
        StoreError::Io(e)
    }
}

/// A stored file: its name, the Live Photo folder it came in, its times.
#[derive(Debug, Clone)]
pub struct Stored {
    pub name: String,
    pub live_photo: Option<String>,
    pub mtime: Option<f64>,
    pub ctime: Option<f64>,
    pub atime: Option<f64>,
}

/// Byte budget for one upload, from the free space on the receive disk.
pub struct Budget {
    pub free_bytes: u64,
    pub byte_limit: u64,
    pub percent: u64,
}

impl Budget {
    pub fn new(dest: &Path, percent: u64) -> Result<Budget, StoreError> {
        let free = disk::free_bytes(dest)?;
        let limit = (free / 100 * percent.min(100)).min(free.saturating_sub(MIN_FREE_BYTES));
        if limit == 0 {
            return Err(StoreError::Limit(format!("not enough free space while preserving {MIN_FREE_BYTES} bytes")));
        }
        Ok(Budget { free_bytes: free, byte_limit: limit, percent })
    }
}

/// The folder a Live Photo member sits in, or None for any other file.
pub fn live_photo_folder(pathname: &str) -> Option<String> {
    pathname.rsplit_once('/')?.0.split('/')
        .find(|p| p.get(p.len().saturating_sub(4)..)
            .is_some_and(|s| s.eq_ignore_ascii_case(LIVE_PHOTO_FOLDER_SUFFIX)))
        .map(str::to_owned)
}

fn appledouble_dates(raw: &[u8]) -> (Option<f64>, Option<f64>, Option<f64>) {
    if raw.len() < 26 || &raw[..8] != APPLEDOUBLE_MAGIC_V2 {
        return (None, None, None);
    }
    let count = (u16::from_be_bytes([raw[24], raw[25]]) as usize).min(32);
    let mut pos = 26;
    let be32 = |o: usize| u32::from_be_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
    for _ in 0..count {
        if pos + 12 > raw.len() {
            break;
        }
        let (eid, off, len) = (be32(pos), be32(pos + 4) as usize, be32(pos + 8));
        pos += 12;
        if eid == 7 && len >= 16 && off <= raw.len().saturating_sub(len as usize) && len as usize <= raw.len() {
            let rel = |i: usize| be32(off + 4 * i) as i32;
            let conv = |v: i32| if v == i32::MIN { None } else { time::valid_timestamp(v as f64 + APPLEDOUBLE_EPOCH_OFFSET) };
            return (conv(rel(0)), conv(rel(1)), conv(rel(3)));
        }
    }
    (None, None, None)
}

enum Current {
    None,
    Skip,
    AppleDouble(String, String, Vec<u8>),
    File { out: BufWriter<File>, path: PathBuf, key: (String, String), index: usize, mtime: u64 },
}

enum Format {
    Cpio(Decoder, cpio::Parser),
    Zip(zip::Parser),
}

/// The extractor. Feed it wire bytes; call `finish` when the body ends.
pub struct Extractor {
    dest: PathBuf,
    format: Format,
    state: State,
}

type AppleDoubleDates = (Option<f64>, Option<f64>, Option<f64>);

struct State {
    write_capacity:usize,
    dest: PathBuf,
    limit: u64,
    output: u64,
    /// Decoded bytes of every member, the skipped ones too.
    seen: u64,
    until_disk_check: u64,
    created: Vec<PathBuf>,
    written: Vec<Stored>,
    extracted: Vec<((String, String), usize, PathBuf, u64)>,
    ad_dates: std::collections::HashMap<(String, String), AppleDoubleDates>,
    live_numbers: std::collections::HashMap<String, u32>,
    occupied: Option<std::collections::HashSet<String>>,
    suffix: std::collections::HashMap<String, u32>,
    current: Current,
    preserve_timestamps: bool,
    members: u64,
}

impl Extractor {
    pub fn new(dest: &Path, byte_limit: u64, preserve_timestamps: bool) -> Self {
        Self::with(Format::Cpio(Decoder::new(), cpio::Parser::new()), dest, byte_limit, preserve_timestamps)
    }

    /// For an upload sent as `application/zip`.
    pub fn new_zip(dest: &Path, byte_limit: u64, preserve_timestamps: bool) -> Self {
        Self::with(Format::Zip(zip::Parser::new()), dest, byte_limit, preserve_timestamps)
    }

    fn with(format: Format, dest: &Path, byte_limit: u64, preserve_timestamps: bool) -> Self {
        Extractor {
            dest: dest.to_path_buf(),
            format,
            state: State {
                write_capacity:windrop_transfer::tuning::size("airdrop","diskWrite"),
                dest: dest.to_path_buf(),
                limit: byte_limit,
                output: 0,
                seen: 0,
                until_disk_check: 0,
                created: Vec::new(),
                written: Vec::new(),
                extracted: Vec::new(),
                ad_dates: Default::default(),
                live_numbers: Default::default(),
                occupied: None,
                suffix: Default::default(),
                current: Current::None,
                preserve_timestamps,
                members: 0,
            },
        }
    }

    /// File contents only. Skipped metadata and archive records are not payload.
    pub fn payload_bytes(&self) -> u64 {
        self.state.output
    }

    /// Bytes of the archive decoded so far, including framing.
    pub fn decoded(&self) -> u64 {
        match &self.format {
            Format::Cpio(decoder, _) => decoder.decoded,
            Format::Zip(parser) => parser.decoded,
        }
    }

    /// Whether what has arrived holds a whole archive.
    pub fn complete(&self) -> bool {
        match &self.format {
            Format::Cpio(decoder, parser) => parser.complete() && decoder.at_boundary(),
            Format::Zip(parser) => parser.complete(),
        }
    }

    pub fn feed(&mut self, wire: &[u8]) -> Result<(), StoreError> {
        let Extractor { format, state, .. } = self;
        let limit = state.limit;
        match format {
            Format::Cpio(decoder, parser) => decoder.feed::<StoreError>(wire, &mut |plain| {
                if plain.len() as u64 > limit.saturating_sub(parser.consumed()) {
                    return Err(StoreError::Limit(format!("decompressed archive exceeds {limit}-byte limit")));
                }
                parser.feed(plain, state)
            }),
            Format::Zip(parser) => parser.feed(wire, state),
        }
    }

    /// The body has ended: check the archive is whole and set the times.
    pub fn finish(mut self) -> Result<Vec<Stored>, StoreError> {
        let result = self.finish_inner();
        if result.is_err() {
            self.cleanup();
        }
        result
    }

    fn finish_inner(&mut self) -> Result<Vec<Stored>, StoreError> {
        let whole = match &self.format {
            Format::Cpio(decoder, parser) => {
                decoder.finish()?;
                parser.trailer_seen()
            }
            Format::Zip(parser) => parser.complete(),
        };
        if !whole {
            return Err(StoreError::Invalid("truncated archive".into()));
        }
        let st = &mut self.state;
        for (key, idx, path, raw_mtime) in std::mem::take(&mut st.extracted) {
            let (adc, adm, ada) = st.ad_dates.get(&key).copied().unwrap_or((None, None, None));
            let mt = adm.or_else(|| time::valid_timestamp(raw_mtime as f64));
            let s = &mut st.written[idx];
            s.mtime = mt;
            s.ctime = adc;
            s.atime = ada;
            if st.preserve_timestamps && (mt.is_some() || adc.is_some() || ada.is_some()) {
                time::apply(&path, adc, mt, ada);
            }
        }
        st.created.clear();
        Ok(std::mem::take(&mut st.written))
    }

    /// Remove every file this upload created.
    pub fn cleanup(&mut self) {
        self.state.current = Current::None;
        for p in self.state.created.drain(..).rev() {
            if let Err(e) = std::fs::remove_file(p) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("partial AirDrop file cleanup failed: {e}");
                }
            }
        }
    }

    pub fn dest(&self) -> &Path {
        &self.dest
    }
}

impl Drop for Extractor {
    fn drop(&mut self) {
        // An extractor dropped without finish (a cancelled or failed upload)
        // leaves nothing half-written behind.
        self.cleanup();
    }
}

// A movie can arrive before the still. Reserve room for either .MOV or
// .HEIC when checking availability and when writing each member.
const LIVE_STEM_UNITS: usize = names::MAX_NAME_UNITS - ".HEIC".len();

fn live_prefix(stem: &str, suffix_len: usize) -> &str {
    let budget = LIVE_STEM_UNITS - suffix_len;
    let prefix = names::fit_stem(stem, budget);
    if prefix.is_empty() { "file" } else { prefix }
}

fn free_live_number(taken: &std::collections::HashSet<String>, stem: &str) -> std::io::Result<u32> {
    let mut key = names::casefold(live_prefix(stem, 0));
    if !taken.contains(&key) {
        return Ok(0);
    }
    let mut width = 0;
    for n in 1..names::MAX_NAME_ATTEMPTS {
        let suffix = format!("-{n}");
        // Only a change in digit count can shorten the shared prefix.
        if width != suffix.len() {
            width = suffix.len();
            key = names::casefold(live_prefix(stem, width));
        }
        if !taken.contains(&format!("{key}{suffix}")) {
            return Ok(n);
        }
    }
    Err(std::io::Error::new(std::io::ErrorKind::AlreadyExists, stem.to_owned()))
}

impl cpio::Sink for State {
    type Error = StoreError;

    fn entry(&mut self, h: &Header) -> Result<(), StoreError> {
        self.members += 1;
        if self.members > MAX_ARCHIVE_MEMBERS {
            return Err(StoreError::Limit(format!("archive exceeds {MAX_ARCHIVE_MEMBERS}-member limit")));
        }
        let (parent, leaf) = match h.pathname.rfind('/') {
            Some(i) => (h.pathname[..i].to_string(), h.pathname[i + 1..].to_string()),
            None => (String::new(), h.pathname.clone()),
        };
        // A ZIP may keep the AppleDouble files apart from the files they belong to.
        let parent = if parent == "__MACOSX" { String::new() } else {
            parent.strip_prefix("__MACOSX/").map(str::to_owned).unwrap_or(parent)
        };
        let live = live_photo_folder(&h.pathname);
        if h.is_file() && leaf.starts_with("._") && leaf.len() > 2 {
            // A streamed ZIP member gives its size only after its data, so `data` checks it too.
            self.current = if h.size <= MAX_APPLEDOUBLE_BYTES {
                Current::AppleDouble(parent, leaf[2..].to_string(), Vec::with_capacity(h.size as usize))
            } else {
                Current::Skip
            };
            return Ok(());
        }
        if !h.is_file() || leaf.starts_with("._") || (live.is_some() && leaf == LIVE_PHOTO_METADATA) {
            self.current = Current::Skip;
            return Ok(());
        }
        if h.size > self.limit.saturating_sub(self.output) {
            return Err(StoreError::Limit(format!("archive declares more than {} output bytes", self.limit)));
        }
        let mut wanted = names::safe_name(&h.pathname, "file");
        if let Some(folder) = &live {
            let (stem, ext) = names::split_ext(&wanted);
            let fits_pair = ext.encode_utf16().count() <= ".HEIC".len();
            let n = match self.live_numbers.get(folder) {
                Some(n) => *n,
                None => {
                    if self.occupied.is_none() {
                        self.occupied = Some(store::occupied_stems(&self.dest)?);
                    }
                    let taken = self.occupied.as_ref().unwrap();
                    let n = if fits_pair {
                        free_live_number(taken, stem)?
                    } else {
                        store::first_free(taken, stem)?
                    };
                    self.live_numbers.insert(folder.clone(), n);
                    n
                }
            };
            wanted = if fits_pair {
                let suffix = if n == 0 { String::new() } else { format!("-{n}") };
                format!("{}{suffix}{ext}", live_prefix(stem, suffix.len()))
            } else {
                names::numbered(&wanted, n)
            };
        }
        let next = self.suffix.entry(names::casefold(&wanted)).or_default();
        let (name, file, cursor) = store::open_new_from(&self.dest, &wanted, *next)?;
        *next = cursor;
        if let Some(taken) = self.occupied.as_mut() {
            taken.insert(names::casefold(names::split_ext(&name).0));
        }
        let path = self.dest.join(&name);
        self.created.push(path.clone());
        let index = self.written.len();
        self.written.push(Stored { name, live_photo: live, mtime: None, ctime: None, atime: None });
        self.current = Current::File {
            // Streaming ZIP entries may not know their size in advance.
            out: BufWriter::with_capacity(if h.size == 0 { self.write_capacity.min(128 * 1024) }
                else { self.write_capacity.min(h.size.min(usize::MAX as u64) as usize) }, file),
            path,
            key: (parent, leaf),
            index,
            mtime: h.mtime,
        };
        Ok(())
    }

    fn data(&mut self, bytes: &[u8]) -> Result<(), StoreError> {
        self.seen += bytes.len() as u64;
        if self.seen > self.limit {
            return Err(StoreError::Limit(format!("decompressed archive exceeds {}-byte limit", self.limit)));
        }
        if matches!(&self.current, Current::AppleDouble(_, _, buf) if buf.len() + bytes.len() > MAX_APPLEDOUBLE_BYTES as usize) {
            self.current = Current::Skip;
        }
        match &mut self.current {
            Current::File { out, .. } => {
                let size = bytes.len() as u64;
                if size > self.limit.saturating_sub(self.output) {
                    return Err(StoreError::Limit(format!("archive output exceeds {}-byte limit", self.limit)));
                }
                if size >= self.until_disk_check {
                    if disk::free_bytes(&self.dest)? < MIN_FREE_BYTES + DISK_CHECK_INTERVAL {
                        return Err(StoreError::Limit(format!("stopped to preserve {MIN_FREE_BYTES} bytes free")));
                    }
                    self.until_disk_check = DISK_CHECK_INTERVAL;
                }
                out.write_all(bytes)?;
                self.output += size;
                self.until_disk_check -= size.min(self.until_disk_check);
            }
            Current::AppleDouble(_, _, buf) => buf.extend_from_slice(bytes),
            Current::Skip | Current::None => {}
        }
        Ok(())
    }

    fn entry_end(&mut self) -> Result<(), StoreError> {
        match std::mem::replace(&mut self.current, Current::None) {
            Current::File { out, path, key, index, mtime } => {
                let f = out.into_inner().map_err(|e| e.into_error())?;
                drop(f);
                store::mark_as_downloaded(&path);
                self.extracted.push((key, index, path, mtime));
            }
            Current::AppleDouble(parent, name, buf) => {
                let d = appledouble_dates(&buf);
                if d.0.is_some() || d.1.is_some() || d.2.is_some() {
                    self.ad_dates.insert((parent, name), d);
                }
            }
            _ => {}
        }
        Ok(())
    }
}

/// [still, video] for each Live Photo whose two files were stored together.
pub fn live_photos(stored: &[Stored]) -> Vec<[String; 2]> {
    // Preserve the first-seen order. More than one still or one video
    // makes a folder ambiguous, so do not silently select one of them.
    let mut lookup: std::collections::HashMap<&str, usize> = Default::default();
    let mut folders: Vec<[Option<&str>; 2]> = Vec::new();
    for s in stored {
        let Some(f) = s.live_photo.as_deref() else { continue };
        let i = *lookup.entry(f).or_insert_with(|| {
            folders.push([None, None]);
            folders.len() - 1
        });
        let video = names::split_ext(&s.name).1.eq_ignore_ascii_case(".mov");
        let slot = &mut folders[i][video as usize];
        *slot = Some(if slot.is_some() { "" } else { &s.name });
    }
    folders.into_iter().filter_map(|[still, movie]| {
        let (a, b) = (still?, movie?);
        (!a.is_empty() && !b.is_empty()).then(|| [a.to_owned(), b.to_owned()])
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cpio::Writer, dvzip::Encoder};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nd-extract-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    /// An archive macOS made: files are stored, folders and AppleDouble files are not.
    #[test]
    fn stores_a_zip() {
        let dir = scratch("zip");
        let archive = zip::tests::from_apple();
        let mut x = Extractor::new_zip(&dir, 1 << 30, true);
        for p in archive.chunks(5) {
            assert!(!x.complete());
            x.feed(p).unwrap();
        }
        assert!(x.complete());
        let payload = x.payload_bytes();
        assert!(x.decoded() > payload);
        let stored = x.finish().unwrap();
        assert_eq!(payload, stored.iter().map(|s| std::fs::metadata(dir.join(&s.name)).unwrap().len()).sum::<u64>());
        let names: Vec<_> = stored.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["empty", "中文 é.txt", "link", "a.txt", "b.txt"]);
        assert_eq!(stored[3].mtime, Some(1_735_787_045.0));
        assert_eq!(std::fs::read(dir.join("a.txt")).unwrap(), b"hello");

        // Cut short, or over the limit: nothing is left behind.
        let empty = scratch("zip-cut");
        let mut x = Extractor::new_zip(&empty, 1 << 30, true);
        x.feed(&archive[..archive.len() - 30]).unwrap();
        assert!(x.finish().is_err());
        let mut x = Extractor::new_zip(&empty, 100, true);
        assert!(matches!(x.feed(&archive), Err(StoreError::Limit(_))));
        drop(x);
        assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn long_live_photo_rechecks_the_prefix_at_ten() {
        let stem = "a".repeat(LIVE_STEM_UNITS);
        let mut taken = std::collections::HashSet::from([stem.clone()]);
        for n in 1..=9 {
            taken.insert(format!("{}-{n}", &stem[..LIVE_STEM_UNITS - 2]));
        }
        taken.insert(format!("{}-10", &stem[..LIVE_STEM_UNITS - 3]));
        assert_eq!(free_live_number(&taken, &stem).unwrap(), 11);
    }

    #[test]
    fn long_live_photo_checks_the_final_stem_in_both_orders() {
        let stem = "a".repeat(names::MAX_NAME_UNITS - ".HEIC".len());
        let prefix = &stem[..stem.len() - "-1".len()];
        for movie_first in [false, true] {
            let dir = scratch("long-live");
            let original = dir.join(format!("{stem}.MOV"));
            let occupied = dir.join(format!("{prefix}-1.HEIC"));
            std::fs::write(&original, b"old video").unwrap();
            std::fs::write(&occupied, b"old photo").unwrap();
            let mut w = Writer::new();
            let mut archive = Vec::new();
            let mut pair = [("HEIC", b'p'), ("MOV", b'v')];
            if movie_first {
                pair.reverse();
            }
            for (ext, byte) in pair {
                let path = format!("./album.pvt/{stem}.{ext}");
                w.member(&mut archive, &path, cpio::FILE_MODE, 1, 0).unwrap();
                archive.push(byte);
            }
            w.finish(&mut archive).unwrap();
            let mut body = Vec::new();
            let mut encoder = Encoder::new();
            encoder.push(&archive, &mut body);
            encoder.finish(&mut body);
            let mut x = Extractor::new(&dir, 1 << 30, true);
            x.feed(&body).unwrap();
            let stored = x.finish().unwrap();
            let photo = format!("{prefix}-2.HEIC");
            let movie = format!("{prefix}-2.MOV");
            assert_eq!(live_photos(&stored), [[photo.clone(), movie.clone()]]);
            assert_eq!(std::fs::read(dir.join(photo)).unwrap(), b"p");
            assert_eq!(std::fs::read(dir.join(movie)).unwrap(), b"v");
            assert_eq!(std::fs::read(original).unwrap(), b"old video");
            assert_eq!(std::fs::read(occupied).unwrap(), b"old photo");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn live_photo_with_dotted_stem_uses_one_free_number_for_both_files() {
        let dir = scratch("dotted-live");
        std::fs::write(dir.join("trip.01.jpg"), b"old photo").unwrap();
        std::fs::write(dir.join("trip.01-1.MOV"), b"old video").unwrap();
        let mut w = Writer::new();
        let mut archive = Vec::new();
        for (ext, byte) in [("HEIC", b'p'), ("MOV", b'v')] {
            let path = format!("./trip.01.pvt/trip.01.{ext}");
            w.member(&mut archive, &path, cpio::FILE_MODE, 1, 0).unwrap();
            archive.push(byte);
        }
        w.finish(&mut archive).unwrap();
        let mut body = Vec::new();
        let mut encoder = Encoder::new();
        encoder.push(&archive, &mut body);
        encoder.finish(&mut body);
        let mut x = Extractor::new(&dir, 1 << 30, true);
        x.feed(&body).unwrap();
        let stored = x.finish().unwrap();
        assert_eq!(std::fs::read(dir.join("trip.01.jpg")).unwrap(), b"old photo");
        assert_eq!(std::fs::read(dir.join("trip.01-1.MOV")).unwrap(), b"old video");
        assert_eq!(live_photos(&stored), [["trip.01-2.HEIC", "trip.01-2.MOV"]]);
        assert_eq!(std::fs::read(dir.join("trip.01-2.HEIC")).unwrap(), b"p");
        assert_eq!(std::fs::read(dir.join("trip.01-2.MOV")).unwrap(), b"v");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stores_and_pairs() {
        let dir = scratch("cpio");
        let mut w = Writer::new();
        let mut a = Vec::new();
        w.member(&mut a, ".", cpio::DIRECTORY_MODE, 0, 0).unwrap();
        w.member(&mut a, "./IMG_1.pvt/IMG_1.HEIC", cpio::FILE_MODE, 3, 1_600_000_000).unwrap();
        a.extend_from_slice(b"abc");
        w.member(&mut a, "./IMG_1.pvt/IMG_1.MOV", cpio::FILE_MODE, 2, 1_600_000_000).unwrap();
        a.extend_from_slice(b"de");
        w.member(&mut a, "./IMG_1.pvt/metadata.plist", cpio::FILE_MODE, 1, 0).unwrap();
        a.push(b'x');
        w.member(&mut a, "./../evil.txt", cpio::FILE_MODE, 1, 0).unwrap();
        a.push(b'y');
        w.finish(&mut a).unwrap();
        let mut e = Encoder::new();
        let mut body = Vec::new();
        e.push(&a, &mut body);
        e.finish(&mut body);
        let mut x = Extractor::new(&dir, 1 << 30, true);
        for p in body.chunks(5) {
            x.feed(p).unwrap();
        }
        assert!(x.complete());
        assert_eq!(x.payload_bytes(), 6);
        assert!(x.decoded() > x.payload_bytes());
        let stored = x.finish().unwrap();
        let names: Vec<_> = stored.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["IMG_1.HEIC", "IMG_1.MOV", "evil.txt"]);
        assert_eq!(live_photos(&stored).len(), 1);
        assert_eq!(std::fs::read(dir.join("IMG_1.MOV")).unwrap(), b"de");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
