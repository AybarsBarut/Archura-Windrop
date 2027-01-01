// SPDX-License-Identifier: GPL-2.0-only
//! Direct2D / DirectWrite / WIC rendering helpers and layered window surface support.

use crate::contract::RgbaColor;
use std::f32::consts::PI;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{BOOL, E_FAIL, HGLOBAL, HWND, POINT, SIZE, S_OK};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1RenderTarget,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_CUSTOM, D2D1_DASH_STYLE_SOLID,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppPBGRA, IWICBitmap,
    IWICBitmapDecoder, IWICFormatConverter, IWICImagingFactory, WICBitmapCacheOnLoad,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, IStream, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
    STATFLAG_NONAME, STATSTG,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

const AC_SRC_OVER: u8 = 0;
const AC_SRC_ALPHA: u8 = 1;

pub struct D2dEnv {
    pub wic: IWICImagingFactory,
    pub d2d: ID2D1Factory,
    pub dwrite: IDWriteFactory,
}

pub fn ensure_com_sta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

impl D2dEnv {
    pub fn new() -> windows::core::Result<Self> {
        ensure_com_sta();
        unsafe {
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Self { wic, d2d, dwrite })
        }
    }

    pub fn create_wic_target(
        &self,
        width_px: u32,
        height_px: u32,
        dpi: f32,
    ) -> windows::core::Result<(IWICBitmap, ID2D1RenderTarget)> {
        unsafe {
            let bmp = self.wic.CreateBitmap(
                width_px.max(1),
                height_px.max(1),
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            let rt = self.d2d.CreateWicBitmapRenderTarget(&bmp, &props)?;
            Ok((bmp, rt))
        }
    }

    pub fn encode_wic_png(&self, bmp: &IWICBitmap) -> windows::core::Result<Vec<u8>> {
        unsafe {
            let stream: IStream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let encoder = self.wic.CreateEncoder(&GUID_ContainerFormatPng, null())?;
            encoder.Initialize(
                &stream,
                windows::Win32::Graphics::Imaging::WICBitmapEncoderNoCache,
            )?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, null_mut())?;
            let frame = frame.ok_or_else(|| windows::core::Error::from(E_FAIL))?;
            frame.Initialize(None)?;
            let (mut w, mut h) = (0u32, 0u32);
            bmp.GetSize(&mut w, &mut h)?;
            frame.SetSize(w, h)?;
            let mut fmt = GUID_WICPixelFormat32bppPBGRA;
            frame.SetPixelFormat(&mut fmt)?;
            frame.WriteSource(bmp, null())?;
            frame.Commit()?;
            encoder.Commit()?;

            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            let len = stat.cbSize as usize;
            let mut out = vec![0u8; len];
            stream.Seek(0, windows::Win32::System::Com::STREAM_SEEK_SET, None)?;
            let mut read = 0u32;
            let hr = stream.Read(out.as_mut_ptr() as *mut _, len as u32, Some(&mut read));
            if hr.is_err() {
                return Err(hr.into());
            }
            out.truncate(read as usize);
            Ok(out)
        }
    }

    pub fn create_dc_target(&self, dpi: f32) -> windows::core::Result<ID2D1DCRenderTarget> {
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: dpi,
                dpiY: dpi,
                ..Default::default()
            };
            self.d2d.CreateDCRenderTarget(&props)
        }
    }

    pub fn text_format(
        &self,
        family: &str,
        size: f32,
        weight: DWRITE_FONT_WEIGHT,
        align: DWRITE_TEXT_ALIGNMENT,
        valign: DWRITE_PARAGRAPH_ALIGNMENT,
        wrap: bool,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let fam = HSTRING::from(if family.is_empty() {
                "Segoe UI Variable Text"
            } else {
                family
            });
            let locale = HSTRING::from("en-US");
            let fmt = self.dwrite.CreateTextFormat(
                &fam,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &locale,
            )?;
            fmt.SetTextAlignment(align)?;
            fmt.SetParagraphAlignment(valign)?;
            fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            })?;
            if !wrap {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(ellipsis) = self.dwrite.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = fmt.SetTrimming(&trimming, Some(&ellipsis));
                }
            }
            Ok(fmt)
        }
    }

    pub fn measure_text(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        max_w: f32,
        max_h: f32,
    ) -> (f32, f32) {
        unsafe {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let layout: windows::core::Result<IDWriteTextLayout> =
                self.dwrite
                    .CreateTextLayout(&wide, fmt, max_w.max(1.0), max_h.max(1.0));
            if let Ok(layout) = layout {
                let mut metrics = Default::default();
                if layout.GetMetrics(&mut metrics).is_ok() {
                    return (metrics.widthIncludingTrailingWhitespace, metrics.height);
                }
            }
            (0.0, 0.0)
        }
    }

    pub fn decode_bitmap_from_bytes(
        &self,
        rt: &ID2D1RenderTarget,
        bytes: &[u8],
    ) -> Option<ID2D1Bitmap> {
        unsafe {
            let mem = windows::Win32::System::Memory::GlobalAlloc(
                windows::Win32::System::Memory::GMEM_MOVEABLE,
                bytes.len(),
            )
            .ok()?;
            let ptr = GlobalLock(mem);
            if ptr.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(mem);
            let stream = CreateStreamOnHGlobal(mem, true).ok()?;
            let decoder: IWICBitmapDecoder = self
                .wic
                .CreateDecoderFromStream(&stream, null(), WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let conv: IWICFormatConverter = self.wic.CreateFormatConverter().ok()?;
            conv.Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeMedianCut,
            )
            .ok()?;
            rt.CreateBitmapFromWicBitmap(&conv, None).ok()
        }
    }

    pub fn round_cap_stroke(&self, dashed: bool) -> windows::core::Result<ID2D1StrokeStyle> {
        unsafe {
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                dashStyle: if dashed {
                    D2D1_DASH_STYLE_CUSTOM
                } else {
                    D2D1_DASH_STYLE_SOLID
                },
                ..Default::default()
            };
            if dashed {
                self.d2d.CreateStrokeStyle(&props, Some(&[3.5f32, 2.5f32]))
            } else {
                self.d2d.CreateStrokeStyle(&props, None)
            }
        }
    }
}

