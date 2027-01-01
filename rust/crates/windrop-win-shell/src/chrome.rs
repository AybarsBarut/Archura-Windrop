// SPDX-License-Identifier: GPL-2.0-only
//! Window chrome, DWM backdrop, Per-Monitor DPI, taskbar avoidance, floating window math,
//! and multi-HWND `WM_ACTIVATEAPP` focus deactivation tracking (`app/client/Native.cs`).

use crate::contract::NativeThemeTokens;
use std::collections::HashSet;
use std::mem::size_of;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Shell::{SHAppBarMessage, ABM_GETTASKBARPOS, APPBARDATA};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    SetWindowLongW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE, SM_SWAPBUTTON, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_SYSMENU,
};

const DWMWA_USE_IMMERSIVE_DARK_MODE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(20);
const DWMWA_WINDOW_CORNER_PREFERENCE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(33);
const DWMWA_SYSTEMBACKDROP_TYPE: DWMWINDOWATTRIBUTE = DWMWINDOWATTRIBUTE(38);

/// Returns Windows build number (e.g. 22621 for Win11 22H2).
pub fn windows_build_number() -> u32 {
    use windows_sys::Win32::System::SystemInformation::{GetVersionExW, OSVERSIONINFOW};
    unsafe {
        let mut info: OSVERSIONINFOW = std::mem::zeroed();
        info.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
        if GetVersionExW(&mut info) != 0 {
            info.dwBuildNumber
        } else {
            0
        }
    }
}

/// WPF Native.Accent reads the DWM value in ABGR byte order.
pub fn system_accent_rgb() -> u32 {
    read_hkcu_dword(r"Software\Microsoft\Windows\DWM","AccentColor")
        .map(|abgr|abgr.swap_bytes()>>8).unwrap_or(0x0067c0)
}

pub fn apps_use_dark_theme() -> bool {
    read_hkcu_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "AppsUseLightTheme",
    )
    .is_some_and(|v| v == 0)
}

pub fn transparency_enabled() -> bool {
    read_hkcu_dword(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "EnableTransparency",
    )
    .is_none_or(|v| v != 0)
}

/// Windows "Show accent colour on title bars and window borders" (`ColorPrevalence == 1`).
pub fn accent_on_title_bars() -> bool {
    read_hkcu_dword("Software\\Microsoft\\Windows\\DWM", "ColorPrevalence").is_some_and(|v| v == 1)
}

/// Mica is allowed on Windows 11 22H2+ (build >= 22621) with transparency on and accent off title bars.
pub fn mica_allowed(build: u32, transparency: bool, accent_on_title_bars: bool) -> bool {
    build >= 22621 && transparency && !accent_on_title_bars
}

fn read_hkcu_dword(subkey: &str, name: &str) -> Option<u32> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_DWORD,
    };
    let sub_w: Vec<u16> = subkey.encode_utf16().chain(Some(0)).collect();
    let val_w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut hkey = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut typ = 0u32;
        let mut data = 0u32;
        let mut cb = size_of::<u32>() as u32;
        let rc = RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null(),
            &mut typ,
            &mut data as *mut u32 as *mut u8,
            &mut cb,
        );
        RegCloseKey(hkey);
        if rc == 0 && typ == REG_DWORD {
            Some(data)
        } else {
            None
        }
    }
}

