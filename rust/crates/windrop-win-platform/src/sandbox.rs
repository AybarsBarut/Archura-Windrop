// SPDX-License-Identifier: GPL-2.0-only
//! Windows AppContainer sandbox, JobObject, NTFS ACL, `SentFileAccess`, and
//! `CheckNetIsolation` loopback helpers matching `app/Windrop.Core/Modules/ModuleSandbox.cs`.

use windrop_core::sandbox::{container_name, derive_container_sid, quote_windows_arg};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{c_void, OsStr};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tokio::sync::mpsc;

const MAX_PENDING_BYTES: usize = 32 << 20;

/// Enables or disables `127.0.0.1` loopback exemption for a module's AppContainer.
pub fn set_loopback_exempt(module_id: &str, on: bool) -> Result<bool, String> {
    windrop_core::sandbox::set_loopback_exempt(module_id, on)
}

/// Deletes a module's AppContainer profile (its temp folder and registry entry).
#[cfg(windows)]
pub fn delete_appcontainer_profile(module_id: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "userenv")]
    extern "system" {
        fn DeleteAppContainerProfile(psz_app_container_name: *const u16) -> i32;
    }

    let name = container_name(module_id);
    let wide: Vec<u16> = OsStr::new(&name).encode_wide().chain(Some(0)).collect();
    let hr = unsafe { DeleteAppContainerProfile(wide.as_ptr()) };
    // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND) = 0x80070002, ERROR_NOT_FOUND = 0x80070490
    if hr == 0 || hr as u32 == 0x8007_0002 || hr as u32 == 0x8007_0490 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(hr))
    }
}

