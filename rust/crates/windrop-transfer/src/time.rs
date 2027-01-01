// SPDX-License-Identifier: GPL-2.0-only
//! File timestamps carried by senders.
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MIN_VALID_TIMESTAMP: f64 = 315_532_800.0; // 1980-01-01

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// A sender's timestamp if it is plausible: after 1980 and at most two days ahead.
pub fn valid_timestamp(ts: f64) -> Option<f64> {
    (ts.is_finite() && ts >= MIN_VALID_TIMESTAMP && ts <= now_secs() + 172_800.0).then_some(ts)
}

fn to_system(ts: f64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs_f64(ts.max(0.0))
}

/// Set creation, modification and access times, filling missing ones from
/// the primary (modification) time.
pub fn apply(path: &Path, ctime: Option<f64>, mtime: Option<f64>, atime: Option<f64>) {
    let Some(base) = mtime.or(ctime).or(atime) else {
        return;
    };
    let m = mtime.unwrap_or(base);
    let c = ctime.unwrap_or(m);
    let a = atime.unwrap_or(m);
    let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) else {
        return;
    };
    #[allow(unused_mut)]
    let mut times = std::fs::FileTimes::new()
        .set_modified(to_system(m))
        .set_accessed(to_system(a));
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTimesExt;
        times = times.set_created(to_system(c));
    }
    #[cfg(not(windows))]
    let _ = c;
    let _ = file.set_times(times);
}

use crate::media::MediaTypes;
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    sync::RwLock,
};
// ---------------------------------------------------------------------------
// FileTimestamps (FileTimestamps.cs)
// ---------------------------------------------------------------------------

/// Optional application-supplied image metadata reader.
pub type ImageCaptureReader<'a> = dyn Fn(&Path) -> Option<SystemTime> + 'a;
/// Function pointer hook for EXIF capture-time extraction (e.g. `windrop_media::exif::read_shooting_time`).
pub type ExifTimeFn = fn(&Path) -> Option<SystemTime>;

static EXIF_TIME_HOOK: RwLock<Option<ExifTimeFn>> = RwLock::new(None);

/// Registers a global EXIF shooting-time reader so `FileTimestamps::apply_received`
/// and `FileTimestamps::try_read_media_capture_utc` can use it without creating a
/// crate dependency cycle.
pub fn register_exif_time_reader(reader: ExifTimeFn) {
    if let Ok(mut guard) = EXIF_TIME_HOOK.write() {
        *guard = Some(reader);
    }
}

/// Clears the global EXIF shooting-time reader (mainly for unit tests).
pub fn clear_exif_time_reader() {
    if let Ok(mut guard) = EXIF_TIME_HOOK.write() {
        *guard = None;
    }
}

fn registered_exif_time(path: &Path) -> Option<SystemTime> {
    let hook = EXIF_TIME_HOOK.read().ok().and_then(|g| *g)?;
    hook(path)
}

/// Bundle of optional UTC timestamps for one file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileTimestampSet {
    pub created_utc: Option<SystemTime>,
    pub modified_utc: Option<SystemTime>,
    pub accessed_utc: Option<SystemTime>,
}

impl FileTimestampSet {
    pub fn has_any(self) -> bool {
        self.created_utc.is_some() || self.modified_utc.is_some() || self.accessed_utc.is_some()
    }

    /// Serializes present timestamps to `{ "mtime": ..., "ctime": ..., "atime": ... }`
    /// as Unix seconds (millisecond resolution), matching `FileTimestampSet.ToJson`.
    pub fn to_json(self) -> Map<String, Value> {
        let mut obj = Map::new();
        if let Some(m) = self.modified_utc.and_then(system_time_to_unix_secs_ms) {
            obj.insert("mtime".to_string(), Value::from(m));
        }
        if let Some(c) = self.created_utc.and_then(system_time_to_unix_secs_ms) {
            obj.insert("ctime".to_string(), Value::from(c));
        }
        if let Some(a) = self.accessed_utc.and_then(system_time_to_unix_secs_ms) {
            obj.insert("atime".to_string(), Value::from(a));
        }
        obj
    }
}