/// Applies DWM dark title bar, corner preference, `DwmExtendFrameIntoClientArea(-1)`,
/// and system backdrop (`mica` / `acrylic` / `tabbed` / `solid`), returning `true` when
/// translucent backdrop is active (caller should keep WebView2 background transparent).
pub fn sync_window_chrome(hwnd_raw: isize, theme: &NativeThemeTokens) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let dark: i32 = if theme.dark { 1 } else { 0 };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const i32 as *const _,
            size_of::<i32>() as u32,
        );

        let corner_pref: i32 = match theme.window_corners.as_str() {
            "square" => 1,     // DWMWCP_DONOTROUND
            "roundSmall" => 3, // DWMWCP_ROUNDSMALL
            _ => 2,            // DWMWCP_ROUND
        };
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const i32 as *const _,
            size_of::<i32>() as u32,
        );

        let build = windows_build_number();
        let wants_backdrop =
            theme.use_mica && matches!(theme.backdrop_mode.as_str(), "mica" | "acrylic" | "tabbed");

        if !wants_backdrop || !mica_allowed(build, transparency_enabled(), accent_on_title_bars()) {
            if build >= 22621 {
                let none_backdrop: i32 = 1; // DWMSBT_NONE
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_SYSTEMBACKDROP_TYPE,
                    &none_backdrop as *const i32 as *const _,
                    size_of::<i32>() as u32,
                );
            }
            let zero_margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &zero_margins);
            return false;
        }

        let full_margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        if DwmExtendFrameIntoClientArea(hwnd, &full_margins).is_err() {
            return false;
        }

        let backdrop_type: i32 = match theme.backdrop_mode.as_str() {
            "acrylic" => 3, // DWMSBT_TRANSIENTWINDOW
            "tabbed" => 4,  // DWMSBT_TABBEDWINDOW
            _ => 2,         // DWMSBT_MAINWINDOW
        };
        if DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_type as *const i32 as *const _,
            size_of::<i32>() as u32,
        )
        .is_err()
        {
            let zero_margins = MARGINS {
                cxLeftWidth: 0,
                cxRightWidth: 0,
                cyTopHeight: 0,
                cyBottomHeight: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &zero_margins);
            return false;
        }
        true
    }
}

/// Removes `WS_SYSMENU` so Windows doesn't paint duplicate system caption buttons over custom chrome.
pub fn strip_system_menu_buttons(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        SetWindowLongW(hwnd, GWL_STYLE, style & !(WS_SYSMENU.0 as i32));
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

/// Keeps a floating window out of Alt+Tab (`WS_EX_TOOLWINDOW`) and optionally sets `WS_EX_NOACTIVATE`.
pub fn set_floating_ex_style(hwnd_raw: isize, no_activate: bool) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut _);
    unsafe {
        let mut ex = GetWindowLongW(hwnd, GWL_EXSTYLE) | (WS_EX_TOOLWINDOW.0 as i32);
        if no_activate {
            ex |= WS_EX_NOACTIVATE.0 as i32;
        } else {
            ex &= !(WS_EX_NOACTIVATE.0 as i32);
        }
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex);
    }
}

/// Physical left mouse button state (swapped-button aware, #45).
pub fn left_button_down() -> bool {
    unsafe {
        let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
        let vk = if swapped { 0x02 } else { 0x01 };
        (GetAsyncKeyState(vk) as u16 & 0x8000) != 0
    }
}

/// Either mouse button used for drag-and-drop (left or right) is currently held.
pub fn any_drag_button_down() -> bool {
    unsafe {
        ((GetAsyncKeyState(0x01) as u16 & 0x8000) != 0)
            || ((GetAsyncKeyState(0x02) as u16 & 0x8000) != 0)
    }
}

/// True when most of a window is on screen and not covered by other windows.
pub fn mostly_visible(raw: isize) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetAncestor, IsIconic, IsWindowVisible, WindowFromPoint, GA_ROOT,
    };
    const GRID: i32 = 5;
    let hwnd = HWND(raw as *mut _);
    let mut rc = RECT::default();
    unsafe {
        if raw == 0
            || !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || GetWindowRect(hwnd, &mut rc).is_err()
        {
            return false;
        }
        let at = |from: i32, to: i32, i: i32| from + (to - from) * (2 * i + 1) / (2 * GRID);
        let seen = (0..GRID * GRID)
            .filter(|i| {
                let pt = POINT {
                    x: at(rc.left, rc.right, i % GRID),
                    y: at(rc.top, rc.bottom, i / GRID),
                };
                GetAncestor(WindowFromPoint(pt), GA_ROOT) == hwnd
            })
            .count() as i32;
        seen * 2 > GRID * GRID
    }
}

