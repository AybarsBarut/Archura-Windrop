// SPDX-License-Identifier: GPL-2.0-only
//! Out-of-context `SetWinEventHook` global file/OLE drag detector with fullscreen suppression
//! (`app/client/DragWatcher.cs`).

use crate::chrome::{any_drag_button_down, cursor_position};
use std::cell::RefCell;
use std::mem::size_of;
use std::rc::Rc;
use std::time::Instant;
use windows::Win32::Foundation::{BOOL, HWND, POINT};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::Shell::SHQueryUserNotificationState;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
    IsWindowVisible, EVENT_SYSTEM_CAPTUREEND, EVENT_SYSTEM_CAPTURESTART,
    EVENT_SYSTEM_DRAGDROPSTART, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART,
    GUITHREADINFO, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
};

const CANDIDATE_MOVE_PX: i32 = 24;
const CANDIDATE_DELAY_MS: u128 = 80;

pub fn is_drag_image_class(name: &str) -> bool {
    matches!(name, "SysDragImage" | "DragWindow")
}

pub fn is_ole_capture_class(name: &str) -> bool {
    matches!(name, "CLIPBRDWNDCLASS" | "OleMainThreadWndClass")
}

/// Suppress during full-screen games (3), presentation mode (4), busy full-screen (2), or Store apps (7).
pub fn is_suppressed_notification_state(state: i32) -> bool {
    matches!(state, 2 | 3 | 4 | 7)
}

/// Desktop/taskbar shell windows report `QUNS_BUSY` (2) while covering the screen.
pub fn is_shell_window_class(name: &str) -> bool {
    matches!(
        name,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

fn class_name_of(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

// Fallback polling does not inherit WINEVENT_SKIPOWNPROCESS.
fn external_window(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)); }
    pid != 0 && pid != std::process::id()
}

fn has_visible_sys_drag_image() -> bool {
    // A hidden drag image from an earlier shell operation may be first in Z order.
    unsafe {
        for class in [windows::core::w!("SysDragImage"), windows::core::w!("DragWindow")] {
            let mut after = HWND::default();
            for _ in 0..32 {
                let Ok(hwnd) = windows::Win32::UI::WindowsAndMessaging::FindWindowExW(
                    HWND::default(), after, class, None,
                ) else { break };
                if hwnd.0.is_null() || hwnd == after { break; }
                if IsWindowVisible(hwnd) != BOOL(0) && external_window(hwnd) { return true; }
                after = hwnd;
            }
        }
    }
    false
}

fn has_ole_capture_on_thread(tid: u32) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetGUIThreadInfo(tid, &mut info).is_ok() && !info.hwndCapture.0.is_null() {
            return external_window(info.hwndCapture)
                && is_ole_capture_class(&class_name_of(info.hwndCapture));
        }
    }
    false
}

fn is_ole_capture_active(candidate_thread: u32) -> bool {
    if candidate_thread != 0 && has_ole_capture_on_thread(candidate_thread) {
        return true;
    }
    if has_ole_capture_on_thread(0) {
        return true;
    }
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let tid = GetWindowThreadProcessId(fg, None);
        tid != 0 && tid != candidate_thread && has_ole_capture_on_thread(tid)
    }
}

struct WatcherInner {
    suppress: Box<dyn Fn() -> bool>,
    on_start: Box<dyn Fn()>,
    on_end: Box<dyn Fn()>,
    moving_window: bool,
    moving_at: Option<Instant>,
    candidate: bool,
    candidate_thread: u32,
    candidate_origin: POINT,
    candidate_at: Option<Instant>,
    active: bool,
    disposed: bool,
}

impl WatcherInner {
    fn moving(&mut self) -> bool {
        if self.moving_window {
            if let Some(at) = self.moving_at {
                if at.elapsed().as_millis() > 30_000 {
                    self.moving_window = false;
                }
            }
        }
        self.moving_window
    }

    fn is_suppressed(&self) -> bool {
        if (self.suppress)() {
            return true;
        }
        unsafe {
            if let Ok(state) = SHQueryUserNotificationState() {
                let s = state.0;
                if is_suppressed_notification_state(s)
                    && !(s == 2 && is_shell_window_class(&class_name_of(GetForegroundWindow())))
                {
                    return true;
                }
            }
        }
        false
    }

