// SPDX-License-Identifier: GPL-2.0-only
//! JPEG 2000 (`.jp2`) encoding & decoding via `openjpeg-sys` (OpenJPEG 2.5.x).
//! Implements AirDrop `FileIcon` generation (`<= 480 px`, white alpha composite,
//! `<= 64 KiB` target / `<= 96 KiB` cap) and `prepare_toast_preview`.

use crate::MediaError;
use image::{ColorType, ImageEncoder, RgbaImage};
use windrop_transfer::media::MediaTypes;
use openjpeg_sys as opj;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};

pub const AIRDROP_ICON_MAX_DIM: u32 = 480;
pub const AIRDROP_ICON_TARGET_BYTES: usize = 65_536;
pub const AIRDROP_ICON_MAX_BYTES: usize = 98_304;
pub const AIRDROP_ICON_MIN_BYTES: usize = 16;

struct CodecGuard(*mut opj::opj_codec_t);
impl Drop for CodecGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { opj::opj_destroy_codec(self.0) };
        }
    }
}

struct StreamGuard(*mut opj::opj_stream_t);
impl Drop for StreamGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { opj::opj_stream_destroy(self.0) };
        }
    }
}

struct ImageGuard(*mut opj::opj_image_t);
impl Drop for ImageGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { opj::opj_image_destroy(self.0) };
        }
    }
}

struct MemRead<'a> {
    data: &'a [u8],
    pos: usize,
}

