// SPDX-License-Identifier: GPL-2.0-only
//! Windows WIC HEIC -> JPEG decoding, EXIF orientation normalization,
//! and PR #512 atomic non-overwriting `save_converted_jpeg`.

use crate::MediaError;
use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, ImageEncoder, RgbaImage};
use windrop_transfer::media::MediaTypes;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Applies EXIF orientation (`1..=8`) to an RGBA image.
pub fn apply_exif_orientation(img: RgbaImage, orientation: u16) -> RgbaImage {
    match orientation {
        2 => image::imageops::flip_horizontal(&img),
        3 => image::imageops::rotate180(&img),
        4 => image::imageops::flip_vertical(&img),
        5 => image::imageops::flip_horizontal(&image::imageops::rotate90(&img)),
        6 => image::imageops::rotate90(&img),
        7 => image::imageops::flip_horizontal(&image::imageops::rotate270(&img)),
        8 => image::imageops::rotate270(&img),
        _ => img,
    }
}

/// A JPEG APP1 segment holds 65535 bytes, less its length field and the `Exif\0\0` header.
const MAX_EXIF_BYTES: usize = 65535 - 2 - 6;

/// The EXIF block of a HEIC (capture time, camera, location), adjusted for the converted
/// JPEG: its pixels are already upright (#790). None when it is missing, damaged or too large.
fn jpeg_exif(path: &Path, w: u32, h: u32) -> Option<Vec<u8>> {
    let mut input = io::BufReader::new(File::open(path).ok()?);
    let metadata = ::exif::Reader::new().read_from_container(&mut input).ok()?;
    let mut data = metadata.buf().to_vec();
    if data.len() > MAX_EXIF_BYTES {
        return None;
    }
    normalize_exif(&mut data, w, h)?;
    Some(data)
}