#[cfg(not(windows))]
pub fn delete_appcontainer_profile(_module_id: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "AppContainer is only supported on Windows",
    ))
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use windows_sys::Win32::Foundation::{
        CloseHandle, LocalFree, ERROR_SUCCESS, FALSE, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, TRUE,
        WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW, SetEntriesInAclW,
        SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, GRANT_ACCESS, REVOKE_ACCESS, SE_FILE_OBJECT,
        TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::{
        FreeSid, ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
        OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES,
        SID_AND_ATTRIBUTES,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_GENERIC_WRITE, SYNCHRONIZE,
    };
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Pipes::CreatePipe;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, ResumeThread, TerminateProcess, UpdateProcThreadAttribute,
        WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
        EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOEXW,
    };

    const HANDLE_FLAG_INHERIT: u32 = 1;
    const SE_GROUP_ENABLED: u32 = 4;
    const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
    const PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES: usize = 0x0002_0009;
    const HRESULT_ALREADY_EXISTS: u32 = 0x8007_00B7;

    #[link(name = "userenv")]
    extern "system" {
        fn CreateAppContainerProfile(
            psz_app_container_name: *const u16,
            psz_display_name: *const u16,
            psz_description: *const u16,
            p_capabilities: *const SID_AND_ATTRIBUTES,
            dw_capability_count: u32,
            ppsid_app_container_sid: *mut PSID,
        ) -> i32;
        fn DeriveAppContainerSidFromAppContainerName(
            psz_app_container_name: *const u16,
            ppsid_app_container_sid: *mut PSID,
        ) -> i32;
        fn GetAppContainerFolderPath(
            psz_app_container_sid: *const u16,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn SetHandleInformation(h_object: HANDLE, dw_mask: u32, dw_flags: u32) -> i32;
    }

    fn to_wide_null(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        std::ffi::OsString::from_wide(std::slice::from_raw_parts(ptr, len))
            .to_string_lossy()
            .into_owned()
    }

    struct OwnedHandle(HANDLE);
    unsafe impl Send for OwnedHandle {}
    unsafe impl Sync for OwnedHandle {}

    impl OwnedHandle {
        fn is_valid(&self) -> bool {
            !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if self.is_valid() {
                unsafe {
                    CloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    struct AppContainerSid(PSID);
    impl Drop for AppContainerSid {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    FreeSid(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    struct LocalSid(PSID);
    impl Drop for LocalSid {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    LocalFree(self.0 as HLOCAL);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    fn create_or_derive_sid(module_id: &str) -> io::Result<AppContainerSid> {
        let name = container_name(module_id);
        let display = format!("windrop module {module_id}");
        let desc = format!("A windrop module ({module_id})");
        let w_name = to_wide_null(OsStr::new(&name));
        let w_display = to_wide_null(OsStr::new(&display));
        let w_desc = to_wide_null(OsStr::new(&desc));
        let mut sid: PSID = std::ptr::null_mut();
        let mut hr = unsafe {
            CreateAppContainerProfile(
                w_name.as_ptr(),
                w_display.as_ptr(),
                w_desc.as_ptr(),
                std::ptr::null(),
                0,
                &mut sid,
            )
        };
        if hr as u32 == HRESULT_ALREADY_EXISTS {
            hr = unsafe { DeriveAppContainerSidFromAppContainerName(w_name.as_ptr(), &mut sid) };
        }
        if hr != 0 || sid.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                format!("AppContainer SID failed: 0x{:08x}", hr as u32),
            ));
        }
        Ok(AppContainerSid(sid))
    }

    fn sid_to_string(sid: PSID) -> io::Result<String> {
        let mut ptr: *mut u16 = std::ptr::null_mut();
        let ok = unsafe { ConvertSidToStringSidW(sid, &mut ptr) };
        if ok == 0 || ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let text = unsafe { wide_ptr_to_string(ptr) };
        unsafe {
            LocalFree(ptr as HLOCAL);
        }
        Ok(text)
    }

    fn string_to_sid(text: &str) -> io::Result<LocalSid> {
        let wide = to_wide_null(OsStr::new(text));
        let mut sid: PSID = std::ptr::null_mut();
        let ok = unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut sid) };
        if ok == 0 || sid.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(LocalSid(sid))
    }

    fn update_path_acl(
        path: &Path,
        sid: PSID,
        access: u32,
        inheritance: u32,
        grant: bool,
    ) -> io::Result<()> {
        let wide_path = to_wide_null(path.as_os_str());
        let mut old_dacl: *mut ACL = std::ptr::null_mut();
        let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
        let rc = unsafe {
            GetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut old_dacl,
                std::ptr::null_mut(),
                &mut sd,
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc as i32));
        }

        let ea = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: if grant { GRANT_ACCESS } else { REVOKE_ACCESS },
            grfInheritance: inheritance,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: sid as *mut u16,
            },
        };

        let mut new_dacl: *mut ACL = std::ptr::null_mut();
        let rc2 = unsafe { SetEntriesInAclW(1, &ea, old_dacl, &mut new_dacl) };
        if rc2 != ERROR_SUCCESS {
            unsafe {
                if !sd.is_null() {
                    LocalFree(sd as HLOCAL);
                }
            }
            return Err(io::Error::from_raw_os_error(rc2 as i32));
        }

        let rc3 = unsafe {
            SetNamedSecurityInfoW(
                wide_path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                new_dacl,
                std::ptr::null_mut(),
            )
        };
        unsafe {
            if !new_dacl.is_null() {
                LocalFree(new_dacl as HLOCAL);
            }
            if !sd.is_null() {
                LocalFree(sd as HLOCAL);
            }
        }
        if rc3 != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(rc3 as i32));
        }
        Ok(())
    }

    pub fn grant_folder_acl(folder: &Path, module_id: &str) -> io::Result<()> {
        let sid_str = derive_container_sid(module_id)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let sid = string_to_sid(&sid_str)?;
        std::fs::create_dir_all(folder)?;
        let modify = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE | SYNCHRONIZE;
        update_path_acl(
            folder,
            sid.0,
            modify,
            CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
            true,
        )
    }

    pub fn revoke_folder_acl(folder: &Path, module_id: &str) -> io::Result<()> {
        if !folder.exists() {
            return Ok(());
        }
        let sid_str = derive_container_sid(module_id)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let sid = string_to_sid(&sid_str)?;
        update_path_acl(folder, sid.0, 0, NO_INHERITANCE, false)
    }

    pub fn change_file_read_acl(file: &Path, sid_str: &str, add: bool) -> io::Result<()> {
        if !file.exists() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "sent file missing"));
        }
        let sid = string_to_sid(sid_str)?;
        update_path_acl(
            file,
            sid.0,
            FILE_GENERIC_READ | SYNCHRONIZE,
            NO_INHERITANCE,
            add,
        )
    }

    fn create_pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
        let mut read_h: HANDLE = std::ptr::null_mut();
        let mut write_h: HANDLE = std::ptr::null_mut();
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: std::ptr::null_mut(),
            bInheritHandle: TRUE,
        };
        if unsafe { CreatePipe(&mut read_h, &mut write_h, &sa, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((OwnedHandle(read_h), OwnedHandle(write_h)))
    }

    /// Running AppContainer child process with JobObject (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)
    /// and bounded non-blocking stdio pipes.
    pub struct SandboxChild {
        pid: u32,
        process: OwnedHandle,
        job: OwnedHandle,
        input_tx: Mutex<Option<std_mpsc::SyncSender<String>>>,
        pending_bytes: Arc<AtomicUsize>,
        disposed: AtomicBool,
        stdout_rx: Option<mpsc::Receiver<String>>,
        stderr_rx: Option<mpsc::Receiver<String>>,
        writer_thread: Option<JoinHandle<()>>,
    }

    impl SandboxChild {
        pub fn pid(&self) -> u32 {
            self.pid
        }

        pub fn pending_bytes(&self) -> usize {
            self.pending_bytes.load(Ordering::Acquire)
        }

        pub fn take_stdout(&mut self) -> Option<mpsc::Receiver<String>> {
            self.stdout_rx.take()
        }

        pub fn take_stderr(&mut self) -> Option<mpsc::Receiver<String>> {
            self.stderr_rx.take()
        }

        pub fn write_line(&self, line: &str) -> io::Result<()> {
            if self.disposed.load(Ordering::Acquire) {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the module has stopped",
                ));
            }
            let len = line.len();
            let prev = self.pending_bytes.fetch_add(len, Ordering::AcqRel);
            if prev.saturating_add(len) > MAX_PENDING_BYTES {
                self.pending_bytes.fetch_sub(len, Ordering::AcqRel);
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "the module does not read its input",
                ));
            }
            let guard = self.input_tx.lock().unwrap();
            let Some(tx) = guard.as_ref() else {
                self.pending_bytes.fetch_sub(len, Ordering::AcqRel);
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the module has stopped",
                ));
            };
            if tx.send(line.to_owned()).is_err() {
                self.pending_bytes.fetch_sub(len, Ordering::AcqRel);
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the module has stopped",
                ));
            }
            Ok(())
        }

        pub fn has_exited(&self) -> bool {
            unsafe { WaitForSingleObject(self.process.0, 0) == WAIT_OBJECT_0 }
        }

        pub fn wait_for_exit(&self, timeout: Duration) -> bool {
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            unsafe { WaitForSingleObject(self.process.0, ms) == WAIT_OBJECT_0 }
        }

        pub fn exit_code(&self) -> Option<u32> {
            if !self.has_exited() {
                return None;
            }
            let mut code = 0u32;
            if unsafe { GetExitCodeProcess(self.process.0, &mut code) } != 0 {
                Some(code)
            } else {
                None
            }
        }

        pub fn kill(&self) {
            unsafe {
                let _ = TerminateJobObject(windows::Win32::Foundation::HANDLE(self.job.0), 1);
                let _ = TerminateProcess(self.process.0, 1);
            }
        }
    }

    impl Drop for SandboxChild {
        fn drop(&mut self) {
            self.disposed.store(true, Ordering::Release);
            let _ = self.input_tx.lock().unwrap().take();
            unsafe {
                // Closing job handle triggers JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
                if self.job.is_valid() {
                    CloseHandle(self.job.0);
                    self.job.0 = std::ptr::null_mut();
                }
                if self.process.is_valid() {
                    WaitForSingleObject(self.process.0, 2000);
                }
            }
            if let Some(h) = self.writer_thread.take() {
                let _ = h.join();
            }
        }
    }

    pub fn start_appcontainer(
        module_id: &str,
        caps: &[&str],
        program: &Path,
        args: &[String],
        cwd: &Path,
        writable: &[&Path],
        env_extra: &[(String, String)],
    ) -> io::Result<SandboxChild> {
        let sid = create_or_derive_sid(module_id)?;
        let sid_text = sid_to_string(sid.0)?;

        let modify = FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE | SYNCHRONIZE;
        for folder in writable {
            std::fs::create_dir_all(folder)?;
            update_path_acl(
                folder,
                sid.0,
                modify,
                CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
                true,
            )?;
        }

        // Resolve AppContainer Temp folder created with the profile.
        let mut temp_dir = String::new();
        let w_sid_text = to_wide_null(OsStr::new(&sid_text));
        let mut app_folder_ptr: *mut u16 = std::ptr::null_mut();
        if unsafe { GetAppContainerFolderPath(w_sid_text.as_ptr(), &mut app_folder_ptr) } == 0
            && !app_folder_ptr.is_null()
        {
            let base = unsafe { wide_ptr_to_string(app_folder_ptr) };
            unsafe { CoTaskMemFree(Some(app_folder_ptr as *const c_void)) };
            if !base.is_empty() {
                let t = PathBuf::from(base).join("Temp");
                let _ = std::fs::create_dir_all(&t);
                temp_dir = t.to_string_lossy().into_owned();
            }
        }

        // Capability SIDs
        let mut cap_sids = Vec::with_capacity(caps.len());
        let mut cap_attrs = Vec::with_capacity(caps.len());
        for c in caps {
            let csid = string_to_sid(c)?;
            cap_attrs.push(SID_AND_ATTRIBUTES {
                Sid: csid.0,
                Attributes: SE_GROUP_ENABLED,
            });
            cap_sids.push(csid);
        }

        let mut sec_caps = SECURITY_CAPABILITIES {
            AppContainerSid: sid.0,
            Capabilities: if cap_attrs.is_empty() {
                std::ptr::null_mut()
            } else {
                cap_attrs.as_mut_ptr()
            },
            CapabilityCount: cap_attrs.len() as u32,
            Reserved: 0,
        };

        // Pipes: parent keeps in_write, out_read, err_read (non-inheritable).
        let (in_read, in_write) = create_pipe()?;
        let (out_read, out_write) = create_pipe()?;
        let (err_read, err_write) = create_pipe()?;
        unsafe {
            SetHandleInformation(in_write.0, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(out_read.0, HANDLE_FLAG_INHERIT, 0);
            SetHandleInformation(err_read.0, HANDLE_FLAG_INHERIT, 0);
        }

        let mut handle_list = [in_read.0, out_write.0, err_write.0];

        // Attribute list (SECURITY_CAPABILITIES + HANDLE_LIST)
        let mut attr_size: usize = 0;
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut attr_size);
        }
        if attr_size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut attr_buf = vec![0u8; attr_size];
        let attr_list = attr_buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        if unsafe { InitializeProcThreadAttributeList(attr_list, 2, 0, &mut attr_size) } == 0 {
            return Err(io::Error::last_os_error());
        }

        struct AttrListGuard(LPPROC_THREAD_ATTRIBUTE_LIST);
        impl Drop for AttrListGuard {
            fn drop(&mut self) {
                unsafe {
                    DeleteProcThreadAttributeList(self.0);
                }
            }
        }
        let _attr_guard = AttrListGuard(attr_list);

        if unsafe {
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                &mut sec_caps as *mut _ as *const c_void,
                std::mem::size_of::<SECURITY_CAPABILITIES>(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        if unsafe {
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handle_list.as_mut_ptr() as *const c_void,
                std::mem::size_of_val(&handle_list),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }

        let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        si.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = in_read.0;
        si.StartupInfo.hStdOutput = out_write.0;
        si.StartupInfo.hStdError = err_write.0;
        si.lpAttributeList = attr_list;

        // Build sorted Unicode environment block
        let mut env_map: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (k, v) in std::env::vars() {
            env_map.insert(k.to_ascii_uppercase(), (k, v));
        }
        if !temp_dir.is_empty() {
            env_map.insert("TEMP".into(), ("TEMP".into(), temp_dir.clone()));
            env_map.insert("TMP".into(), ("TMP".into(), temp_dir));
        }
        for (k, v) in env_extra {
            env_map.insert(k.to_ascii_uppercase(), (k.clone(), v.clone()));
        }
        let mut env_wide: Vec<u16> = Vec::new();
        for (_, (k, v)) in env_map {
            env_wide.extend(k.encode_utf16());
            env_wide.push(b'=' as u16);
            env_wide.extend(v.encode_utf16());
            env_wide.push(0);
        }
        env_wide.push(0);

        let prog_str = program.to_string_lossy();
        let mut cmd_line = quote_windows_arg(&prog_str);
        for a in args {
            cmd_line.push(' ');
            cmd_line.push_str(&quote_windows_arg(a));
        }
        let mut cmd_wide = to_wide_null(OsStr::new(&cmd_line));
        let prog_wide = to_wide_null(program.as_os_str());
        let cwd_str = cwd.as_os_str();
        let cwd_wide = if cwd_str.is_empty() {
            None
        } else {
            Some(to_wide_null(cwd_str))
        };

        let flags = EXTENDED_STARTUPINFO_PRESENT
            | CREATE_NO_WINDOW
            | CREATE_SUSPENDED
            | CREATE_UNICODE_ENVIRONMENT;
        let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            CreateProcessW(
                prog_wide.as_ptr(),
                cmd_wide.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                TRUE,
                flags,
                env_wide.as_ptr() as *const c_void,
                cwd_wide.as_ref().map_or(std::ptr::null(), |w| w.as_ptr()),
                &si.StartupInfo,
                &mut pi,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let process = OwnedHandle(pi.hProcess);
        let thread = OwnedHandle(pi.hThread);

        let job_raw = unsafe { CreateJobObjectW(None, None) }
            .map_err(|e| {
                unsafe { TerminateProcess(process.0, 1) };
                io::Error::new(io::ErrorKind::Other, format!("CreateJobObjectW: {e}"))
            })?;
        let job = OwnedHandle(job_raw.0);
        if !job.is_valid() {
            let err = io::Error::last_os_error();
            unsafe { TerminateProcess(process.0, 1) };
            return Err(err);
        }

        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set_res = unsafe {
            SetInformationJobObject(
                job_raw,
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        let assign_res = unsafe {
            AssignProcessToJobObject(job_raw, windows::Win32::Foundation::HANDLE(process.0))
        };
        if set_res.is_err() || assign_res.is_err() {
            let err = io::Error::last_os_error();
            unsafe { TerminateProcess(process.0, 1) };
            return Err(err);
        }

        if unsafe { ResumeThread(thread.0) } == u32::MAX {
            let err = io::Error::last_os_error();
            unsafe { TerminateProcess(process.0, 1) };
            return Err(err);
        }
        drop(thread);
        // Close child ends in parent so EOF is observed on exit.
        drop(in_read);
        drop(out_write);
        drop(err_write);

        // Convert parent pipe ends to Rust Files (transferring ownership).
        let in_raw = in_write.0 as RawHandle;
        std::mem::forget(in_write);
        let out_raw = out_read.0 as RawHandle;
        std::mem::forget(out_read);
        let err_raw = err_read.0 as RawHandle;
        std::mem::forget(err_read);

        let mut in_file = unsafe { File::from_raw_handle(in_raw) };
        let out_file = unsafe { File::from_raw_handle(out_raw) };
        let err_file = unsafe { File::from_raw_handle(err_raw) };

        let pending_bytes = Arc::new(AtomicUsize::new(0));
        let pending_writer = pending_bytes.clone();
        let (input_tx, input_rx) = std_mpsc::sync_channel::<String>(4096);
        let writer_thread = thread::Builder::new()
            .name("module-stdin".into())
            .spawn(move || {
                while let Ok(line) = input_rx.recv() {
                    let len = line.len();
                    let res = writeln!(in_file, "{line}").and_then(|_| in_file.flush());
                    pending_writer.fetch_sub(len, Ordering::AcqRel);
                    if res.is_err() {
                        break;
                    }
                }
            })?;

        let (stdout_tx, stdout_rx) = mpsc::channel(256);
        thread::Builder::new()
            .name("module-stdout".into())
            .spawn(move || {
                let mut reader = BufReader::new(out_file);
                let mut buf = Vec::new();
                while let Ok(n) = reader.read_until(b'\n', &mut buf) {
                    if n == 0 {
                        break;
                    }
                    let line = String::from_utf8_lossy(&buf)
                        .trim_end_matches(&['\r', '\n'][..])
                        .to_owned();
                    buf.clear();
                    if stdout_tx.blocking_send(line).is_err() {
                        break;
                    }
                }
            })?;

        let (stderr_tx, stderr_rx) = mpsc::channel(256);
        thread::Builder::new()
            .name("module-stderr".into())
            .spawn(move || {
                let mut reader = BufReader::new(err_file);
                let mut buf = Vec::new();
                while let Ok(n) = reader.read_until(b'\n', &mut buf) {
                    if n == 0 {
                        break;
                    }
                    let line = String::from_utf8_lossy(&buf)
                        .trim_end_matches(&['\r', '\n'][..])
                        .chars()
                        .take(2000)
                        .collect::<String>();
                    buf.clear();
                    if !line.is_empty() && stderr_tx.blocking_send(line).is_err() {
                        break;
                    }
                }
            })?;

        // `cap_sids` and `sid` stay alive until after `CreateProcessW`
        drop(cap_attrs);
        drop(cap_sids);
        drop(sid);
        let _ = FALSE;

        Ok(SandboxChild {
            pid: pi.dwProcessId,
            process,
            job,
            input_tx: Mutex::new(Some(input_tx)),
            pending_bytes,
            disposed: AtomicBool::new(false),
            stdout_rx: Some(stdout_rx),
            stderr_rx: Some(stderr_rx),
            writer_thread: Some(writer_thread),
        })
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    pub struct SandboxChild;
    impl SandboxChild {
        pub fn pid(&self) -> u32 { 0 }
        pub fn pending_bytes(&self) -> usize { 0 }
        pub fn take_stdout(&mut self) -> Option<mpsc::Receiver<String>> { None }
        pub fn take_stderr(&mut self) -> Option<mpsc::Receiver<String>> { None }
        pub fn write_line(&self, _line: &str) -> io::Result<()> {
            Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
        }
        pub fn has_exited(&self) -> bool { true }
        pub fn wait_for_exit(&self, _timeout: Duration) -> bool { true }
        pub fn exit_code(&self) -> Option<u32> { None }
        pub fn kill(&self) {}
    }
    pub fn grant_folder_acl(_folder: &Path, _module_id: &str) -> io::Result<()> { Ok(()) }
    pub fn revoke_folder_acl(_folder: &Path, _module_id: &str) -> io::Result<()> { Ok(()) }
    pub fn change_file_read_acl(_file: &Path, _sid_str: &str, _add: bool) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
    pub fn start_appcontainer(
        _module_id: &str,
        _caps: &[&str],
        _program: &Path,
        _args: &[String],
        _cwd: &Path,
        _writable: &[&Path],
        _env_extra: &[(String, String)],
    ) -> io::Result<SandboxChild> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "Windows only"))
    }
}

pub use win::SandboxChild;

/// Starts `program` inside the module's Windows AppContainer, granting NTFS Modify ACLs
/// on `writable` directories and wrapping the child in a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` JobObject.
pub fn start_appcontainer(
    module_id: &str,
    caps: &[&str],
    program: &Path,
    args: &[String],
    cwd: &Path,
    writable: &[&Path],
    env_extra: &[(String, String)],
) -> io::Result<SandboxChild> {
    win::start_appcontainer(module_id, caps, program, args, cwd, writable, env_extra)
}

/// Grants read+write (`Modify`) NTFS ACL on `folder` to `module_id`'s AppContainer SID.
pub fn grant_folder_acl(folder: &Path, module_id: &str) -> io::Result<()> {
    win::grant_folder_acl(folder, module_id)
}

/// Revokes `module_id`'s AppContainer SID ACLs on `folder`.
pub fn revoke_folder_acl(folder: &Path, module_id: &str) -> io::Result<()> {
    win::revoke_folder_acl(folder, module_id)
}

/// RAII guard revoking temporary read-only NTFS ACLs granted for a single send batch.
pub struct SentFileGuard {
    sid: String,
    files: Vec<PathBuf>,
}

impl SentFileGuard {
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }
}