/// Shows or hides the Windows touch keyboard for one of our windows.
pub fn touch_keyboard(raw: isize, show: bool) {
    use windows::Win32::System::WinRT::IInputPaneInterop;
    use windows::UI::ViewManagement::InputPane;
    let run = || -> windows::core::Result<bool> {
        let interop = windows::core::factory::<InputPane, IInputPaneInterop>()?;
        let pane: InputPane = unsafe { interop.GetForWindow(HWND(raw as *mut _)) }?;
        if show { pane.TryShow() } else { pane.TryHide() }
    };
    if let Err(e) = run() {
        tracing::debug!("touch keyboard: {e}");
    }
}

pub fn cursor_position() -> POINT {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    pt
}

pub fn dpi_scale_at(pt: POINT, hwnd: HWND) -> f64 {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if !mon.is_invalid() {
            let mut dpi_x = 0u32;
            let mut dpi_y = 0u32;
            if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y).is_ok() && dpi_x > 0
            {
                return dpi_x as f64 / 96.0;
            }
        }
        if !hwnd.0.is_null() {
            let dpi = GetDpiForWindow(hwnd);
            if dpi > 0 {
                return dpi as f64 / 96.0;
            }
        }
    }
    1.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl PixelRect {
    pub fn width(self) -> i32 {
        self.right - self.left
    }
    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
    pub fn intersects(self, other: Self) -> bool {
        self.left < other.right
            && self.right > other.left
            && self.top < other.bottom
            && self.bottom > other.top
    }
}

pub fn monitor_rects_at(pt: POINT) -> (PixelRect, PixelRect) {
    unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !mon.is_invalid() && GetMonitorInfoW(mon, &mut mi) != BOOL(0) {
            return (
                PixelRect {
                    left: mi.rcMonitor.left,
                    top: mi.rcMonitor.top,
                    right: mi.rcMonitor.right,
                    bottom: mi.rcMonitor.bottom,
                },
                PixelRect {
                    left: mi.rcWork.left,
                    top: mi.rcWork.top,
                    right: mi.rcWork.right,
                    bottom: mi.rcWork.bottom,
                },
            );
        }
    }
    let fallback = PixelRect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    };
    (fallback, fallback)
}

pub fn monitor_work_area_for_hwnd(hwnd: HWND) -> PixelRect {
    unsafe {
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !mon.is_invalid() && GetMonitorInfoW(mon, &mut mi) != BOOL(0) {
            return PixelRect {
                left: mi.rcWork.left,
                top: mi.rcWork.top,
                right: mi.rcWork.right,
                bottom: mi.rcWork.bottom,
            };
        }
    }
    monitor_rects_at(cursor_position()).1
}

/// Which side of a screen the taskbar is on: 0 left, 1 top, 2 right, 3 bottom.
pub fn taskbar_edge(bounds: PixelRect, work: PixelRect) -> u32 {
    if work.top > bounds.top {
        return 1;
    }
    if work.left > bounds.left {
        return 0;
    }
    if work.right < bounds.right {
        return 2;
    }
    if work.bottom < bounds.bottom {
        return 3;
    }
    unsafe {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        if SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) != 0 && data.uEdge <= 3 {
            return data.uEdge;
        }
    }
    3
}

pub fn taskbar_edge_at_cursor() -> u32 {
    let (bounds, work) = monitor_rects_at(cursor_position());
    taskbar_edge(bounds, work)
}

