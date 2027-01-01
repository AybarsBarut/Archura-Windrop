// SPDX-License-Identifier: GPL-2.0-only
//! STA Windows clipboard helper: dual `CF_HDROP` + `CF_DIB` writer, `SetClipboardText`,
//! `ReadClipboardText` (respecting `ExcludeClipboardContentFromMonitorProcessing`),
//! `CanPasteClipboard`, and `ExtractClipboardPayload` with legacy 32-bit DIB alpha repair
//! (`app/client/ClipboardData.cs` & `MediaHelper.cs`).

use crate::contract::ClipboardResult;
use crate::d2d::{ensure_com_sta, D2dEnv};
use crate::ole_drop::{decode_clipboard_text_bytes, read_hglobal, write_shared_temp};
use windrop_core::history::TransferHistory;
use windrop_core::l10n::L;
use windrop_core::media_and_folders::{MediaTypes, ReceivedText};
use windrop_core::transfers::is_sendable_url;
use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

use windows::Win32::Foundation::{BOOL, HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;
use windows::Win32::Graphics::Imaging::{
    GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, IWICBitmap, IWICFormatConverter,
    WICBitmapAlphaChannelOption, WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut,
    WICDecodeMetadataCacheOnDemand, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_TEXT, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};

pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;

fn cf_png() -> u32 {
    static CF: OnceLock<u32> = OnceLock::new();
    *CF.get_or_init(|| unsafe { RegisterClipboardFormatW(windows::core::w!("PNG")) })
}

fn cf_exclude_monitor() -> u32 {
    static CF: OnceLock<u32> = OnceLock::new();
    *CF.get_or_init(|| unsafe {
        RegisterClipboardFormatW(windows::core::w!(
            "ExcludeClipboardContentFromMonitorProcessing"
        ))
    })
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, String> {
        ensure_com_sta();
        for attempt in 0..5 {
            if unsafe { OpenClipboard(HWND::default()).is_ok() } {
                return Ok(Self);
            }
            if attempt < 4 {
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        }
        Err("the clipboard is busy".to_string())
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn alloc_hglobal_bytes(bytes: &[u8]) -> Result<HGLOBAL, String> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(mem);
        if ptr.is_null() {
            return Err("GlobalLock failed".to_string());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = GlobalUnlock(mem);
        Ok(mem)
    }
}

pub fn set_clipboard_text(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Err("text is missing".to_string());
    }
    let _guard = ClipboardGuard::open()?;
    unsafe {
        EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
        let wide: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
        let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let mem = alloc_hglobal_bytes(bytes)?;
        SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(mem.0))
            .map_err(|e| format!("SetClipboardData failed: {e}"))?;
    }
    Ok(())
}

/// Reads clipboard Unicode text while honoring `ExcludeClipboardContentFromMonitorProcessing`.
pub fn read_clipboard_text() -> Result<String, String> {
    let _guard = ClipboardGuard::open()?;
    unsafe {
        if IsClipboardFormatAvailable(cf_exclude_monitor()).is_ok() {
            return Err("private".to_string());
        }
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok() {
            if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
                if let Some(bytes) = read_hglobal(HGLOBAL(h.0), 4 * 1024 * 1024) {
                    let s = decode_clipboard_text_bytes(&bytes, true);
                    let capped: String = s.chars().take(65536).collect();
                    return Ok(capped);
                }
            }
        }
        if IsClipboardFormatAvailable(CF_TEXT.0 as u32).is_ok() {
            if let Ok(h) = GetClipboardData(CF_TEXT.0 as u32) {
                if let Some(bytes) = read_hglobal(HGLOBAL(h.0), 4 * 1024 * 1024) {
                    let s = decode_clipboard_text_bytes(&bytes, false);
                    let capped: String = s.chars().take(65536).collect();
                    return Ok(capped);
                }
            }
        }
    }
    Ok(String::new())
}

/// Lightweight format-only check for enabling the Paste button.
pub fn can_paste_clipboard() -> bool {
    ensure_com_sta();
    unsafe {
        IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok()
            || IsClipboardFormatAvailable(cf_png()).is_ok()
            || IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok()
            || IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok()
            || IsClipboardFormatAvailable(CF_TEXT.0 as u32).is_ok()
    }
}