impl Drop for SentFileGuard {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = win::change_file_read_acl(f, &self.sid, false);
        }
    }
}

/// Grants temporary read-only NTFS access to `files` for `module_id`'s AppContainer SID,
/// revoking the explicit ACEs when the returned [`SentFileGuard`] is dropped.
pub fn grant_sent_file_access(module_id: &str, files: &[PathBuf]) -> io::Result<SentFileGuard> {
    let sid = derive_container_sid(module_id)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
    let mut granted: Vec<PathBuf> = Vec::new();
    let mut seen = HashSet::new();
    for f in files {
        let key = f.to_string_lossy().to_ascii_lowercase();
        if !seen.insert(key) {
            continue;
        }
        if let Err(e) = win::change_file_read_acl(f, &sid, true) {
            for prev in &granted {
                let _ = win::change_file_read_acl(prev, &sid, false);
            }
            return Err(e);
        }
        granted.push(f.clone());
    }
    Ok(SentFileGuard {
        sid,
        files: granted,
    })
}

#[derive(Default)]
struct SentState {
    sends: HashMap<String, Vec<PathBuf>>,
    uses: HashMap<String, (PathBuf, usize)>,
}

/// Ref-counted temporary read-only file ACL manager across overlapping sends (`SentFileAccess`).
pub struct SentFileAccess {
    module_id: String,
    sid: String,
    state: Mutex<SentState>,
    log: Arc<dyn Fn(&str) + Send + Sync>,
}

