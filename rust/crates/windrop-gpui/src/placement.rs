// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_win_shell::chrome::{self, PixelRect};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub fn target(width: f32, height: f32, main: bool) -> (PixelRect, f32, u32) {
    let pt = if main {
        windrop_win_shell::tray::notification_point()
    } else {
        None
    }
    .unwrap_or_else(chrome::cursor_position);
    let area = chrome::dock_area_at(pt);
    let scale = chrome::dpi_scale_at(pt, Default::default()) as f32;
    let (screen, work) = chrome::monitor_rects_at(pt);
    let edge = chrome::taskbar_edge(screen, work);
    (layout(area, scale, edge, width, height, main), scale, edge)
}

pub(super) fn tray_gap(scale: f32) -> i32 {
    (12. * scale).round() as i32
}

fn layout(
    area: PixelRect,
    scale: f32,
    edge: u32,
    width: f32,
    height: f32,
    main: bool,
) -> PixelRect {
    let gap = if main { tray_gap(scale) } else { 0 };
    let w = ((width * scale).round() as i32).min((area.width() - gap * 2).max(1));
    let h = ((height * scale).round() as i32).min((area.height() - gap * 2).max(1));
    let left = if !main {
        area.left + (area.width() - w) / 2
    } else if edge == 0 {
        area.left + gap
    } else {
        area.right - gap - w
    };
    let top = if !main {
        area.top + (area.height() - h) / 2
    } else if edge == 1 {
        area.top + gap
    } else {
        area.bottom - gap - h
    };
    PixelRect {
        left,
        top,
        right: left + w,
        bottom: top + h,
    }
}
pub fn handle(win: &Window) -> isize {
    if let Ok(h) = HasWindowHandle::window_handle(win) {
        if let RawWindowHandle::Win32(h) = h.as_raw() {
            return h.hwnd.get();
        }
    }
    0
}
pub fn place(win: &Window, rect: PixelRect) {
    if let Ok(handle) = HasWindowHandle::window_handle(win) {
        if let RawWindowHandle::Win32(h) = handle.as_raw() {
            chrome::place_client_window(h.hwnd.get(), rect);
        }
    }
}

// The DWM client bounds clip a DirectComposition visual. Keep the larger
// swap chain while revealing either page; only the HWND changes per tick.
// Do not suppress size events from another window, user resize or DPI move.
thread_local! {
    static MOVING: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    // GPUI delivers activation changes asynchronously. Sample the press
    // here, before a quick click can be released or the cursor can move.
    static OUTSIDE_PRESS: std::cell::Cell<Option<(isize, i32, i32)>> = const { std::cell::Cell::new(None) };
}
pub(super) fn reveal(hwnd: isize, rect: PixelRect) -> bool {
    let previous = MOVING.replace(hwnd);
    let ok = chrome::place_client_window(hwnd, rect);
    MOVING.set(previous);
    ok
}
pub(super) fn surface_size(hwnd: isize, width: i32, height: i32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SIZE_RESTORED, SendMessageW, WM_SIZE};
    unsafe {
        SendMessageW(
            hwnd as _,
            WM_SIZE,
            SIZE_RESTORED as usize,
            width as isize | (height as isize) << 16,
        );
    }
}
pub(super) fn present(hwnd: isize) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_PAINT};
    unsafe {
        SendMessageW(hwnd as _, WM_PAINT, 0, 0);
    }
}

// GPUI can fall back to a centered initial placement on another DPI.
// Show the already-positioned native popup without replaying that placement.
pub fn show_main(win: &Window, cx: &mut App) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_TOP, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    };
    let hwnd = handle(win);
    cx.foreground_executor()
        .spawn(async move {
            if hwnd != 0 && chrome::client_rect(hwnd).is_some() {
                unsafe {
                    // open_window builds a scene, but only a paint presents it.
                    // Warm the hidden surface before showing its DWM backdrop.
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        IsWindowVisible, SendMessageW, WM_PAINT,
                    };
                    if IsWindowVisible(hwnd as _) == 0 {
                        SendMessageW(hwnd as _, WM_PAINT, 0, 0);
                    }
                    SetWindowPos(
                        hwnd as _,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
                    );
                    SetForegroundWindow(hwnd as _);
                }
            }
        })
        .detach();
}

