// SPDX-License-Identifier: GPL-2.0-only
//! Headless Win32 UAC elevation helpers (`ShellExecuteExW` with `"runas"`).

use windrop_core::plugin_installer::PluginInstaller;
use windrop_core::sandbox::quote_windows_arg;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;
use uuid::Uuid;

/// Returns `true` when the current process token is elevated.
#[cfg(windows)]
pub fn is_elevated() -> bool {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            &mut elevation as *mut _ as *mut c_void,
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
pub fn is_elevated() -> bool {
    false
}

/// Launches `exe` elevated via Win32 `ShellExecuteExW("runas", ...)`.
/// When `wait == true`, blocks until the elevated process exits and returns its exit code.
#[cfg(windows)]
pub fn run_elevated(exe: &Path, args: &[String], wait: bool, hide_window: bool) -> io::Result<Option<i32>> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, HANDLE, HINSTANCE, HWND};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};

    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const SEE_MASK_NOASYNC: u32 = 0x0000_0100;
    const SW_HIDE: i32 = 0;
    const SW_SHOWNORMAL: i32 = 1;

    #[repr(C)]
    struct ShellExecuteInfoW {
        cb_size: u32,
        f_mask: u32,
        hwnd: HWND,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: HINSTANCE,
        lp_id_list: *mut c_void,
        lp_class: *const u16,
        hkey_class: *mut c_void,
        dw_hot_key: u32,
        h_monitor: HANDLE,
        h_process: HANDLE,
    }

    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(p_exec_info: *mut ShellExecuteInfoW) -> i32;
    }

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    let verb = to_wide_null(OsStr::new("runas"));
    let file = to_wide_null(exe.as_os_str());
    let joined = args
        .iter()
        .map(|a| quote_windows_arg(a))
        .collect::<Vec<_>>()
        .join(" ");
    let params = to_wide_null(OsStr::new(&joined));
    let dir = exe.parent().map(|p| to_wide_null(p.as_os_str()));

    let mut sei = ShellExecuteInfoW {
        cb_size: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        f_mask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: std::ptr::null_mut(),
        lp_verb: verb.as_ptr(),
        lp_file: file.as_ptr(),
        lp_parameters: if joined.is_empty() {
            std::ptr::null()
        } else {
            params.as_ptr()
        },
        lp_directory: dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
        n_show: if hide_window { SW_HIDE } else { SW_SHOWNORMAL },
        h_inst_app: std::ptr::null_mut(),
        lp_id_list: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: std::ptr::null_mut(),
        dw_hot_key: 0,
        h_monitor: std::ptr::null_mut(),
        h_process: std::ptr::null_mut(),
    };

    let ok = unsafe { ShellExecuteExW(&mut sei) };
    if ok == 0 {
        let err = unsafe { GetLastError() };
        return Err(io::Error::from_raw_os_error(err as i32));
    }

    let proc_handle = sei.h_process;
    if proc_handle.is_null() {
        return Ok(None);
    }

    let exit_code = if wait {
        unsafe {
            WaitForSingleObject(proc_handle, INFINITE);
            let mut code = 1u32;
            if GetExitCodeProcess(proc_handle, &mut code) == 0 {
                CloseHandle(proc_handle);
                return Err(io::Error::last_os_error());
            }
            CloseHandle(proc_handle);
            Some(code as i32)
        }
    } else {
        unsafe {
            CloseHandle(proc_handle);
        }
        None
    };
    Ok(exit_code)
}

#[cfg(not(windows))]
pub fn run_elevated(_exe: &Path, _args: &[String], _wait: bool, _hide_window: bool) -> io::Result<Option<i32>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "UAC elevation is only supported on Windows",
    ))
}

/// Runs `exe --plugin-op <op_args...> --result <temp>` elevated via UAC,
/// matching `SettingsWindow.Store.cs::Elevated`.
///
/// Returns:
/// - `Ok((true, None))` on exit code `0`
/// - `Ok((true, Some(msg)))` on `PluginInstaller::PARTLY_DONE` (`2`)
/// - `Ok((false, Some("cancelled")))` if UAC was cancelled (`ERROR_CANCELLED = 1223`)
/// - `Err(reason)` on failure
pub fn run_plugin_op_elevated(exe: &Path, op_args: &[String]) -> Result<(bool, Option<String>), String> {
    let result_file = std::env::temp_dir().join(format!("windrop-plugin-{}.txt", Uuid::new_v4().simple()));
    let mut full_args = Vec::with_capacity(op_args.len() + 3);
    full_args.push("--plugin-op".to_string());
    full_args.extend(op_args.iter().cloned());
    full_args.push("--result".to_string());
    full_args.push(result_file.to_string_lossy().into_owned());

    let res = run_elevated(exe, &full_args, true, true);
    let text = fs::read_to_string(&result_file).unwrap_or_default();
    let _ = fs::remove_file(&result_file);

    match res {
        Ok(Some(0)) => Ok((true, None)),
        Ok(Some(code)) if code == PluginInstaller::PARTLY_DONE => Ok((true, Some(text))),
        Ok(Some(code)) => Err(if text.is_empty() {
            format!("exit {code}")
        } else {
            text
        }),
        Ok(None) => Err("elevated process handle unavailable".into()),
        Err(e) if e.raw_os_error() == Some(1223) => Ok((false, Some("cancelled".into()))),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_elevated_does_not_panic() {
        let _ = is_elevated();
    }
}