impl SentFileAccess {
    pub fn new<F>(module_id: impl Into<String>, log: F) -> io::Result<Self>
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        let module_id = module_id.into();
        let sid = derive_container_sid(&module_id)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        Ok(Self {
            module_id,
            sid,
            state: Mutex::new(SentState::default()),
            log: Arc::new(log),
        })
    }

    pub fn module_id(&self) -> &str {
        &self.module_id
    }

    pub fn grant(&self, send_id: &str, files: &[PathBuf]) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut seen = HashSet::new();
        let mut granted = Vec::new();
        for f in files {
            let key = f.to_string_lossy().to_ascii_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            if let Some((_, count)) = st.uses.get_mut(&key) {
                *count += 1;
                granted.push(f.clone());
            } else {
                match win::change_file_read_acl(f, &self.sid, true) {
                    Ok(()) => {
                        st.uses.insert(key, (f.clone(), 1));
                        granted.push(f.clone());
                    }
                    Err(e) => {
                        (self.log)(&format!("could not open a sent file to the module: {e}"));
                    }
                }
            }
        }
        st.sends
            .entry(send_id.to_string())
            .or_default()
            .extend(granted);
    }

    pub fn release(&self, send_id: &str) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(files) = st.sends.remove(send_id) else {
            return;
        };
        for f in files {
            let key = f.to_string_lossy().to_ascii_lowercase();
            let remove = if let Some((_, count)) = st.uses.get_mut(&key) {
                *count = count.saturating_sub(1);
                *count == 0
            } else {
                false
            };
            if remove {
                st.uses.remove(&key);
                if let Err(e) = win::change_file_read_acl(&f, &self.sid, false) {
                    (self.log)(&format!("could not close a sent file to the module: {e}"));
                }
            }
        }
    }

    pub fn release_all(&self) {
        let keys: Vec<String> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.sends.keys().cloned().collect()
        };
        for k in keys {
            self.release(&k);
        }
    }
}

