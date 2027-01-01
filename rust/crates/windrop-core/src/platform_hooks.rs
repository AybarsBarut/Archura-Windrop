// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Product version constant and platform trait seams for keeping the crate DAG
//! strictly acyclic (`windrop-core` <- `windrop-win-platform`).

use windrop_contracts::plugin_manifest::PluginManifest;
use std::io;
use std::path::Path;

/// Canonical product version matching `installer/windrop.iss` `#define AppVersion`.
/// Never use crate Cargo `0.1.0` for `Updater` comparisons.
pub const APP_VERSION: &str = "2.1.0";

/// Upstream Windrop engine compatibility version for plugin `minWindrop` checks.
pub const WINDROP_COMPAT_VERSION: &str = "3.9.4";

/// Windows DPAPI encryption seam for `ModuleSettings` (`secret` fields).
pub trait DpapiCipher: Send + Sync {
    fn protect(&self, plain: &str) -> io::Result<String>;
    fn unprotect(&self, b64: &str) -> Option<String>;
}

/// Platform hooks invoked by `--plugin-op` (`PluginInstaller`) for firewall rules,
/// loopback exemptions, AppContainer profile deletion, module settings, and ACLs.
pub trait PluginPlatformHooks: Send + Sync {
    /// Applies firewall rules (`AddPluginFirewall` + `KeepToLan`) and AppContainer
    /// loopback exemption (`SetLoopback`) for an installed/updated plugin.
    fn setup_plugin(&self, manifest: &PluginManifest, folder: &Path) -> Result<(), String>;
    /// Cleans up firewall rules, loopback exemption, AppContainer profile, module
    /// settings, and SaveFolder ACLs on plugin removal.
    fn teardown_plugin(&self, module_id: &str);
    /// Apply the machine dependency for the built-in Apple ID Plus module.
    fn apple_id_plus_trust(&self, _app_dir: &Path, _install: bool) -> Result<(), String> {
        Ok(())
    }
    /// Revokes access to a user folder (`SaveFolder` or module `folder` setting) for `module_id`.
    fn revoke_folder_acl(&self, _folder: &Path, _module_id: &str) {}
}

/// Clash/mihomo TUN detection & watcher control seam (`ClashTun.cs`).
pub trait ClashController: Send + Sync {
    fn is_meta_tunnel_present(&self) -> bool;
    fn start_watcher(&self, app_dir: &Path) -> bool;
    fn stop_watcher(&self, app_dir: &Path) -> bool;
}

/// Default no-op DPAPI cipher for headless CLI / unit tests without Windows DPAPI.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopDpapiCipher;

impl DpapiCipher for NoopDpapiCipher {
    fn protect(&self, _plain: &str) -> io::Result<String> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "DPAPI cipher not registered",
        ))
    }

    fn unprotect(&self, _b64: &str) -> Option<String> {
        None
    }
}

/// Default no-op plugin platform hooks for headless CLI / unit tests.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopPluginPlatformHooks;

impl PluginPlatformHooks for NoopPluginPlatformHooks {
    fn setup_plugin(&self, _manifest: &PluginManifest, _folder: &Path) -> Result<(), String> {
        Ok(())
    }

    fn teardown_plugin(&self, _module_id: &str) {}
}

/// Default no-op Clash controller delegating tunnel detection to `crate::networking::ClashTun`.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopClashController;

impl ClashController for NoopClashController {
    fn is_meta_tunnel_present(&self) -> bool {
        crate::networking::ClashTun::present()
    }

    fn start_watcher(&self, _app_dir: &Path) -> bool {
        false
    }

    fn stop_watcher(&self, _app_dir: &Path) -> bool {
        false
    }
}
