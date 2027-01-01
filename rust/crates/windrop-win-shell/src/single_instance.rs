// SPDX-License-Identifier: GPL-2.0-only
//! Single-instance mutex (`Local\windrop-ui`), `windrop-ui-<SID>` NamedPipe forwarding,
//! and `AllowSetForegroundWindow(ASFW_ANY)` (`app/client/App.cs`).

use std::ffi::c_void;
use std::io;
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS,
    ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, TokenUser, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE,
    OPEN_EXISTING, PIPE_ACCESS_INBOUND,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, OpenProcessToken, ReleaseMutex,
};
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

pub const MUTEX_NAME: &str = "Local\\windrop-ui";
pub const GLOBAL_MUTEX_NAME: &str = "Global\\windrop-ui";
const ASFW_ANY: u32 = u32::MAX;

/// Holds the single-instance mutex (`Local\windrop-ui`, plus `Global\windrop-ui`
/// when acquired via [`acquire_or_forward`]) for the lifetime of the primary process.
pub struct SingleInstanceGuard {
    handle: HANDLE,
    global_handle: HANDLE,
    pub pipe_name: String,
}

unsafe impl Send for SingleInstanceGuard {}
unsafe impl Sync for SingleInstanceGuard {}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            if !self.global_handle.is_null() {
                ReleaseMutex(self.global_handle);
                CloseHandle(self.global_handle);
            }
            if !self.handle.is_null() {
                ReleaseMutex(self.handle);
                CloseHandle(self.handle);
            }
        }
    }
}

pub enum SingleInstanceOutcome {
    Primary(SingleInstanceGuard),
    ForwardedToExisting,
}

/// Returns the current Windows user's SID string (e.g. `S-1-5-21-...`).
pub fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token: HANDLE = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut needed = 0u32;
        GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed);
        if needed == 0 {
            CloseHandle(token);
            return None;
        }
        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return None;
        }
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut str_ptr: *mut u16 = null_mut();
        if ConvertSidToStringSidW(tu.User.Sid, &mut str_ptr) == 0 || str_ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *str_ptr.add(len) != 0 {
            len += 1;
        }
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(str_ptr, len));
        LocalFree(str_ptr as *mut c_void);
        Some(sid)
    }
}

pub fn default_pipe_name() -> String {
    let sid = current_user_sid().unwrap_or_else(|| "default".to_string());
    format!("windrop-ui-{sid}")
}

/// Acquires `Local\windrop-ui` and `Global\windrop-ui`, forwarding `args` over
/// `windrop-ui-<SID>` when another instance is already running in this session,
/// or returning `ErrorKind::AlreadyExists` when another Windows session owns the
/// machine-wide `Global\windrop-ui` mutex (#598).
pub fn acquire_or_forward(args: &[String]) -> io::Result<SingleInstanceOutcome> {
    acquire_or_forward_with_global(MUTEX_NAME, Some(GLOBAL_MUTEX_NAME), &default_pipe_name(), args)
}

pub fn acquire_or_forward_named(
    mutex_name: &str,
    pipe_name: &str,
    args: &[String],
) -> io::Result<SingleInstanceOutcome> {
    acquire_or_forward_with_global(mutex_name, None, pipe_name, args)
}

pub fn acquire_or_forward_with_global(
    mutex_name: &str,
    global_mutex_name: Option<&str>,
    pipe_name: &str,
    args: &[String],
) -> io::Result<SingleInstanceOutcome> {
    let wide: Vec<u16> = mutex_name.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let handle = CreateMutexW(null(), 1, wide.as_ptr());
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(handle);
            forward_args_to_pipe(pipe_name, args)?;
            return Ok(SingleInstanceOutcome::ForwardedToExisting);
        }
        let global_handle = if let Some(global_name) = global_mutex_name {
            let gwide: Vec<u16> = global_name.encode_utf16().chain(Some(0)).collect();
            let gh = CreateMutexW(null(), 1, gwide.as_ptr());
            if gh.is_null() {
                let err = GetLastError();
                ReleaseMutex(handle);
                CloseHandle(handle);
                if err == ERROR_ACCESS_DENIED {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "windrop is already running in another Windows session",
                    ));
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(gh);
                ReleaseMutex(handle);
                CloseHandle(handle);
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "windrop is already running in another Windows session",
                ));
            }
            gh
        } else {
            null_mut()
        };
        Ok(SingleInstanceOutcome::Primary(SingleInstanceGuard {
            handle,
            global_handle,
            pipe_name: pipe_name.to_string(),
        }))
    }
}

