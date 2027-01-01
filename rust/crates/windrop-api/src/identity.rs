// SPDX-License-Identifier: GPL-2.0-only
use std::{io, os::windows::io::RawHandle, path::PathBuf};

pub fn endpoint() -> io::Result<String> {
    let (lo, hi) = login(std::process::id())?;
    Ok(format!(r"\\.\pipe\windrop-app-v1-{hi:x}-{lo:x}"))
}

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            if !self.0.is_null() {
                CloseHandle(self.0);
            }
        }
    }
}

/// Authentication comes from Windows, never from the request body. A desktop
/// client must be a normal process in the same logon as the host, not a low
/// integrity sandbox. Block elevation rather than sharing privileged file access.
pub fn peer(pipe: RawHandle, client: bool) -> io::Result<PathBuf> {
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    unsafe {
        let mut pid = 0;
        let ok = if client {
            GetNamedPipeClientProcessId(pipe, &mut pid)
        } else {
            GetNamedPipeServerProcessId(pipe, &mut pid)
        };
        if ok == 0 {
            return Err(denied());
        }
        let p = Handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid));
        if p.0.is_null() || login(pid)? != login(std::process::id())? {
            return Err(denied());
        }
        let mut raw = std::ptr::null_mut();
        if OpenProcessToken(p.0, TOKEN_QUERY, &mut raw) == 0 {
            return Err(denied());
        }
        let token = Handle(raw);
        let mut len = 0;
        for class in [TokenIsAppContainer, TokenElevation] {
            let mut flag = 0u32;
            if GetTokenInformation(token.0, class, (&mut flag as *mut u32).cast(), 4, &mut len) == 0
                || flag != 0
            {
                return Err(denied());
            }
        }
        let mut storage = [0usize; 64];
        if GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            storage.as_mut_ptr().cast(),
            std::mem::size_of_val(&storage) as u32,
            &mut len,
        ) == 0
        {
            return Err(denied());
        }
        let sid = (*storage.as_ptr().cast::<TOKEN_MANDATORY_LABEL>())
            .Label
            .Sid;
        if IsValidSid(sid) == 0 {
            return Err(denied());
        }
        let count = *GetSidSubAuthorityCount(sid);
        if count == 0 || *GetSidSubAuthority(sid, (count - 1) as u32) < 0x2000 {
            return Err(denied());
        }
        let mut name = vec![0u16; 32768];
        let mut n = name.len() as u32;
        if QueryFullProcessImageNameW(p.0, 0, name.as_mut_ptr(), &mut n) == 0 {
            return Err(denied());
        }
        let path = PathBuf::from(String::from_utf16(&name[..n as usize]).map_err(|_| denied())?);
        if !path.is_absolute() {
            return Err(denied());
        }
        Ok(path)
    }
}
use windows_sys::Win32::{
    Foundation::*,
    Security::*,
    System::{Pipes::*, Threading::*},
};
pub fn login(pid: u32) -> io::Result<(u32, i32)> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut token = std::ptr::null_mut();
        let ok = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        CloseHandle(process);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut info: TOKEN_STATISTICS = std::mem::zeroed();
        let mut len = 0;
        let ok = GetTokenInformation(
            token,
            TokenStatistics,
            (&mut info as *mut TOKEN_STATISTICS).cast(),
            std::mem::size_of_val(&info) as u32,
            &mut len,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((
            info.AuthenticationId.LowPart,
            info.AuthenticationId.HighPart,
        ))
    }
}