/// Preserves and restores original file timestamps (`CreationTime`, `LastWriteTime`,
/// `LastAccessTime`) across AirDrop, LocalSend, MTA ZIP headers (`0x000A` / `0x5455`),
/// and embedded QuickTime/MP4 `moov -> mvhd` capture metadata.
pub struct FileTimestamps;

impl FileTimestamps {
    /// 1980-01-01T00:00:00Z in Unix seconds.
    pub const MIN_VALID_UNIX_SECS: u64 = 315_532_800;
    /// 2100-01-01T00:00:00Z in Unix seconds.
    pub const MAX_UNIX_SECS: u64 = 4_102_444_800;
    /// Seconds between QuickTime/Mac epoch (1904-01-01) and Unix epoch (1970-01-01).
    pub const QUICKTIME_EPOCH_OFFSET_SECS: u64 = 2_082_844_800;
    /// Seconds between Windows FILETIME epoch (1601-01-01) and Unix epoch (1970-01-01).
    pub const FILETIME_UNIX_EPOCH_SECS: u64 = 11_644_473_600;
    pub const ZIP_NTFS_EXTRA_ID: u16 = 0x000A;
    pub const ZIP_EXTENDED_TIMESTAMP_ID: u16 = 0x5455;
    pub const ZIP_NTFS_EXTRA_TOTAL_BYTES: usize = 36;

    /// Rejects timestamps earlier than 1980-01-01Z or more than 2 days in the future.
    pub fn sanitize_utc(value: Option<SystemTime>) -> Option<SystemTime> {
        let dt = value?;
        let min = UNIX_EPOCH + Duration::from_secs(Self::MIN_VALID_UNIX_SECS);
        let max = SystemTime::now() + Duration::from_secs(2 * 86_400);
        if dt < min || dt > max {
            return None;
        }
        Some(dt)
    }

    pub fn from_unix_seconds(seconds: f64) -> Option<SystemTime> {
        if !seconds.is_finite()
            || seconds < Self::MIN_VALID_UNIX_SECS as f64
            || seconds > Self::MAX_UNIX_SECS as f64
        {
            return None;
        }
        let ms = (seconds * 1000.0).round();
        if ms < 0.0 {
            return None;
        }
        let dt = UNIX_EPOCH + Duration::from_millis(ms as u64);
        Self::sanitize_utc(Some(dt))
    }

