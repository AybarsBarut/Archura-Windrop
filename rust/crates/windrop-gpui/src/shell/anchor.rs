// SPDX-License-Identifier: GPL-2.0-only
//! The tray keepalive is not a user window. Never restore it on monitor loss.
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Shell::{DefSubclassProc, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
const ID: usize = 0x4E44414E;

// GPUI 0.2.2 creates even a hidden PopUp at CW_USEDEFAULT; its requested
// 4x4 placement isn't applied until the first normal show. On display loss
// handle_display_change_msg unconditionally calls ShowWindow(SW_SHOWNORMAL).
// Intercept that event only on the keepalive, not on Main or editor windows.
unsafe extern "system" fn keep_hidden(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    _: usize,
) -> isize {
    match msg {
        WM_DISPLAYCHANGE => return 0,
        WM_WINDOWPOSCHANGING if lp != 0 => {
            // Windows may also try to restore a hidden window while rearranging
            // the desktop. Disallow visibility and activation before composition.
            // SAFETY: WM_WINDOWPOSCHANGING supplies a writable WINDOWPOS.
            let pos = unsafe { &mut *(lp as *mut WINDOWPOS) };
            if pos.flags & SWP_SHOWWINDOW != 0 {
                pos.flags = (pos.flags & !SWP_SHOWWINDOW) | SWP_NOACTIVATE | SWP_NOSIZE;
            }
        }
        WM_NCDESTROY => unsafe {
            windows_sys::Win32::UI::Shell::RemoveWindowSubclass(hwnd, Some(keep_hidden), id);
        },
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
}

pub(super) fn protect(hwnd: HWND) -> bool {
    if hwnd.is_null() {
        return false;
    }
    // Called by open_window on the creating GUI thread. No heap state or
    // process-wide hooks, so the lifetime is exactly that of this HWND.
    unsafe {
        let guarded = SetWindowSubclass(hwnd, Some(keep_hidden), ID, 0) != 0;
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            4,
            4,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW,
        );
        guarded
    }
}

// Simulate a GPUI monitor loss on a disposable Win32 test window. Never change
// the real display configuration, send broadcasts or touch another process.
#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    unsafe extern "system" fn restore_on_disconnect(
        hwnd: HWND,
        msg: u32,
        wp: usize,
        lp: isize,
        _: usize,
        _: usize,
    ) -> isize {
        if msg == WM_DISPLAYCHANGE {
            // Same restore as GPUI, without taking foreground during the test.
            unsafe {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            return 0;
        }
        unsafe { DefSubclassProc(hwnd, msg, wp, lp) }
    }

    #[test]
    fn monitor_loss_never_reveals_anchor_or_blocks_other_windows() {
        unsafe {
            let make = || {
                let hwnd = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    windows_sys::core::w!("STATIC"),
                    std::ptr::null(),
                    WS_POPUP,
                    -4000,
                    -4000,
                    4,
                    4,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    std::ptr::null(),
                );
                assert!(!hwnd.is_null());
                assert_ne!(
                    SetWindowSubclass(hwnd, Some(restore_on_disconnect), 1, 0),
                    0
                );
                hwnd
            };
            let control = make();
            let anchor = make();
            assert!(protect(anchor));
            for _ in 0..3 {
                SendMessageW(control, WM_DISPLAYCHANGE, 32, 0);
                SendMessageW(anchor, WM_DISPLAYCHANGE, 32, 0);
                assert_ne!(IsWindowVisible(control), 0);
                ShowWindow(control, SW_HIDE);
                assert_eq!(
                    IsWindowVisible(anchor),
                    0,
                    "anchor became visible on display loss"
                );
                assert_ne!(
                    SetWindowPos(
                        anchor,
                        null_mut(),
                        0,
                        0,
                        1440,
                        740,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_SHOWWINDOW | SWP_NOACTIVATE
                    ),
                    0
                );
                assert_eq!(IsWindowVisible(anchor), 0, "unexpected SWP_SHOWWINDOW");
                assert_ne!(IsWindow(anchor), 0);
            }
            assert_ne!(DestroyWindow(control), 0);
            assert_ne!(DestroyWindow(anchor), 0);
        }
    }

    #[test]
    #[ignore = "requires an interactive Windows GPUI session"]
    fn gpui_tray_helper_survives_display_change() {
        use crate::{Main, Settings, Ui, placement};
        use std::time::Duration;
        gpui_platform::application().run(|cx| {
            let task = super::super::open_anchor(cx);
            let ui = Ui::new(&["qa".into(), "--demo".into()]);
            cx.spawn(async move |cx| {
                let anchor = task.await.unwrap();
                let handle = anchor.update(cx, |_,w,_|placement::handle(w)).unwrap();
                let timer = cx.background_executor().clone();
                for page in [Main, Settings, Main] {
                    unsafe {
                        let hwnd = handle as HWND;
                        assert_ne!(IsWindow(hwnd), 0);
                        assert_eq!(IsWindowVisible(hwnd), 0);
                        SendMessageW(hwnd, WM_DISPLAYCHANGE, 32, 0);
                        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                        assert_eq!(IsWindowVisible(hwnd), 0);
                    }
                    cx.update(|cx| ui.open(page, cx));
                    timer.timer(Duration::from_millis(450)).await;
                    let window = cx
                        .update(|cx| {
                            cx.windows()
                                .into_iter()
                                .find_map(|h| h.downcast::<Ui>())
                                .unwrap()
                        });
                    window
                        .update(cx, |_, win, _| {
                            assert_ne!(unsafe { IsWindowVisible(placement::handle(win) as _) }, 0);
                            assert_eq!(unsafe { IsWindowVisible(handle as _) }, 0);
                            println!(
                                "anchor hidden; panel visible, size {:?}",
                                win.viewport_size()
                            );
                            win.remove_window();
                        })
                        .unwrap();
                    timer.timer(Duration::from_millis(200)).await;
                    assert_eq!(cx.update(|cx| cx.windows().len()), 1);
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    }
}