unsafe extern "C" fn mem_read(
    p_buffer: *mut c_void,
    p_nb_bytes: opj::OPJ_SIZE_T,
    p_user_data: *mut c_void,
) -> opj::OPJ_SIZE_T {
    let st = &mut *(p_user_data as *mut MemRead<'_>);
    if st.pos >= st.data.len() {
        return opj::OPJ_SIZE_T::MAX;
    }
    let avail = st.data.len() - st.pos;
    let n = avail.min(p_nb_bytes);
    if n == 0 {
        return opj::OPJ_SIZE_T::MAX;
    }
    std::ptr::copy_nonoverlapping(st.data.as_ptr().add(st.pos), p_buffer as *mut u8, n);
    st.pos += n;
    n
}

unsafe extern "C" fn mem_read_skip(
    p_nb_bytes: opj::OPJ_OFF_T,
    p_user_data: *mut c_void,
) -> opj::OPJ_OFF_T {
    let st = &mut *(p_user_data as *mut MemRead<'_>);
    let target = (st.pos as i64).saturating_add(p_nb_bytes);
    if target < 0 || (target as usize) > st.data.len() {
        return -1;
    }
    st.pos = target as usize;
    p_nb_bytes
}

unsafe extern "C" fn mem_read_seek(
    p_nb_bytes: opj::OPJ_OFF_T,
    p_user_data: *mut c_void,
) -> opj::OPJ_BOOL {
    let st = &mut *(p_user_data as *mut MemRead<'_>);
    if p_nb_bytes < 0 || (p_nb_bytes as usize) > st.data.len() {
        return opj::OPJ_FALSE as opj::OPJ_BOOL;
    }
    st.pos = p_nb_bytes as usize;
    opj::OPJ_TRUE as opj::OPJ_BOOL
}

struct MemWrite {
    buf: Vec<u8>,
    pos: usize,
}

unsafe extern "C" fn mem_write(
    p_buffer: *mut c_void,
    p_nb_bytes: opj::OPJ_SIZE_T,
    p_user_data: *mut c_void,
) -> opj::OPJ_SIZE_T {
    let st = &mut *(p_user_data as *mut MemWrite);
    let end = st.pos.saturating_add(p_nb_bytes);
    if end > st.buf.len() {
        st.buf.resize(end, 0);
    }
    std::ptr::copy_nonoverlapping(p_buffer as *const u8, st.buf.as_mut_ptr().add(st.pos), p_nb_bytes);
    st.pos = end;
    p_nb_bytes
}

unsafe extern "C" fn mem_write_skip(
    p_nb_bytes: opj::OPJ_OFF_T,
    p_user_data: *mut c_void,
) -> opj::OPJ_OFF_T {
    let st = &mut *(p_user_data as *mut MemWrite);
    let target = (st.pos as i64).saturating_add(p_nb_bytes);
    if target < 0 {
        return -1;
    }
    let target = target as usize;
    if target > st.buf.len() {
        st.buf.resize(target, 0);
    }
    st.pos = target;
    p_nb_bytes
}

unsafe extern "C" fn mem_write_seek(
    p_nb_bytes: opj::OPJ_OFF_T,
    p_user_data: *mut c_void,
) -> opj::OPJ_BOOL {
    let st = &mut *(p_user_data as *mut MemWrite);
    if p_nb_bytes < 0 {
        return opj::OPJ_FALSE as opj::OPJ_BOOL;
    }
    let target = p_nb_bytes as usize;
    if target > st.buf.len() {
        st.buf.resize(target, 0);
    }
    st.pos = target;
    opj::OPJ_TRUE as opj::OPJ_BOOL
}

fn load_oriented_rgba(path: &Path) -> Option<RgbaImage> {
    if let Ok(img) = image::open(path) {
        let orientation = crate::exif::read_orientation(path).unwrap_or(1);
        return Some(crate::heic::apply_exif_orientation(img.to_rgba8(), orientation));
    }
    #[cfg(windows)]
    {
        if let Ok(rgba) = crate::heic::decode_image_with_wic_rgba(path) {
            return Some(rgba);
        }
    }
    None
}

/// Builds an Apple-native JPEG 2000 (`.jp2`) `FileIcon` thumbnail (`<= 480 px`,
/// EXIF-oriented, alpha flattened onto white, `<= 98,304` bytes) from the first
/// decodable image in `files`.
pub fn build_airdrop_file_icon<P: AsRef<Path>>(files: &[P]) -> Option<Vec<u8>> {
    for p in files {
        let path = p.as_ref();
        if path.as_os_str().is_empty() || !MediaTypes::is_image(path) || !path.is_file() {
            continue;
        }
        let Some(src) = load_oriented_rgba(path) else {
            continue;
        };
        if let Ok(jp2) = encode_rgba_to_jp2_icon(&src) {
            if is_valid_jp2_icon(&jp2) {
                return Some(jp2);
            }
        }
    }
    None
}

fn is_valid_jp2_icon(bytes: &[u8]) -> bool {
    (AIRDROP_ICON_MIN_BYTES..=AIRDROP_ICON_MAX_BYTES).contains(&bytes.len())
        && bytes.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'j', b'P'])
}

/// Resizes `src` to at most 480 px, composites alpha over opaque white, and encodes a
/// `.jp2` targeting `<= 65,536` bytes (hard cap `<= 98,304` bytes).
pub fn encode_rgba_to_jp2_icon(src: &RgbaImage) -> Result<Vec<u8>, MediaError> {
    let (sw, sh) = src.dimensions();
    if sw == 0 || sh == 0 {
        return Err(MediaError::Codec("empty image".into()));
    }

    let longest = sw.max(sh);
    let resized;
    let img = if longest > AIRDROP_ICON_MAX_DIM {
        let scale = AIRDROP_ICON_MAX_DIM as f64 / longest as f64;
        let nw = ((sw as f64 * scale).round() as u32).max(1);
        let nh = ((sh as f64 * scale).round() as u32).max(1);
        resized = image::imageops::resize(src, nw, nh, image::imageops::FilterType::Triangle);
        &resized
    } else {
        src
    };

    let (w, h) = img.dimensions();
    let pixel_count = (w as usize) * (h as usize);
    let mut r_plane = vec![0i32; pixel_count];
    let mut g_plane = vec![0i32; pixel_count];
    let mut b_plane = vec![0i32; pixel_count];

    for (idx, px) in img.pixels().enumerate() {
        let [mut r, mut g, mut b, a] = px.0.map(|c| c as i32);
        if a < 255 {
            let inv = 255 - a;
            r = (r * a + 255 * inv) / 255;
            g = (g * a + 255 * inv) / 255;
            b = (b * a + 255 * inv) / 255;
        }
        r_plane[idx] = r;
        g_plane[idx] = g;
        b_plane[idx] = b;
    }

    let raw_bytes = (pixel_count * 3) as f32;
    let mut best_under_max: Option<Vec<u8>> = None;

    for target in [60_000usize, 48_000, 36_000, 24_000, 14_000, 8_000] {
        let ratio = (raw_bytes / target as f32).max(1.0);
        let encoded = encode_rgb_planes_jp2(w, h, &r_plane, &g_plane, &b_plane, ratio)?;
        if encoded.len() <= AIRDROP_ICON_TARGET_BYTES {
            return Ok(encoded);
        }
        if encoded.len() <= AIRDROP_ICON_MAX_BYTES && best_under_max.is_none() {
            best_under_max = Some(encoded);
        }
    }

    best_under_max.ok_or_else(|| {
        MediaError::Codec("could not fit JP2 FileIcon within 98,304 byte budget".into())
    })
}

fn encode_rgb_planes_jp2(
    w: u32,
    h: u32,
    r: &[i32],
    g: &[i32],
    b: &[i32],
    rate: f32,
) -> Result<Vec<u8>, MediaError> {
    let mut cmptparms = [opj::opj_image_cmptparm_t {
        dx: 1,
        dy: 1,
        w,
        h,
        x0: 0,
        y0: 0,
        prec: 8,
        bpp: 8,
        sgnd: 0,
    }; 3];

    let img_ptr = unsafe {
        opj::opj_image_create(
            3,
            cmptparms.as_mut_ptr(),
            opj::COLOR_SPACE::OPJ_CLRSPC_SRGB,
        )
    };
    if img_ptr.is_null() {
        return Err(MediaError::Codec("opj_image_create failed".into()));
    }
    let _img_guard = ImageGuard(img_ptr);

    unsafe {
        let img = &mut *img_ptr;
        img.x0 = 0;
        img.y0 = 0;
        img.x1 = w;
        img.y1 = h;
        let comps = std::slice::from_raw_parts_mut(img.comps, 3);
        let len = (w as usize) * (h as usize);
        std::ptr::copy_nonoverlapping(r.as_ptr(), comps[0].data, len);
        std::ptr::copy_nonoverlapping(g.as_ptr(), comps[1].data, len);
        std::ptr::copy_nonoverlapping(b.as_ptr(), comps[2].data, len);
    }

    let mut params: opj::opj_cparameters_t = unsafe { std::mem::zeroed() };
    unsafe { opj::opj_set_default_encoder_parameters(&mut params) };
    params.cod_format = 1; // JP2
    params.tcp_numlayers = 1;
    params.cp_disto_alloc = 1;
    params.tcp_rates[0] = rate;
    params.irreversible = 1; // 9-7 irreversible DWT
    params.tcp_mct = 1;
    let min_dim = w.min(h).max(1);
    params.numresolution = (min_dim.ilog2() as i32 + 1).clamp(1, 6);

    let codec_ptr = unsafe { opj::opj_create_compress(opj::CODEC_FORMAT::OPJ_CODEC_JP2) };
    if codec_ptr.is_null() {
        return Err(MediaError::Codec("opj_create_compress failed".into()));
    }
    let _codec_guard = CodecGuard(codec_ptr);

    if unsafe { opj::opj_setup_encoder(codec_ptr, &mut params, img_ptr) } == 0 {
        return Err(MediaError::Codec("opj_setup_encoder failed".into()));
    }

    let mut state = Box::new(MemWrite {
        buf: Vec::with_capacity(65_536),
        pos: 0,
    });
    let stream_ptr = unsafe { opj::opj_stream_default_create(opj::OPJ_STREAM_WRITE as i32) };
    if stream_ptr.is_null() {
        return Err(MediaError::Codec("opj_stream_default_create failed".into()));
    }
    let _stream_guard = StreamGuard(stream_ptr);

    unsafe {
        let user_ptr = (&mut *state as *mut MemWrite).cast::<c_void>();
        opj::opj_stream_set_write_function(stream_ptr, Some(mem_write));
        opj::opj_stream_set_skip_function(stream_ptr, Some(mem_write_skip));
        opj::opj_stream_set_seek_function(stream_ptr, Some(mem_write_seek));
        opj::opj_stream_set_user_data(stream_ptr, user_ptr, None);

        if opj::opj_start_compress(codec_ptr, img_ptr, stream_ptr) == 0 {
            return Err(MediaError::Codec("opj_start_compress failed".into()));
        }
        if opj::opj_encode(codec_ptr, stream_ptr) == 0 {
            return Err(MediaError::Codec("opj_encode failed".into()));
        }
        if opj::opj_end_compress(codec_ptr, stream_ptr) == 0 {
            return Err(MediaError::Codec("opj_end_compress failed".into()));
        }
    }

    Ok(state.buf)
}

/// Decodes `.jp2` (or raw `.j2k` codestream) bytes into an `RgbaImage`.
pub fn decode_jp2_to_rgba(jp2_bytes: &[u8]) -> Result<RgbaImage, MediaError> {
    if jp2_bytes.len() < 8 {
        return Err(MediaError::Codec("JP2 payload too short".into()));
    }
    let format = if jp2_bytes.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'j', b'P']) {
        opj::CODEC_FORMAT::OPJ_CODEC_JP2
    } else {
        opj::CODEC_FORMAT::OPJ_CODEC_J2K
    };

    let codec_ptr = unsafe { opj::opj_create_decompress(format) };
    if codec_ptr.is_null() {
        return Err(MediaError::Codec("opj_create_decompress failed".into()));
    }
    let _codec_guard = CodecGuard(codec_ptr);

    let mut params: opj::opj_dparameters_t = unsafe { std::mem::zeroed() };
    unsafe { opj::opj_set_default_decoder_parameters(&mut params) };
    if unsafe { opj::opj_setup_decoder(codec_ptr, &mut params) } == 0 {
        return Err(MediaError::Codec("opj_setup_decoder failed".into()));
    }

    let mut state = Box::new(MemRead {
        data: jp2_bytes,
        pos: 0,
    });
    let stream_ptr = unsafe { opj::opj_stream_default_create(opj::OPJ_STREAM_READ as i32) };
    if stream_ptr.is_null() {
        return Err(MediaError::Codec("opj_stream_default_create failed".into()));
    }
    let _stream_guard = StreamGuard(stream_ptr);

    let mut img_ptr: *mut opj::opj_image_t = std::ptr::null_mut();
    unsafe {
        let user_ptr = (&mut *state as *mut MemRead<'_>).cast::<c_void>();
        opj::opj_stream_set_read_function(stream_ptr, Some(mem_read));
        opj::opj_stream_set_skip_function(stream_ptr, Some(mem_read_skip));
        opj::opj_stream_set_seek_function(stream_ptr, Some(mem_read_seek));
        opj::opj_stream_set_user_data(stream_ptr, user_ptr, None);
        opj::opj_stream_set_user_data_length(stream_ptr, jp2_bytes.len() as u64);

        if opj::opj_read_header(stream_ptr, codec_ptr, &mut img_ptr) == 0 || img_ptr.is_null() {
            return Err(MediaError::Codec("opj_read_header failed".into()));
        }
    }
    let _img_guard = ImageGuard(img_ptr);

    unsafe {
        // FileIcon is supplied by a remote device, before the user accepts.
        let header = &*img_ptr;
        if !(1..=4).contains(&header.numcomps)
            || header.x1.saturating_sub(header.x0) > 2048
            || header.y1.saturating_sub(header.y0) > 2048
        {
            return Err(MediaError::Codec("oversized JP2 icon".into()));
        }
        if opj::opj_decode(codec_ptr, stream_ptr, img_ptr) == 0 {
            return Err(MediaError::Codec("opj_decode failed".into()));
        }
        let _ = opj::opj_end_decompress(codec_ptr, stream_ptr);

        let img = &*img_ptr;
        if img.numcomps == 0 || img.comps.is_null() {
            return Err(MediaError::Codec("JP2 has no components".into()));
        }
        let comps = std::slice::from_raw_parts(img.comps, img.numcomps as usize);
        let w = comps[0].w;
        let h = comps[0].h;
        if w == 0 || h == 0 {
            return Err(MediaError::Codec("JP2 has zero dimensions".into()));
        }
        let n = (w as usize) * (h as usize);
        for c in comps {
            if c.data.is_null() || c.w != w || c.h != h {
                return Err(MediaError::Codec(
                    "JP2 subsampled or null component data".into(),
                ));
            }
        }

        let norm = |comp: &opj::opj_image_comp_t, idx: usize| -> u8 {
            let mut v = *comp.data.add(idx);
            if comp.sgnd != 0 {
                v += 1 << (comp.prec.saturating_sub(1));
            }
            if comp.prec > 8 {
                v >>= comp.prec - 8;
            } else if comp.prec < 8 && comp.prec > 0 {
                v <<= 8 - comp.prec;
            }
            v.clamp(0, 255) as u8
        };

        let mut rgba = vec![255u8; n * 4];
        match comps.len() {
            1 => {
                for i in 0..n {
                    let y = norm(&comps[0], i);
                    rgba[i * 4] = y;
                    rgba[i * 4 + 1] = y;
                    rgba[i * 4 + 2] = y;
                }
            }
            2 => {
                for i in 0..n {
                    let y = norm(&comps[0], i);
                    rgba[i * 4] = y;
                    rgba[i * 4 + 1] = y;
                    rgba[i * 4 + 2] = y;
                    rgba[i * 4 + 3] = norm(&comps[1], i);
                }
            }
            3 => {
                for i in 0..n {
                    rgba[i * 4] = norm(&comps[0], i);
                    rgba[i * 4 + 1] = norm(&comps[1], i);
                    rgba[i * 4 + 2] = norm(&comps[2], i);
                }
            }
            _ => {
                for i in 0..n {
                    rgba[i * 4] = norm(&comps[0], i);
                    rgba[i * 4 + 1] = norm(&comps[1], i);
                    rgba[i * 4 + 2] = norm(&comps[2], i);
                    rgba[i * 4 + 3] = norm(&comps[3], i);
                }
            }
        }

        RgbaImage::from_raw(w, h, rgba)
            .ok_or_else(|| MediaError::Codec("invalid RGBA dimensions".into()))
    }
}

/// Decodes `.jp2` bytes into PNG bytes.
pub fn decode_jp2_to_png(jp2_bytes: &[u8]) -> Result<Vec<u8>, MediaError> {
    let rgba = decode_jp2_to_rgba(jp2_bytes)?;
    let (w, h) = rgba.dimensions();
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder.write_image(rgba.as_raw(), w, h, ColorType::Rgba8.into())?;
    Ok(out)
}

/// Ensures a preview icon saved from AirDrop Ask's `FileIcon` is toast-ready (`.png`/`.jpg`).
/// Decodes Apple's JPEG 2000 (`.jp2`) icons via `decode_jp2_to_png` or converts other images via `image`/WIC.
pub fn prepare_toast_preview(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || !path.is_file() {
        return None;
    }
    if MediaTypes::is_toast_previewable(path) {
        return Some(path.to_path_buf());
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let target = path.with_extension("png");
    if ext.eq_ignore_ascii_case("jp2") {
        let bytes = fs::read(path).ok()?;
        let png = decode_jp2_to_png(&bytes).ok()?;
        fs::write(&target, png).ok()?;
        return Some(target);
    }
    let rgba = load_oriented_rgba(path)?;
    rgba.save(&target).ok()?;
    Some(target)
}
