// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Windows shell integration: AUMID, `windrop:` / `.windropplugin` registry,
//! Run/Startup shortcut with readback verification, SendTo, sparse MSIX `windrop.shell`
//! reconciliation, `--unregister`, and Share target extraction (`app/client/Shell.cs`).

use crate::d2d::ensure_com_sta;
use crate::ole_drop::{picture_extension, write_shared_temp};
use windrop_core::transfers::is_sendable_url;
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use windows::core::{Interface, HSTRING};
use windows::Foundation::Uri;
use windows::Management::Deployment::{AddPackageOptions, PackageManager};
use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Programs, FOLDERID_SendTo, FOLDERID_Startup, IShellLinkW,
    SHGetKnownFolderPath, SetCurrentProcessExplicitAppUserModelID, ShellLink, KF_FLAG_DEFAULT,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
    RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
};

pub const AUMID: &str = "windrop.app";
pub const MENU_PACKAGE: &str = "windrop.shell";
pub const REQUIRED_MENU_PACKAGE_MINOR: u16 = 5;
const IDENTITY_KEY: &str = "Software\\Classes\\AppUserModelId\\windrop.app";

static CONTEXT_MENU_GATE: Mutex<()> = Mutex::new(());

fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("windrop.exe"))
}

pub fn set_identity() {
    let wide = HSTRING::from(AUMID);
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(&wide);
    }
}

pub fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let Ok(pwstr) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) else {
            return None;
        };
        let mut len = 0usize;
        while *pwstr.0.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(pwstr.0, len));
        windows::Win32::System::Com::CoTaskMemFree(Some(pwstr.0 as *const _));
        if s.is_empty() {
            None
        } else {
            Some(PathBuf::from(s))
        }
    }
}

pub fn register_shell(start_with_windows: bool, language: &str, send_menu_title: &str) {
    let exe = exe_path();
    let exe_str = exe.to_string_lossy().into_owned();

    register_protocol(&exe_str);
    register_plugin_files(&exe_str);

    let _ = hkcu_set_sz("Software\\windrop", "Language", language);
    let _ = hkcu_set_sz("Software\\windrop", "SendMenuTitle", send_menu_title);

    register_startup(&exe_str, start_with_windows);

    if let Some(send_to) = known_folder(&FOLDERID_SendTo) {
        let lnk = send_to.join("Archura Windrop.lnk");
        let _ = create_shortcut(&lnk, &exe, "--send");
    }

    reconcile_live_context_menu(&exe_str, send_menu_title);
}

pub fn register_protocol(exe: &str) {
    let command = format!("\"{exe}\" \"%1\"");
    if hkcu_get_sz("Software\\Classes\\windrop", "URL Protocol").is_some()
        && hkcu_get_sz("Software\\Classes\\windrop\\shell\\open\\command", "").as_deref()
            == Some(command.as_str())
    {
        return;
    }
    let _ = hkcu_set_sz("Software\\Classes\\windrop", "", "URL:windrop");
    let _ = hkcu_set_sz("Software\\Classes\\windrop", "URL Protocol", "");
    let _ = hkcu_set_sz(
        "Software\\Classes\\windrop\\shell\\open\\command",
        "",
        &command,
    );
}

/// Files Explorer opens with windrop: extension, class, class name, argument.
const PACKAGE_FILES: [(&str, &str, &str, &str); 2] = [
    (".windropplugin", "windrop.plugin", "Archura Windrop plugin", "--install-plugin"),
    (".windroptheme", "windrop.theme", "Archura Windrop theme", "--install-theme"),
];

pub fn register_plugin_files(exe: &str) {
    for (ext, class, name, flag) in PACKAGE_FILES {
        let command = format!("\"{exe}\" {flag} \"%1\"");
        let class_key = format!("Software\\Classes\\{class}");
        let command_key = format!("{class_key}\\shell\\open\\command");
        if hkcu_get_sz(&command_key, "").as_deref() == Some(command.as_str()) {
            continue;
        }
        let _ = hkcu_set_sz(&format!("Software\\Classes\\{ext}"), "", class);
        let _ = hkcu_set_sz(&class_key, "", name);
        let _ = hkcu_set_sz(&format!("{class_key}\\DefaultIcon"), "", &format!("\"{exe}\",0"));
        let _ = hkcu_set_sz(&command_key, "", &command);
    }
}

