// SPDX-License-Identifier: GPL-2.0-only
//! System tray icon (`Shell_NotifyIconW`) and multi-DPI `TrayGlyph` renderer (`app/client/TrayGlyph.cs` & `App.Tray.cs`).

use crate::assets::{WINDROP_ICO, TRAY_BACKGROUND_PNG, TRAY_RECEIVING_PNG, TRAY_WAITING_PNG};
use crate::chrome::windows_build_number;
use crate::contract::{RgbaColor, ShellUiSnapshot};
use crate::d2d::{d2d_color, ensure_com_sta, D2dEnv};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW,
    D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap, ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE,
    D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_ELLIPSE,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HDC,
};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppBGRA, WICBitmapPaletteTypeMedianCut, WICRect,
};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, CreateIconIndirect, DestroyIcon, GetSystemMetrics,
    LookupIconIdFromDirectoryEx, HICON, ICONINFO, LR_DEFAULTCOLOR, SM_CXSMICON,
};

pub const WM_TRAY_CALLBACK: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 101;
const TRAY_ICON_ID: u32 = 1;

// Resolve the notification icon at open time: the pointer may already be
// over a different display by the time the tray callback reaches the UI.
static TRAY_OWNER:std::sync::atomic::AtomicIsize=std::sync::atomic::AtomicIsize::new(0);
pub fn notification_point()->Option<windows::Win32::Foundation::POINT>{
    use windows::Win32::UI::Shell::{Shell_NotifyIconGetRect,NOTIFYICONIDENTIFIER};
    let owner=TRAY_OWNER.load(std::sync::atomic::Ordering::Acquire);
    if owner==0{return None}
    let id=NOTIFYICONIDENTIFIER{
        cbSize:size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd:HWND(owner as _),uID:TRAY_ICON_ID,..Default::default()
    };
    let rect=unsafe{Shell_NotifyIconGetRect(&id)}.ok()?;
    (rect.right>rect.left&&rect.bottom>rect.top).then(||windows::Win32::Foundation::POINT{
        x:rect.left+(rect.right-rect.left)/2,y:rect.top+(rect.bottom-rect.top)/2,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayReceiveState {
    Idle,
    Waiting,
    Receiving,
    Sending,
}

/// Windows 11 (build 22000+) draws tray icons as monochrome glyphs by default.
pub fn wanted() -> bool {
    windows_build_number() >= 22000
}

pub fn chosen(setting: &str) -> bool {
    match setting {
        "mono" => true,
        "colour" => false,
        _ => wanted(),
    }
}

pub fn taskbar_is_light() -> bool {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    };
    let sub_w: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let val_w: Vec<u16> = "SystemUsesLightTheme"
        .encode_utf16()
        .chain(Some(0))
        .collect();
    unsafe {
        let mut hkey = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return true;
        }
        let mut typ = 0u32;
        let mut data = 1u32;
        let mut cb = size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            null(),
            &mut typ,
            &mut data as *mut u32 as *mut u8,
            &mut cb,
        );
        RegCloseKey(hkey);
        if rc == 0 && typ == REG_DWORD {
            data == 1
        } else {
            true
        }
    }
}

/// Renders one antialiased layer in `color` on a transparent `size`x`size` canvas.
fn render_layer(
    env: &D2dEnv,
    size: u32,
    color: RgbaColor,
    draw: impl FnOnce(&ID2D1RenderTarget, &ID2D1SolidColorBrush) -> windows::core::Result<()>,
) -> windows::core::Result<Vec<u8>> {
    let (bmp, rt) = env.create_wic_target(size, size, 96.0)?;
    unsafe {
        let brush = rt.CreateSolidColorBrush(&d2d_color(color), None)?;
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F::default()));
        let drawn = draw(&rt, &brush);
        rt.EndDraw(None, None)?;
        drawn?;
    }
    copy_wic_bgra(env, &bmp, size)
}