// Width belongs to a presentation. Height belongs to the single window.
// Store logical pixels, not monitor-specific outer bounds or the DWM frame.
const MAIN: usize = 1;
const WIDE: usize = 2;
const DEMO: usize = 4;
const COMPACT: usize = 8;
const MIN_HEIGHT: f32 = 420.;
fn geometry_file(demo: bool) -> Option<std::path::PathBuf> {
    Some(AppPaths::data_dir().ok()?.join(if demo {
        "panel-demo.json"
    } else {
        "panel.json"
    }))
}
fn read_size(path: Option<&std::path::Path>, wide: bool) -> (f32, f32) {
    let data: serde_json::Value = path
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let get = |key: &str, fallback: f32, min: f32| {
        data[key]
            .as_f64()
            .map(|v| v as f32)
            .filter(|v| (min..=8192.).contains(v))
            .unwrap_or(fallback)
    };
    let width = if wide {
        get("settings", navigation::FULL, 600.)
    } else {
        get("home", navigation::HOME, navigation::HOME)
    };
    (width, get("height", 700., MIN_HEIGHT))
}
pub fn panel_size(demo: bool, wide: bool, hidden: bool) -> (f32, f32) {
    let (width, height) = read_size(geometry_file(demo).as_deref(), wide);
    (presented_width(width, wide, compact(wide, hidden)), height)
}
// A horizontal bar never takes width from the radar, and settings pages keep
// their full width under it. Only a collapsed side strip narrows them.
fn compact(wide: bool, hidden: bool) -> bool {
    let horizontal = skin::layout().rail.is_horizontal();
    if wide {
        hidden && !horizontal
    } else {
        hidden || horizontal
    }
}
fn presented_width(width: f32, wide: bool, compact: bool) -> f32 {
    let shown = width - rail_discount(wide, compact);
    if wide { shown.max(forms::WIDTH) } else { shown }
}
// Store the width including the icon strip. This keeps existing preferences
// compatible and makes a compact/normal round trip lossless.
fn rail_discount(wide: bool, compact: bool) -> f32 {
    match (compact, wide) {
        (false, _) => 0.,
        (true, false) => navigation::RAIL,
        (true, true) => navigation::WIDE_RAIL,
    }
}
fn remember_size(
    path: &std::path::Path,
    wide: bool,
    width: Option<f32>,
    height: Option<f32>,
) -> std::io::Result<()> {
    let (mut home, h) = read_size(Some(path), false);
    let (mut settings, _) = read_size(Some(path), true);
    if let Some(value) = width {
        if wide {
            settings = value.max(600.);
        } else {
            home = value.max(navigation::HOME);
        }
    }
    let hidden = rail_hidden_at(path);
    let data = serde_json::json!({"home":home,"settings":settings,"height":height.unwrap_or(h).max(MIN_HEIGHT),"hideRail":hidden});
    save_panel(path, &data)
}
fn rail_hidden_at(path: &std::path::Path) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|data| data["hideRail"] == true)
}
pub fn rail_hidden(demo: bool) -> bool {
    geometry_file(demo).is_some_and(|path| rail_hidden_at(&path))
}
pub fn set_hidden(demo: bool, hidden: bool) {
    if let Some(path) = geometry_file(demo) {
        let (home, height) = read_size(Some(&path), false);
        let (settings, _) = read_size(Some(&path), true);
        if let Err(e) = save_panel(
            &path,
            &serde_json::json!({"home":home,"settings":settings,"height":height,"hideRail":hidden}),
        ) {
            eprintln!("Saving navigation state: {e}");
        }
    }
}
pub(super) fn save_panel(path: &std::path::Path, data: &serde_json::Value) -> std::io::Result<()> {
    use std::io::Write;
    let dir = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(data.to_string().as_bytes())?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
#[::core::prelude::v1::test]
fn manual_dimensions_survive_reopen_and_switches() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("panel.json");
    let read = |wide| read_size(Some(&path), wide);
    assert_eq!(read(false), (468., 700.));
    assert_eq!(read(false).0 - rail_discount(false, true), 420.);
    // Settings pages lose the whole labelled strip, never their own column.
    assert_eq!(presented_width(728., true, true), forms::WIDTH);
    assert_eq!(presented_width(728., true, false), 728.);
    assert_eq!(presented_width(600., true, true), forms::WIDTH);
    assert_eq!(presented_width(900., true, true), 724.);
    assert_eq!(724. + rail_discount(true, true), 900.);
    let compact_width = 472.;
    remember_size(
        &path,
        false,
        Some(compact_width + rail_discount(false, true)),
        None,
    )
    .unwrap();
    assert_eq!(read(false).0 - rail_discount(false, true), compact_width);
    remember_size(&path, false, Some(520.), Some(632.)).unwrap();
    remember_size(&path, true, Some(786.), None).unwrap();
    assert_eq!(read(false), (520., 632.));
    assert_eq!(read(true), (786., 632.));
    remember_size(&path, true, None, Some(664.)).unwrap();
    assert_eq!(read(false), (520., 664.));
    assert_eq!(read(true), (786., 664.));
    std::fs::write(&path, b"not json").unwrap();
    assert_eq!(read(true), (728., 700.));
}

