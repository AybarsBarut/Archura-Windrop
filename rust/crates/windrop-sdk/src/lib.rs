// SPDX-License-Identifier: GPL-2.0-only
//! windrop desktop API v1. Run in the application's native backend, not a WebView.
//! Each call has its own connection; no AI assistant, helper process or API key.
use windrop_api::{identity, LIMIT};
pub use windrop_api::{Request, Target, VERSION};
use serde_json::{json, Value};
use std::{
    io,
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::ClientOptions,
    time::timeout,
};
use winreg::{
    enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY},
    RegKey,
};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{6C1F2E7A-4B8E-4E57-9C61-5E2B1D0A9F31}_is1";

#[derive(Clone, Debug)]
pub struct Client {
    exe: PathBuf,
}

pub type Result<T> = std::result::Result<T, String>;

impl Client {
    /// Does not launch, authorize, or change the installed app.
    pub fn discover() -> Result<Self> {
        let root = RegKey::predef(HKEY_LOCAL_MACHINE);
        for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
            let Ok(key) = root.open_subkey_with_flags(UNINSTALL, KEY_READ | view) else {
                continue;
            };
            let Ok(dir) = key.get_value::<String, _>("InstallLocation") else {
                continue;
            };
            if let Ok(client) = Self::from_dir(Path::new(&dir)) {
                return Ok(client);
            }
        }
        Err("not_installed".into())
    }
    /// For a trusted custom installation only. Never derive this from downloaded content.
    pub fn from_dir(dir: &Path) -> Result<Self> {
        Self::from_executable(dir.join("windrop.exe"))
    }
    /// Pin the expected host executable in a local development build.
    pub fn from_executable(exe: PathBuf) -> Result<Self> {
        if !exe.to_str().is_some_and(windrop_api::local_path) || !exe.is_file() {
            return Err("not_installed".into());
        }
        Ok(Self { exe })
    }
    /// Native UI handoff; no default-recipient flag, no app link required.
    pub fn open_picker(&self, paths: &[String]) -> Result<()> {
        let mut cmd = picker(&self.exe, paths)?;
        let _ui = cmd.spawn().map_err(|_| "launch_failed")?;
        Ok(())
    }
    pub async fn status(&self) -> Result<Value> {
        self.request(Request::Status {}).await
    }
    pub async fn devices(&self) -> Result<Value> {
        self.request(Request::Devices {}).await
    }
    pub async fn send_files(&self, target: Target, paths: Vec<String>) -> Result<Value> {
        self.request(Request::SendFiles { target, paths }).await
    }
    pub async fn send_link(&self, target: Target, url: String) -> Result<Value> {
        self.request(Request::SendLink { target, url }).await
    }
    pub async fn transfer(&self, id: &str) -> Result<Value> {
        self.request(Request::Transfer { id: id.into() }).await
    }
    pub async fn watch(&self, id: &str, after: u64) -> Result<Value> {
        self.request(Request::Watch {
            id: id.into(),
            after,
        })
        .await
    }
    pub async fn cancel(&self, id: &str) -> Result<Value> {
        self.request(Request::Cancel { id: id.into() }).await
    }

    /// Do not retry writes after an unknown outcome. Watch returns changes or a heartbeat.
    pub async fn request(&self, req: Request) -> Result<Value> {
        if !req.valid() {
            return Err("invalid_arguments".into());
        }
        let data = serde_json::to_vec(&req).map_err(|_| "invalid_arguments")?;
        if data.len() as u64 > LIMIT {
            return Err("too_large".into());
        }
        let endpoint = identity::endpoint().map_err(|_| "identity")?;
        timeout(Duration::from_secs(16), self.exchange(&endpoint, &data))
            .await
            .map_err(|_| "timeout".to_string())?
    }
    async fn exchange(&self, endpoint: &str, data: &[u8]) -> Result<Value> {
        use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
        let mut attempts = 0;
        let mut pipe = loop {
            match ClientOptions::new()
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(endpoint)
            {
                Ok(p) => break p,
                Err(e) if e.raw_os_error() == Some(231) && attempts < 20 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    return Err("access_denied".into())
                }
                Err(_) => return Err("unavailable".into()),
            }
        };
        let actual = identity::peer(pipe.as_raw_handle(), false).map_err(|_| "identity")?;
        if !actual
            .to_string_lossy()
            .eq_ignore_ascii_case(&self.exe.to_string_lossy())
        {
            return Err("identity".into());
        }
        pipe.write_u32_le(data.len() as u32)
            .await
            .map_err(|_| "transport")?;
        pipe.write_all(data).await.map_err(|_| "transport")?;
        let n = pipe.read_u32_le().await.map_err(|_| "unknown_outcome")?;
        if u64::from(n) > LIMIT {
            return Err("too_large".into());
        }
        let mut buf = vec![0; n as usize];
        pipe.read_exact(&mut buf)
            .await
            .map_err(|_| "unknown_outcome")?;
        let mut result: Value = serde_json::from_slice(&buf).map_err(|_| "invalid_response")?;
        if result["ok"] == true && result.get("data").is_some() {
            Ok(result["data"].take())
        } else {
            Err(result["error"]
                .as_str()
                .unwrap_or("invalid_response")
                .into())
        }
    }
}