    fn begin_candidate(&mut self, thread: u32) {
        self.candidate = true;
        self.candidate_thread = thread;
        self.candidate_origin = cursor_position();
        self.candidate_at = Some(Instant::now());
        // The out-of-context WinEvent callback can run inside GetMessageW.
        // Wake the idle STA so it arms the candidate timer immediately.
        unsafe {
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_NULL};
            let _ = PostMessageW(HWND::default(), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }

    fn activate_drag(&mut self) {
        if self.active {
            return;
        }
        self.candidate = false;
        self.active = true;
        (self.on_start)();
    }

    fn cancel_pending(&mut self) {
        self.candidate = false;
    }

    fn on_win_event(&mut self, event_type: u32, thread: u32) {
        if self.disposed {
            return;
        }
        match event_type {
            EVENT_SYSTEM_MOVESIZESTART => {
                self.moving_window = true;
                self.moving_at = Some(Instant::now());
                self.cancel_pending();
            }
            EVENT_SYSTEM_MOVESIZEEND => {
                self.moving_window = false;
            }
            EVENT_SYSTEM_DRAGDROPSTART => {
                if self.moving() || self.active || !any_drag_button_down() || self.is_suppressed() {
                    return;
                }
                self.activate_drag();
            }
            EVENT_SYSTEM_CAPTURESTART => {
                if self.moving() || self.active || !any_drag_button_down() || self.is_suppressed() {
                    return;
                }
                if has_visible_sys_drag_image() {
                    self.activate_drag();
                    return;
                }
                self.begin_candidate(thread);
            }
            EVENT_SYSTEM_CAPTUREEND => {
                if self.candidate && !self.active && !any_drag_button_down() {
                    self.cancel_pending();
                }
            }
            _ => {}
        }
    }

    fn poll_tick(&mut self) {
        if self.disposed || (!self.candidate && !self.active) {
            return;
        }
        if !any_drag_button_down() {
            self.candidate = false;
            if self.active {
                self.active = false;
                (self.on_end)();
            }
            return;
        }
        if self.moving() || self.is_suppressed() {
            self.cancel_pending();
            return;
        }
        if self.candidate && !self.active {
            if has_visible_sys_drag_image() {
                self.activate_drag();
                return;
            }
            if let Some(at) = self.candidate_at {
                let pos = cursor_position();
                let dx = pos.x - self.candidate_origin.x;
                let dy = pos.y - self.candidate_origin.y;
                if at.elapsed().as_millis() >= CANDIDATE_DELAY_MS
                    && dx * dx + dy * dy >= CANDIDATE_MOVE_PX * CANDIDATE_MOVE_PX
                    && is_ole_capture_active(self.candidate_thread)
                {
                    self.activate_drag();
                }
            }
        }
    }
}

thread_local! {
    static ACTIVE_WATCHER: RefCell<Option<Rc<RefCell<WatcherInner>>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    _id_object: i32,
    _id_child: i32,
    dw_event_thread: u32,
    _dwms_event_time: u32,
) {
    ACTIVE_WATCHER.with(|slot| {
        if let Some(inner) = slot.borrow().as_ref() {
            if let Ok(mut guard) = inner.try_borrow_mut() {
                guard.on_win_event(event, dw_event_thread);
            }
        }
    });
}

/// STA-thread global drag watcher driven by `SetWinEventHook` + host poll tick.
pub struct DragWatcher {
    inner: Rc<RefCell<WatcherInner>>,
    hooks: [HWINEVENTHOOK; 3],
}

impl DragWatcher {
    pub fn new<S, F1, F2>(suppress: S, on_start: F1, on_end: F2) -> Self
    where
        S: Fn() -> bool + 'static,
        F1: Fn() + 'static,
        F2: Fn() + 'static,
    {
        let inner = Rc::new(RefCell::new(WatcherInner {
            suppress: Box::new(suppress),
            on_start: Box::new(on_start),
            on_end: Box::new(on_end),
            moving_window: false,
            moving_at: None,
            candidate: false,
            candidate_thread: 0,
            candidate_origin: POINT::default(),
            candidate_at: None,
            active: false,
            disposed: false,
        }));
        ACTIVE_WATCHER.with(|slot| {
            *slot.borrow_mut() = Some(inner.clone());
        });

        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let hooks = unsafe {
            [
                SetWinEventHook(
                    EVENT_SYSTEM_CAPTURESTART,
                    EVENT_SYSTEM_CAPTUREEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                ),
                SetWinEventHook(
                    EVENT_SYSTEM_MOVESIZESTART,
                    EVENT_SYSTEM_MOVESIZEEND,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                ),
                SetWinEventHook(
                    EVENT_SYSTEM_DRAGDROPSTART,
                    EVENT_SYSTEM_DRAGDROPSTART,
                    None,
                    Some(win_event_proc),
                    0,
                    0,
                    flags,
                ),
            ]
        };

        Self { inner, hooks }
    }

    // Recover a missed capture notification, but never infer a drag from
    // button state alone (selection, window resize and scrolling use it too).
    pub fn recover_drag(&self) {
        if !any_drag_button_down() { return; }
        if let Ok(mut g) = self.inner.try_borrow_mut() {
            if g.disposed || g.active || g.candidate || g.moving() {
                return;
            }
            let image = has_visible_sys_drag_image();
            if (!image && !is_ole_capture_active(0)) || g.is_suppressed() {
                return;
            }
            if image {
                g.activate_drag();
            } else {
                // Capture by itself is not enough: apply the normal movement/time gates.
                g.begin_candidate(0);
            }
        }
    }

    pub fn needs_poll(&self) -> bool {
        let g = self.inner.borrow();
        g.candidate || g.active
    }

    pub fn poll_tick(&self) {
        if let Ok(mut guard) = self.inner.try_borrow_mut() {
            guard.poll_tick();
        }
    }
}

impl Drop for DragWatcher {
    fn drop(&mut self) {
        self.inner.borrow_mut().disposed = true;
        for h in self.hooks {
            if !h.0.is_null() {
                unsafe {
                    let _ = UnhookWinEvent(h);
                }
            }
        }
        ACTIVE_WATCHER.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}