    /// Parses an ISO-8601 UTC or offset timestamp (`YYYY-MM-DDTHH:MM:SS[.fff][Z|±HH:MM]`).
    pub fn parse_iso_utc(text: &str) -> Option<SystemTime> {
        let s = text.trim();
        if !s.is_ascii() || s.len() < 19 {
            return None;
        }
        let bytes = s.as_bytes();
        if bytes[4] != b'-'
            || bytes[7] != b'-'
            || (bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ')
            || bytes[13] != b':'
            || bytes[16] != b':'
        {
            return None;
        }
        let year: i32 = s[0..4].parse().ok()?;
        let month: u32 = s[5..7].parse().ok()?;
        let day: u32 = s[8..10].parse().ok()?;
        let hour: u32 = s[11..13].parse().ok()?;
        let minute: u32 = s[14..16].parse().ok()?;
        let second: u32 = s[17..19].parse().ok()?;
        if !(1..=12).contains(&month)
            || !(1..=31).contains(&day)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return None;
        }
        if day > days_in_month(year, month) {
            return None;
        }

        let mut rest = &s[19..];
        let mut millis: u64 = 0;
        if let Some(after_dot) = rest.strip_prefix('.') {
            let frac_len = after_dot.bytes().take_while(u8::is_ascii_digit).count();
            if frac_len == 0 {
                return None;
            }
            let frac = &after_dot[..frac_len];
            // Normalize fractional seconds to milliseconds.
            let mut scaled = 0u64;
            for i in 0..3 {
                scaled *= 10;
                if let Some(&b) = frac.as_bytes().get(i) {
                    scaled += (b - b'0') as u64;
                }
            }
            millis = scaled;
            rest = &after_dot[frac_len..];
        }

        let offset_secs: i64 = if rest.is_empty() || rest.eq_ignore_ascii_case("Z") {
            0
        } else if rest.starts_with('+') || rest.starts_with('-') {
            let sign = if rest.starts_with('+') { 1i64 } else { -1i64 };
            let tz = &rest[1..];
            let (oh, om) = if let Some((h, m)) = tz.split_once(':') {
                (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
            } else if tz.len() == 4 {
                (tz[..2].parse::<i64>().ok()?, tz[2..].parse::<i64>().ok()?)
            } else if tz.len() == 2 {
                (tz.parse::<i64>().ok()?, 0)
            } else {
                return None;
            };
            if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        } else {
            return None;
        };

        let days = days_from_civil(year, month, day);
        let utc_secs =
            days * 86_400 + (hour as i64) * 3600 + (minute as i64) * 60 + (second as i64)
                - offset_secs;
        if utc_secs < 0 {
            return None;
        }
        let dt = UNIX_EPOCH + Duration::from_secs(utc_secs as u64) + Duration::from_millis(millis);
        Self::sanitize_utc(Some(dt))
    }

    pub fn from_filetime_ticks_utc(filetime_utc: i64) -> Option<SystemTime> {
        if filetime_utc <= 0 {
            return None;
        }
        let ticks = filetime_utc as u64;
        let epoch_ticks = Self::FILETIME_UNIX_EPOCH_SECS * 10_000_000;
        let unix_ticks = ticks.checked_sub(epoch_ticks)?;
        let secs = unix_ticks / 10_000_000;
        let nanos = ((unix_ticks % 10_000_000) * 100) as u32;
        Self::sanitize_utc(Some(UNIX_EPOCH + Duration::new(secs, nanos)))
    }

    pub fn to_filetime_ticks_utc(time: SystemTime) -> Option<i64> {
        let dur = time.duration_since(UNIX_EPOCH).ok()?;
        let ticks = (dur.as_secs() + Self::FILETIME_UNIX_EPOCH_SECS)
            .checked_mul(10_000_000)?
            .checked_add((dur.subsec_nanos() / 100) as u64)?;
        i64::try_from(ticks).ok()
    }

    /// Parses `{ "<filename>": { "ctime": ..., "mtime": ..., "atime": ... } }`
    /// into a lowercase-keyed map for case-insensitive lookup.
    pub fn parse_stored_event_times(
        times_obj: &Map<String, Value>,
    ) -> HashMap<String, FileTimestampSet> {
        let mut map = HashMap::new();
        for (name, node) in times_obj {
            if name.is_empty() {
                continue;
            }
            let Some(item) = node.as_object() else {
                continue;
            };
            let set = FileTimestampSet {
                created_utc: parse_json_time(item.get("ctime")),
                modified_utc: parse_json_time(item.get("mtime")),
                accessed_utc: parse_json_time(item.get("atime")),
            };
            if set.has_any() {
                map.insert(name.to_lowercase(), set);
            }
        }
        map
    }

    /// Resolves final `(created_utc, modified_utc, accessed_utc)`, matching `FileTimestamps.Resolve`.
    pub fn resolve(
        file_path: Option<&Path>,
        wire: FileTimestampSet,
        allow_media_fallback: bool,
    ) -> Option<(SystemTime, SystemTime, SystemTime)> {
        Self::resolve_with_image_reader(file_path, wire, allow_media_fallback, None)
    }

    /// Same as [`Self::resolve`], allowing an optional host-provided EXIF reader for images.
    pub fn resolve_with_image_reader(
        file_path: Option<&Path>,
        wire: FileTimestampSet,
        allow_media_fallback: bool,
        image_capture_reader: Option<&ImageCaptureReader<'_>>,
    ) -> Option<(SystemTime, SystemTime, SystemTime)> {
        let crt = Self::sanitize_utc(wire.created_utc);
        let mut mtime = Self::sanitize_utc(wire.modified_utc);
        let acc = Self::sanitize_utc(wire.accessed_utc);

        let has_all_or_distinct = crt.is_some() || acc.is_some();
        let now = SystemTime::now();
        let looks_like_transcode_now = !has_all_or_distinct
            && mtime.is_some_and(|wm| abs_duration(now, wm) < Duration::from_secs(180));

        if allow_media_fallback {
            if let Some(path) = file_path.filter(|p| !p.as_os_str().is_empty()) {
                if (mtime.is_none() && !has_all_or_distinct) || looks_like_transcode_now {
                    if let Some(capture_utc) =
                        Self::try_read_media_capture_utc_with(path, image_capture_reader)
                    {
                        let should_override = match mtime {
                            None => true,
                            Some(wm) => wm
                                .duration_since(capture_utc)
                                .is_ok_and(|d| d > Duration::from_secs(180)),
                        };
                        if should_override {
                            mtime = Some(capture_utc);
                        }
                    }
                }
            }
        }

        let primary = mtime.or(crt).or(acc)?;
        let final_mod = mtime.unwrap_or(primary);
        let final_crt = crt.unwrap_or(final_mod);
        let final_acc = acc.unwrap_or(final_mod);
        Some((final_crt, final_mod, final_acc))
    }

    pub fn apply_received(
        file_path: impl AsRef<Path>,
        wire: FileTimestampSet,
        allow_media_fallback: bool,
    ) -> bool {
        Self::apply_received_with_image_reader(file_path, wire, allow_media_fallback, None)
    }

    pub fn apply_received_with_image_reader(
        file_path: impl AsRef<Path>,
        wire: FileTimestampSet,
        allow_media_fallback: bool,
        image_capture_reader: Option<&ImageCaptureReader<'_>>,
    ) -> bool {
        let path = file_path.as_ref();
        if path.as_os_str().is_empty() || !path.is_file() {
            return false;
        }
        let Some((crt, mtime, acc)) = Self::resolve_with_image_reader(
            Some(path),
            wire,
            allow_media_fallback,
            image_capture_reader,
        ) else {
            return false;
        };
        Self::set_file_times_utc(path, crt, mtime, acc)
    }

    pub fn apply_received_with_exif(
        file_path: impl AsRef<Path>,
        wire: FileTimestampSet,
        allow_media_fallback: bool,
        exif: Option<ExifTimeFn>,
    ) -> bool {
        match exif {
            Some(f) => Self::apply_received_with_image_reader(
                file_path,
                wire,
                allow_media_fallback,
                Some(&f),
            ),
            None => Self::apply_received(file_path, wire, allow_media_fallback),
        }
    }

    pub fn copy_from_file(source: impl AsRef<Path>, target: impl AsRef<Path>) -> bool {
        Self::copy_from_file_with_exif(source, target, None)
    }

    pub fn copy_from_file_with_exif(
        source: impl AsRef<Path>,
        target: impl AsRef<Path>,
        exif: Option<ExifTimeFn>,
    ) -> bool {
        let src = source.as_ref();
        let dst = target.as_ref();
        if !src.is_file() || !dst.is_file() {
            return false;
        }
        let Ok(meta) = fs::metadata(src) else {
            return false;
        };
        let Ok(mtime) = meta.modified() else {
            return false;
        };
        let crt = meta.created().unwrap_or(mtime);
        let acc = meta.accessed().unwrap_or(mtime);
        if let Some(f) = exif {
            if let Some(capture) = f(src).and_then(|t| Self::sanitize_utc(Some(t))) {
                let now = SystemTime::now();
                let looks_recent = abs_duration(now, mtime) < Duration::from_secs(180)
                    && mtime.duration_since(capture).is_ok_and(|d| d > Duration::from_secs(180));
                if looks_recent {
                    return Self::set_file_times_utc(dst, capture, capture, capture);
                }
            }
        }
        Self::set_file_times_utc(dst, crt, mtime, acc)
    }

    /// Sets creation, last-write, and last-access timestamps on a file (or directory).
    pub fn set_file_times_utc(
        path: impl AsRef<Path>,
        created_utc: SystemTime,
        modified_utc: SystemTime,
        accessed_utc: SystemTime,
    ) -> bool {
        let path = path.as_ref();
        #[cfg(windows)]
        {
            if set_file_times_windows(path, created_utc, modified_utc, accessed_utc) {
                return true;
            }
        }
        #[cfg(not(windows))]
        let _ = created_utc;

        let Ok(file) = fs::OpenOptions::new().write(true).open(path) else {
            return false;
        };
        let times = fs::FileTimes::new()
            .set_modified(modified_utc)
            .set_accessed(accessed_utc);
        file.set_times(times).is_ok()
    }

    // ------------------------------------------------- Media capture timestamp

    pub fn try_read_media_capture_utc(path: impl AsRef<Path>) -> Option<SystemTime> {
        Self::try_read_media_capture_utc_with(path.as_ref(), None)
    }

    pub fn try_read_media_capture_utc_with(
        path: &Path,
        image_capture_reader: Option<&ImageCaptureReader<'_>>,
    ) -> Option<SystemTime> {
        if MediaTypes::is_image(path) {
            return image_capture_reader
                .and_then(|f| f(path))
                .or_else(|| registered_exif_time(path));
        }
        let ext = path.extension().and_then(|e| e.to_str())?;
        if ext.eq_ignore_ascii_case("mov")
            || ext.eq_ignore_ascii_case("mp4")
            || ext.eq_ignore_ascii_case("m4v")
        {
            return Self::try_read_quicktime_capture_utc(path);
        }
        None
    }

    pub fn try_read_quicktime_capture_utc(path: impl AsRef<Path>) -> Option<SystemTime> {
        let mut file = File::open(path).ok()?;
        Self::try_read_quicktime_capture_from_reader(&mut file)
    }

    /// Walks top-level ISO BMFF / QuickTime boxes to find `moov -> mvhd` and
    /// extract its `creation_time` (version 0 32-bit or version 1 64-bit).
    pub fn try_read_quicktime_capture_from_reader<R: Read + Seek>(r: &mut R) -> Option<SystemTime> {
        let len = r.seek(SeekFrom::End(0)).ok()?;
        let mut pos: u64 = 0;
        let mut hdr = [0u8; 16];

        for _ in 0..64 {
            if pos + 8 > len {
                break;
            }
            r.seek(SeekFrom::Start(pos)).ok()?;
            r.read_exact(&mut hdr[..8]).ok()?;
            let mut box_size = u32::from_be_bytes(hdr[0..4].try_into().ok()?) as u64;
            let box_type = u32::from_be_bytes(hdr[4..8].try_into().ok()?);
            let mut header_bytes: u64 = 8;

            if box_size == 1 {
                if pos + 16 > len {
                    return None;
                }
                r.read_exact(&mut hdr[8..16]).ok()?;
                box_size = u64::from_be_bytes(hdr[8..16].try_into().ok()?);
                header_bytes = 16;
            } else if box_size == 0 {
                box_size = len - pos;
            }

            if box_size < header_bytes || pos.checked_add(box_size)? > len {
                return None;
            }

            // 'moov' == 0x6D6F6F76
            if box_type == 0x6D6F_6F76 {
                let moov_end = pos + box_size;
                let mut child = pos + header_bytes;
                let mut mvhd = [0u8; 16];

                for _ in 0..64 {
                    if child + 8 > moov_end {
                        break;
                    }
                    r.seek(SeekFrom::Start(child)).ok()?;
                    r.read_exact(&mut hdr[..8]).ok()?;
                    let mut c_size = u32::from_be_bytes(hdr[0..4].try_into().ok()?) as u64;
                    let c_type = u32::from_be_bytes(hdr[4..8].try_into().ok()?);
                    let mut c_hdr: u64 = 8;

                    if c_size == 1 {
                        if child + 16 > moov_end {
                            return None;
                        }
                        r.read_exact(&mut hdr[8..16]).ok()?;
                        c_size = u64::from_be_bytes(hdr[8..16].try_into().ok()?);
                        c_hdr = 16;
                    } else if c_size == 0 {
                        c_size = moov_end - child;
                    }

                    if c_size < c_hdr || child.checked_add(c_size)? > moov_end {
                        return None;
                    }

                    // 'mvhd' == 0x6D766864
                    if c_type == 0x6D76_6864 {
                        let payload_len = c_size - c_hdr;
                        if payload_len < 8 {
                            return None;
                        }
                        let want = payload_len.min(16) as usize;
                        r.read_exact(&mut mvhd[..want]).ok()?;
                        let version = mvhd[0];
                        let mac_sec = if version == 1 && want >= 12 {
                            u64::from_be_bytes(mvhd[4..12].try_into().ok()?)
                        } else if version == 0 {
                            u32::from_be_bytes(mvhd[4..8].try_into().ok()?) as u64
                        } else {
                            0
                        };
                        if mac_sec <= Self::QUICKTIME_EPOCH_OFFSET_SECS {
                            return None;
                        }
                        return Self::from_unix_seconds(
                            (mac_sec - Self::QUICKTIME_EPOCH_OFFSET_SECS) as f64,
                        );
                    }
                    child += c_size;
                }
                return None;
            }
            pos += box_size;
        }
        None
    }

    // --------------------------------------------------------- ZIP timestamps

    /// Converts a UTC `SystemTime` into MS-DOS `(dos_time, dos_date)`.
    pub fn to_dos_date_time_utc(utc: SystemTime) -> (u16, u16) {
        let secs = match utc.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(_) => return (0, 0x0021),
        };
        let (mut year, mut month, mut day, mut hour, mut minute, mut second) =
            civil_from_unix_secs(secs);
        if year < 1980 {
            return (0, 0x0021);
        }
        if year > 2107 {
            year = 2107;
            month = 12;
            day = 31;
            hour = 23;
            minute = 59;
            second = 58;
        }
        let dos_date = (((year - 1980) as u16) << 9) | ((month as u16) << 5) | (day as u16);
        let dos_time = ((hour as u16) << 11) | ((minute as u16) << 5) | ((second / 2) as u16);
        (dos_time, dos_date)
    }