/// Grants foreground activation (`AllowSetForegroundWindow(ASFW_ANY)`) and sends
/// `\x1f`-delimited arguments to `\\.\pipe\<pipe_name>` (3 attempts, 4000 ms timeout).
pub fn forward_args_to_pipe(pipe_name: &str, args: &[String]) -> io::Result<()> {
    unsafe {
        AllowSetForegroundWindow(ASFW_ANY);
    }
    let full_pipe = format!("\\\\.\\pipe\\{pipe_name}");
    let pipe_w: Vec<u16> = full_pipe.encode_utf16().chain(Some(0)).collect();
    let mut payload = args.join("\u{001f}");
    payload.push('\n');
    let bytes = payload.as_bytes();

    let mut last_err = io::Error::new(io::ErrorKind::TimedOut, "pipe connect timed out");
    for attempt in 0..40 {
        if attempt > 0 {
            thread::sleep(Duration::from_millis(125));
        }
        unsafe {
            let _ = WaitNamedPipeW(pipe_w.as_ptr(), 125);
            let handle = CreateFileW(
                pipe_w.as_ptr(),
                FILE_GENERIC_WRITE,
                0,
                null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                null_mut(),
            );
            if handle == INVALID_HANDLE_VALUE {
                last_err = io::Error::last_os_error();
                continue;
            }
            let mut written = 0u32;
            let ok = WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                null_mut(),
            );
            let _ = FlushFileBuffers(handle);
            CloseHandle(handle);
            if ok != 0 && written as usize == bytes.len() {
                return Ok(());
            }
            last_err = io::Error::last_os_error();
        }
    }
    Err(last_err)
}

/// Only the current user; preserve the primary's default integrity boundary.
fn arg_pipe_sddl(sid: &str) -> String {
    format!("D:(A;;GRGW;;;{sid})")
}