fn picker(exe: &Path, paths: &[String]) -> Result<std::process::Command> {
    if !(1..=16).contains(&paths.len())
        || paths.iter().any(|p| {
            !windrop_api::local_path(p) || p.chars().count() > 512 || !Path::new(p).is_file()
        })
    {
        return Err("invalid_files".into());
    }
    let mut cmd = std::process::Command::new(exe);
    cmd.args(paths);
    Ok(cmd)
}

/// Blocking ABI for native hosts. Keep off the UI thread. No shell commands.
fn dispatch(bytes: &[u8]) -> Result<Value> {
    if bytes.len() as u64 > LIMIT {
        return Err("too_large".into());
    }
    let v: Value = serde_json::from_slice(bytes).map_err(|_| "invalid_arguments")?;
    if v == json!({"op":"installation"}) {
        return Ok(json!({"installed":Client::discover().is_ok()}));
    }
    let client = Client::discover()?;
    if v["op"] == "open_picker" {
        let paths: Vec<String> =
            serde_json::from_value(v["paths"].clone()).map_err(|_| "invalid_arguments")?;
        client.open_picker(&paths)?;
        return Ok(json!({"state":"launched"}));
    }
    let request: Request = serde_json::from_value(v).map_err(|_| "invalid_arguments")?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "runtime")?;
    runtime.block_on(client.request(request))
}
use std::ffi::{c_char, CStr, CString};
/// # Safety
/// Input is a NUL-terminated UTF-8 JSON string. Release a non-null output with nd_free.
#[no_mangle]
pub unsafe extern "C" fn nd_call(input: *const c_char) -> *mut c_char {
    if input.is_null() {
        return std::ptr::null_mut();
    }
    std::panic::catch_unwind(|| {
        let bytes = unsafe { CStr::from_ptr(input) }.to_bytes();
        let reply = match dispatch(bytes) {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(error) => json!({"ok":false,"error":error}),
        };
        CString::new(reply.to_string())
            .map(CString::into_raw)
            .unwrap_or(std::ptr::null_mut())
    })
    .unwrap_or(std::ptr::null_mut())
}
/// # Safety
/// Pass only an unmodified allocation returned by nd_call, once.
#[no_mangle]
pub unsafe extern "C" fn nd_free(output: *mut c_char) {
    if !output.is_null() {
        drop(unsafe { CString::from_raw(output) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_paths_are_not_automatic_send() {
        let p = std::env::current_exe().unwrap();
        let cmd = picker(&p, &[p.display().to_string()]).unwrap();
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), vec![p.as_os_str()]);
        assert!(picker(&p, &["--send".into()]).is_err());
    }
    #[test]
    fn abi_round_trip() {
        let req = CString::new(r#"{"op":"installation"}"#).unwrap();
        unsafe {
            let reply = nd_call(req.as_ptr());
            assert!(!reply.is_null());
            let v: Value = serde_json::from_slice(CStr::from_ptr(reply).to_bytes()).unwrap();
            nd_free(reply);
            assert!(v["data"]["installed"].is_boolean());
        }
    }
}