/// Extracts clipboard content in priority order:
/// 1. `CF_HDROP` local files
/// 2. `"PNG"` raw stream -> temp `.png`
/// 3. `CF_DIB` bitmap (with legacy 32-bit zero-alpha repair) -> temp `.png`
/// 4. Sendable URL -> `[url]`
/// 5. Verbatim text -> temp `.txt`
pub fn extract_clipboard_payload() -> Vec<String> {
    let Ok(_guard) = ClipboardGuard::open() else {
        return Vec::new();
    };
    unsafe {
        // 1. CF_HDROP
        if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
            if let Ok(h) = GetClipboardData(CF_HDROP.0 as u32) {
                let hdrop = HDROP(h.0);
                let count = DragQueryFileW(hdrop, u32::MAX, None);
                let mut paths = Vec::new();
                for i in 0..count {
                    let len = DragQueryFileW(hdrop, i, None);
                    if len == 0 {
                        continue;
                    }
                    let mut buf = vec![0u16; len as usize + 1];
                    let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                    if copied > 0 {
                        let s = String::from_utf16_lossy(&buf[..copied as usize]);
                        let trimmed = s.trim();
                        if !trimmed.is_empty() {
                            paths.push(trimmed.to_string());
                        }
                    }
                }
                if !paths.is_empty() {
                    return paths;
                }
            }
        }

        // 2. Raw "PNG" stream
        if IsClipboardFormatAvailable(cf_png()).is_ok() {
            if let Ok(h) = GetClipboardData(cf_png()) {
                if let Some(bytes) = read_hglobal(HGLOBAL(h.0), MAX_IMAGE_BYTES) {
                    if !bytes.is_empty() {
                        if let Ok(p) = write_shared_temp(Some("clipboard"), "image", ".png", &bytes)
                        {
                            return vec![p.to_string_lossy().into_owned()];
                        }
                    }
                }
            }
        }

        // 3. CF_DIB (with legacy zero-alpha repair)
        if IsClipboardFormatAvailable(CF_DIB.0 as u32).is_ok() {
            if let Ok(h) = GetClipboardData(CF_DIB.0 as u32) {
                if let Some(dib_bytes) = read_hglobal(HGLOBAL(h.0), MAX_IMAGE_BYTES) {
                    if let Some(png_bytes) = dib_to_png_with_alpha_repair(&dib_bytes) {
                        if let Ok(p) =
                            write_shared_temp(Some("clipboard"), "image", ".png", &png_bytes)
                        {
                            return vec![p.to_string_lossy().into_owned()];
                        }
                    }
                }
            }
        }

        // 4 & 5. Text / URL
        let mut text: Option<String> = None;
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_ok() {
            if let Ok(h) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
                if let Some(bytes) = read_hglobal(HGLOBAL(h.0), 16 * 1024 * 1024) {
                    text = Some(decode_clipboard_text_bytes(&bytes, true));
                }
            }
        } else if IsClipboardFormatAvailable(CF_TEXT.0 as u32).is_ok() {
            if let Ok(h) = GetClipboardData(CF_TEXT.0 as u32) {
                if let Some(bytes) = read_hglobal(HGLOBAL(h.0), 16 * 1024 * 1024) {
                    text = Some(decode_clipboard_text_bytes(&bytes, false));
                }
            }
        }

        if let Some(t) = text {
            if !t.trim().is_empty() {
                let trimmed = t.trim();
                if is_sendable_url(trimmed) {
                    return vec![trimmed.to_string()];
                }
                let title = first_non_empty_line(&t, 36);
                if let Ok(p) = write_shared_temp(Some(&title), "text", ".txt", t.as_bytes()) {
                    return vec![p.to_string_lossy().into_owned()];
                }
            }
        }
    }
    Vec::new()
}

pub fn first_non_empty_line(text: &str, max_len: usize) -> String {
    for raw in text.split(['\r', '\n']) {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let clipped: String = line.chars().take(max_len).collect();
        return clipped.trim().to_string();
    }
    "text".to_string()
}