impl Drop for SentFileAccess {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tokio::time::timeout;

    #[cfg(windows)]
    #[tokio::test]
    async fn appcontainer_spawns_pipes_enforces_acl_and_kills_on_job_drop() {
        let id = format!("org.example.sbtest.{}", std::process::id());
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("data");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let sys_dir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let cmd = Path::new(&sys_dir).join("System32").join("cmd.exe");
        let script = format!(
            "set /p L=& echo got !L!& echo ok>{}\\ok.txt& echo bad>{}\\bad.txt",
            data.display(),
            outside.display()
        );
        let args = vec!["/d".into(), "/q".into(), "/v:on".into(), "/c".into(), script];

        {
            let mut child = start_appcontainer(
                &id,
                &[],
                &cmd,
                &args,
                Path::new(&sys_dir).join("System32").as_path(),
                &[data.as_path()],
                &[],
            )
            .expect("start_appcontainer");
            let mut stdout = child.take_stdout().unwrap();
            child.write_line("hello").unwrap();
            let line = timeout(Duration::from_secs(10), stdout.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(line.trim(), "got hello");
            assert!(child.wait_for_exit(Duration::from_secs(10)));
        }

        assert!(data.join("ok.txt").exists(), "writable dir should allow write");
        assert!(!outside.join("bad.txt").exists(), "outside dir must deny write");

        // SentFileAccess + SentFileGuard: unreadable before grant, readable during, unreadable after drop.
        let sent = outside.join("sent.txt");
        let beside = outside.join("beside.txt");
        fs::write(&sent, "sent-content").unwrap();
        fs::write(&beside, "beside-content").unwrap();

        let read_in_sandbox = || -> String {
            let cmdline = format!(
                "(set /p A=<{})& (set /p B=<{})& echo !A! !B!",
                sent.display(),
                beside.display()
            );
            let mut c = start_appcontainer(
                &id,
                &[],
                &cmd,
                &["/d".into(), "/q".into(), "/v:on".into(), "/c".into(), cmdline],
                Path::new(&sys_dir).join("System32").as_path(),
                &[data.as_path()],
                &[],
            )
            .unwrap();
            let mut out = c.take_stdout().unwrap();
            assert!(c.wait_for_exit(Duration::from_secs(10)));
            out.try_recv().unwrap_or_default()
        };

        assert!(!read_in_sandbox().contains("sent-content"));
        {
            let _guard = grant_sent_file_access(&id, std::slice::from_ref(&sent)).unwrap();
            let text = read_in_sandbox();
            assert!(text.contains("sent-content"), "sent should be readable: {text}");
            assert!(!text.contains("beside-content"), "beside must stay closed: {text}");
        }
        assert!(!read_in_sandbox().contains("sent-content"));

        // Overlapping SentFileAccess ref-count
        let access = SentFileAccess::new(&id, |_| {}).unwrap();
        access.grant("s1", std::slice::from_ref(&sent));
        access.grant("s2", std::slice::from_ref(&sent));
        assert!(read_in_sandbox().contains("sent-content"));
        access.release("s1");
        assert!(read_in_sandbox().contains("sent-content"));
        access.release("s2");
        assert!(!read_in_sandbox().contains("sent-content"));

        // JobObject kills lingering child on drop
        {
            let hang = start_appcontainer(
                &id,
                &[],
                &cmd,
                &["/d".into(), "/q".into(), "/c".into(), "set /p L=".into()],
                Path::new(&sys_dir).join("System32").as_path(),
                &[data.as_path()],
                &[],
            )
            .unwrap();
            assert!(!hang.wait_for_exit(Duration::from_millis(200)));
            hang.kill();
            assert!(hang.wait_for_exit(Duration::from_secs(5)));
        }

        let _ = revoke_folder_acl(&data, &id);
        let _ = delete_appcontainer_profile(&id);
    }
}
