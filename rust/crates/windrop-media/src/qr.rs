// SPDX-License-Identifier: GPL-2.0-only
//! QR code generation (SVG and PNG) for Xiaomi pairing & Lyra login.

use crate::MediaError;
use base64::Engine as _;
use image::codecs::png::PngEncoder;
use image::{ColorType, GrayImage, ImageEncoder, Luma};
use qrcode::render::svg;
use qrcode::{Color, QrCode};

/// Generates an SVG QR code string for `payload`.
pub fn generate_svg(payload: &str) -> Result<String, MediaError> {
    let code = QrCode::new(payload.as_bytes())
        .map_err(|e| MediaError::Codec(format!("QR encode failed: {e}")))?;
    let svg_str = code
        .render::<svg::Color<'_>>()
        .quiet_zone(true)
        .min_dimensions(256, 256)
        .dark_color(svg::Color("#000000"))
        .light_color(svg::Color("#ffffff"))
        .build();
    Ok(svg_str)
}

/// Generates PNG bytes for `payload` with `module_px` pixels per module and `quiet_zone` modules border.
pub fn generate_png(payload: &str, module_px: u32, quiet_zone: u32) -> Result<Vec<u8>, MediaError> {
    let code = QrCode::new(payload.as_bytes())
        .map_err(|e| MediaError::Codec(format!("QR encode failed: {e}")))?;
    let mod_px = module_px.max(1);
    let modules = code.width() as u32;
    let total_modules = modules + quiet_zone * 2;
    let img_px = total_modules * mod_px;

    let mut img = GrayImage::from_pixel(img_px, img_px, Luma([255u8]));
    let colors = code.to_colors();

    for y in 0..modules {
        for x in 0..modules {
            if colors[(y * modules + x) as usize] == Color::Dark {
                let px0 = (x + quiet_zone) * mod_px;
                let py0 = (y + quiet_zone) * mod_px;
                for dy in 0..mod_px {
                    for dx in 0..mod_px {
                        img.put_pixel(px0 + dx, py0 + dy, Luma([0u8]));
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    let encoder = PngEncoder::new(&mut out);
    encoder.write_image(img.as_raw(), img_px, img_px, ColorType::L8.into())?;
    Ok(out)
}

/// Generates a `data:image/png;base64,...` URI for WebView2 / UI consumption.
pub fn generate_png_data_url(payload: &str) -> Result<String, MediaError> {
    let png = generate_png(payload, 8, 4)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    Ok(format!("data:image/png;base64,{b64}"))
}
