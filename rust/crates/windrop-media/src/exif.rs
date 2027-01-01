// SPDX-License-Identifier: GPL-2.0-only
//! EXIF capture-date & orientation extraction using `kamadak-exif`.
//! Mirrors `app/client/FileTimestampsExif.cs`.

use exif::{In, Reader, Tag, Value};
use windrop_transfer::time::FileTimestamps;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Reads the EXIF shooting time (`DateTimeOriginal`, with optional `OffsetTimeOriginal`),
/// returning a sanitized UTC `SystemTime`.
pub fn read_shooting_time(path: &Path) -> Option<SystemTime> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let exif = Reader::new().read_from_container(&mut reader).ok()?;

    let orig = exif
        .get_field(Tag::DateTimeOriginal, In::PRIMARY)
        .and_then(ascii_field_str)?;
    let offset = exif
        .get_field(Tag::OffsetTimeOriginal, In::PRIMARY)
        .and_then(ascii_field_str);

    parse_exif_datetime(&orig, offset.as_deref())
}

/// Reads EXIF orientation (`1..=8`) if present.
pub fn read_orientation(path: &Path) -> Option<u16> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let exif = Reader::new().read_from_container(&mut reader).ok()?;
    let field = exif.get_field(Tag::Orientation, In::PRIMARY)?;
    field.value.get_uint(0).and_then(|v| u16::try_from(v).ok())
}

fn ascii_field_str(field: &exif::Field) -> Option<String> {
    match &field.value {
        Value::Ascii(items) => {
            for bytes in items {
                let s = String::from_utf8_lossy(bytes)
                    .trim_matches(|c: char| c == '\0' || c.is_whitespace())
                    .to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn parse_exif_datetime(raw: &str, offset: Option<&str>) -> Option<SystemTime> {
    let trimmed = raw.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    if trimmed.len() < 19 {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes[4] != b':'
        || bytes[7] != b':'
        || bytes[10] != b' '
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }

    let year: u16 = trimmed[0..4].parse().ok()?;
    let month: u16 = trimmed[5..7].parse().ok()?;
    let day: u16 = trimmed[8..10].parse().ok()?;
    let hour: u16 = trimmed[11..13].parse().ok()?;
    let minute: u16 = trimmed[14..16].parse().ok()?;
    let second: u16 = trimmed[17..19].parse().ok()?;

    if let Some(off_raw) = offset
        .map(|s| s.trim_matches(|c: char| c == '\0' || c.is_whitespace()))
        .filter(|s| !s.is_empty())
    {
        let iso = format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{off_raw}"
        );
        return FileTimestamps::parse_iso_utc(&iso);
    }

    #[cfg(windows)]
    if let Some(utc) = local_datetime_to_utc_windows(year, month, day, hour, minute, second) {
        return FileTimestamps::sanitize_utc(Some(utc));
    }

    let iso = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z");
    FileTimestamps::parse_iso_utc(&iso)
}

#[cfg(windows)]
fn local_datetime_to_utc_windows(
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
) -> Option<SystemTime> {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{SystemTimeToFileTime, TzSpecificLocalTimeToSystemTime};

    let local = SYSTEMTIME {
        wYear: year,
        wMonth: month,
        wDayOfWeek: 0,
        wDay: day,
        wHour: hour,
        wMinute: minute,
        wSecond: second,
        wMilliseconds: 0,
    };
    let mut utc = SYSTEMTIME::default();
    let mut ft = FILETIME::default();
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    let epoch_ticks = FileTimestamps::FILETIME_UNIX_EPOCH_SECS * 10_000_000;
    let unix_ticks = ticks.checked_sub(epoch_ticks)?;
    let secs = unix_ticks / 10_000_000;
    let nanos = ((unix_ticks % 10_000_000) * 100) as u32;
    Some(UNIX_EPOCH + Duration::new(secs, nanos))
}
