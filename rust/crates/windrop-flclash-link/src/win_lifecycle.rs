// SPDX-License-Identifier: GPL-2.0-only
//! Windows lifecycle primitives for `windrop-flclash-link`:
//! - Per-user SID single-instance mutex (`Local\Windrop.FlClashLink.<SID>`)
//! - Graceful stop event (`Local\Windrop.FlClashLink.<SID>.stop`)
//! - HKCU Run registry key (`windrop-clash-egress`) for `--enable` / `--disable`

use std::io;
use std::time::{Duration, Instant};

#[cfg(windows)]
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE_NAME: &str = "windrop-clash-egress";

/// Returns the per-user mutex base name matching C# `Program.cs`:
/// `Local\Windrop.FlClashLink.<USER_SID>`.
pub fn instance_name() -> String {
    windrop_contracts::service_protocol::clash_watcher_mutex(&current_user_sid())
}

#[cfg(windows)]
fn current_user_sid() -> String {
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, HANDLE};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
    }

    let mut needed: u32 = 0;
    unsafe {
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut needed);
    }
    let mut sid_str = None;
    if needed > 0 {
        let mut buf = vec![0u8; needed as usize];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr() as *mut _,
                needed,
                &mut needed,
            )
        } != 0
        {
            let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
            let mut wide_ptr: *mut u16 = std::ptr::null_mut();
            if unsafe { ConvertSidToStringSidW(user.User.Sid, &mut wide_ptr) } != 0
                && !wide_ptr.is_null()
            {
                let mut len = 0usize;
                unsafe {
                    while *wide_ptr.add(len) != 0 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(wide_ptr, len);
                    sid_str = Some(String::from_utf16_lossy(slice));
                    LocalFree(wide_ptr as _);
                }
            }
        }
    }
    unsafe {
        CloseHandle(token);
    }
    sid_str.unwrap_or_else(|| std::env::var("USERNAME").unwrap_or_else(|_| "user".into()))
}