pub fn weight_normal() -> DWRITE_FONT_WEIGHT {
    DWRITE_FONT_WEIGHT_NORMAL
}
pub fn weight_medium() -> DWRITE_FONT_WEIGHT {
    DWRITE_FONT_WEIGHT_MEDIUM
}
pub fn weight_semibold() -> DWRITE_FONT_WEIGHT {
    DWRITE_FONT_WEIGHT_SEMI_BOLD
}
pub fn weight_bold() -> DWRITE_FONT_WEIGHT {
    DWRITE_FONT_WEIGHT_BOLD
}

pub fn align_left() -> DWRITE_TEXT_ALIGNMENT {
    DWRITE_TEXT_ALIGNMENT_LEADING
}
pub fn align_center() -> DWRITE_TEXT_ALIGNMENT {
    DWRITE_TEXT_ALIGNMENT_CENTER
}
pub fn align_right() -> DWRITE_TEXT_ALIGNMENT {
    DWRITE_TEXT_ALIGNMENT_TRAILING
}

pub fn valign_top() -> DWRITE_PARAGRAPH_ALIGNMENT {
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR
}
pub fn valign_center() -> DWRITE_PARAGRAPH_ALIGNMENT {
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER
}

pub fn d2d_color(c: RgbaColor) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

pub fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub fn rrect(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT {
        rect: rect_f(x, y, w, h),
        radiusX: r,
        radiusY: r,
    }
}

pub fn brush(rt: &ID2D1RenderTarget, c: RgbaColor) -> windows::core::Result<ID2D1SolidColorBrush> {
    unsafe { rt.CreateSolidColorBrush(&d2d_color(c), None) }
}