/// Repairs legacy 32-bit BGRA clipboard bitmaps where RGB has pixel data but every alpha byte is `0`.
/// Returns `true` if alpha was repaired (set to 255).
pub fn repair_legacy_bgra_alpha(bgra: &mut [u8]) -> bool {
    let mut has_color = false;
    for px in bgra.chunks_exact(4) {
        if px[3] != 0 {
            return false;
        }
        if (px[0] | px[1] | px[2]) != 0 {
            has_color = true;
        }
    }
    if !has_color {
        return false;
    }
    for px in bgra.chunks_exact_mut(4) {
        px[3] = 255;
    }
    true
}

/// Encodes raw BGRA pixels (`width * height * 4`) to PNG via WIC, applying legacy zero-alpha repair.
pub fn encode_bgra_to_png_with_alpha_repair(
    width: u32,
    height: u32,
    bgra: &[u8],
) -> Option<Vec<u8>> {
    if width == 0 || height == 0 || bgra.len() < (width as usize) * (height as usize) * 4 {
        return None;
    }
    let mut pixels = bgra[..(width as usize) * (height as usize) * 4].to_vec();
    repair_legacy_bgra_alpha(&mut pixels);
    encode_bgra_to_png_exact(width, height, &pixels)
}

pub fn encode_bgra_to_png_exact(width: u32, height: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    let env = D2dEnv::new().ok()?;
    let stride = width * 4;
    unsafe {
        let bmp: IWICBitmap = env
            .wic
            .CreateBitmapFromMemory(width, height, &GUID_WICPixelFormat32bppBGRA, stride, bgra)
            .ok()?;
        let stream: IStream = CreateStreamOnHGlobal(HGLOBAL::default(), true).ok()?;
        let encoder = env
            .wic
            .CreateEncoder(&GUID_ContainerFormatPng, null())
            .ok()?;
        encoder
            .Initialize(
                &stream,
                windows::Win32::Graphics::Imaging::WICBitmapEncoderNoCache,
            )
            .ok()?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, null_mut()).ok()?;
        let frame = frame?;
        frame.Initialize(None).ok()?;
        frame.SetSize(width, height).ok()?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt).ok()?;
        frame.WriteSource(&bmp, null()).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;

        let mut stat = STATSTG::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let len = stat.cbSize as usize;
        if len > MAX_IMAGE_BYTES {
            return None;
        }
        let mut out = vec![0u8; len];
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut read = 0u32;
        if stream
            .Read(out.as_mut_ptr() as *mut c_void, len as u32, Some(&mut read))
            .is_err()
        {
            return None;
        }
        out.truncate(read as usize);
        Some(out)
    }
}