/// Draws the monochrome droplet glyph at `size`x`size` in straight BGRA (`len = size * size * 4`).
pub fn draw_glyph_bgra(size: u32, color: RgbaColor) -> windows::core::Result<Vec<u8>> {
    draw_mono_bgra(size, color, TrayReceiveState::Idle)
}

/// The droplet and wind swirl of `app/assets/windrop.png`, on a 32x32 grid. Transfer
/// states add a badge: a dot (waiting), a down arrow (receiving) or an up arrow (sending).
fn draw_mono_bgra(
    size: u32,
    color: RgbaColor,
    state: TrayReceiveState,
) -> windows::core::Result<Vec<u8>> {
    ensure_com_sta();
    let env = D2dEnv::new()?;
    let k = size as f32 / 32.0;
    let p = |x: f32, y: f32| D2D_POINT_2F { x: x * k, y: y * k };
    let circle = |x: f32, y: f32, r: f32| D2D1_ELLIPSE {
        point: p(x, y),
        radiusX: r * k,
        radiusY: r * k,
    };
    let arc = |x: f32, y: f32, r: f32, sweep, arc_size| D2D1_ARC_SEGMENT {
        point: p(x, y),
        size: D2D_SIZE_F {
            width: r * k,
            height: r * k,
        },
        rotationAngle: 0.0,
        sweepDirection: sweep,
        arcSize: arc_size,
    };
    let (bx, by) = (24.5f32, 24.5f32);

    let mut px = render_layer(&env, size, color, |rt, brush| unsafe {
        let path = env.d2d.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(p(17.2, 2.1), D2D1_FIGURE_BEGIN_FILLED);
        sink.AddBezier(&D2D1_BEZIER_SEGMENT {
            point1: p(22.5, 9.4),
            point2: p(26.5, 14.6),
            point3: p(26.5, 20.1),
        });
        sink.AddArc(&arc(
            5.5,
            20.1,
            10.5,
            D2D1_SWEEP_DIRECTION_CLOCKWISE,
            D2D1_ARC_SIZE_SMALL,
        ));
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
        Ok(())
    })?;

    // Everything in this layer is cut out of the droplet.
    let cut = render_layer(&env, size, RgbaColor::rgb(0, 0, 0), |rt, brush| unsafe {
        let path = env.d2d.CreatePathGeometry()?;
        let sink = path.Open()?;
        sink.BeginFigure(p(3.0, 21.9), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(p(16.7, 21.9));
        sink.AddArc(&arc(
            13.2,
            18.4,
            3.5,
            D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
            D2D1_ARC_SIZE_LARGE,
        ));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
        let style = env.round_cap_stroke(false)?;
        rt.DrawGeometry(&path, brush, 2.6 * k, &style);
        if state != TrayReceiveState::Idle {
            rt.FillEllipse(&circle(bx, by, 8.5), brush);
        }
        Ok(())
    })?;
    for (out, cut) in px.chunks_exact_mut(4).zip(cut.chunks_exact(4)) {
        out[3] = (out[3] as u32 * (255 - cut[3] as u32) / 255) as u8;
    }

    if state != TrayReceiveState::Idle {
        let badge = render_layer(&env, size, color, |rt, brush| unsafe {
            // +1 points down, -1 points up.
            let dir = match state {
                TrayReceiveState::Receiving => 1.0,
                TrayReceiveState::Sending => -1.0,
                _ => {
                    rt.FillEllipse(&circle(bx, by, 5.0), brush);
                    return Ok(());
                }
            };
            let path = env.d2d.CreatePathGeometry()?;
            let sink = path.Open()?;
            sink.BeginFigure(p(bx, by + 6.5 * dir), D2D1_FIGURE_BEGIN_FILLED);
            for (x, y) in [
                (-6.5, 0.0),
                (-2.0, 0.0),
                (-2.0, -6.5),
                (2.0, -6.5),
                (2.0, 0.0),
                (6.5, 0.0),
            ] {
                sink.AddLine(p(bx + x, by + y * dir));
            }
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            rt.FillGeometry(&path, brush, None);
            Ok(())
        })?;
        for (out, badge) in px.chunks_exact_mut(4).zip(badge.chunks_exact(4)) {
            if badge[3] > out[3] {
                out.copy_from_slice(badge);
            }
        }
    }
    // Fully transparent pixels come back black; keep the glyph one flat colour.
    for out in px.chunks_exact_mut(4) {
        out[..3].copy_from_slice(&[color.b, color.g, color.r]);
    }
    Ok(px)
}

/// Draws a transfer-state icon at `size`x`size` in straight BGRA.
pub fn draw_receive_state_bgra(
    size: u32,
    state: TrayReceiveState,
    monochrome: Option<RgbaColor>,
) -> windows::core::Result<Vec<u8>> {
    if let Some(fg) = monochrome {
        return draw_mono_bgra(size, fg, state);
    }
    ensure_com_sta();
    let env = D2dEnv::new()?;
    let src_bytes = match state {
        TrayReceiveState::Waiting => TRAY_WAITING_PNG,
        _ => TRAY_RECEIVING_PNG,
    };
    // The layer's colour is only used for the sending badge.
    render_layer(&env, size, RgbaColor::rgb(139, 92, 246), |rt, brush| unsafe {
        let sz = size as f32;
        if let Some(src_bmp) = env.decode_bitmap_from_bytes(rt, src_bytes) {
            if let Some(bg_bmp) = env.decode_bitmap_from_bytes(rt, TRAY_BACKGROUND_PNG) {
                draw_bitmap_hq(rt, &bg_bmp, 0.0, 0.0, sz, sz);
            }
            let inset = (size as f64 / 8.0).round() as f32;
            let inner = (sz - 2.0 * inset).max(1.0);
            draw_bitmap_hq(rt, &src_bmp, inset, inset, inner, inner);
            if state == TrayReceiveState::Sending {
                // Recolour the badge of tray-receiving.png: centre (100,103), radius 17 of 128.
                let at = |v: f32| inset + inner * v / 128.0;
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: at(100.0),
                            y: at(103.0),
                        },
                        radiusX: inner * 17.0 / 128.0,
                        radiusY: inner * 17.0 / 128.0,
                    },
                    brush,
                );
            }
        }
        Ok(())
    })
}