pub fn draw_text(
    rt: &ID2D1RenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    color: RgbaColor,
) {
    if text.is_empty() {
        return;
    }
    if let Ok(b) = brush(rt, color) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            rt.DrawText(
                &wide,
                fmt,
                &rect,
                &b,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP
                    | windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

pub fn draw_text_line_measure(
    env: &D2dEnv,
    text: &str,
    family: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    max_w: f32,
) -> (f32, f32) {
    if let Ok(fmt) = env.text_format(family, size, weight, align_left(), valign_top(), false) {
        env.measure_text(text, &fmt, max_w, 200.0)
    } else {
        (0.0, size * 1.4)
    }
}

/// Draws the AirDrop concentric open-arcs emblem (`Radar.cs` `AirDropMark`).
pub fn draw_airdrop_mark(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    size: f32,
    color: RgbaColor,
) {
    let k = size / 20.0;
    let Ok(b) = brush(rt, color) else {
        return;
    };
    let stroke = env.round_cap_stroke(false).ok();
    for r in [8.2f32, 5.4f32] {
        let radius = r * k;
        let a_from = 2.0 * PI / 3.0;
        let a_to = PI / 3.0;
        let p_from = D2D_POINT_2F {
            x: cx + radius * a_from.cos(),
            y: cy + radius * a_from.sin(),
        };
        let p_to = D2D_POINT_2F {
            x: cx + radius * a_to.cos(),
            y: cy + radius * a_to.sin(),
        };
        unsafe {
            if let Ok(path) = env.d2d.CreatePathGeometry() {
                if let Ok(sink) = path.Open() {
                    sink.BeginFigure(p_from, D2D1_FIGURE_BEGIN_HOLLOW);
                    sink.AddArc(&D2D1_ARC_SEGMENT {
                        point: p_to,
                        size: D2D_SIZE_F {
                            width: radius,
                            height: radius,
                        },
                        rotationAngle: 0.0,
                        sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                        arcSize: D2D1_ARC_SIZE_LARGE,
                    });
                    sink.EndFigure(D2D1_FIGURE_END_OPEN);
                    if sink.Close().is_ok() {
                        rt.DrawGeometry(&path, &b, 1.6 * k, stroke.as_ref());
                    }
                }
            }
        }
    }
    unsafe {
        rt.FillEllipse(
            &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                point: D2D_POINT_2F { x: cx, y: cy },
                radiusX: 2.4 * k,
                radiusY: 2.4 * k,
            },
            &b,
        );
    }
}

/// Fills the droplet of `app/assets/windrop.png` in a `size`x`size` box at (`x`, `y`).
pub fn fill_droplet(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    size: f32,
    brush: &ID2D1SolidColorBrush,
) -> windows::core::Result<()> {
    let s = size / 32.0;
    let p = |px: f32, py: f32| D2D_POINT_2F {
        x: x + px * s,
        y: y + py * s,
    };
    unsafe {
        let path = env.d2d.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(p(17.2, 2.1), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: p(22.5, 9.4),
            point2: p(26.5, 14.6),
            point3: p(26.5, 20.1),
        });
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: p(5.5, 20.1),
            size: D2D_SIZE_F {
                width: 10.5 * s,
                height: 10.5 * s,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_SMALL,
        });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: p(5.5, 14.6),
            point2: p(9.5, 9.4),
            point3: p(14.8, 2.1),
        });
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: p(15.4, 1.3),
            point2: p(16.6, 1.3),
            point3: p(17.2, 2.1),
        });
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
        rt.FillGeometry(&path, brush, None);
    }
    Ok(())
}

/// Draws the wind swirl that runs into the droplet from its left edge, in the same box.
pub fn draw_swirl(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    size: f32,
    brush: &ID2D1SolidColorBrush,
) -> windows::core::Result<()> {
    let s = size / 32.0;
    let p = |px: f32, py: f32| D2D_POINT_2F {
        x: x + px * s,
        y: y + py * s,
    };
    unsafe {
        let path = env.d2d.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(p(5.3, 21.9), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(p(16.7, 21.9));
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: p(13.2, 18.4),
            size: D2D_SIZE_F {
                width: 3.5 * s,
                height: 3.5 * s,
            },
            rotationAngle: 0.0,
            sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            arcSize: D2D1_ARC_SIZE_LARGE,
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        // Flat at the droplet's edge, so nothing sticks out of it; round at the inner end.
        rt.DrawGeometry(&path, brush, 2.6 * s, None);
        rt.FillEllipse(
            &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                point: p(13.2, 18.4),
                radiusX: 1.3 * s,
                radiusY: 1.3 * s,
            },
            brush,
        );
    }
    Ok(())
}

/// Draws the brand mark (theme `brandMark: "cat"`), matching `app/assets/cat-mark.svg`.
pub fn draw_cat_mark(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    size: f32,
    body: RgbaColor,
    swirl: RgbaColor,
) {
    if let (Ok(body), Ok(swirl)) = (brush(rt, body), brush(rt, swirl)) {
        let _ = fill_droplet(env, rt, x, y, size, &body);
        let _ = draw_swirl(env, rt, x, y, size, &swirl);
    }
}