/// Sets Orientation to 1 and the size fields to `w` x `h`, and drops the embedded thumbnail.
/// Edits values in place, so every offset (MakerNote, GPS, capture time) stays valid.
fn normalize_exif(data: &mut [u8], w: u32, h: u32) -> Option<()> {
    let le = match data.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let word = |b: &[u8]| -> Option<u16> {
        let b: [u8; 2] = b.try_into().ok()?;
        Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let long = |b: &[u8]| -> Option<u32> {
        let b: [u8; 4] = b.try_into().ok()?;
        Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let mut offset = long(data.get(4..8)?)? as usize;
    for primary in [true, false] {
        let dir = data.get_mut(offset..).filter(|_| offset >= 8)?;
        let end = 2 + word(dir.get(..2)?)? as usize * 12;
        let mut sub = None;
        for entry in dir.get_mut(2..end)?.chunks_exact_mut(12) {
            let (tag, kind) = (word(&entry[..2])?, word(&entry[2..4])?);
            if long(&entry[4..8])? != 1 {
                continue;
            }
            let value = match (primary, tag) {
                (true, 0x8769) if kind == 4 => {
                    sub = Some(long(&entry[8..12])? as usize);
                    continue;
                }
                (true, 0x0112) => 1,
                (true, 0x0100) | (false, 0xa002) => w,
                (true, 0x0101) | (false, 0xa003) => h,
                _ => continue,
            };
            match kind {
                3 => {
                    let v = u16::try_from(value).ok()?;
                    entry[8..10].copy_from_slice(&if le { v.to_le_bytes() } else { v.to_be_bytes() });
                }
                4 => entry[8..12]
                    .copy_from_slice(&if le { value.to_le_bytes() } else { value.to_be_bytes() }),
                _ => return None,
            }
        }
        if primary {
            dir.get_mut(end..end + 4)?.fill(0);
        }
        match sub {
            Some(next) => offset = next,
            None => break,
        }
    }
    Some(())
}

/// Splits an ISO-BMFF range into `(type, payload)` boxes; stops at the first damaged one.
fn bmff_boxes(mut data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    while data.len() >= 8 {
        let short = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
        let kind = [data[4], data[5], data[6], data[7]];
        let (head, size) = match short {
            0 => (8, data.len()),
            1 => {
                let Some(long) = data.get(8..16).and_then(|b| b.try_into().ok()) else {
                    break;
                };
                (16, usize::try_from(u64::from_be_bytes(long)).unwrap_or(usize::MAX))
            }
            n => (8, n as usize),
        };
        if size < head || size > data.len() {
            break;
        }
        out.push((kind, &data[head..size]));
        data = &data[size..];
    }
    out
}

/// The RGB ICC profile of a HEIF file's primary item (#793). WIC hands the pixels over in the
/// photo's own colour space, so without it a Display P3 photo is shown as sRGB and looks pale.
/// Follows the item's property links: auxiliary images carry grey profiles of their own.
fn primary_icc_profile(file: &[u8]) -> Option<Vec<u8>> {
    fn child<'a>(data: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
        bmff_boxes(data).into_iter().find(|b| b.0 == *kind).map(|b| b.1)
    }
    fn take(data: &mut &[u8], n: usize) -> Option<u32> {
        let v = data.get(..n)?.iter().fold(0u32, |v, b| v << 8 | u32::from(*b));
        *data = &data[n..];
        Some(v)
    }
    let meta = child(file, b"meta")?.get(4..)?;
    let mut pitm = child(meta, b"pitm")?;
    let wide = take(&mut pitm, 4)? >> 24 != 0;
    let primary = take(&mut pitm, if wide { 4 } else { 2 })?;
    let iprp = child(meta, b"iprp")?;
    let properties = bmff_boxes(child(iprp, b"ipco")?);
    for (_, mut links) in bmff_boxes(iprp).into_iter().filter(|b| b.0 == *b"ipma") {
        let header = take(&mut links, 4)?;
        let (id_len, index_len) = (if header >> 24 == 0 { 2 } else { 4 }, 1 + (header & 1) as usize);
        for _ in 0..take(&mut links, 4)? {
            let item = take(&mut links, id_len)?;
            for _ in 0..take(&mut links, 1)? {
                let index = take(&mut links, index_len)? & if index_len == 2 { 0x7fff } else { 0x7f };
                if item != primary || index == 0 {
                    continue;
                }
                let Some((kind, body)) = properties.get(index as usize - 1) else {
                    continue;
                };
                if kind != b"colr" || !matches!(body.get(..4), Some(b"prof" | b"rICC")) {
                    continue;
                }
                let icc = &body[4..];
                if icc.get(16..20) == Some(b"RGB ".as_slice()) && icc.get(36..40) == Some(b"acsp".as_slice()) {
                    return Some(icc.to_vec());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use ::exif::{In, Reader, Tag, Value};

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
        b.extend_from_slice(kind);
        b.extend_from_slice(body);
        b
    }

    fn profile(space: &[u8; 4], mark: u8) -> Vec<u8> {
        let mut icc = vec![mark; 132];
        icc[16..20].copy_from_slice(space);
        icc[36..40].copy_from_slice(b"acsp");
        icc
    }

    /// Item 1 is an auxiliary grey image, item 2 the primary photo.
    fn heif(primary: u8) -> Vec<u8> {
        let colr = |icc: Vec<u8>| boxed(b"colr", &[b"prof".to_vec(), icc].concat());
        let ipco = boxed(
            b"ipco",
            &[colr(profile(b"GRAY", 1)), boxed(b"irot", &[1]), colr(profile(b"RGB ", 2))].concat(),
        );
        let ipma = boxed(b"ipma", &[0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 1, 1, 0, 2, 2, 0x82, 3]);
        let meta = [
            vec![0; 4],
            boxed(b"pitm", &[0, 0, 0, 0, 0, primary]),
            boxed(b"iprp", &[ipco, ipma].concat()),
        ]
        .concat();
        [boxed(b"ftyp", b"heic"), boxed(b"meta", &meta), boxed(b"mdat", &[7; 9])].concat()
    }

    #[test]
    fn icc_comes_from_the_primary_item_only() {
        assert_eq!(primary_icc_profile(&heif(2)), Some(profile(b"RGB ", 2)));
        assert_eq!(primary_icc_profile(&heif(1)), None);
        let whole = heif(2);
        for cut in 0..whole.len() - 17 {
            assert_eq!(primary_icc_profile(&whole[..cut]), None, "cut at {cut}");
        }
    }

    #[test]
    fn jpeg_keeps_time_and_profile_and_is_upright() {
        let mut tiff = b"II*\0\x08\0\0\0\x02\0".to_vec();
        tiff.extend_from_slice(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0");
        tiff.extend_from_slice(b"\x69\x87\x04\0\x01\0\0\0\x26\0\0\0");
        tiff.extend_from_slice(b"\0\0\0\0\x01\0");
        tiff.extend_from_slice(b"\x03\x90\x02\0\x14\0\0\0\x38\0\0\0");
        tiff.extend_from_slice(b"\0\0\0\x002026:01:17 16:10:08\0");
        normalize_exif(&mut tiff, 1, 1).unwrap();
        let icc = profile(b"RGB ", 2);
        let mut jpeg = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, 92);
        encoder.set_exif_metadata(tiff).unwrap();
        encoder.set_icc_profile(icc.clone()).unwrap();
        encoder.write_image(&[1, 2, 3], 1, 1, ColorType::Rgb8.into()).unwrap();
        assert!(jpeg.windows(icc.len()).any(|w| w == icc));
        let x = Reader::new().read_from_container(&mut io::Cursor::new(jpeg)).unwrap();
        let turn = x.get_field(Tag::Orientation, In::PRIMARY).unwrap();
        assert_eq!(turn.value.get_uint(0), Some(1));
        let date = x.get_field(Tag::DateTimeOriginal, In::PRIMARY).unwrap();
        assert!(matches!(&date.value, Value::Ascii(v) if v[0].as_slice() == b"2026:01:17 16:10:08"));
    }

    #[test]
    fn big_endian_and_damaged_exif() {
        let mut b = *b"MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x08\0\0\0\0\0\0";
        normalize_exif(&mut b, 4, 3).unwrap();
        assert_eq!(&b[18..20], &[0, 1]);
        for cut in 0..b.len() {
            assert!(normalize_exif(&mut b[..cut].to_vec(), 4, 3).is_none(), "cut at {cut}");
        }
    }
}

/// Converts a `.heic` / `.heif` photo into a sibling `.jpg` copy using Windows WIC
/// (requires Microsoft's HEIF Image Extensions on Windows 10/11).
pub fn try_convert_heic_to_jpg(source_path: &Path) -> Result<PathBuf, MediaError> {
    if !source_path.is_file() || !MediaTypes::is_heic(source_path) {
        return Err(MediaError::Codec("not an existing HEIC/HEIF file".into()));
    }
    let dir = source_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("image");

    let img = decode_image_with_wic_rgba(source_path)?;
    let rgb = image::DynamicImage::ImageRgba8(img).to_rgb8();
    let (w, h) = rgb.dimensions();
    // Best effort: a photo whose metadata cannot be carried over still gets its JPG.
    let exif = jpeg_exif(source_path, w, h);
    let icc = fs::read(source_path).ok().and_then(|b| primary_icc_profile(&b));

    save_converted_jpeg(dir, stem, |file| {
        let mut writer = BufWriter::new(file);
        let mut encoder = JpegEncoder::new_with_quality(&mut writer, 92);
        if let Some(exif) = exif {
            let _ = encoder.set_exif_metadata(exif);
        }
        if let Some(icc) = icc {
            let _ = encoder.set_icc_profile(icc);
        }
        encoder
            .write_image(rgb.as_raw(), w, h, ColorType::Rgb8.into())
            .map_err(MediaError::Image)?;
        writer.flush().map_err(MediaError::Io)?;
        Ok(())
    })
}

/// Decodes any WIC-supported image (including `.heic`/`.heif` when HEIF extension is installed)
/// into an EXIF-oriented `RgbaImage`.
#[cfg(windows)]
pub fn decode_image_with_wic_rgba(path: &Path) -> Result<RgbaImage, MediaError> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{PCWSTR, PROPVARIANT};
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICImagingFactory,
        IWICMetadataQueryReader, WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom,
        WICDecodeMetadataCacheOnLoad,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    // S_OK (0) or S_FALSE (1) mean we must pair with CoUninitialize; RPC_E_CHANGED_MODE means STA is active.
    let com_guard = ComGuard(hr.is_ok());

    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| MediaError::Codec(format!("WIC factory failed: {e}")))?;

    let wide_path: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let decoder = unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(wide_path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )
    }
    .map_err(|e| MediaError::Codec(format!("WIC decode failed: {e}")))?;

    let frame = unsafe { decoder.GetFrame(0) }
        .map_err(|e| MediaError::Codec(format!("WIC frame 0 missing: {e}")))?;

    let mut w = 0u32;
    let mut h = 0u32;
    unsafe { frame.GetSize(&mut w, &mut h) }
        .map_err(|e| MediaError::Codec(format!("WIC GetSize failed: {e}")))?;
    if w == 0 || h == 0 {
        return Err(MediaError::Codec("WIC image has zero dimensions".into()));
    }

    let orientation = unsafe {
        frame
            .GetMetadataQueryReader()
            .ok()
            .and_then(|qr| query_wic_orientation(&qr))
    }
    .or_else(|| crate::exif::read_orientation(path))
    .unwrap_or(1);

    unsafe fn query_wic_orientation(qr: &IWICMetadataQueryReader) -> Option<u16> {
        for query in [
            windows::core::w!("System.Photo.Orientation"),
            windows::core::w!("/app1/ifd/{ushort=274}"),
            windows::core::w!("/ifd/{ushort=274}"),
        ] {
            let mut pv = PROPVARIANT::default();
            if qr.GetMetadataByName(query, &mut pv).is_ok() {
                if let Ok(val) = u16::try_from(&pv) {
                    return Some(val);
                }
            }
        }
        None
    }

    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|e| MediaError::Codec(format!("WIC converter failed: {e}")))?;
    unsafe {
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| MediaError::Codec(format!("WIC format convert failed: {e}")))?;

    let stride = w
        .checked_mul(4)
        .ok_or_else(|| MediaError::Codec("image stride overflow".into()))?;
    let buf_len = (stride as usize)
        .checked_mul(h as usize)
        .ok_or_else(|| MediaError::Codec("image buffer overflow".into()))?;
    let mut pixels = vec![0u8; buf_len];
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut pixels) }
        .map_err(|e| MediaError::Codec(format!("WIC CopyPixels failed: {e}")))?;

    drop(com_guard);

    let raw = RgbaImage::from_raw(w, h, pixels)
        .ok_or_else(|| MediaError::Codec("invalid WIC RGBA buffer".into()))?;
    Ok(apply_exif_orientation(raw, orientation))
}