unsafe fn draw_bitmap_hq(
    rt: &ID2D1RenderTarget,
    bmp: &ID2D1Bitmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) {
    let dst = D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    rt.DrawBitmap(
        bmp,
        Some(&dst),
        1.0,
        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        None,
    );
}

fn copy_wic_bgra(
    env: &D2dEnv,
    bmp: &windows::Win32::Graphics::Imaging::IWICBitmap,
    size: u32,
) -> windows::core::Result<Vec<u8>> {
    unsafe {
        let conv = env.wic.CreateFormatConverter()?;
        conv.Initialize(
            bmp,
            &GUID_WICPixelFormat32bppBGRA,
            windows::Win32::Graphics::Imaging::WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeMedianCut,
        )?;
        let stride = size * 4;
        let mut out = vec![0u8; (stride * size) as usize];
        let rc = WICRect {
            X: 0,
            Y: 0,
            Width: size as i32,
            Height: size as i32,
        };
        conv.CopyPixels(&rc, stride, &mut out)?;
        Ok(out)
    }
}

pub fn bgra_to_hicon(bgra: &[u8], size: u32) -> windows::core::Result<HICON> {
    let w = size as i32;
    let h = size as i32;
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = null_mut();
        let color_bmp = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        if !bits.is_null() {
            let expected = (w * h * 4) as usize;
            let copy_len = expected.min(bgra.len());
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), bits as *mut u8, copy_len);
        }
        let mask_bmp = CreateBitmap(w, h, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask_bmp,
            hbmColor: color_bmp,
        };
        let res = CreateIconIndirect(&icon_info);
        if !color_bmp.is_invalid() {
            let _ = DeleteObject(color_bmp);
        }
        if !mask_bmp.is_invalid() {
            let _ = DeleteObject(mask_bmp);
        }
        res
    }
}