    /// Decodes MS-DOS `(dos_time, dos_date)` as UTC `SystemTime`.
    pub fn from_dos_date_time_utc(dos_time: u16, dos_date: u16) -> Option<SystemTime> {
        if dos_date == 0 || (dos_date == 0x0021 && dos_time == 0) {
            return None;
        }
        let year = (((dos_date >> 9) & 0x7F) as i32) + 1980;
        let month = ((dos_date >> 5) & 0x0F) as u32;
        let day = (dos_date & 0x1F) as u32;
        let hour = ((dos_time >> 11) & 0x1F) as u32;
        let minute = ((dos_time >> 5) & 0x3F) as u32;
        let second = ((dos_time & 0x1F) as u32 * 2).min(59);
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
            return None;
        }
        if day > days_in_month(year, month) {
            return None;
        }
        let days = days_from_civil(year, month, day);
        let secs = days * 86_400 + (hour as i64) * 3600 + (minute as i64) * 60 + (second as i64);
        if secs < 0 {
            return None;
        }
        Self::sanitize_utc(Some(UNIX_EPOCH + Duration::from_secs(secs as u64)))
    }

    /// Encodes a 36-byte ZIP NTFS (`0x000A`) extra field carrying `mtime`, `atime`, and `ctime`.
    pub fn encode_zip_ntfs_extra_field(
        created_utc: SystemTime,
        modified_utc: SystemTime,
        accessed_utc: SystemTime,
    ) -> [u8; Self::ZIP_NTFS_EXTRA_TOTAL_BYTES] {
        let mut buf = [0u8; Self::ZIP_NTFS_EXTRA_TOTAL_BYTES];
        buf[0..2].copy_from_slice(&Self::ZIP_NTFS_EXTRA_ID.to_le_bytes());
        buf[2..4].copy_from_slice(&32u16.to_le_bytes());
        // bytes 4..8: reserved (0)
        buf[8..10].copy_from_slice(&0x0001u16.to_le_bytes()); // Tag 1: NTFS timestamps
        buf[10..12].copy_from_slice(&24u16.to_le_bytes());
        let m = Self::to_filetime_ticks_utc(modified_utc).unwrap_or(0);
        let a = Self::to_filetime_ticks_utc(accessed_utc).unwrap_or(0);
        let c = Self::to_filetime_ticks_utc(created_utc).unwrap_or(0);
        buf[12..20].copy_from_slice(&m.to_le_bytes());
        buf[20..28].copy_from_slice(&a.to_le_bytes());
        buf[28..36].copy_from_slice(&c.to_le_bytes());
        buf
    }

    /// Parses ZIP header DOS timestamps plus NTFS (`0x000A`) and Extended Timestamp (`0x5455`)
    /// extra fields, matching `FileTimestamps.ParseZipHeaderTimestamps`.
    pub fn parse_zip_header_timestamps(
        dos_time: u16,
        dos_date: u16,
        extra: &[u8],
    ) -> FileTimestampSet {
        let (mut ntfs_c, mut ntfs_m, mut ntfs_a) = (None, None, None);
        let (mut ut_c, mut ut_m, mut ut_a) = (None, None, None);

        let mut i = 0usize;
        while i + 4 <= extra.len() {
            let id = u16::from_le_bytes([extra[i], extra[i + 1]]);
            let sz = u16::from_le_bytes([extra[i + 2], extra[i + 3]]) as usize;
            i += 4;
            if i + sz > extra.len() {
                break;
            }
            let field = &extra[i..i + sz];
            if id == Self::ZIP_NTFS_EXTRA_ID && field.len() >= 32 {
                let mut pos = 4usize; // skip 4-byte reserved
                while pos + 4 <= field.len() {
                    let tag = u16::from_le_bytes([field[pos], field[pos + 1]]);
                    let tsz = u16::from_le_bytes([field[pos + 2], field[pos + 3]]) as usize;
                    pos += 4;
                    if pos + tsz > field.len() {
                        break;
                    }
                    if tag == 0x0001 && tsz >= 24 {
                        ntfs_m = Self::from_filetime_ticks_utc(i64::from_le_bytes(
                            field[pos..pos + 8].try_into().unwrap(),
                        ));
                        ntfs_a = Self::from_filetime_ticks_utc(i64::from_le_bytes(
                            field[pos + 8..pos + 16].try_into().unwrap(),
                        ));
                        ntfs_c = Self::from_filetime_ticks_utc(i64::from_le_bytes(
                            field[pos + 16..pos + 24].try_into().unwrap(),
                        ));
                        break;
                    }
                    pos += tsz;
                }
            } else if id == Self::ZIP_EXTENDED_TIMESTAMP_ID && field.len() >= 5 {
                let flags = field[0];
                let mut pos = 1usize;
                if (flags & 0x01) != 0 && pos + 4 <= field.len() {
                    ut_m = Self::from_unix_seconds(i32::from_le_bytes(
                        field[pos..pos + 4].try_into().unwrap(),
                    ) as f64);
                    pos += 4;
                }
                if (flags & 0x02) != 0 && pos + 4 <= field.len() {
                    ut_a = Self::from_unix_seconds(i32::from_le_bytes(
                        field[pos..pos + 4].try_into().unwrap(),
                    ) as f64);
                    pos += 4;
                }
                if (flags & 0x04) != 0 && pos + 4 <= field.len() {
                    ut_c = Self::from_unix_seconds(i32::from_le_bytes(
                        field[pos..pos + 4].try_into().unwrap(),
                    ) as f64);
                }
            }
            i += sz;
        }

        let dos_m = Self::from_dos_date_time_utc(dos_time, dos_date);
        FileTimestampSet {
            created_utc: ntfs_c.or(ut_c),
            modified_utc: ntfs_m.or(ut_m).or(dos_m),
            accessed_utc: ntfs_a.or(ut_a),
        }
    }
}

