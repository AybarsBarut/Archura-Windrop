// SPDX-License-Identifier: GPL-2.0-only
//! Shared transport identity and plain-text diagnostics.
pub mod radio;
pub mod report;
use windrop_api::identity::login;
pub use windrop_api::{controls, LIMIT};
use std::{io, path::PathBuf};
use windows_sys::Win32::{
    Foundation::*,
    System::{Pipes::*, Threading::*},
};

pub fn plugin() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("windrop-mcp.exe"))
}
pub fn endpoint() -> io::Result<String> {
    let (lo, hi) = login(std::process::id())?;
    Ok(format!(r"\\.\pipe\windrop-mcp-v1-{hi:x}-{lo:x}"))
}
pub fn check_peer(pipe: std::os::windows::io::RawHandle, client: bool) -> io::Result<()> {
    let mut pid = 0;
    let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
    unsafe {
        let ok = if client {
            GetNamedPipeClientProcessId(pipe, &mut pid)
        } else {
            GetNamedPipeServerProcessId(pipe, &mut pid)
        };
        if ok == 0 || login(pid)? != login(std::process::id())? {
            return Err(denied());
        }
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if p.is_null() {
            return Err(denied());
        }
        let mut name = vec![0u16; 32768];
        let mut len = name.len() as u32;
        let ok = QueryFullProcessImageNameW(p, 0, name.as_mut_ptr(), &mut len);
        CloseHandle(p);
        if ok == 0 {
            return Err(denied());
        }
        let actual = String::from_utf16(&name[..len as usize]).map_err(|_| denied())?;
        let expected = std::env::current_exe()?;
        let names: &[&str] = if client {
            &["windrop-mcp.exe"]
        } else {
            &["windrop.exe", "windrop-gpui.exe"]
        };
        if !names.iter().any(|n| {
            expected
                .with_file_name(n)
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case(&actual))
        }) {
            return Err(denied());
        }
        Ok(())
    }
}