pub fn install_caption(win: &Window, main: bool, settings: bool) {
    install(
        win,
        if main {
            MAIN
        } else if settings {
            WIDE
        } else {
            0
        },
    );
}
pub fn install_main(win: &Window, wide: bool, demo: bool, hidden: bool) {
    install(
        win,
        MAIN | (wide as usize) * WIDE | (demo as usize) * DEMO | (hidden as usize) * COMPACT,
    );
}
// GPUI 0.2.2 consults the previous mouse-move position during WM_NCHITTEST.
// Resolve the *current* screen point instead, including the first touch/press.
#[cfg(windows)]
fn install(win: &Window, kind: usize) {
    type Proc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: isize, callback: Proc, id: usize, data: usize) -> i32;
        fn DefSubclassProc(hwnd: isize, msg: u32, wp: usize, lp: isize) -> isize;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetDpiForWindow(hwnd: isize) -> u32;
    }
    unsafe extern "system" fn caption(
        hwnd: isize,
        msg: u32,
        wp: usize,
        lp: isize,
        _: usize,
        kind: usize,
    ) -> isize {
        // Only a user sizing gesture writes geometry. A programmatic page
        // change, a drag, or a temporary work-area clamp must never save it.
        let main = kind & MAIN != 0;
        if main && msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_ACTIVATE {
            let outside = wp & 0xffff == 0 && kind & WIDE == 0 && chrome::any_drag_button_down();
            OUTSIDE_PRESS.set(if outside {
                let p = chrome::cursor_position();
                chrome::client_rect(hwnd)
                    .filter(|r| !inside(*r, p.x, p.y))
                    .map(|_| (hwnd, p.x, p.y))
            } else { None });
        }
        if main
            && msg == windows_sys::Win32::UI::WindowsAndMessaging::WM_SIZE
            && MOVING.get() == hwnd
        {
            return 0;
        }
        if main {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                GetWindowRect, MINMAXINFO, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETMINMAXINFO,
            };
            thread_local! {
                static START: std::cell::Cell<Option<(isize,PixelRect,u32)>> = const { std::cell::Cell::new(None) };
            }
            let wide = kind & WIDE != 0;
            let discount = rail_discount(wide, compact(wide, kind & COMPACT != 0));
            match msg {
                WM_ENTERSIZEMOVE => {
                    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
                    START.set(chrome::client_rect(hwnd).map(|r| (hwnd, r, dpi)));
                }
                WM_EXITSIZEMOVE => {
                    if let Some((old, start, dpi)) = START.take()
                        && old == hwnd
                        && dpi == unsafe { GetDpiForWindow(hwnd) }
                        && let Some(end) = chrome::client_rect(hwnd)
                        && (start.width() != end.width() || start.height() != end.height())
                        && let Some(path) = geometry_file(kind & DEMO != 0)
                    {
                        let scale = dpi as f32 / 96.;
                        let width = (start.width() != end.width())
                            .then(|| end.width() as f32 / scale + discount);
                        let height =
                            (start.height() != end.height()).then(|| end.height() as f32 / scale);
                        if let Err(err) = remember_size(&path, wide, width, height) {
                            eprintln!("Saving window size: {err}");
                        }
                    }
                }
                WM_GETMINMAXINFO if lp != 0 && START.get().is_some() => {
                    let result = unsafe { DefSubclassProc(hwnd, msg, wp, lp) };
                    let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.;
                    let mut outer = windows_sys::Win32::Foundation::RECT {
                        left: 0,
                        right: 0,
                        top: 0,
                        bottom: 0,
                    };
                    if let Some(rect) = chrome::client_rect(hwnd)
                        && unsafe { GetWindowRect(hwnd as _, &mut outer) } != 0
                    {
                        let info = unsafe { &mut *(lp as *mut MINMAXINFO) };
                        let min_w = if wide && discount > 0. {
                            forms::WIDTH
                        } else if wide {
                            600.
                        } else {
                            navigation::HOME - discount
                        };
                        info.ptMinTrackSize.x = (min_w * scale).round() as i32 + outer.right
                            - outer.left
                            - rect.width();
                        info.ptMinTrackSize.y = (MIN_HEIGHT * scale).round() as i32 + outer.bottom
                            - outer.top
                            - rect.height();
                    }
                    return result;
                }
                _ => {}
            }
        }
        if msg == 0x84 {
            let client = chrome::client_rect(hwnd);
            if let Some(rect) = client {
                let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.;
                let x = (lp as i16 as i32 - rect.left) as f32 / scale;
                let y = ((lp >> 16) as i16 as i32 - rect.top) as f32 / scale;
                let width = rect.width() as f32 / scale;
                if main {
                    use windows_sys::Win32::UI::WindowsAndMessaging::{
                        HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT,
                        HTTOPRIGHT,
                    };
                    let height = rect.height() as f32 / scale;
                    let edge = match (x < 4., x >= width - 1., y < 4., y >= height - 4.) {
                        (true, _, true, _) => HTTOPLEFT,
                        (_, true, true, _) => HTTOPRIGHT,
                        (true, _, _, true) => HTBOTTOMLEFT,
                        (_, true, _, true) => HTBOTTOMRIGHT,
                        (_, _, true, _) => HTTOP,
                        (_, _, _, true) => HTBOTTOM,
                        (true, _, _, _) => HTLEFT,
                        (_, true, _, _) => HTRIGHT,
                        _ => 0,
                    };
                    if edge != 0 {
                        return edge as isize;
                    }
                }
                let height = rect.height() as f32 / scale;
                let cap_top = if main {
                    skin::layout().header_y(height)
                } else {
                    0.
                };
                if x >= 0. && x < width && (cap_top..cap_top + 40.).contains(&y) {
                    let mac = kind != 0 && skin::mac();
                    let drag = if main {
                        // The wordmark grows with its status words.
                        let title = wordmark::right();
                        if mac {
                            (title..width - 40.).contains(&x)
                        } else {
                            let gap = touch::close_gap();
                            (title..width - 76. - gap).contains(&x)
                                || (width - 40. - gap..width - 40.).contains(&x)
                        }
                    } else if mac {
                        x >= 64.
                    } else {
                        x < width - 40.
                    };
                    return if drag { 2 } else { 1 };
                }
                if x >= 0. && x < width && y >= 0. && y < height {
                    return 1;
                }
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
    }
    let hwnd = handle(win);
    if hwnd != 0 {
        unsafe {
            touch::install(hwnd);
            SetWindowSubclass(hwnd, caption, 0x4e44, kind);
        }
    }
}
#[cfg(not(windows))]
fn install(_: &Window, _: usize) {}