pub fn load_app_ico_hicon(size: i32) -> Option<HICON> {
    unsafe {
        let offset =
            LookupIconIdFromDirectoryEx(WINDROP_ICO.as_ptr(), true, size, size, LR_DEFAULTCOLOR);
        if offset <= 0 || (offset as usize) >= WINDROP_ICO.len() {
            return None;
        }
        let slice = &WINDROP_ICO[offset as usize..];
        CreateIconFromResourceEx(slice, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR).ok()
    }
}

fn taskbar_icon_size() -> u32 {
    use windows::Win32::UI::{HiDpi::{GetDpiForWindow,GetSystemMetricsForDpi},WindowsAndMessaging::FindWindowW};
    unsafe {
        if let Ok(bar)=FindWindowW(windows::core::w!("Shell_TrayWnd"),None){
            let dpi=GetDpiForWindow(bar);
            if dpi>0{return GetSystemMetricsForDpi(SM_CXSMICON,dpi).max(16) as u32;}
        }
        GetSystemMetrics(SM_CXSMICON).max(16) as u32
    }
}
pub fn create_tray_hicon(state: TrayReceiveState, monochrome: bool) -> HICON {
    let sm = taskbar_icon_size();
    if !monochrome && state == TrayReceiveState::Idle {
        if let Some(ico) = load_app_ico_hicon(sm as i32) {
            return ico;
        }
    }
    let fg = if monochrome {
        Some(if taskbar_is_light() {
            RgbaColor::rgb(0, 0, 0)
        } else {
            RgbaColor::rgb(255, 255, 255)
        })
    } else {
        None
    };
    let bgra = match state {
        TrayReceiveState::Idle => {
            draw_glyph_bgra(sm, fg.unwrap_or_else(|| RgbaColor::rgb(255, 255, 255)))
        }
        _ => draw_receive_state_bgra(sm, state, fg),
    };
    if let Ok(px) = bgra {
        if let Ok(hicon) = bgra_to_hicon(&px, sm) {
            return hicon;
        }
    }
    load_app_ico_hicon(sm as i32).unwrap_or_default()
}

/// Computes tray badge state + tooltip label from `ShellUiSnapshot` (`App.Tray.cs` parity).
pub fn tray_receive_status(snapshot: &ShellUiSnapshot) -> (TrayReceiveState, String) {
    let cards = || snapshot.devices.iter().chain(&snapshot.tray_only);
    let receiving: Vec<_> = cards().filter(|d| d.receive_receiving).take(2).collect();
    if !receiving.is_empty() {
        let first = receiving[0];
        let label = if receiving.len() == 1 && first.receive_progress_known {
            let pct = (first.receive_progress * 100.0).round() as i64;
            snapshot
                .strings
                .req_receiving_pct_fmt
                .replace("{0:P0}", &format!("{pct}%"))
                .replace("{0}", &pct.to_string())
        } else {
            snapshot.strings.req_receiving.clone()
        };
        return (TrayReceiveState::Receiving, label);
    }
    if cards().any(|d| d.receive_waiting) {
        return (
            TrayReceiveState::Waiting,
            snapshot.strings.req_waiting.clone(),
        );
    }
    let mut sending = cards().filter(|d| d.is_busy());
    if let Some(first) = sending.next() {
        let others = sending.count();
        let label = if others > 0 {
            snapshot
                .strings
                .drag_sending_many
                .replace("{0}", &(others + 1).to_string())
        } else if !first.status.is_empty() {
            first.status.clone()
        } else {
            windrop_core::l10n::L::t("send.sending").replace(
                "{0:P0}",
                &format!("{:.0}%", first.progress.clamp(0., 1.) * 100.),
            )
        };
        return (TrayReceiveState::Sending, label);
    }
    let idle_label = match snapshot.air_state.as_str() {
        "off" => String::new(),
        "lan_only" => windrop_core::l10n::L::t("lan.network"),
        "on" | "ready" => snapshot.strings.status_ready.clone(),
        "starting" => snapshot.strings.status_starting.clone(),
        "standby" => snapshot.strings.status_standby.clone(),
        "error" => snapshot.strings.status_error.clone(),
        "no_adapter" => snapshot.strings.status_no_card.clone(),
        _ => snapshot.strings.status_no_service.clone(),
    };
    (TrayReceiveState::Idle, idle_label)
}