#[cfg(not(windows))]
pub fn decode_image_with_wic_rgba(_path: &Path) -> Result<RgbaImage, MediaError> {
    Err(MediaError::Unsupported("Windows WIC required for HEIC"))
}

/// PR #512: Atomically writes encoded JPEG bytes to `<dir>/<uuid>.tmp` (`create_new(true)`)
/// and claims the first unused name among `stem.jpg`, `stem (2).jpg`..`stem (999).jpg`,
/// `stem-<uuid>.jpg` using a non-overwriting OS rename (`ReplaceIfExists = false`).
/// Cleans up `.tmp` on any failure.
pub fn save_converted_jpeg<F>(dir: &Path, stem: &str, encode: F) -> Result<PathBuf, MediaError>
where
    F: FnOnce(&mut File) -> Result<(), MediaError>,
{
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!("{}.tmp", Uuid::new_v4().simple()));

    struct Cleanup<'a> {
        path: &'a Path,
        published: bool,
    }
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            if !self.published {
                let _ = fs::remove_file(self.path);
            }
        }
    }

    let mut guard = Cleanup {
        path: &tmp,
        published: false,
    };

    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        encode(&mut file)?;
        file.flush()?;
    }

    for i in 1..=1000 {
        let name = if i == 1 {
            stem.to_string()
        } else if i < 1000 {
            format!("{stem} ({i})")
        } else {
            format!("{stem}-{}", Uuid::new_v4().simple())
        };
        let target = dir.join(format!("{name}.jpg"));
        if target.exists() {
            continue;
        }
        match rename_no_overwrite(&tmp, &target) {
            Ok(()) => {
                guard.published = true;
                return Ok(target);
            }
            Err(e) if is_already_exists(&e) || target.exists() => continue,
            Err(e) => return Err(MediaError::Io(e)),
        }
    }

    Err(MediaError::Io(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "No available JPEG filename.",
    )))
}

