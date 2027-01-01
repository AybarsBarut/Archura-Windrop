// SPDX-License-Identifier: GPL-2.0-only
//! Headless media processing for Windrop:
//! - WIC HEIC -> JPEG conversion with EXIF orientation and PR #512 atomic non-overwriting save
//! - EXIF shooting-time extraction (`kamadak-exif`)
//! - OpenJPEG JPEG 2000 (`.jp2`) AirDrop `FileIcon` encoder and toast preview decoder
//! - QR code SVG & PNG generation (Xiaomi pairing & Lyra login)
//! - PR #510 / #514 bounded 2 MiB link preview & thumbnail fetcher (YouTube / Bilibili)

pub mod exif;
pub mod heic;
pub mod jp2;
pub mod preview;
pub mod qr;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("{0}")]
    Codec(String),
    #[error("unsupported on this platform: {0}")]
    Unsupported(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgba, RgbaImage};
    use std::io::Write;
    use std::sync::{Arc, Barrier};

    #[test]
    fn heic_atomic_save_collision_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let p1 = heic::save_converted_jpeg(dir.path(), "IMG_0001", |f| {
            f.write_all(b"jpeg-1")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(p1, dir.path().join("IMG_0001.jpg"));
        assert_eq!(std::fs::read(&p1).unwrap(), b"jpeg-1");

        let p2 = heic::save_converted_jpeg(dir.path(), "IMG_0001", |f| {
            f.write_all(b"jpeg-2")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(p2, dir.path().join("IMG_0001 (2).jpg"));

        // Failure cleans up .tmp file
        let err = heic::save_converted_jpeg(dir.path(), "IMG_0001", |f| {
            f.write_all(b"partial")?;
            Err(MediaError::Codec("boom".into()))
        });
        assert!(err.is_err());
        let temps: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == "tmp"))
            .collect();
        assert!(temps.is_empty(), "leftover tmp files: {temps:?}");

        // Concurrent saves never overwrite each other
        let cdir = tempfile::tempdir().unwrap();
        let barrier = Arc::new(Barrier::new(6));
        let mut handles = Vec::new();
        for idx in 0..6 {
            let b = barrier.clone();
            let d = cdir.path().to_path_buf();
            handles.push(std::thread::spawn(move || {
                b.wait();
                heic::save_converted_jpeg(&d, "photo", |f| {
                    write!(f, "payload-{idx}")?;
                    Ok(())
                })
                .unwrap()
            }));
        }
        let mut paths = Vec::new();
        for h in handles {
            paths.push(h.join().unwrap());
        }
        let unique: std::collections::HashSet<_> = paths.iter().collect();
        assert_eq!(unique.len(), 6, "concurrent atomic saves collided");
    }

    #[test]
    fn exif_reads_shooting_time_and_orientation_from_jpeg() {
        // Minimal valid JPEG SOI + APP1 EXIF (TIFF II little-endian) + EOI
        let tiff = build_minimal_exif_tiff("2024:05:01 12:30:45", "+08:00", 6);
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        let seg_len = (2 + 6 + tiff.len()) as u16;
        jpeg.extend_from_slice(&seg_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("shot.jpg");
        std::fs::write(&path, &jpeg).unwrap();

        assert_eq!(exif::read_orientation(&path), Some(6));
        let shot = exif::read_shooting_time(&path).expect("shooting time");
        let expected = windrop_transfer::time::FileTimestamps::parse_iso_utc("2024-05-01T12:30:45+08:00")
            .unwrap();
        assert_eq!(shot, expected);

        // Hook integration with windrop-transfer
        windrop_transfer::time::register_exif_time_reader(exif::read_shooting_time);
        assert_eq!(
            windrop_transfer::time::FileTimestamps::try_read_media_capture_utc(&path),
            Some(expected)
        );
    }

    fn build_minimal_exif_tiff(dt_orig: &str, offset: &str, orientation: u16) -> Vec<u8> {
        // Little-endian TIFF:
        // Header (8 bytes): "II", 42, offset 8
        // IFD0 at 8: 2 entries -> Orientation (0x0112, SHORT, 1, val), ExifIFDPointer (0x8769, LONG, 1, offset)
        // IFD0 size = 2 + 2*12 + 4 = 30 -> ExifIFD starts at 38
        // ExifIFD at 38: 2 entries -> DateTimeOriginal (0x9003, ASCII, 20), OffsetTimeOriginal (0x9011, ASCII, 7)
        // ExifIFD size = 2 + 2*12 + 4 = 30 -> strings start at 68
        let dt_bytes: Vec<u8> = dt_orig.bytes().chain(std::iter::once(0)).collect(); // 20 bytes
        let off_bytes: Vec<u8> = offset.bytes().chain(std::iter::once(0)).collect(); // 7 bytes
        let dt_off = 68u32;
        let off_off = dt_off + dt_bytes.len() as u32;

        let mut out = Vec::new();
        out.extend_from_slice(b"II");
        out.extend_from_slice(&42u16.to_le_bytes());
        out.extend_from_slice(&8u32.to_le_bytes());

        // IFD0
        out.extend_from_slice(&2u16.to_le_bytes());
        // Entry 1: Orientation (0x0112)
        out.extend_from_slice(&0x0112u16.to_le_bytes());
        out.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(orientation as u32).to_le_bytes());
        // Entry 2: ExifIFDPointer (0x8769)
        out.extend_from_slice(&0x8769u16.to_le_bytes());
        out.extend_from_slice(&4u16.to_le_bytes()); // LONG
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&38u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // next IFD

        // ExifIFD at 38
        out.extend_from_slice(&2u16.to_le_bytes());
        // DateTimeOriginal (0x9003)
        out.extend_from_slice(&0x9003u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        out.extend_from_slice(&(dt_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&dt_off.to_le_bytes());
        // OffsetTimeOriginal (0x9011)
        out.extend_from_slice(&0x9011u16.to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        out.extend_from_slice(&(off_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&off_off.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // next IFD

        out.extend_from_slice(&dt_bytes);
        out.extend_from_slice(&off_bytes);
        out
    }

    #[test]
    fn jp2_airdrop_icon_roundtrip_and_budget() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Oversized semi-transparent 960x480 PNG -> scaled 480x240, white alpha composite
        let wide_path = dir.path().join("wide.png");
        let wide = RgbaImage::from_pixel(960, 480, Rgba([30, 120, 240, 128]));
        wide.save_with_format(&wide_path, ImageFormat::Png).unwrap();

        let jp2 = jp2::build_airdrop_file_icon(&[&wide_path]).expect("jp2 icon");
        assert!(jp2.len() >= 16 && jp2.len() <= jp2::AIRDROP_ICON_MAX_BYTES);
        assert!(jp2.starts_with(&[0x00, 0x00, 0x00, 0x0C, b'j', b'P']));

        let decoded = jp2::decode_jp2_to_rgba(&jp2).unwrap();
        assert_eq!(decoded.dimensions(), (480, 240));
        // Semi-transparent [30,120,240,128] composited over white ~ [142, 187, 247]
        let center = decoded.get_pixel(240, 120);
        assert!(center[0] > 120 && center[1] > 165 && center[2] > 230);

        let jp2_file = dir.path().join("icon.jp2");
        std::fs::write(&jp2_file, &jp2).unwrap();
        let toast_png = jp2::prepare_toast_preview(&jp2_file).expect("prepare_toast_preview");
        assert!(toast_png.is_file());
        let loaded_png = image::open(&toast_png).unwrap();
        assert_eq!((loaded_png.width(), loaded_png.height()), (480, 240));

        // 2. High-entropy noisy 960x720 photo stays within 98,304 byte cap
        let noisy_path = dir.path().join("noisy.png");
        let mut seed = 0x1234_5678u32;
        let noisy = RgbaImage::from_fn(960, 720, |_, _| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let r = (seed >> 24) as u8;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let g = (seed >> 24) as u8;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let b = (seed >> 24) as u8;
            Rgba([r, g, b, 255])
        });
        noisy.save_with_format(&noisy_path, ImageFormat::Png).unwrap();
        let noisy_jp2 = jp2::build_airdrop_file_icon(&[&noisy_path]).expect("noisy jp2");
        assert!(noisy_jp2.len() <= jp2::AIRDROP_ICON_MAX_BYTES);
        let decoded_noisy = jp2::decode_jp2_to_rgba(&noisy_jp2).unwrap();
        assert_eq!(decoded_noisy.dimensions(), (480, 360));

        // 3. Non-image returns None; mixed picks image
        let txt_path = dir.path().join("note.txt");
        std::fs::write(&txt_path, "hello").unwrap();
        assert!(jp2::build_airdrop_file_icon(&[&txt_path]).is_none());
        assert!(jp2::build_airdrop_file_icon(&[&txt_path, &wide_path]).is_some());
    }

    #[test]
    fn qr_generates_svg_and_png() {
        let payload = "https://windrop.example/pair?token=12345";
        let svg = qr::generate_svg(payload).unwrap();
        assert!(svg.contains("<svg"));
        assert!(svg.contains("</svg>"));

        let png = qr::generate_png(payload, 6, 4).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        let data_url = qr::generate_png_data_url(payload).unwrap();
        assert!(data_url.starts_with("data:image/png;base64,"));
    }

    #[tokio::test]
    async fn preview_enforces_2mib_limit_and_parses_links() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        assert_eq!(preview::MAX_PREVIEW_BYTES, 2 * 1024 * 1024);

        // Exact 2 MiB succeeds
        let exact = vec![0xABu8; preview::MAX_PREVIEW_BYTES];
        let mut cursor = std::io::Cursor::new(exact.clone());
        let got = preview::read_bounded_stream(&mut cursor, None, preview::MAX_PREVIEW_BYTES)
            .await
            .expect("exact 2 MiB must succeed");
        assert_eq!(got.len(), preview::MAX_PREVIEW_BYTES);

        // 2 MiB + 1 with unknown Content-Length aborts immediately
        let over = vec![0xABu8; preview::MAX_PREVIEW_BYTES + 1];
        let mut cursor_over = std::io::Cursor::new(over);
        assert!(
            preview::read_bounded_stream(&mut cursor_over, None, preview::MAX_PREVIEW_BYTES)
                .await
                .is_none()
        );

        // Content-Length > 2 MiB rejected upfront before reading body
        let small = vec![0xABu8; 16];
        let mut cursor_cl = std::io::Cursor::new(small);
        assert!(preview::read_bounded_stream(
            &mut cursor_cl,
            Some((preview::MAX_PREVIEW_BYTES + 1) as u64),
            preview::MAX_PREVIEW_BYTES
        )
        .await
        .is_none());

        // End-to-end HTTP test via local TcpListener
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req_buf = [0u8; 1024];
                let n = sock.read(&mut req_buf).await.unwrap();
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                if req_str.contains("GET /big-cl") {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        preview::MAX_PREVIEW_BYTES + 10
                    );
                    let _ = sock.write_all(hdr.as_bytes()).await;
                } else {
                    let hdr = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n";
                    let _ = sock.write_all(hdr.as_bytes()).await;
                    let _ = sock.write_all(&vec![0x55u8; 100]).await;
                }
            }
        });

        let client = preview::build_preview_client().unwrap();
        let req_bad = client
            .get(format!("http://{addr}/big-cl"))
            .build()
            .unwrap();
        assert!(preview::fetch_preview_bytes(&client, req_bad).await.is_none());

        let req_ok = client.get(format!("http://{addr}/ok")).build().unwrap();
        let bytes = preview::fetch_preview_bytes(&client, req_ok)
            .await
            .expect("100-byte preview");
        assert_eq!(bytes.len(), 100);
        srv.await.unwrap();

        // YouTube & Bilibili parsing helpers
        assert_eq!(
            preview::try_extract_youtube_id("https://www.youtube.com/watch?v=dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            preview::try_extract_youtube_id("https://youtu.be/dQw4w9WgXcQ").as_deref(),
            Some("dQw4w9WgXcQ")
        );
        assert_eq!(
            preview::parse_bilibili_title(
                r#"<head><meta property="og:title" content="Test Video_哔哩哔哩_bilibili"></head>"#
            )
            .as_deref(),
            Some("Test Video")
        );
    }
}
