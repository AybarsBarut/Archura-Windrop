// SPDX-License-Identifier: GPL-2.0-only
//! Named-pipe peer authentication helpers shared by all service IPC clients.
//!
//! Ensures `\\.\pipe\windrop` is owned by `LocalSystem` or `BUILTIN\Administrators`
//! so an unprivileged local user cannot squat the pipe while `WinDropService` is
//! stopped and capture Wi-Fi credentials or spoof service state.

#[cfg(windows)]
use std::os::windows::io::RawHandle;

#[cfg(windows)]
pub fn is_trusted_pipe_server_handle(raw_handle: RawHandle) -> bool {
    use std::ptr;
    use windows_sys::Win32::Foundation::{LocalFree, ERROR_SUCCESS, HANDLE};
    use windows_sys::Win32::Security::Authorization::{GetSecurityInfo, SE_KERNEL_OBJECT};
    use windows_sys::Win32::Security::{
        IsWellKnownSid, WinBuiltinAdministratorsSid, WinLocalSystemSid,
        OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    };

    unsafe {
        let mut owner_sid: PSID = ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let rc = GetSecurityInfo(
            raw_handle as HANDLE,
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner_sid,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut sd,
        );
        if rc != ERROR_SUCCESS || owner_sid.is_null() {
            if !sd.is_null() {
                LocalFree(sd);
            }
            return false;
        }
        let trusted = IsWellKnownSid(owner_sid, WinLocalSystemSid) != 0
            || IsWellKnownSid(owner_sid, WinBuiltinAdministratorsSid) != 0;
        if !sd.is_null() {
            LocalFree(sd);
        }
        trusted
    }
}

#[cfg(not(windows))]
pub fn is_trusted_pipe_server_handle(_raw_handle: usize) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn null_handle_is_not_trusted() {
        assert!(!is_trusted_pipe_server_handle(std::ptr::null_mut()));
    }
}