/// Starts a background listener on `\\.\pipe\<pipe_name>` allowing connections from the
/// current user's SID at the primary's integrity level.
pub fn spawn_arg_pipe_listener<F>(
    pipe_name: String,
    stop: Arc<AtomicBool>,
    on_args: F,
) -> thread::JoinHandle<()>
where
    F: Fn(Vec<String>) + Send + 'static,
{
    thread::Builder::new()
        .name("windrop-arg-pipe".to_string())
        .spawn(move || {
            let full_pipe = format!("\\\\.\\pipe\\{pipe_name}");
            let pipe_w: Vec<u16> = full_pipe.encode_utf16().chain(Some(0)).collect();
            let sid = current_user_sid();
            let sddl = sid.as_deref().map(arg_pipe_sddl);
            while !stop.load(Ordering::Relaxed) {
                let mut sd_ptr: *mut c_void = null_mut();
                let mut sa = SECURITY_ATTRIBUTES {
                    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: null_mut(),
                    bInheritHandle: 0,
                };
                if let Some(ref sddl_str) = sddl {
                    let sddl_w: Vec<u16> = sddl_str.encode_utf16().chain(Some(0)).collect();
                    unsafe {
                        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                            sddl_w.as_ptr(),
                            SDDL_REVISION_1,
                            &mut sd_ptr,
                            null_mut(),
                        ) != 0
                        {
                            sa.lpSecurityDescriptor = sd_ptr;
                        }
                    }
                }
                let sa_ptr = if sa.lpSecurityDescriptor.is_null() {
                    null()
                } else {
                    &sa as *const SECURITY_ATTRIBUTES
                };

                let pipe = unsafe {
                    CreateNamedPipeW(
                        pipe_w.as_ptr(),
                        PIPE_ACCESS_INBOUND,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                        1,
                        0,
                        4096,
                        0,
                        sa_ptr,
                    )
                };
                if !sd_ptr.is_null() {
                    unsafe {
                        LocalFree(sd_ptr);
                    }
                }
                if pipe == INVALID_HANDLE_VALUE {
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }

                let connected = unsafe {
                    ConnectNamedPipe(pipe, null_mut()) != 0
                        || GetLastError() == ERROR_PIPE_CONNECTED
                };
                if connected && !stop.load(Ordering::Relaxed) {
                    let mut all = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let mut read = 0u32;
                        let ok = unsafe {
                            ReadFile(
                                pipe,
                                buf.as_mut_ptr(),
                                buf.len() as u32,
                                &mut read,
                                null_mut(),
                            )
                        };
                        if ok == 0 || read == 0 {
                            break;
                        }
                        all.extend_from_slice(&buf[..read as usize]);
                        if all.contains(&b'\n') || all.len() > 1024 * 1024 {
                            break;
                        }
                    }
                    let line = String::from_utf8_lossy(&all);
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    let args: Vec<String> = if trimmed.is_empty() {
                        Vec::new()
                    } else {
                        trimmed.split('\u{001f}').map(str::to_string).collect()
                    };
                    if !stop.load(Ordering::Relaxed) {
                        on_args(args);
                    }
                }

                unsafe {
                    DisconnectNamedPipe(pipe);
                    CloseHandle(pipe);
                }
            }
        })
        .expect("spawn arg pipe thread")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_mutex_blocks_second_session_until_released() {
        let pid = std::process::id();
        let local_a = format!("Local\\windrop-test-a-{pid}");
        let local_b = format!("Local\\windrop-test-b-{pid}");
        let global = format!("Global\\windrop-test-global-{pid}");
        let pipe = format!("windrop-test-pipe-{pid}");

        let guard = match acquire_or_forward_with_global(&local_a, Some(&global), &pipe, &[])
            .expect("first session should acquire local + global mutexes")
        {
            SingleInstanceOutcome::Primary(g) => g,
            SingleInstanceOutcome::ForwardedToExisting => panic!("unexpected forward"),
        };

        let second = acquire_or_forward_with_global(&local_b, Some(&global), &pipe, &[]);
        assert!(
            matches!(second, Err(ref e) if e.kind() == io::ErrorKind::AlreadyExists),
            "second session should be rejected while first holds global mutex"
        );

        drop(guard);

        let after_drop = acquire_or_forward_with_global(&local_b, Some(&global), &pipe, &[])
            .expect("second session should acquire after first exits");
        assert!(matches!(after_drop, SingleInstanceOutcome::Primary(_)));
    }

    #[test]
    fn arg_pipe_sddl_preserves_primary_integrity() {
        let sddl = arg_pipe_sddl("S-1-5-21-1-2-3-1001");
        assert_eq!(sddl, "D:(A;;GRGW;;;S-1-5-21-1-2-3-1001)");

        // Explicitly verify Windows parses the SDDL (spawn_arg_pipe_listener falls back to null on failure).
        let live_sid = current_user_sid().expect("current_user_sid should succeed on Windows");
        let live_sddl = arg_pipe_sddl(&live_sid);
        let live_sddl_w: Vec<u16> = live_sddl.encode_utf16().chain(Some(0)).collect();
        let mut sd_ptr: *mut c_void = null_mut();
        let parsed = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                live_sddl_w.as_ptr(),
                SDDL_REVISION_1,
                &mut sd_ptr,
                null_mut(),
            )
        };
        assert!(parsed != 0 && !sd_ptr.is_null(), "Windows must parse SDDL: {live_sddl}");
        unsafe {
            LocalFree(sd_ptr);
        }

        // Verify pipe creation + client write at the caller's IL with bounded startup/shutdown loops.
        let pid = std::process::id();
        let pipe = format!("windrop-test-sddl-{pid}");
        let stop = Arc::new(AtomicBool::new(false));
        let received = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let rx_clone = received.clone();
        let listener = spawn_arg_pipe_listener(pipe.clone(), stop.clone(), move |args| {
            *rx_clone.lock().unwrap() = args;
        });

        let expected = vec!["--send".to_string(), "C:\\Temp\\photo.jpg".to_string()];
        let full_pipe = format!("\\\\.\\pipe\\{pipe}");
        let pipe_w: Vec<u16> = full_pipe.encode_utf16().chain(Some(0)).collect();

        // Wait up to 5 s for the background thread to create its pipe instance before forwarding.
        let mut sent = false;
        for _ in 0..100 {
            let ready = unsafe { WaitNamedPipeW(pipe_w.as_ptr(), 50) != 0 };
            if ready && forward_args_to_pipe(&pipe, &expected).is_ok() {
                sent = true;
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(sent, "forwarding args over SDDL-protected pipe should succeed");

        for _ in 0..100 {
            if !received.lock().unwrap().is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(*received.lock().unwrap(), expected);

        stop.store(true, Ordering::Release);
        // Bounded lightweight wake loop so ConnectNamedPipe cannot hang if the listener re-entered.
        for _ in 0..200 {
            if listener.is_finished() {
                break;
            }
            unsafe {
                let h = CreateFileW(
                    pipe_w.as_ptr(),
                    FILE_GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                );
                if h != INVALID_HANDLE_VALUE {
                    CloseHandle(h);
                }
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(listener.is_finished(), "arg pipe listener thread did not exit cleanly");
        listener.join().unwrap();
    }
}