pub fn register_startup(exe: &str, on: bool) {
    let command = format!("\"{exe}\" --background");
    let run_key = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    if on {
        let _ = hkcu_set_sz(run_key, "ArchuraWindrop", &command);
        hkcu_delete_value(run_key, "windrop");
    } else {
        hkcu_delete_value(run_key, "ArchuraWindrop");
        hkcu_delete_value(run_key, "windrop");
    }

    let in_run = hkcu_get_sz(run_key, "ArchuraWindrop").as_deref() == Some(command.as_str());
    if let Some(startup) = known_folder(&FOLDERID_Startup) {
        let link = startup.join("Archura Windrop.lnk");
        let old_link = startup.join("windrop.lnk");
        if old_link.exists() {
            let _ = fs::remove_file(&old_link);
        }
        if on && !in_run {
            let _ = create_shortcut(&link, Path::new(exe), "--background");
            if link.exists() {
                tracing::info!("startup: Run value did not stick; using Startup folder shortcut");
            } else {
                tracing::warn!("startup: neither Run value nor Startup shortcut could be written");
            }
        } else if link.exists() {
            let _ = fs::remove_file(&link);
        }
    }
}

pub fn register_identity() {
    for fid in [&FOLDERID_CommonPrograms, &FOLDERID_Programs] {
        if let Some(dir) = known_folder(fid) {
            if dir.join("Archura Windrop").join("Archura Windrop.lnk").exists() {
                return;
            }
        }
    }
    if hkcu_get_sz(IDENTITY_KEY, "DisplayName").is_some() {
        return;
    }
    let _ = hkcu_set_sz(IDENTITY_KEY, "DisplayName", "Archura Windrop");
}