/// Work area less an auto-hidden or expanded 2-in-1 taskbar (`Native.cs` `DockArea`).
pub fn dock_area_at(pt: POINT) -> PixelRect {
    let (bounds, work) = monitor_rects_at(pt);
    unsafe {
        let mut data = APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            ..Default::default()
        };
        if SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) == 0 || data.uEdge > 3 {
            return work;
        }
        let bar = PixelRect {
            left: data.rc.left,
            top: data.rc.top,
            right: data.rc.right,
            bottom: data.rc.bottom,
        };
        if !bar.intersects(bounds) {
            return work;
        }
        let thick = if matches!(data.uEdge, 0 | 2) {
            bar.width()
        } else {
            bar.height()
        };
        let limit = if matches!(data.uEdge, 0 | 2) {
            work.width() / 3
        } else {
            work.height() / 3
        };
        if thick <= 0 || thick > limit {
            return work;
        }
        if work == bounds {
            return match data.uEdge {
                0 => PixelRect {
                    left: work.left + thick,
                    ..work
                },
                1 => PixelRect {
                    top: work.top + thick,
                    ..work
                },
                2 => PixelRect {
                    right: work.right - thick,
                    ..work
                },
                _ => PixelRect {
                    bottom: work.bottom - thick,
                    ..work
                },
            };
        }
        match data.uEdge {
            0 if bar.right > work.left => PixelRect {
                left: bar.right,
                ..work
            },
            1 if bar.bottom > work.top => PixelRect {
                top: bar.bottom,
                ..work
            },
            2 if bar.left < work.right => PixelRect {
                right: bar.left,
                ..work
            },
            3 if bar.top < work.bottom => PixelRect {
                bottom: bar.top,
                ..work
            },
            _ => work,
        }
    }
}