pub fn tray_hover_text(label: &str) -> String {
    if label.is_empty() {
        "windrop".to_string()
    } else {
        format!("windrop — {label}")
    }
}

pub fn tray_refresh_due(
    state_changed: bool,
    progress: bool,
    now_ms: u64,
    last_text_ms: u64,
) -> bool {
    state_changed || !progress || now_ms.saturating_sub(last_text_ms) >= 1000
}

// A failed modify and immediate re-add can happen without TaskbarCreated.
// Schedule only on the falling edge: resetting a live timer for every progress
// event could postpone recovery indefinitely.
fn registration_lost(before: bool, after: bool) -> bool {
    before && !after
}

pub struct TrayIconHost {
    size:u32,
    next_dpi_check:u64,
    hwnd: HWND,
    current_icon: HICON,
    state: TrayReceiveState,
    monochrome: bool,
    last_tip: String,
    last_text_ms: u64,
    added: bool,
}

impl TrayIconHost {
    pub fn new(hwnd: HWND, snapshot: &ShellUiSnapshot) -> Self {
        let monochrome = chosen(&snapshot.tray_icon_mode);
        let (state, label) = tray_receive_status(snapshot);
        let icon = create_tray_hicon(state, monochrome);
        let tip = tray_hover_text(&label);
        let mut host = Self {
            size:taskbar_icon_size(),
            next_dpi_check:1000,
            hwnd,
            current_icon: icon,
            state,
            monochrome,
            last_tip: tip.clone(),
            last_text_ms: 0,
            added: false,
        };
        host.add_icon(&tip);
        host
    }

    fn make_nid(&self, flags: u32, tip: Option<&str>) -> NOTIFYICONDATAW {
        let mut nid = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ICON_ID,
            uFlags: windows::Win32::UI::Shell::NOTIFY_ICON_DATA_FLAGS(flags),
            uCallbackMessage: WM_TRAY_CALLBACK,
            hIcon: self.current_icon,
            ..Default::default()
        };
        if let Some(t) = tip {
            let wide: Vec<u16> = t.encode_utf16().take(127).collect();
            nid.szTip[..wide.len()].copy_from_slice(&wide);
        }
        nid
    }

    fn add_icon(&mut self, tip: &str) {
        let nid = self.make_nid((NIF_MESSAGE | NIF_ICON | NIF_TIP).0, Some(tip));
        unsafe {
            // TaskbarCreated is also sent for display changes. If the
            // icon still exists, update its callback and tip in place.
            self.added = Shell_NotifyIconW(NIM_ADD, &nid).as_bool()
                || Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool();
            if self.added{TRAY_OWNER.store(self.hwnd.0 as isize,std::sync::atomic::Ordering::Release);}
        }
    }

    pub fn ensure_registered(&mut self) -> bool {
        if !self.added {
            self.add_icon(&self.last_tip.clone());
        }
        self.added
    }

    pub fn re_add_after_explorer_restart(&mut self) -> bool {
        self.added = false;
        self.ensure_registered()
    }

    /// Returns true when the host must start its registration retry timer.
    pub fn update(&mut self, snapshot: &ShellUiSnapshot, now_ms: u64, progress: bool) -> bool {
        let was_added = self.added;
        let new_mono = chosen(&snapshot.tray_icon_mode);
        let (new_state, label) = tray_receive_status(snapshot);
        let mut state_changed = new_state != self.state || new_mono != self.monochrome;
        if now_ms>=self.next_dpi_check {
            self.next_dpi_check=now_ms.saturating_add(1000);
            let size=taskbar_icon_size();
            state_changed |= size!=self.size;
            self.size=size;
        }
        let progress = progress
            && matches!(
                new_state,
                TrayReceiveState::Receiving | TrayReceiveState::Sending
            );
        if !tray_refresh_due(state_changed, progress, now_ms, self.last_text_ms) {
            return false;
        }
        let mut flags = 0u32;
        if state_changed {
            self.state = new_state;
            self.monochrome = new_mono;
            let new_icon = create_tray_hicon(new_state, new_mono);
            let old = self.current_icon;
            self.current_icon = new_icon;
            if !old.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
            flags |= NIF_ICON.0;
        }
        let tip = tray_hover_text(&label);
        if tip != self.last_tip {
            self.last_tip = tip;
            self.last_text_ms = now_ms;
            flags |= NIF_TIP.0;
        }
        if flags != 0 && self.added {
            let nid = self.make_nid(flags, Some(&self.last_tip));
            self.added = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() };
        }
        if !self.added {
            self.add_icon(&self.last_tip.clone());
        }
        registration_lost(was_added, self.added)
    }

    pub fn refresh_theme(&mut self) {
        let new_icon = create_tray_hicon(self.state, self.monochrome);
        let old = self.current_icon;
        self.current_icon = new_icon;
        if !old.is_invalid() {
            unsafe {
                let _ = DestroyIcon(old);
            }
        }
        if self.added {
            let nid = self.make_nid(NIF_ICON.0, None);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
        }
    }

    pub fn remove(&mut self) {
        use std::sync::atomic::Ordering;
        let _=TRAY_OWNER.compare_exchange(self.hwnd.0 as isize,0,Ordering::AcqRel,Ordering::Acquire);
        if self.added {
            let nid = self.make_nid(0, None);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            }
            self.added = false;
        }
        if !self.current_icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.current_icon);
            }
            self.current_icon = HICON::default();
        }
    }
}