pub fn draw_progress_arc(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    radius: f32,
    progress: f32,
    stroke_width: f32,
    color: RgbaColor,
) {
    let clamped = progress.clamp(0.0, 1.0);
    if clamped <= 0.005 {
        return;
    }
    let Ok(b) = brush(rt, color) else {
        return;
    };
    if clamped >= 0.995 {
        unsafe {
            rt.DrawEllipse(
                &windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &b,
                stroke_width,
                None,
            );
        }
        return;
    }
    let start = -PI / 2.0;
    let end = start + 2.0 * PI * clamped;
    let p_from = D2D_POINT_2F {
        x: cx + radius * start.cos(),
        y: cy + radius * start.sin(),
    };
    let p_to = D2D_POINT_2F {
        x: cx + radius * end.cos(),
        y: cy + radius * end.sin(),
    };
    let style = env.round_cap_stroke(false).ok();
    unsafe {
        if let Ok(path) = env.d2d.CreatePathGeometry() {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(p_from, D2D1_FIGURE_BEGIN_HOLLOW);
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: p_to,
                    size: D2D_SIZE_F {
                        width: radius,
                        height: radius,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: if clamped > 0.5 {
                        D2D1_ARC_SIZE_LARGE
                    } else {
                        D2D1_ARC_SIZE_SMALL
                    },
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    rt.DrawGeometry(&path, &b, stroke_width, style.as_ref());
                }
            }
        }
    }
}

pub fn draw_checkmark(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    size: f32,
    stroke_w: f32,
    color: RgbaColor,
) {
    let Ok(b) = brush(rt, color) else {
        return;
    };
    let style = env.round_cap_stroke(false).ok();
    let s = size;
    unsafe {
        if let Ok(path) = env.d2d.CreatePathGeometry() {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(
                    D2D_POINT_2F {
                        x: cx - 0.36 * s,
                        y: cy + 0.02 * s,
                    },
                    D2D1_FIGURE_BEGIN_HOLLOW,
                );
                sink.AddLine(D2D_POINT_2F {
                    x: cx - 0.08 * s,
                    y: cy + 0.30 * s,
                });
                sink.AddLine(D2D_POINT_2F {
                    x: cx + 0.38 * s,
                    y: cy - 0.26 * s,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    rt.DrawGeometry(&path, &b, stroke_w, style.as_ref());
                }
            }
        }
    }
}

pub fn draw_chevron_left(
    env: &D2dEnv,
    rt: &ID2D1RenderTarget,
    cx: f32,
    cy: f32,
    size: f32,
    color: RgbaColor,
) {
    let Ok(b) = brush(rt, color) else {
        return;
    };
    let style = env.round_cap_stroke(false).ok();
    let h = size * 0.45;
    let w = size * 0.28;
    unsafe {
        if let Ok(path) = env.d2d.CreatePathGeometry() {
            if let Ok(sink) = path.Open() {
                sink.BeginFigure(
                    D2D_POINT_2F {
                        x: cx + w,
                        y: cy - h,
                    },
                    D2D1_FIGURE_BEGIN_HOLLOW,
                );
                sink.AddLine(D2D_POINT_2F { x: cx - w, y: cy });
                sink.AddLine(D2D_POINT_2F {
                    x: cx + w,
                    y: cy + h,
                });
                sink.EndFigure(D2D1_FIGURE_END_OPEN);
                if sink.Close().is_ok() {
                    rt.DrawGeometry(&path, &b, 1.4, style.as_ref());
                }
            }
        }
    }
}

pub fn draw_shadow_box(
    rt: &ID2D1RenderTarget,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    shadow_scale: f64,
) {
    if shadow_scale <= 0.01 {
        return;
    }
    let scale = (shadow_scale as f32).clamp(0.0, 2.0);
    for (expand, dy, alpha) in [
        (6.0f32, 4.0f32, 0.05f32),
        (3.0f32, 2.0f32, 0.09f32),
        (1.0f32, 1.0f32, 0.12f32),
    ] {
        let a = (alpha * scale * 255.0).round() as u8;
        if a == 0 {
            continue;
        }
        if let Ok(b) = brush(rt, RgbaColor::rgba(0, 0, 0, a)) {
            unsafe {
                rt.FillRoundedRectangle(
                    &rrect(
                        x - expand,
                        y - expand + dy,
                        w + expand * 2.0,
                        h + expand * 2.0,
                        radius + expand,
                    ),
                    &b,
                );
            }
        }
    }
}