pub fn clamp_float_origin(
    left: i32,
    top: i32,
    width_px: i32,
    height_px: i32,
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
) -> (i32, i32) {
    let max_left = (work_right - width_px).max(work_left);
    let max_top = (work_bottom - height_px).max(work_top);
    (
        left.clamp(work_left, max_left),
        top.clamp(work_top, max_top),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn compute_float_position(
    dock: &str,
    anchor: f64,
    free_x: f64,
    free_y: f64,
    taskbar_edge: u32,
    width_px: i32,
    height_px: i32,
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    gap_px: i32,
) -> (i32, i32) {
    if dock == "custom" && (0.0..=1.0).contains(&free_x) && (0.0..=1.0).contains(&free_y) {
        let free_usable_w = ((work_right - work_left) - width_px).max(0);
        let free_usable_h = ((work_bottom - work_top) - height_px).max(0);
        let raw_left = work_left + ((free_usable_w as f64) * free_x).round() as i32;
        let raw_top = work_top + ((free_usable_h as f64) * free_y).round() as i32;
        return clamp_float_origin(
            raw_left,
            raw_top,
            width_px,
            height_px,
            work_left,
            work_top,
            work_right,
            work_bottom,
        );
    }

    let usable_w = ((work_right - work_left) - 2 * gap_px - width_px).max(0);
    let usable_h = ((work_bottom - work_top) - 2 * gap_px - height_px).max(0);
    let has_anchor = (0.0..=1.0).contains(&anchor);
    let default_v = if taskbar_edge == 1 { 0.0 } else { 1.0 };

    let (preset_left, preset_top) = match dock {
        "left" => (
            work_left + gap_px,
            work_top
                + gap_px
                + ((usable_h as f64) * if has_anchor { anchor } else { default_v }).round() as i32,
        ),
        "top" => (
            work_left
                + gap_px
                + ((usable_w as f64) * if has_anchor { anchor } else { 0.5 }).round() as i32,
            work_top + gap_px,
        ),
        "bottom" => (
            work_left
                + gap_px
                + ((usable_w as f64) * if has_anchor { anchor } else { 1.0 }).round() as i32,
            work_bottom - height_px - gap_px,
        ),
        _ => (
            work_right - width_px - gap_px,
            work_top
                + gap_px
                + ((usable_h as f64) * if has_anchor { anchor } else { default_v }).round() as i32,
        ),
    };
    clamp_float_origin(
        preset_left,
        preset_top,
        width_px,
        height_px,
        work_left,
        work_top,
        work_right,
        work_bottom,
    )
}

pub fn compute_free_ratio_from_origin(
    left: i32,
    top: i32,
    width_px: i32,
    height_px: i32,
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
) -> (f64, f64) {
    let usable_w = ((work_right - work_left) - width_px).max(0);
    let usable_h = ((work_bottom - work_top) - height_px).max(0);
    let x = if usable_w > 0 {
        ((left - work_left) as f64 / usable_w as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let y = if usable_h > 0 {
        ((top - work_top) as f64 / usable_h as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (x, y)
}

/// Clamps a `WM_MOVING` `LPARAM` (`*mut RECT`) in place inside the cursor monitor's work area.
pub fn clamp_moving_rect(lparam: LPARAM) {
    if lparam.0 == 0 {
        return;
    }
    unsafe {
        let rect = &mut *(lparam.0 as *mut RECT);
        let width = (rect.right - rect.left).max(1);
        let height = (rect.bottom - rect.top).max(1);
        let work = dock_area_at(cursor_position());
        let (left, top) = clamp_float_origin(
            rect.left,
            rect.top,
            width,
            height,
            work.left,
            work.top,
            work.right,
            work.bottom,
        );
        if left == rect.left && top == rect.top {
            return;
        }
        rect.left = left;
        rect.top = top;
        rect.right = left + width;
        rect.bottom = top + height;
    }
}

/// GPUI's non-client frame can differ between displays. Align the content,
/// not the invisible DWM resize border, to the WPF work-area coordinates.
pub fn client_rect(raw: isize) -> Option<PixelRect> {
    use windows::Win32::{Graphics::Gdi::ClientToScreen, UI::WindowsAndMessaging::GetClientRect};
    let hwnd = HWND(raw as *mut _);
    let mut rect = RECT::default();
    let mut origin = POINT::default();
    unsafe {
        GetClientRect(hwnd, &mut rect).ok()?;
        if !ClientToScreen(hwnd, &mut origin).as_bool() { return None; }
    }
    Some(PixelRect { left: origin.x, top: origin.y, right: origin.x + rect.right, bottom: origin.y + rect.bottom })
}

pub fn place_client_window(raw: isize, target: PixelRect) -> bool {
    if raw == 0 { return false; }
    let hwnd = HWND(raw as *mut _);
    // WM_DPICHANGED may apply a suggested size synchronously before the
    // new monitor's actual non-client metrics are available.
    for _ in 0..3 {
        let Some(client) = client_rect(raw) else {return false};
        if client == target {return true;}
        let mut outer = RECT::default();
        unsafe {
            if GetWindowRect(hwnd, &mut outer).is_err() {return false;}
            if SetWindowPos(hwnd, HWND::default(),
                outer.left + target.left - client.left, outer.top + target.top - client.top,
                target.width() + outer.right - outer.left - client.width(),
                target.height() + outer.bottom - outer.top - client.height(),
                SWP_NOACTIVATE | SWP_NOZORDER).is_err() {return false;}
        }
    }
    client_rect(raw)==Some(target)
}

pub fn owned_dialog_rect(raw:isize,w:i32,h:i32)->Option<PixelRect>{
    let hwnd=HWND(raw as *mut _);
    let owner=client_rect(raw)?;
    let area=monitor_work_area_for_hwnd(hwnd);
    let scale=unsafe{GetDpiForWindow(hwnd)}.max(96) as f64/96.;
    let width=((w as f64*scale).round() as i32).min(area.width());
    let height=((h as f64*scale).round() as i32).min(area.height());
    let left=(owner.left+(owner.width()-width)/2).clamp(area.left,area.right-width);
    let top=(owner.top+(owner.height()-height)/2).clamp(area.top,area.bottom-height);
    Some(PixelRect{left,top,right:left+width,bottom:top+height})
}

pub fn set_owner_enabled(raw:isize,enabled:bool){
    if raw!=0 { unsafe {
        let _=windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(HWND(raw as *mut _), enabled);
    }}
}

pub fn client_is_foreground() -> bool {
    unsafe {
        let mut pid = 0;
        let window = GetForegroundWindow();
        if window.0.is_null() { return false; }
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(window, Some(&mut pid));
        pid == std::process::id()
    }
}

pub fn get_window_origin(hwnd: HWND) -> Option<(i32, i32)> {
    let mut rc = RECT::default();
    unsafe {
        if !hwnd.0.is_null() && GetWindowRect(hwnd, &mut rc).is_ok() {
            Some((rc.left, rc.top))
        } else {
            None
        }
    }
}

/// Tracks owned HWNDs for `WM_ACTIVATEAPP` deactivation and `WaitForRelease` 400ms drag grace.
pub struct FocusTracker {
    owned_hwnds: Mutex<HashSet<isize>>,
    shown_at: Mutex<Option<Instant>>,
    drag_at: Mutex<Option<Instant>>,
    waiting_release: Mutex<Option<Instant>>,
    last_fg: Mutex<isize>,
}

impl Default for FocusTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl FocusTracker {
    pub const GRACE: Duration = Duration::from_millis(600);
    pub const WAIT_FOR_RELEASE_GRACE: Duration = Duration::from_millis(400);

    pub fn new() -> Self {
        Self {
            owned_hwnds: Mutex::new(HashSet::new()),
            shown_at: Mutex::new(None),
            drag_at: Mutex::new(None),
            waiting_release: Mutex::new(None),
            last_fg: Mutex::new(0),
        }
    }

    pub fn register_hwnd(&self, hwnd: isize) {
        if hwnd != 0 {
            self.owned_hwnds.lock().unwrap().insert(hwnd);
        }
    }

    pub fn unregister_hwnd(&self, hwnd: isize) {
        self.owned_hwnds.lock().unwrap().remove(&hwnd);
    }

    pub fn mark_main_shown(&self) {
        *self.shown_at.lock().unwrap() = Some(Instant::now());
        *self.waiting_release.lock().unwrap() = None;
    }

    pub fn mark_drag_over(&self) {
        *self.drag_at.lock().unwrap() = Some(Instant::now());
    }

    pub fn is_owned(&self, hwnd: isize) -> bool {
        hwnd != 0 && self.owned_hwnds.lock().unwrap().contains(&hwnd)
    }

    /// Evaluates foreground window changes (`WM_ACTIVATEAPP(FALSE)` or periodic check),
    /// returning `Some(active_hwnd)` if an external app took focus outside grace / drag.
    pub fn poll_deactivation(&self) -> Option<isize> {
        let fg = unsafe { GetForegroundWindow().0 as isize };
        let prev = {
            let mut g = self.last_fg.lock().unwrap();
            let p = *g;
            *g = fg;
            p
        };

        if self.is_owned(fg) {
            *self.waiting_release.lock().unwrap() = None;
            return None;
        }

        // Check WaitForRelease state when left button was down on deactivation.
        let mut waiting = self.waiting_release.lock().unwrap();
        if let Some(since) = *waiting {
            if left_button_down() {
                return None;
            }
            *waiting = None;
            let dragged_onto_us = self
                .drag_at
                .lock()
                .unwrap()
                .is_some_and(|d| d >= since || d.elapsed() <= Self::WAIT_FOR_RELEASE_GRACE);
            if dragged_onto_us {
                return None;
            }
            return Some(fg);
        }

        // Triggered transition out of our owned HWND set
        if self.is_owned(prev) && !self.is_owned(fg) {
            if let Some(shown) = *self.shown_at.lock().unwrap() {
                if shown.elapsed() < Self::GRACE {
                    return None;
                }
            }
            if left_button_down() {
                *waiting = Some(Instant::now());
                return None;
            }
            if self
                .drag_at
                .lock()
                .unwrap()
                .is_some_and(|d| d.elapsed() <= Self::WAIT_FOR_RELEASE_GRACE)
            {
                return None;
            }
            return Some(fg);
        }

        None
    }
}