impl Drop for TrayIconHost {
    fn drop(&mut self) {
        self.remove();
    }
}

pub fn handle_tray_message(_wparam: WPARAM, lparam: LPARAM) -> Option<TrayClick> {
    let msg = (lparam.0 & 0xFFFF) as u32;
    use windows::Win32::UI::WindowsAndMessaging::{WM_CONTEXTMENU, WM_LBUTTONUP, WM_RBUTTONUP};
    match msg {
        WM_LBUTTONUP => Some(TrayClick::Left),
        WM_RBUTTONUP | WM_CONTEXTMENU => Some(TrayClick::Right),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClick {
    Left,
    Right,
}

#[cfg(test)]
mod transfer_icon_tests {
    use super::*;

    #[test]
    fn retry_starts_only_when_an_update_loses_the_icon() {
        assert!(registration_lost(true, false));
        assert!(!registration_lost(false, false));
        assert!(!registration_lost(true, true));
        assert!(!registration_lost(false, true));
    }

    #[test]
    fn tray_hover_reports_running_radio_as_ready() {
        let mut snapshot = ShellUiSnapshot::default();
        let (_, stopped) = tray_receive_status(&snapshot);
        assert_eq!(stopped, snapshot.strings.status_no_service);

        for state in ["on", "ready"] {
            snapshot.air_state = state.into();
            let (badge, label) = tray_receive_status(&snapshot);
            assert_eq!(badge, TrayReceiveState::Idle);
            assert_eq!(label, snapshot.strings.status_ready);
            assert_ne!(label, stopped);
        }
    }

    #[test]
    fn mono_glyphs_show_the_droplet_on_a_transparent_background() {
        let white = RgbaColor::rgb(255, 255, 255);
        let alpha = |px: &[u8], x: usize, y: usize| px[4 * (y * 32 + x) + 3];
        let idle = draw_glyph_bgra(32, white).unwrap();
        // The droplet's tip is at the top centre, where the old cat had a gap between its ears.
        assert!(alpha(&idle, 16, 4) > 200);
        assert_eq!(alpha(&idle, 6, 5), 0);
        // The wind swirl is cut out of it.
        assert!(alpha(&idle, 14, 22) < 60);
        use TrayReceiveState::*;
        for state in [Waiting, Receiving, Sending] {
            let px = draw_receive_state_bgra(32, state, Some(white)).unwrap();
            for (x, y) in [(0, 0), (31, 0), (0, 31)] {
                assert_eq!(alpha(&px, x, y), 0, "{state:?} has an opaque background");
            }
        }
    }

    #[test]
    fn native_transfer_glyphs() {
        use TrayReceiveState::*;
        for size in [16u32, 20, 24, 32, 48, 64] {
            for fg in [
                None,
                Some(RgbaColor::rgb(255, 255, 255)),
                Some(RgbaColor::rgb(0, 0, 0)),
            ] {
                let mut images = Vec::new();
                for state in [Idle, Waiting, Receiving, Sending] {
                    if state == Idle && fg.is_none() {
                        continue; // Colour idle is windrop.ico itself.
                    }
                    let bytes = draw_receive_state_bgra(size, state, fg).unwrap();
                    assert_eq!(bytes.len(), (4 * size * size) as usize);
                    assert!(bytes.chunks_exact(4).any(|p| p[3] > 200));
                    let h = bgra_to_hicon(&bytes, size).unwrap();
                    assert!(!h.is_invalid());
                    unsafe { DestroyIcon(h).unwrap() };
                    if let Some(out) = std::env::var_os("WINDROP_GLYPH_QA") {
                        let name =
                            fg.map_or("colour", |v| if v.r == 0 { "black" } else { "white" });
                        std::fs::write(
                            std::path::PathBuf::from(out)
                                .join(format!("{state:?}-{name}-{size}.bgra")),
                            &bytes,
                        )
                        .unwrap();
                    }
                    images.push(bytes);
                }
                for (i, a) in images.iter().enumerate() {
                    assert!(images[i + 1..].iter().all(|b| a != b));
                }
            }
        }
        assert!(tray_refresh_due(true, true, 12, 1));
        assert!(!tray_refresh_due(false, true, 999, 0));
        assert!(tray_refresh_due(false, true, 1000, 0));
        println!("66 native tray glyphs: 16/20/24/32/48/64 px x colour/light/dark x idle (mono)/waiting/receiving/sending; HICON create/destroy OK");
    }
    #[test]
    #[ignore = "interactive Windows shell; uses a private short-lived notification icon"]
    fn explorer_transfer_cycle() {
        use crate::contract::ShellPeerCard;
        use windows::{
            core::w,
            Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        };
        use TrayReceiveState::*;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Windrop QA"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        let mut snap = ShellUiSnapshot {
            air_state: "ready".into(),
            tray_icon_mode: "colour".into(),
            ..Default::default()
        };
        let mut host = TrayIconHost::new(hwnd, &snap);
        assert!(host.added);
        assert_eq!(host.state, Idle);
        for mode in ["colour", "mono"] {
            snap.tray_icon_mode = mode.into();
            for state in [Waiting, Receiving, Sending, Idle] {
                snap.devices.clear();
                if state != Idle {
                    snap.devices.push(ShellPeerCard {
                        receive_waiting: state == Waiting,
                        receive_receiving: state == Receiving,
                        receive_progress_known: true,
                        receive_progress: 0.42,
                        busy: state == Sending,
                        progress: 0.75,
                        ..Default::default()
                    });
                }
                host.update(&snap, 20, true);
                assert!(host.added && !host.current_icon.is_invalid());
                assert_eq!(host.state, state);
                assert_eq!(host.monochrome, mode == "mono");
                println!("Explorer {mode} {state:?} {}", host.last_tip);
                if state == Receiving {
                    assert!(host.last_tip.contains("42%"));
                    snap.devices[0].receive_progress = 0.83;
                    host.update(&snap, 200, true);
                    assert!(host.last_tip.contains("42%"));
                    host.update(&snap, 1020, true);
                    assert!(host.last_tip.contains("83%"));
                }
            }
        }
        host.remove();
        assert!(!host.added && host.current_icon.is_invalid());
        unsafe { DestroyWindow(hwnd).unwrap() };
    }
}