pub fn create_shortcut(lnk_path: &Path, target: &Path, args: &str) -> windows::core::Result<()> {
    ensure_com_sta();
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let target_w = HSTRING::from(target.as_os_str());
        let args_w = HSTRING::from(args);
        let icon_w = HSTRING::from(target.as_os_str());
        link.SetPath(&target_w)?;
        link.SetArguments(&args_w)?;
        link.SetIconLocation(&icon_w, 0)?;
        let persist: IPersistFile = link.cast()?;
        let path_w = HSTRING::from(lnk_path.as_os_str());
        persist.Save(&path_w, true)?;
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredMenuPackage {
    pub full_name: String,
    pub major: u16,
    pub minor: u16,
    pub external_path: String,
}

pub trait ContextMenuEnv {
    fn exe_path(&self) -> &str;
    fn file_exists(&self, path: &Path) -> bool;
    fn list_packages(&self) -> Result<Vec<RegisteredMenuPackage>, String>;
    fn add_package(&mut self, msix_path: &str, dir: &str) -> Result<(), String>;
    fn remove_package(&mut self, full_name: &str) -> Result<(), String>;
    fn write_classic_menu(&mut self);
    fn remove_classic_menu(&mut self);
    fn log(&mut self, msg: String);
}

fn normalize_dir(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn paths_equal(a: &str, b: &str) -> bool {
    let na = normalize_dir(a);
    let nb = normalize_dir(b);
    !na.is_empty() && na == nb
}

fn has_shell_files(dir: &str, exists: &dyn Fn(&Path) -> bool) -> bool {
    if dir.trim().is_empty() {
        return false;
    }
    let p = Path::new(dir);
    exists(&p.join("windrop-shell.dll")) && exists(&p.join("windrop.exe"))
}

fn is_up_to_date_package(p: &RegisteredMenuPackage) -> bool {
    p.major > 0 || p.minor >= REQUIRED_MENU_PACKAGE_MINOR
}

fn is_working_package(p: &RegisteredMenuPackage, exists: &dyn Fn(&Path) -> bool) -> bool {
    has_shell_files(&p.external_path, exists)
}

/// Decides whether the sparse package or the classic registry fallback owns the
/// Explorer context menu. Returns `true` when the sparse package owns the menu.
pub fn reconcile_context_menu(env: &mut dyn ContextMenuEnv) -> bool {
    let exe_dir = Path::new(env.exe_path())
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let msix = Path::new(&exe_dir)
        .join("shell")
        .join("windrop-shell.msix");
    let msix_str = msix.to_string_lossy().into_owned();
    let has_local_package = !exe_dir.is_empty()
        && env.file_exists(&msix)
        && has_shell_files(&exe_dir, &|p| env.file_exists(p));

    let packages = match env.list_packages() {
        Ok(p) => p,
        Err(e) => {
            env.log(format!("shell: could not query sparse menu packages: {e}"));
            Vec::new()
        }
    };

    if has_local_package {
        if packages
            .iter()
            .any(|p| is_up_to_date_package(p) && paths_equal(&p.external_path, &exe_dir))
        {
            env.remove_classic_menu();
            return true;
        }

        let add_result = match env.add_package(&msix_str, &exe_dir) {
            Ok(()) => Ok(()),
            Err(first_err) => {
                let broken: Vec<String> = packages
                    .iter()
                    .filter(|p| !is_working_package(p, &|path| env.file_exists(path)))
                    .map(|p| p.full_name.clone())
                    .collect();
                if !broken.is_empty() {
                    for full_name in broken {
                        if let Err(re) = env.remove_package(&full_name) {
                            env.log(format!(
                                "shell: could not remove stale sparse menu package {full_name}: {re}"
                            ));
                        }
                    }
                    env.add_package(&msix_str, &exe_dir)
                } else {
                    Err(first_err)
                }
            }
        };

        if add_result.is_ok() {
            env.remove_classic_menu();
            return true;
        }

        let err_msg = add_result.unwrap_err();
        env.log(format!(
            "shell: sparse menu package registration failed ({err_msg})"
        ));

        let after = env.list_packages().unwrap_or(packages);
        if after
            .iter()
            .any(|p| is_working_package(p, &|path| env.file_exists(path)))
        {
            env.log(
                "shell: keeping existing working sparse menu package; skipping classic registry fallback"
                    .to_string(),
            );
            env.remove_classic_menu();
            return true;
        }

        env.log("shell: falling back to classic registry context menu".to_string());
        env.write_classic_menu();
        return false;
    }

    if packages
        .iter()
        .any(|p| is_working_package(p, &|path| env.file_exists(path)))
    {
        env.remove_classic_menu();
        return true;
    }

    env.write_classic_menu();
    false
}

struct LiveContextMenuEnv {
    exe: String,
    verb: String,
}

impl ContextMenuEnv for LiveContextMenuEnv {
    fn exe_path(&self) -> &str {
        &self.exe
    }

    fn file_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn list_packages(&self) -> Result<Vec<RegisteredMenuPackage>, String> {
        list_registered_menu_packages()
    }

    fn add_package(&mut self, msix_path: &str, dir: &str) -> Result<(), String> {
        let pm = PackageManager::new().map_err(|e| e.to_string())?;
        let opts = AddPackageOptions::new().map_err(|e| e.to_string())?;
        let dir_uri_str = file_uri(Path::new(dir), true);
        let msix_uri_str = file_uri(Path::new(msix_path), false);
        let dir_uri = Uri::CreateUri(&HSTRING::from(dir_uri_str)).map_err(|e| e.to_string())?;
        let msix_uri = Uri::CreateUri(&HSTRING::from(msix_uri_str)).map_err(|e| e.to_string())?;
        opts.SetExternalLocationUri(&dir_uri)
            .map_err(|e| e.to_string())?;
        opts.SetForceAppShutdown(false).map_err(|e| e.to_string())?;
        opts.SetForceUpdateFromAnyVersion(true)
            .map_err(|e| e.to_string())?;
        let op = pm
            .AddPackageByUriAsync(&msix_uri, &opts)
            .map_err(|e| e.to_string())?;
        let res = op.get().map_err(|e| e.to_string())?;
        let err = res.ErrorText().map(|s| s.to_string()).unwrap_or_default();
        if !err.is_empty() {
            return Err(err);
        }
        Ok(())
    }

    fn remove_package(&mut self, full_name: &str) -> Result<(), String> {
        let pm = PackageManager::new().map_err(|e| e.to_string())?;
        let op = pm
            .RemovePackageAsync(&HSTRING::from(full_name))
            .map_err(|e| e.to_string())?;
        let _ = op.get().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn write_classic_menu(&mut self) {
        for target in [
            "Software\\Classes\\*\\shell\\ArchuraWindrop",
            "Software\\Classes\\Directory\\shell\\ArchuraWindrop",
        ] {
            let _ = hkcu_set_sz(target, "", &self.verb);
            let _ = hkcu_set_sz(target, "Icon", &format!("\"{}\",0", self.exe));
            let _ = hkcu_set_sz(target, "MultiSelectModel", "Player");
            let cmd = format!("{target}\\command");
            let _ = hkcu_set_sz(&cmd, "", &format!("\"{}\" --send \"%1\"", self.exe));
        }
    }

    fn remove_classic_menu(&mut self) {
        hkcu_delete_tree("Software\\Classes\\*\\shell\\ArchuraWindrop");
        hkcu_delete_tree("Software\\Classes\\Directory\\shell\\ArchuraWindrop");
        hkcu_delete_tree("Software\\Classes\\*\\shell\\windrop");
        hkcu_delete_tree("Software\\Classes\\Directory\\shell\\windrop");
    }

    fn log(&mut self, msg: String) {
        tracing::info!("{msg}");
    }
}

fn file_uri(path: &Path, trailing_slash: bool) -> String {
    let mut s = path.to_string_lossy().replace('\\', "/");
    if trailing_slash && !s.ends_with('/') {
        s.push('/');
    }
    if s.starts_with("file://") {
        s
    } else {
        format!("file:///{}", s.trim_start_matches('/'))
    }
}

pub fn list_registered_menu_packages() -> Result<Vec<RegisteredMenuPackage>, String> {
    let pm = PackageManager::new().map_err(|e| e.to_string())?;
    let col = pm
        .FindPackagesByUserSecurityId(&HSTRING::from(""))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for pkg in col {
        let Ok(id) = pkg.Id() else { continue };
        let Ok(name) = id.Name() else { continue };
        if name.to_string_lossy() != MENU_PACKAGE {
            continue;
        }
        let full_name = id
            .FullName()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let ver = id.Version().unwrap_or_default();
        let ext = pkg
            .EffectiveExternalPath()
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        out.push(RegisteredMenuPackage {
            full_name,
            major: ver.Major,
            minor: ver.Minor,
            external_path: ext,
        });
    }
    Ok(out)
}

fn reconcile_live_context_menu(exe: &str, send_menu_title: &str) {
    let _guard = CONTEXT_MENU_GATE.lock().unwrap();
    let mut env = LiveContextMenuEnv {
        exe: exe.to_string(),
        verb: send_menu_title.to_string(),
    };
    let _ = reconcile_context_menu(&mut env);
}

pub fn unregister_shell() {
    hkcu_delete_tree("Software\\Classes\\*\\shell\\ArchuraWindrop");
    hkcu_delete_tree("Software\\Classes\\Directory\\shell\\ArchuraWindrop");
    hkcu_delete_tree("Software\\Classes\\*\\shell\\windrop");
    hkcu_delete_tree("Software\\Classes\\Directory\\shell\\windrop");
    hkcu_delete_tree("Software\\Classes\\windrop");
    hkcu_delete_tree(IDENTITY_KEY);
    for (ext, class, ..) in PACKAGE_FILES {
        hkcu_delete_tree(&format!("Software\\Classes\\{class}"));
        let ext_key = format!("Software\\Classes\\{ext}");
        if hkcu_get_sz(&ext_key, "").as_deref() == Some(class) {
            hkcu_delete_tree(&ext_key);
        }
    }
    hkcu_delete_tree("Software\\windrop");
    hkcu_delete_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
        "ArchuraWindrop",
    );
    hkcu_delete_value(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
        "windrop",
    );

    if let Some(startup) = known_folder(&FOLDERID_Startup) {
        let _ = fs::remove_file(startup.join("Archura Windrop.lnk"));
        let _ = fs::remove_file(startup.join("windrop.lnk"));
    }
    if let Some(send_to) = known_folder(&FOLDERID_SendTo) {
        let _ = fs::remove_file(send_to.join("Archura Windrop.lnk"));
        let _ = fs::remove_file(send_to.join("windrop.lnk"));
    }

    if let Ok(pkgs) = list_registered_menu_packages() {
        if let Ok(pm) = PackageManager::new() {
            for p in pkgs {
                if let Ok(op) = pm.RemovePackageAsync(&HSTRING::from(p.full_name)) {
                    let _ = op.get();
                }
            }
        }
    }
}

/// Extracts shared files/URLs/text when launched via Windows Share Target (`windrop.shell`).
pub fn shared_files() -> Vec<String> {
    use windows::ApplicationModel::Activation::{ActivationKind, ShareTargetActivatedEventArgs};
    use windows::ApplicationModel::AppInstance;
    use windows::ApplicationModel::DataTransfer::StandardDataFormats;
    use windows::Storage::IStorageItem;
    use windows::Storage::Streams::DataReader;

    let Ok(args) = AppInstance::GetActivatedEventArgs() else {
        return Vec::new();
    };
    if args.Kind() != Ok(ActivationKind::ShareTarget) {
        return Vec::new();
    }
    let Ok(share) = args.cast::<ShareTargetActivatedEventArgs>() else {
        return Vec::new();
    };
    let Ok(op) = share.ShareOperation() else {
        return Vec::new();
    };
    let _ = op.ReportStarted();
    let mut out = Vec::new();
    if let Ok(data) = op.Data() {
        let title = data
            .Properties()
            .and_then(|p| p.Title())
            .ok()
            .map(|s| s.to_string_lossy());
        if let Ok(fmt) = StandardDataFormats::StorageItems() {
            if data.Contains(&fmt).unwrap_or(false) {
                if let Ok(items_op) = data.GetStorageItemsAsync() {
                    if let Ok(items) = items_op.get() {
                        for item in items {
                            if let Ok(si) = item.cast::<IStorageItem>() {
                                if let Ok(p) = si.Path() {
                                    let ps = p.to_string_lossy();
                                    if !ps.is_empty() {
                                        out.push(ps);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if out.is_empty() {
            if let Ok(fmt) = StandardDataFormats::Bitmap() {
                if data.Contains(&fmt).unwrap_or(false) {
                    if let Ok(bmp_op) = data.GetBitmapAsync() {
                        if let Ok(r) = bmp_op.get() {
                            if let Ok(stream_op) = r.OpenReadAsync() {
                                if let Ok(stream) = stream_op.get() {
                                    if let Ok(sz) = stream.Size() {
                                        if sz > 0 && sz <= 64 * 1024 * 1024 {
                                            if let Ok(reader) =
                                                DataReader::CreateDataReader(&stream)
                                            {
                                                if let Ok(load_op) = reader.LoadAsync(sz as u32) {
                                                    if load_op.get().is_ok() {
                                                        let mut buf = vec![0u8; sz as usize];
                                                        if reader.ReadBytes(&mut buf).is_ok() {
                                                            let ext = picture_extension(&buf);
                                                            if let Ok(p) = write_shared_temp(
                                                                title.as_deref(),
                                                                "image",
                                                                ext,
                                                                &buf,
                                                            ) {
                                                                out.push(
                                                                    p.to_string_lossy()
                                                                        .into_owned(),
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if out.is_empty() {
            if let Ok(fmt) = StandardDataFormats::WebLink() {
                if data.Contains(&fmt).unwrap_or(false) {
                    if let Ok(link_op) = data.GetWebLinkAsync() {
                        if let Ok(uri) = link_op.get() {
                            if let Ok(abs) = uri.AbsoluteUri() {
                                let url = abs.to_string_lossy();
                                if is_sendable_url(&url) {
                                    out.push(url);
                                } else {
                                    let text = match title.as_deref().map(str::trim) {
                                        Some(t) if !t.is_empty() => format!("{t}\r\n{url}\r\n"),
                                        _ => format!("{url}\r\n"),
                                    };
                                    if let Ok(p) = write_shared_temp(
                                        title.as_deref(),
                                        "link",
                                        ".txt",
                                        text.as_bytes(),
                                    ) {
                                        out.push(p.to_string_lossy().into_owned());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        if out.is_empty() {
            if let Ok(fmt) = StandardDataFormats::Text() {
                if data.Contains(&fmt).unwrap_or(false) {
                    if let Ok(txt_op) = data.GetTextAsync() {
                        if let Ok(txt) = txt_op.get() {
                            let s = txt.to_string_lossy();
                            if !s.is_empty() {
                                let trimmed = s.trim();
                                if is_sendable_url(trimmed) {
                                    out.push(trimmed.to_string());
                                } else if let Ok(p) = write_shared_temp(
                                    title.as_deref(),
                                    "text",
                                    ".txt",
                                    s.as_bytes(),
                                ) {
                                    out.push(p.to_string_lossy().into_owned());
                                }
                            }
                        }
                    }
                }
            }
        }
        let _ = op.ReportDataRetrieved();
    }
    let _ = op.ReportCompleted();
    out
}

fn to_wide_null(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

pub fn hkcu_set_sz(subkey: &str, name: &str, val: &str) -> Result<(), i32> {
    let sub_w = to_wide_null(subkey);
    let name_w = to_wide_null(name);
    let val_w = to_wide_null(val);
    unsafe {
        let mut hkey: HKEY = null_mut();
        let rc = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            sub_w.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            null(),
            &mut hkey,
            null_mut(),
        );
        if rc != 0 {
            return Err(rc as i32);
        }
        let rc2 = RegSetValueExW(
            hkey,
            if name.is_empty() {
                null()
            } else {
                name_w.as_ptr()
            },
            0,
            REG_SZ,
            val_w.as_ptr() as *const u8,
            (val_w.len() * 2) as u32,
        );
        RegCloseKey(hkey);
        if rc2 == 0 {
            Ok(())
        } else {
            Err(rc2 as i32)
        }
    }
}

pub fn hkcu_get_sz(subkey: &str, name: &str) -> Option<String> {
    let sub_w = to_wide_null(subkey);
    let name_w = to_wide_null(name);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut typ = 0u32;
        let mut cb = 0u32;
        let qname = if name.is_empty() {
            null()
        } else {
            name_w.as_ptr()
        };
        let rc = RegQueryValueExW(hkey, qname, null(), &mut typ, null_mut(), &mut cb);
        if rc != 0 || typ != REG_SZ || cb < 2 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (cb as usize).div_ceil(2)];
        let rc2 = RegQueryValueExW(
            hkey,
            qname,
            null(),
            &mut typ,
            buf.as_mut_ptr() as *mut u8,
            &mut cb,
        );
        RegCloseKey(hkey);
        if rc2 != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn hkcu_delete_value(subkey: &str, name: &str) {
    let sub_w = to_wide_null(subkey);
    let name_w = to_wide_null(name);
    unsafe {
        let mut hkey: HKEY = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, sub_w.as_ptr(), 0, KEY_WRITE, &mut hkey) == 0 {
            let _ = RegDeleteValueW(hkey, name_w.as_ptr());
            RegCloseKey(hkey);
        }
    }
}

pub fn hkcu_delete_tree(subkey: &str) {
    let sub_w = to_wide_null(subkey);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, sub_w.as_ptr());
    }
}