#[cfg(windows)]
fn set_file_times_windows(
    path: &Path,
    created_utc: SystemTime,
    modified_utc: SystemTime,
    accessed_utc: SystemTime,
) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{CreateFileW, SetFileTime};

    let (Some(c_ticks), Some(a_ticks), Some(m_ticks)) = (
        FileTimestamps::to_filetime_ticks_utc(created_utc),
        FileTimestamps::to_filetime_ticks_utc(accessed_utc),
        FileTimestamps::to_filetime_ticks_utc(modified_utc),
    ) else {
        return false;
    };

    let to_ft = |ticks: i64| {
        let u = ticks as u64;
        FILETIME {
            dwLowDateTime: (u & 0xFFFF_FFFF) as u32,
            dwHighDateTime: (u >> 32) as u32,
        }
    };
    let c_ft = to_ft(c_ticks);
    let a_ft = to_ft(a_ticks);
    let m_ft = to_ft(m_ticks);

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    const FILE_WRITE_ATTRIBUTES: u32 = 0x0100;
    const SHARE_ALL: u32 = 0x0000_0001 | 0x0000_0002 | 0x0000_0004;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

    unsafe {
        let handle = CreateFileW(
            wide.as_ptr(),
            FILE_WRITE_ATTRIBUTES,
            SHARE_ALL,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return false;
        }
        let ok = SetFileTime(handle, &c_ft, &a_ft, &m_ft) != 0;
        CloseHandle(handle);
        ok
    }
}