fn is_already_exists(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::AlreadyExists {
        return true;
    }
    #[cfg(windows)]
    {
        matches!(e.raw_os_error(), Some(80 | 183)) // ERROR_FILE_EXISTS | ERROR_ALREADY_EXISTS
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(windows)]
fn rename_no_overwrite(src: &Path, dst: &Path) -> io::Result<()> {
    use std::mem::offset_of;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FileRenameInfo, SetFileInformationByHandle, DELETE,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_RENAME_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, OPEN_EXISTING,
    };

    const SYNCHRONIZE: u32 = 0x0010_0000;

    let src_wide: Vec<u16> = src
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_abs = fs::canonicalize(dst.parent().unwrap_or_else(|| Path::new(".")))
        .map(|p| p.join(dst.file_name().unwrap_or_default()))
        .unwrap_or_else(|_| dst.to_path_buf());
    // Strip verbatim \\?\ prefix if canonicalize added it only when dst didn't have one;
    // SetFileInformationByHandle accepts both, and canonicalize keeps it valid >260 chars too.
    let dst_wide: Vec<u16> = dst_abs.as_os_str().encode_wide().collect();
    let file_name_bytes = dst_wide
        .len()
        .checked_mul(2)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination path too long"))?;

    let header_bytes = offset_of!(FILE_RENAME_INFO, FileName);
    let total_bytes = header_bytes + file_name_bytes as usize + 2; // +2 for trailing NUL
    let mut buf = vec![0u8; total_bytes];
    unsafe {
        let info = &mut *(buf.as_mut_ptr() as *mut FILE_RENAME_INFO);
        info.Anonymous.ReplaceIfExists = 0; // FALSE: atomic fail-if-exists
        info.RootDirectory = ptr::null_mut();
        info.FileNameLength = file_name_bytes;
        let name_dst = buf.as_mut_ptr().add(header_bytes) as *mut u16;
        ptr::copy_nonoverlapping(dst_wide.as_ptr(), name_dst, dst_wide.len());
    }

    unsafe {
        let handle = CreateFileW(
            src_wide.as_ptr(),
            DELETE | SYNCHRONIZE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            ptr::null_mut(),
        );
        if handle == INVALID_HANDLE_VALUE || handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = SetFileInformationByHandle(
            handle,
            FileRenameInfo,
            buf.as_ptr().cast(),
            total_bytes as u32,
        );
        let err = if ok == 0 {
            Some(io::Error::last_os_error())
        } else {
            None
        };
        CloseHandle(handle);
        match err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[cfg(not(windows))]
fn rename_no_overwrite(src: &Path, dst: &Path) -> io::Result<()> {
    fs::hard_link(src, dst)?;
    fs::remove_file(src)
}