/// Converts a Windows `CF_DIB` byte buffer into a PNG byte buffer, repairing 32-bit zero alpha.
pub fn dib_to_png_with_alpha_repair(dib: &[u8]) -> Option<Vec<u8>> {
    if dib.len() < size_of::<BITMAPINFOHEADER>() {
        return None;
    }
    let header_size = u32::from_le_bytes(dib[0..4].try_into().ok()?) as usize;
    if header_size < size_of::<BITMAPINFOHEADER>() || header_size > dib.len() {
        return None;
    }
    let width = i32::from_le_bytes(dib[4..8].try_into().ok()?);
    let height_raw = i32::from_le_bytes(dib[8..12].try_into().ok()?);
    let bit_count = u16::from_le_bytes(dib[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(dib[16..20].try_into().ok()?);
    let clr_used = u32::from_le_bytes(dib[32..36].try_into().ok()?);

    if width <= 0 || height_raw == 0 {
        return None;
    }
    let w = width as u32;
    let h = height_raw.unsigned_abs();
    let top_down = height_raw < 0;

    // Fast direct decode for uncompressed / BITFIELDS 32bpp DIBs so 0-alpha repair is exact.
    if bit_count == 32 && (compression == 0 /* BI_RGB */ || compression == 3/* BI_BITFIELDS */) {
        let mask_bytes = if compression == 3 && header_size == 40 {
            12
        } else {
            0
        };
        let palette_bytes = if clr_used > 0 && header_size == 40 {
            (clr_used as usize) * 4
        } else {
            0
        };
        let px_offset = header_size + mask_bytes + palette_bytes;
        let stride = (w as usize) * 4;
        if px_offset + stride * (h as usize) <= dib.len() {
            let mut bgra = vec![0u8; stride * (h as usize)];
            for row in 0..(h as usize) {
                let src_row = if top_down {
                    row
                } else {
                    (h as usize) - 1 - row
                };
                let src = &dib[px_offset + src_row * stride..px_offset + (src_row + 1) * stride];
                bgra[row * stride..(row + 1) * stride].copy_from_slice(src);
            }
            return encode_bgra_to_png_with_alpha_repair(w, h, &bgra);
        }
    }

    // Fallback: prepend BITMAPFILEHEADER and decode via WIC.
    let mut bmp_file = Vec::with_capacity(14 + dib.len());
    bmp_file.extend_from_slice(b"BM");
    bmp_file.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
    bmp_file.extend_from_slice(&0u32.to_le_bytes());
    let off_bits = 14
        + header_size as u32
        + if compression == 3 && header_size == 40 {
            12
        } else {
            0
        };
    bmp_file.extend_from_slice(&off_bits.to_le_bytes());
    bmp_file.extend_from_slice(dib);

    let env = D2dEnv::new().ok()?;
    unsafe {
        let mem = alloc_hglobal_bytes(&bmp_file).ok()?;
        let stream = CreateStreamOnHGlobal(mem, true).ok()?;
        let decoder = env
            .wic
            .CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let conv: IWICFormatConverter = env.wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )
        .ok()?;
        let (mut fw, mut fh) = (0u32, 0u32);
        conv.GetSize(&mut fw, &mut fh).ok()?;
        let mut bgra = vec![0u8; (fw as usize) * (fh as usize) * 4];
        let rc = WICRect {
            X: 0,
            Y: 0,
            Width: fw as i32,
            Height: fh as i32,
        };
        conv.CopyPixels(&rc, fw * 4, &mut bgra).ok()?;
        encode_bgra_to_png_with_alpha_repair(fw, fh, &bgra)
    }
}

/// Copies a URL, text batch, or dual `CF_HDROP` + `CF_DIB` image to the Windows clipboard.
pub fn set_clipboard_dual(
    paths: &[PathBuf],
    url: Option<&str>,
    prefer_text: bool,
) -> ClipboardResult {
    // Older records cached the first embedded URL even for mixed text.
    let url = url.filter(|_| {
        !(prefer_text && paths.len() == 1
            && paths[0].extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
            && paths[0].is_file() && !paths[0].is_symlink())
    });
    if let Some(u) = url {
        if TransferHistory::is_web_url(u) {
            return match set_clipboard_text(u) {
                Ok(()) => ClipboardResult {
                    ok: true,
                    label: TransferHistory::short_url_label(u),
                    error: String::new(),
                },
                Err(e) => ClipboardResult {
                    ok: false,
                    label: String::new(),
                    error: e,
                },
            };
        }
    }

    let mut seen = HashSet::new();
    let existing: Vec<PathBuf> = paths
        .iter()
        .filter(|p| p.exists())
        .filter(|p| seen.insert(p.to_string_lossy().to_ascii_lowercase()))
        .cloned()
        .collect();
    if existing.is_empty() {
        return ClipboardResult {
            ok: false,
            label: String::new(),
            error: L::t("clip.missing"),
        };
    }

    if existing.len() == 1 {
        let link_url = TransferHistory::try_read_url_file(&existing[0]);
        if TransferHistory::is_web_url(&link_url) {
            return match set_clipboard_text(&link_url) {
                Ok(()) => ClipboardResult {
                    ok: true,
                    label: TransferHistory::short_url_label(&link_url),
                    error: String::new(),
                },
                Err(e) => ClipboardResult {
                    ok: false,
                    label: String::new(),
                    error: e,
                },
            };
        }
    }

    let file_label = if existing.len() == 1 {
        existing[0]
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string()
    } else {
        L::f("done.items", &[&existing.len()])
    };

    if prefer_text {
        let refs: Vec<&Path> = existing.iter().map(PathBuf::as_path).collect();
        if let Some(text) = ReceivedText::try_read_batch(&refs) {
            return match set_clipboard_text(&text) {
                Ok(()) => ClipboardResult {
                    ok: true,
                    label: file_label,
                    error: String::new(),
                },
                Err(e) => ClipboardResult {
                    ok: false,
                    label: String::new(),
                    error: e,
                },
            };
        }
    }

    let image_file = existing
        .iter()
        .find(|p| p.is_file() && MediaTypes::is_image(p));
    let include_bitmap = image_file.is_some()
        && (existing.len() == 1
            || existing
                .iter()
                .all(|p| MediaTypes::is_image(p) || MediaTypes::is_motion(p)));

    let dib = if include_bitmap {
        image_file.and_then(|p| build_cf_dib_from_file(p))
    } else {
        None
    };

    let hdrop_bytes = build_cf_hdrop_bytes(&existing);
    let Ok(_guard) = ClipboardGuard::open() else {
        return ClipboardResult {
            ok: false,
            label: String::new(),
            error: "the clipboard is busy".to_string(),
        };
    };

    unsafe {
        if let Err(e) = EmptyClipboard() {
            return ClipboardResult {
                ok: false,
                label: String::new(),
                error: e.to_string(),
            };
        }
        match alloc_hglobal_bytes(&hdrop_bytes) {
            Ok(mem) => {
                if let Err(e) = SetClipboardData(CF_HDROP.0 as u32, HANDLE(mem.0)) {
                    return ClipboardResult {
                        ok: false,
                        label: String::new(),
                        error: e.to_string(),
                    };
                }
            }
            Err(e) => {
                return ClipboardResult {
                    ok: false,
                    label: String::new(),
                    error: e,
                }
            }
        }
        if let Some(dib_bytes) = dib {
            if let Ok(mem) = alloc_hglobal_bytes(&dib_bytes) {
                let _ = SetClipboardData(CF_DIB.0 as u32, HANDLE(mem.0));
            }
        }
    }

    ClipboardResult {
        ok: true,
        label: file_label,
        error: String::new(),
    }
}

pub fn build_cf_hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let df = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: BOOL(0),
        fWide: BOOL(1),
    };
    let mut out = Vec::new();
    let df_bytes = unsafe {
        std::slice::from_raw_parts(&df as *const DROPFILES as *const u8, size_of::<DROPFILES>())
    };
    out.extend_from_slice(df_bytes);
    for p in paths {
        for u in p.to_string_lossy().encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn build_cf_dib_from_file(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    let env = D2dEnv::new().ok()?;
    unsafe {
        let mem = alloc_hglobal_bytes(&bytes).ok()?;
        let stream = CreateStreamOnHGlobal(mem, true).ok()?;
        let decoder = env
            .wic
            .CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let conv: IWICFormatConverter = env.wic.CreateFormatConverter().ok()?;
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )
        .ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        conv.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let stride = (w as usize) * 4;
        let mut bgra = vec![0u8; stride * (h as usize)];
        let rc = WICRect {
            X: 0,
            Y: 0,
            Width: w as i32,
            Height: h as i32,
        };
        conv.CopyPixels(&rc, stride as u32, &mut bgra).ok()?;

        // Composite onto white so opaque-expected targets (WeChat/QQ/Paint) never see black transparent backgrounds.
        for px in bgra.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a < 255 {
                let inv = 255 - a;
                px[0] = ((px[0] as u32 * a + 255 * inv) / 255) as u8;
                px[1] = ((px[1] as u32 * a + 255 * inv) / 255) as u8;
                px[2] = ((px[2] as u32 * a + 255 * inv) / 255) as u8;
                px[3] = 255;
            }
        }

        let bih = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: h as i32, // bottom-up DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0, // BI_RGB
            biSizeImage: (stride * (h as usize)) as u32,
            ..Default::default()
        };
        let bih_bytes = std::slice::from_raw_parts(
            &bih as *const BITMAPINFOHEADER as *const u8,
            size_of::<BITMAPINFOHEADER>(),
        );
        let mut out = Vec::with_capacity(bih_bytes.len() + bgra.len());
        out.extend_from_slice(bih_bytes);
        for row in (0..(h as usize)).rev() {
            out.extend_from_slice(&bgra[row * stride..(row + 1) * stride]);
        }
        Some(out)
    }
}

pub fn unused_alpha_option() -> WICBitmapAlphaChannelOption {
    WICBitmapAlphaChannelOption(0)
}