fn system_time_to_unix_secs_ms(time: SystemTime) -> Option<f64> {
    let dur = time.duration_since(UNIX_EPOCH).ok()?;
    let ms = dur.as_millis() as f64;
    Some(ms / 1000.0)
}

fn parse_json_time(node: Option<&Value>) -> Option<SystemTime> {
    match node? {
        Value::Number(n) => {
            if let Some(f) = n.as_f64() {
                FileTimestamps::from_unix_seconds(f)
            } else {
                None
            }
        }
        Value::String(s) => FileTimestamps::parse_iso_utc(s),
        _ => None,
    }
}

fn abs_duration(a: SystemTime, b: SystemTime) -> Duration {
    a.duration_since(b)
        .or_else(|_| b.duration_since(a))
        .unwrap_or_default()
}

// Howard Hinnant's civil calendar helpers (UTC).
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = (year as i64) - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn civil_from_unix_secs(secs: i64) -> (i32, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = (rem / 3600) as u32;
    let minute = ((rem % 3600) / 60) as u32;
    let second = (rem % 60) as u32;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    let year = (if month <= 2 { y + 1 } else { y }) as i32;
    (year, month, day, hour, minute, second)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

impl FileTimestamps {
    /// UTC with millisecond precision for LocalSend metadata.
    pub fn format_iso_utc(time: SystemTime) -> Option<String> {
        let d = time.duration_since(UNIX_EPOCH).ok()?;
        let (y, m, day, h, min, s) = civil_from_unix_secs(d.as_secs().try_into().ok()?);
        Some(format!(
            "{y:04}-{m:02}-{day:02}T{h:02}:{min:02}:{s:02}.{:03}Z",
            d.subsec_millis()
        ))
    }
}