#[derive(Clone)]
pub struct Panel {
    pub shown: Instant,
    pub closing: Option<Instant>,
    sign: f32,
}
impl Default for Panel {
    fn default() -> Self {
        Self::new(3)
    }
}
impl Panel {
    pub fn new(edge: u32) -> Self {
        Self {
            shown: Instant::now(),
            closing: None,
            sign: if edge == 1 { -1. } else { 1. },
        }
    }
}

pub(crate) fn fluent(x: f32, out: bool) -> f32 {
    bezier(
        x,
        if out {
            (0.1, 0.9, 0.2, 1.)
        } else {
            (0.7, 0., 1., 0.5)
        },
    )
}
pub(crate) fn bezier(x: f32, (a, b, c, d): (f32, f32, f32, f32)) -> f32 {
    if x <= 0. || x >= 1. {
        return x.clamp(0., 1.);
    }
    fn bez(t: f32, a: f32, b: f32) -> f32 {
        3. * a * (1. - t) * (1. - t) * t + 3. * b * (1. - t) * t * t + t * t * t
    }
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..18 {
        let m = (lo + hi) * 0.5;
        if bez(m, a, c) < x { lo = m } else { hi = m }
    }
    bez((lo + hi) * 0.5, b, d)
}
fn inside(r: PixelRect, x: i32, y: i32) -> bool {
    (r.left..r.right).contains(&x) && (r.top..r.bottom).contains(&y)
}

impl Ui {
    pub(super) fn on_panel_activation(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if w.is_window_active() { return; }
        let Some((hwnd, x, y)) = OUTSIDE_PRESS.take() else { return };
        if hwnd != handle(w) || self.nav.tab.is_some() || self.panel.closing.is_some() {
            return;
        }
        // Explorer activates on button-down too. Wait for a click, not
        // a held button or a file drag. No polling while the panel is idle.
        cx.spawn_in(w, async move |weak, cx| {
            for _ in 0..32 {
                cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                if chrome::client_is_foreground() { return; }
                let p = chrome::cursor_position();
                if chrome::any_drag_button_down() {
                    if p.x.abs_diff(x) > 6 || p.y.abs_diff(y) > 6 { return; }
                    continue;
                }
                let _ = weak.update_in(cx, |ui, win, cx| {
                    if ui.nav.tab.is_none() && ui.panel.closing.is_none()
                        && !win.is_window_active() && handle(win) == hwnd
                        && chrome::client_rect(hwnd).is_some_and(|r| !inside(r, p.x, p.y))
                    {
                        ui.close_panel(win, cx);
                    }
                });
                return;
            }
        }).detach();
    }