/// Premultiplied BGRA DIB section bound to a Direct2D DC render target for UpdateLayeredWindow.
pub struct LayeredSurface {
    pub mem_dc: HDC,
    pub bmp: HBITMAP,
    pub old_obj: HGDIOBJ,
    pub width_px: i32,
    pub height_px: i32,
}

impl LayeredSurface {
    pub fn render<F>(
        env: &D2dEnv,
        width_px: i32,
        height_px: i32,
        dpi: f32,
        draw_fn: F,
    ) -> windows::core::Result<Self>
    where
        F: FnOnce(&ID2D1RenderTarget),
    {
        let w = width_px.max(1);
        let h = height_px.max(1);
        let surface = Self::create(w, h)?;
        let dc_rt = env.create_dc_target(dpi)?;
        let rc = windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        unsafe {
            dc_rt.BindDC(surface.mem_dc, &rc)?;
            let rt: ID2D1RenderTarget = dc_rt.cast()?;
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            draw_fn(&rt);
            rt.EndDraw(None, None)?;
        }
        Ok(surface)
    }
    pub fn present(&self, hwnd: HWND, left_px: i32, top_px: i32) -> windows::core::Result<()> {
        let (w, h) = (self.width_px, self.height_px);
        unsafe {
            let dst_pt = POINT {
                x: left_px,
                y: top_px,
            };
            let size = SIZE { cx: w, cy: h };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = windows::Win32::Graphics::Gdi::BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };
            UpdateLayeredWindow(
                hwnd,
                HDC::default(),
                Some(&dst_pt),
                Some(&size),
                self.mem_dc,
                Some(&src_pt),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
        }
        Ok(())
    }

    fn create(width_px: i32, height_px: i32) -> windows::core::Result<Self> {
        unsafe {
            let mem_dc = CreateCompatibleDC(HDC::default());
            if mem_dc.is_invalid() {
                return Err(windows::core::Error::from_win32());
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width_px,
                    biHeight: -height_px, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = null_mut();
            let bmp = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
            if !bits.is_null() {
                std::ptr::write_bytes(bits as *mut u8, 0, (width_px * height_px * 4) as usize);
            }
            let old_obj = SelectObject(mem_dc, bmp);
            Ok(Self {
                mem_dc,
                bmp,
                old_obj,
                width_px,
                height_px,
            })
        }
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() && !self.old_obj.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
            }
            if !self.bmp.is_invalid() {
                let _ = DeleteObject(self.bmp);
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

/// Helper to create a message-only or layered Win32 window safely.
pub fn register_window_class(
    class_name: &str,
    wnd_proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC,
) -> PCWSTR {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        LoadCursorW, RegisterClassExW, IDC_ARROW, WNDCLASSEXW,
    };
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wide: Vec<u16> = class_name.encode_utf16().chain(Some(0)).collect();
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: wnd_proc,
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: PCWSTR(wide.as_ptr()),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    // Leak class name static? Wait: RegisterClassExW copies the name into the kernel atom table;
    // callers pass string literals or store the HSTRING. Let's return PCWSTR::null() and let callers pass HSTRING.
    let _ = wide;
    PCWSTR::null()
}

pub fn register_window_class_hstring(
    class_name: &HSTRING,
    wnd_proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC,
) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        LoadCursorW, RegisterClassExW, IDC_ARROW, WNDCLASSEXW,
    };
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: wnd_proc,
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: PCWSTR(class_name.as_ptr()),
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }
}

pub fn hwnd_dpi(hwnd: HWND) -> f32 {
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    let d = unsafe { GetDpiForWindow(hwnd) };
    if d > 0 {
        d as f32
    } else {
        96.0
    }
}

pub fn is_window_visible(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::IsWindowVisible;
    unsafe { IsWindowVisible(hwnd) != BOOL(0) }
}

pub fn size_u(w: u32, h: u32) -> D2D_SIZE_U {
    D2D_SIZE_U {
        width: w.max(1),
        height: h.max(1),
    }
}

pub fn unused_ok(_: windows::core::HRESULT) -> bool {
    S_OK.is_ok()
}
