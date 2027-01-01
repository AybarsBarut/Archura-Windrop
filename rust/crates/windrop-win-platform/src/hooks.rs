// SPDX-License-Identifier: GPL-2.0-only
//! Concrete Windows implementations of [`windrop_core::platform_hooks`] traits.

use crate::{clash_tun, dpapi, firewall, sandbox};
use windrop_contracts::plugin_manifest::{permissions, PluginManifest};
use windrop_core::modules::ModuleSettingsStore;
use windrop_core::platform_hooks::{ClashController, DpapiCipher, PluginPlatformHooks};
use std::path::Path;
use std::sync::Arc;

pub use crate::dpapi::WinDpapiCipher;

/// [`PluginPlatformHooks`] backed by Windows Firewall COM, `CheckNetIsolation.exe`,
/// `DeleteAppContainerProfile`, DPAPI `ModuleSettings`, and NTFS ACLs.
#[derive(Debug, Default, Clone, Copy)]
pub struct WinPluginPlatformHooks;

impl PluginPlatformHooks for WinPluginPlatformHooks {
    fn setup_plugin(&self, manifest: &PluginManifest, folder: &Path) -> Result<(), String> {
        firewall::remove_plugin_rules(&manifest.id);
        firewall::add_plugin_rules(manifest, folder)?;
        // Without the rule (e.g. firewall service disabled) private networks still reach LAN.
        let _ = firewall::keep_to_lan(manifest);

        let local = manifest.has_permission(permissions::LOCAL_APPS);
        match sandbox::set_loopback_exempt(&manifest.id, local) {
            Ok(true) => Ok(()),
            Ok(false) if local => Err(
                "could not let the module connect to programs on this PC".to_string(),
            ),
            Ok(false) => Ok(()),
            Err(e) if local => Err(format!(
                "could not let the module connect to programs on this PC: {e}"
            )),
            Err(_) => Ok(()),
        }
    }

    fn teardown_plugin(&self, module_id: &str) {
        firewall::remove_plugin_rules(module_id);
        let _ = sandbox::set_loopback_exempt(module_id, false);
        let _ = sandbox::delete_appcontainer_profile(module_id);
        let _ = dpapi::delete_module_settings(module_id);
    }

    fn apple_id_plus_trust(&self, app_dir: &Path, install: bool) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let script = app_dir.join("appleid-plus-trust.ps1");
        let clear_password = || {
            let _ = ModuleSettingsStore::new(ModuleSettingsStore::default_folder())
                .remove("appleidplus", "contactsAppPassword");
        };
        if !install && !app_dir.join("appleid-plus-owned-root.txt").exists() {
            clear_password();
            return Ok(());
        }
        let mut system = [0u16; 260];
        let n = unsafe {
            windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW(
                system.as_mut_ptr(),
                system.len() as u32,
            )
        } as usize;
        if n == 0 || n >= system.len() {
            return Err("cannot locate the system PowerShell".into());
        }
        use std::os::windows::ffi::OsStringExt;
        let system = std::path::PathBuf::from(std::ffi::OsString::from_wide(&system[..n]))
            .join(r"WindowsPowerShell\v1.0\powershell.exe");
        let output = std::process::Command::new(system)
            .env_remove("PSModulePath")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(script)
            .args(["-Action", if install { "Install" } else { "Remove" }])
            .creation_flags(0x08000000)
            .output()
            .map_err(|e| format!("Apple ID Plus root certificate: {e}"))?;
        if output.status.success() {
            if !install {
                clear_password();
            }
            Ok(())
        } else {
            Err(format!(
                "Apple ID Plus root certificate: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }

    fn revoke_folder_acl(&self, folder: &Path, module_id: &str) {
        let _ = sandbox::revoke_folder_acl(folder, module_id);
    }
}

/// [`ClashController`] backed by Windows IPHelper `Meta Tunnel` detection and
/// `windrop-flclash-link.exe` process lifecycle.
#[derive(Debug, Default, Clone, Copy)]
pub struct WinClashController;

impl ClashController for WinClashController {
    fn is_meta_tunnel_present(&self) -> bool {
        clash_tun::is_meta_tunnel_present()
    }

    fn start_watcher(&self, app_dir: &Path) -> bool {
        clash_tun::start_watcher(app_dir)
    }

    fn stop_watcher(&self, app_dir: &Path) -> bool {
        clash_tun::stop_watcher(app_dir)
    }
}

/// Bundle of concrete platform hook implementations for `windrop-core`.
#[derive(Clone)]
pub struct CorePlatformHooks {
    pub dpapi: Arc<dyn DpapiCipher>,
    pub plugin_platform: Arc<dyn PluginPlatformHooks>,
    pub clash: Arc<dyn ClashController>,
}

pub fn dpapi_cipher() -> Arc<dyn DpapiCipher> {
    Arc::new(WinDpapiCipher)
}

pub fn plugin_platform_hooks() -> Arc<dyn PluginPlatformHooks> {
    Arc::new(WinPluginPlatformHooks)
}

pub fn clash_controller() -> Arc<dyn ClashController> {
    Arc::new(WinClashController)
}

/// Returns the Windows platform implementations for all three `windrop-core` trait seams.
pub fn install_core_hooks() -> CorePlatformHooks {
    CorePlatformHooks {
        dpapi: dpapi_cipher(),
        plugin_platform: plugin_platform_hooks(),
        clash: clash_controller(),
    }
}

/// Helper matching `PluginBridgeEngine.ConfigValues()` using `WinDpapiCipher`.
pub fn load_plugin_config_values(manifest: &PluginManifest) -> serde_json::Value {
    let stored = ModuleSettingsStore::new(ModuleSettingsStore::default_folder())
        .load(&manifest.id, &WinDpapiCipher);
    plugin_config_values(manifest, &stored)
}

/// Used by the native worker launcher and isolated upgrade tests.
pub fn plugin_config_values(
    manifest: &PluginManifest,
    stored: &std::collections::BTreeMap<String, String>,
) -> serde_json::Value {
    let mut values = serde_json::Map::new();
    for s in &manifest.settings {
        if let Some(val) = s.resolved(stored.get(&s.key).map(String::as_str)) {
            values.insert(s.key.clone(), val);
        }
    }
    serde_json::Value::Object(values)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn install_core_hooks_dpapi_and_clash_traits_work() {
        let hooks = install_core_hooks();
        let enc = hooks.dpapi.protect("windrop-hook-test").unwrap();
        assert_eq!(
            hooks.dpapi.unprotect(&enc).as_deref(),
            Some("windrop-hook-test")
        );
        let _ = hooks.clash.is_meta_tunnel_present();
        let tmp = tempfile::tempdir().unwrap();
        assert!(!hooks.clash.start_watcher(tmp.path()));
        assert!(!hooks.clash.stop_watcher(tmp.path()));
    }
}