    pub(super) fn quits_on_close(&self) -> bool {
        self.page == Main && self.nav.tab.is_none() && self.state.quit_on_home_close
            && self.shell_events.is_some()
    }

    // Let the tray stop its native host before GPUI exits and the live
    // thread sends client-quit to hand the radio back to Windows.
    pub(super) fn request_home_quit(&self) -> bool {
        self.quits_on_close() && self.shell_events.as_ref().is_some_and(|tx| {
            tx.send(windrop_win_shell::contract::ShellEvent::TrayQuit).is_ok()
        })
    }

    pub(super) fn explicit_close(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.request_home_quit() {
            self.close_panel(w, cx);
        }
    }

    pub fn close_panel(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.flush_editor(cx);
        if self.page != Main || self.still {
            if self.page == Settings {
                self.flush_fields(cx);
            }
            w.remove_window();
            return;
        }
        self.panel.closing.get_or_insert_with(Instant::now);
        cx.notify();
    }
    pub fn panel_frame(&self, content: Div, w: &mut Window) -> Div {
        if self.still {
            if self.panel.closing.is_some() {
                w.remove_window();
            }
            return content;
        }
        let (opacity, y) = if let Some(t) = self.panel.closing {
            let progress = fluent(t.elapsed().as_secs_f32() / 0.14, false);
            if progress >= 1. {
                w.remove_window();
            }
            (1. - progress, progress * 14.)
        } else {
            let main = self.page == Main;
            let progress = fluent(
                self.panel.shown.elapsed().as_secs_f32() / if main { 0.26 } else { 0.18 },
                true,
            );
            if progress >= 1. {
                return content;
            }
            (
                if main { 1. } else { progress },
                (1. - progress) * if main { 7. } else { 10. },
            )
        };
        w.request_animation_frame();
        div().size_full().overflow_hidden().child(
            content
                .absolute()
                .top(px(self.panel.sign * y))
                .opacity(opacity),
        )
    }
}
#[cfg(test)]
mod tests {
    use super::{PixelRect, fluent, layout};
    #[test]
    fn only_opted_in_home_close_requests_tray_quit() {
        use crate::{Main, Send, Ui};
        use windrop_win_shell::contract::ShellEvent;
        let mut ui = Ui::new(&["qa".into(), "--demo".into()]);
        let (tx, rx) = std::sync::mpsc::channel();
        ui.shell_events = Some(tx);
        ui.page = Main;
        assert!(!ui.request_home_quit());
        ui.state.quit_on_home_close = true;
        ui.nav.tab = Some(0);
        assert!(!ui.request_home_quit());
        ui.nav.tab = None;
        ui.page = Send;
        assert!(!ui.request_home_quit());
        assert!(rx.try_recv().is_err());
        ui.page = Main;
        assert!(ui.request_home_quit());
        assert!(matches!(rx.try_recv(), Ok(ShellEvent::TrayQuit)));
        drop(rx);
        assert!(!ui.request_home_quit());
    }

    #[test]
    fn dock_all_edges_negative_monitor_and_short_displays() {
        let a = PixelRect {
            left: -1920,
            top: -80,
            right: 0,
            bottom: 850,
        };
        for factor in [1., 1.25, 1.5, 2.] {
            for e in 0..4 {
                let r = layout(a, factor, e, 420., 700., true);
                let gap = (12. * factor).round() as i32;
                assert_eq!(
                    if e == 0 {
                        r.left - a.left
                    } else {
                        a.right - r.right
                    },
                    gap
                );
                assert_eq!(
                    if e == 1 {
                        r.top - a.top
                    } else {
                        a.bottom - r.bottom
                    },
                    gap
                );
                assert_eq!(r.height(), ((700. * factor) as i32).min(930 - gap * 2));
            }
        }
    }
    #[test]
    fn original_fluent_curves() {
        for out in [true, false] {
            assert_eq!(fluent(0., out), 0.);
            assert_eq!(fluent(1., out), 1.);
            assert!(
                (1..=100)
                    .all(|n| fluent(n as f32 / 100., out) > fluent((n - 1) as f32 / 100., out))
            );
        }
        assert!(fluent(0.5, true) > 0.95 && fluent(0.5, false) < 0.2);
    }
}