#[cfg(not(windows))]
fn current_user_sid() -> String {
    std::env::var("USER").unwrap_or_else(|_| "user".into())
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Writes `"<exe_path>"` to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\windrop-clash-egress`.
#[cfg(windows)]
pub fn enable_autorun(exe_path: &std::path::Path) -> io::Result<()> {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey = to_wide(RUN_SUBKEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let val_name = to_wide(RUN_VALUE_NAME);
    let quoted = format!("\"{}\"", exe_path.display());
    let val_wide = to_wide(&quoted);
    let bytes = unsafe {
        std::slice::from_raw_parts(val_wide.as_ptr() as *const u8, val_wide.len() * 2)
    };
    let set_status = unsafe {
        RegSetValueExW(
            hkey,
            val_name.as_ptr(),
            0,
            REG_SZ,
            bytes.as_ptr(),
            bytes.len() as u32,
        )
    };
    unsafe {
        RegCloseKey(hkey);
    }
    if set_status != 0 {
        return Err(io::Error::from_raw_os_error(set_status as i32));
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn enable_autorun(_exe_path: &std::path::Path) -> io::Result<()> {
    Ok(())
}

/// Deletes `windrop-clash-egress` from `HKCU\...\Run`.
/// Returns `Ok(true)` if the value existed and was removed, `Ok(false)` if it was already absent.
#[cfg(windows)]
pub fn disable_autorun() -> io::Result<bool> {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_QUERY_VALUE, KEY_SET_VALUE,
    };

    let subkey = to_wide(RUN_SUBKEY);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let val_name = to_wide(RUN_VALUE_NAME);
    let mut reg_type: u32 = 0;
    let mut size: u32 = 0;
    let exists = unsafe {
        RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if exists == ERROR_FILE_NOT_FOUND {
        unsafe {
            RegCloseKey(hkey);
        }
        return Ok(false);
    }
    let del_status = unsafe { RegDeleteValueW(hkey, val_name.as_ptr()) };
    unsafe {
        RegCloseKey(hkey);
    }
    if del_status != 0 && del_status != ERROR_FILE_NOT_FOUND {
        return Err(io::Error::from_raw_os_error(del_status as i32));
    }
    Ok(true)
}

#[cfg(not(windows))]
pub fn disable_autorun() -> io::Result<bool> {
    Ok(false)
}

/// Signals an existing instance's `<name>.stop` event and waits up to `timeout`
/// for its mutex `<name>` to disappear. Returns `true` if no instance remains.
#[cfg(windows)]
pub fn signal_stop_and_wait(name: &str, timeout: Duration) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
    use windows_sys::Win32::System::Threading::{
        OpenEventW, OpenMutexW, SetEvent, EVENT_MODIFY_STATE,
    };

    let stop_wide = to_wide(&format!("{name}.stop"));
    let ev = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, stop_wide.as_ptr()) };
    if ev.is_null() {
        return true;
    }
    unsafe {
        SetEvent(ev);
        CloseHandle(ev);
    }

    let mutex_wide = to_wide(name);
    let start = Instant::now();
    while start.elapsed() < timeout {
        let m = unsafe { OpenMutexW(SYNCHRONIZE, 0, mutex_wide.as_ptr()) };
        if m.is_null() {
            return true;
        }
        unsafe {
            CloseHandle(m);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

#[cfg(not(windows))]
pub fn signal_stop_and_wait(_name: &str, _timeout: Duration) -> bool {
    true
}

/// Holds the single-instance mutex and `.stop` event for the lifetime of the watcher process.
#[cfg(windows)]
pub struct SingleInstance {
    mutex: isize,
    stop_event: isize,
}

#[cfg(windows)]
impl SingleInstance {
    /// Acquires the single-instance mutex and creates the `.stop` manual-reset event.
    /// Returns `Ok(None)` when another instance is already running.
    pub fn acquire(name: &str) -> io::Result<Option<(Self, tokio::sync::watch::Receiver<bool>)>> {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, WAIT_OBJECT_0,
        };
        use windows_sys::Win32::System::Threading::{
            CreateEventW, CreateMutexW, WaitForSingleObject, INFINITE,
        };

        let mutex_wide = to_wide(name);
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_wide.as_ptr()) };
        if mutex.is_null() {
            return Err(io::Error::last_os_error());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(mutex);
            }
            return Ok(None);
        }

        let stop_wide = to_wide(&format!("{name}.stop"));
        let stop_event = unsafe { CreateEventW(std::ptr::null(), 1, 0, stop_wide.as_ptr()) };
        if stop_event.is_null() {
            let err = io::Error::last_os_error();
            unsafe {
                CloseHandle(mutex);
            }
            return Err(err);
        }

        let (tx, rx) = tokio::sync::watch::channel(false);
        let raw_ev = stop_event as isize;
        std::thread::spawn(move || {
            let res = unsafe { WaitForSingleObject(raw_ev as _, INFINITE) };
            if res == WAIT_OBJECT_0 {
                let _ = tx.send(true);
            }
        });

        Ok(Some((
            Self {
                mutex: mutex as isize,
                stop_event: stop_event as isize,
            },
            rx,
        )))
    }
}

#[cfg(windows)]
impl Drop for SingleInstance {
    fn drop(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::SetEvent;
        unsafe {
            // Wake the background WaitForSingleObject thread before closing handles.
            SetEvent(self.stop_event as _);
            CloseHandle(self.stop_event as _);
            CloseHandle(self.mutex as _);
        }
    }
}

#[cfg(not(windows))]
pub struct SingleInstance;

#[cfg(not(windows))]
impl SingleInstance {
    pub fn acquire(_name: &str) -> io::Result<Option<(Self, tokio::sync::watch::Receiver<bool>)>> {
        let (_tx, rx) = tokio::sync::watch::channel(false);
        Ok(Some((Self, rx)))
    }
}
