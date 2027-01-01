// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Plugin installation, update, removal, and per-user cleanup (`--plugin-op`).
//! Mirrors `app/Windrop.Core/Modules/PluginInstaller.cs` and `ModuleCleanup`.

use crate::modules::{load_enabled_modules, save_enabled_modules, ModuleSettingsStore, Modules};
use crate::platform_hooks::{DpapiCipher, PluginPlatformHooks, WINDROP_COMPAT_VERSION};
use crate::store::StoreCatalog;
use crate::updater::NumericVersion;
use windrop_contracts::plugin_manifest::PluginManifest;
use windrop_contracts::service_protocol::sha256_file;
use serde_json::json;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use uuid::Uuid;
use zip::ZipArchive;

/// Installs, updates, and removes third-party `.windropplugin` packages and manages `modules.json`.
pub struct PluginInstaller;

impl PluginInstaller {
    pub const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;
    pub const MAX_ENTRIES: usize = 20_000;
    pub const FIREWALL_GROUP: &'static str = "windrop plugins";
    pub const SOURCE_FILE: &'static str = ".windrop-source.json";
    /// Exit code of `update` when some packages succeeded and others failed.
    pub const PARTLY_DONE: i32 = 2;

    const REMOVED_PREFIX: &'static str = ".removed-";
    const STAGING_PREFIX: &'static str = ".staging-";

    /// Executes `--plugin-op ...` arguments cleanly against `plugin_root` and `app_dir`.
    /// Writes `--result <file>` when provided and returns `(exit_code, message)`.
    pub fn run_op(
        args: &[String],
        plugin_root: &Path,
        app_dir: &Path,
        hooks: &dyn PluginPlatformHooks,
    ) -> (i32, String) {
        let mut result_path: Option<PathBuf> = None;
        let mut cleaned: Vec<String> = Vec::with_capacity(args.len());
        let mut idx = 0;
        while idx < args.len() {
            if args[idx] == "--result" && idx + 1 < args.len() {
                result_path = Some(PathBuf::from(&args[idx + 1]));
                idx += 2;
                continue;
            }
            cleaned.push(args[idx].clone());
            idx += 1;
        }

        let rest: &[String] = if let Some(op) = cleaned.iter().position(|a| a == "--plugin-op") {
            &cleaned[op + 1..]
        } else {
            &cleaned
        };

        let mut code = 0;
        let message = match rest {
            [op, file, sha] if op == "install" => {
                match Self::install(Path::new(file), sha, None, false, plugin_root, hooks) {
                    Ok(msg) => msg,
                    Err(e) => {
                        code = 1;
                        e
                    }
                }
            }
            [op, file, sha, source, reviewed] if op == "install" => {
                match Self::install(
                    Path::new(file),
                    sha,
                    Some(source.as_str()),
                    reviewed == "reviewed",
                    plugin_root,
                    hooks,
                ) {
                    Ok(msg) => msg,
                    Err(e) => {
                        code = 1;
                        e
                    }
                }
            }
            [op, packages @ ..]
                if op == "update" && !packages.is_empty() && packages.len() % 4 == 0 =>
            {
                let (c, msg) = Self::update(packages, plugin_root, hooks);
                code = c;
                msg
            }
            [op, id] if op == "remove" => match Self::remove(id, plugin_root, hooks) {
                Ok(msg) => msg,
                Err(e) => {
                    code = 1;
                    e
                }
            },
            [op, list] if op == "modules" => match Self::set_modules(list, app_dir, hooks) {
                Ok(msg) => msg,
                Err(e) => {
                    code = 1;
                    e
                }
            },
            _ => {
                code = 1;
                "usage: --plugin-op install|update|remove|modules ...".to_string()
            }
        };

        if let Some(path) = result_path {
            let _ = fs::write(path, message.as_bytes());
        }
        (code, message)
    }

    /// Reads and validates `plugin.json` directly from a `.windropplugin` zip without unpacking.
    pub fn read_manifest(package: &Path) -> Result<PluginManifest, String> {
        let file = File::open(package).map_err(|e| format!("cannot open package: {e}"))?;
        let mut zip = ZipArchive::new(file).map_err(|e| format!("invalid package zip: {e}"))?;
        let mut entry = zip
            .by_name(PluginManifest::FILE_NAME)
            .map_err(|_| "the package has no plugin.json at its root".to_string())?;
        if entry.size() > 64 * 1024 {
            return Err("plugin.json is too large".to_string());
        }
        let mut text = String::new();
        entry
            .read_to_string(&mut text)
            .map_err(|e| format!("failed to read plugin.json: {e}"))?;
        PluginManifest::parse(&text, false).map_err(|e| e.to_string())
    }

    pub fn file_sha256(path: &Path) -> io::Result<String> {
        sha256_file(path)
    }

    pub fn install(
        package: &Path,
        sha: &str,
        source: Option<&str>,
        mut reviewed: bool,
        plugin_root: &Path,
        hooks: &dyn PluginPlatformHooks,
    ) -> Result<String, String> {
        if let Some(src) = source {
            if src != StoreCatalog::OFFICIAL && StoreCatalog::normalize_repo(src).is_none() {
                return Err(format!("not a store source: {src}"));
            }
            if src != StoreCatalog::OFFICIAL {
                reviewed = false;
            }
        } else {
            reviewed = false;
        }

        let meta = fs::metadata(package).map_err(|_| "the plugin file is gone".to_string())?;
        if meta.len() > Self::MAX_PACKAGE_BYTES {
            return Err("the plugin file is too large".to_string());
        }

        fs::create_dir_all(plugin_root).map_err(|e| format!("create plugins dir: {e}"))?;
        Self::sweep(plugin_root);

        let staging = plugin_root.join(format!(
            "{}{}",
            Self::STAGING_PREFIX,
            Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&staging).map_err(|e| format!("create staging dir: {e}"))?;

        let result = (|| {
            let copy = staging.join("package.zip");
            fs::copy(package, &copy).map_err(|e| format!("copy package: {e}"))?;
            let actual_sha = Self::file_sha256(&copy).map_err(|e| format!("hash package: {e}"))?;
            if !actual_sha.eq_ignore_ascii_case(sha.trim()) {
                return Err("the plugin file changed after it was checked".to_string());
            }

            let manifest = Self::read_manifest(&copy)?;
            if !manifest_fits_app_version(&manifest, WINDROP_COMPAT_VERSION) {
                return Err(format!(
                    "this plugin needs windrop {} or later",
                    manifest.min_windrop
                ));
            }

            let unpacked = staging.join("files");
            Self::extract_zip(&copy, &unpacked, &|_| true)?;
            if !unpacked.join(&manifest.entry).exists() {
                return Err(format!("the package has no {}", manifest.entry));
            }

            let _ = fs::remove_file(unpacked.join(Self::SOURCE_FILE));
            if let Some(src) = source {
                let marker = json!({
                    "source": src,
                    "reviewed": reviewed,
                });
                fs::write(unpacked.join(Self::SOURCE_FILE), marker.to_string().as_bytes())
                    .map_err(|e| format!("write source metadata: {e}"))?;
            }

            Self::replace_folder(plugin_root, &manifest.id, &unpacked, hooks)?;
            Ok(format!("installed {} {}", manifest.id, manifest.version))
        })();

        let _ = fs::remove_dir_all(&staging);
        result
    }

    fn update(
        packages: &[String],
        plugin_root: &Path,
        hooks: &dyn PluginPlatformHooks,
    ) -> (i32, String) {
        let mut failed = Vec::new();
        let mut done = 0usize;
        for chunk in packages.chunks_exact(4) {
            let file = Path::new(&chunk[0]);
            let sha = &chunk[1];
            let src = &chunk[2];
            let reviewed = chunk[3] == "reviewed";
            match Self::install(file, sha, Some(src.as_str()), reviewed, plugin_root, hooks) {
                Ok(_) => done += 1,
                Err(e) => {
                    let stem = file
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("plugin");
                    failed.push(format!("{stem}: {e}"));
                }
            }
        }
        let code = if failed.is_empty() {
            0
        } else if done > 0 {
            Self::PARTLY_DONE
        } else {
            1
        };
        let msg = if failed.is_empty() {
            format!("updated {done}")
        } else {
            failed.join("\n")
        };
        (code, msg)
    }

    pub fn remove(
        id: &str,
        plugin_root: &Path,
        hooks: &dyn PluginPlatformHooks,
    ) -> Result<String, String> {
        if !ModuleSettingsStore::is_valid_id(id)
            || id.contains("..")
            || id.contains(['\\', '/', ':'])
        {
            return Err(format!("not a plugin id: {id}"));
        }

        let aside = Self::move_aside(plugin_root, id, 8000)?;
        hooks.teardown_plugin(id);
        if let Some(old) = aside {
            Self::discard(&old);
        }
        Self::sweep(plugin_root);
        Ok(format!("removed {id}"))
    }

    fn set_modules(
        list: &str,
        app_dir: &Path,
        hooks: &dyn PluginPlatformHooks,
    ) -> Result<String, String> {
        let chosen: Vec<&str> = list
            .split([',', ';', ' '])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        let path = app_dir.join("modules.json");
        let old = load_enabled_modules(&path);
        let had_plus = old.has(Modules::APPLE_ID_PLUS);
        let install_plus = chosen
            .iter()
            .any(|id| id.eq_ignore_ascii_case(Modules::APPLE_ID_PLUS));
        if install_plus && !had_plus {
            hooks.apple_id_plus_trust(app_dir, true)?;
        }
        let ordered = match save_enabled_modules(&path, &chosen) {
            Ok(v) => v,
            Err(e) => {
                if install_plus && !had_plus {
                    hooks
                        .apple_id_plus_trust(app_dir, false)
                        .map_err(|rollback| {
                            format!("write modules.json: {e}; rollback: {rollback}")
                        })?;
                }
                return Err(format!("write modules.json: {e}"));
            }
        };
        if had_plus && !install_plus {
            if let Err(e) = hooks.apple_id_plus_trust(app_dir, false) {
                let previous: Vec<_> = Modules::ALL
                    .iter()
                    .copied()
                    .filter(|id| old.has(id))
                    .collect();
                save_enabled_modules(&path, &previous)
                    .map_err(|rollback| format!("{e}; restore module selection: {rollback}"))?;
                return Err(e);
            }
        }
        Ok(format!("modules: {}", ordered.join(",")))
    }

    /// Replaces `plugin_root/<id>` atomically with `unpacked`, rolling back if `hooks.setup_plugin` fails.
    pub fn replace_folder(
        root: &Path,
        id: &str,
        unpacked: &Path,
        hooks: &dyn PluginPlatformHooks,
    ) -> Result<(), String> {
        let target = root.join(id);
        let old = Self::move_aside(root, id, 8000)?;

        let apply_res = (|| -> Result<(), String> {
            retry_io(8000, || fs::rename(unpacked, &target))
                .map_err(|e| format!("move plugin into place: {e}"))?;
            let manifest_raw = fs::read_to_string(target.join(PluginManifest::FILE_NAME))
                .map_err(|e| format!("read installed manifest: {e}"))?;
            let manifest = PluginManifest::parse(&manifest_raw, false).map_err(|e| e.to_string())?;
            hooks.setup_plugin(&manifest, &target)?;
            Ok(())
        })();

        if let Err(err) = apply_res {
            if let Ok(Some(bad)) = Self::move_aside(root, id, 2000) {
                Self::discard(&bad);
            }
            if let Some(old_dir) = old {
                if retry_io(8000, || fs::rename(&old_dir, &target)).is_ok() {
                    if let Ok(raw) = fs::read_to_string(target.join(PluginManifest::FILE_NAME)) {
                        if let Ok(m) = PluginManifest::parse(&raw, false) {
                            let _ = hooks.setup_plugin(&m, &target);
                        }
                    }
                }
            }
            return Err(err);
        }

        if let Some(old_dir) = old {
            Self::discard(&old_dir);
        }
        Ok(())
    }

    pub fn move_aside(root: &Path, id: &str, timeout_ms: u64) -> Result<Option<PathBuf>, String> {
        let target = root.join(id);
        if !target.exists() {
            return Ok(None);
        }
        let aside = root.join(format!("{}{}", Self::REMOVED_PREFIX, Uuid::new_v4().simple()));
        retry_io(timeout_ms, || fs::rename(&target, &aside))
            .map_err(|e| format!("could not move {id} aside: {e}"))?;
        Ok(Some(aside))
    }

    fn discard(folder: &Path) {
        let _ = retry_io(3000, || {
            if folder.exists() {
                fs::remove_dir_all(folder)
            } else {
                Ok(())
            }
        });
    }

    /// Removes `.removed-*`, stale `.staging-*` (>1h), and empty leftover module directories.
    pub fn sweep(root: &Path) {
        let Ok(entries) = fs::read_dir(root) else {
            return;
        };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with(Self::REMOVED_PREFIX) {
                let _ = fs::remove_dir_all(&path);
            } else if name.starts_with(Self::STAGING_PREFIX) {
                let stale = entry
                    .metadata()
                    .and_then(|m| m.created().or_else(|_| m.modified()))
                    .ok()
                    .and_then(|t| now.duration_since(t).ok())
                    .is_some_and(|age| age > Duration::from_secs(3600));
                if stale {
                    let _ = fs::remove_dir_all(&path);
                }
            } else if !name.starts_with('.') {
                if let Ok(mut rd) = fs::read_dir(&path) {
                    if rd.next().is_none() {
                        let _ = fs::remove_dir(&path);
                    }
                }
            }
        }
    }

    /// Safely extracts a zip archive under `target`, rejecting zip-slip, drive letters, and limits.
    pub fn extract_zip(
        zip_path: &Path,
        target: &Path,
        allow_top: &dyn Fn(&str) -> bool,
    ) -> Result<(), String> {
        fs::create_dir_all(target).map_err(|e| format!("create extract dir: {e}"))?;
        let file = File::open(zip_path).map_err(|e| format!("open zip: {e}"))?;
        let mut zip = ZipArchive::new(file).map_err(|e| format!("invalid zip: {e}"))?;
        if zip.len() > Self::MAX_ENTRIES {
            return Err("the package has too many files".to_string());
        }

        let mut total_unpacked: u64 = 0;
        for i in 0..zip.len() {
            let entry = zip.by_index(i).map_err(|e| format!("zip entry error: {e}"))?;
            total_unpacked = total_unpacked.saturating_add(entry.size());
            if total_unpacked > Self::MAX_PACKAGE_BYTES * 4 {
                return Err("the package unpacks too large".to_string());
            }
            let name = entry.name().map_err(|e| format!("zip entry name: {e}"))?;
            let raw_name = name.replace('/', "\\");
            if raw_name.is_empty()
                || raw_name.starts_with('\\')
                || raw_name.contains(':')
                || raw_name.split('\\').any(|seg| seg == "..")
            {
                return Err(format!("the package has a path outside its folder: {name}"));
            }
            let top = raw_name.split('\\').next().unwrap_or("");
            if !allow_top(top) {
                return Err(format!("the package has a file it may not have: {name}"));
            }
        }

        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| format!("zip entry error: {e}"))?;
            let rel = entry
                .name()
                .map_err(|e| format!("zip entry name: {e}"))?
                .replace('\\', "/");
            let dest = target.join(&rel);
            if entry.is_dir() || rel.ends_with('/') {
                fs::create_dir_all(&dest).map_err(|e| format!("mkdir: {e}"))?;
                continue;
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
            }
            let mut out = File::create(&dest).map_err(|e| format!("create extracted file: {e}"))?;
            // zip 9 stops with an error when an entry unpacks to more than it declares.
            io::copy(&mut entry, &mut out).map_err(|e| format!("extract write: {e}"))?;
        }

        Ok(())
    }
}

fn manifest_fits_app_version(manifest: &PluginManifest, app_ver: &str) -> bool {
    if manifest.min_windrop.trim().is_empty() {
        return true;
    }
    let Some(cur) = NumericVersion::parse(app_ver.split('-').next().unwrap_or(app_ver)) else {
        return true;
    };
    let Some(min) = NumericVersion::parse(&manifest.min_windrop) else {
        return true;
    };
    cur >= min
}

fn retry_io<F>(timeout_ms: u64, mut op: F) -> io::Result<()>
where
    F: FnMut() -> io::Result<()>,
{
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                thread::sleep(Duration::from_millis(200));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Cleans up per-user plugin state (settings, `--data` folder, sandbox profile, folder ACLs).
pub struct ModuleCleanup;

impl ModuleCleanup {
    pub fn default_data_root() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("windrop").join("plugins")
    }

    pub fn forget(
        id: &str,
        manifest: Option<&PluginManifest>,
        save_folder: &str,
        data_root: &Path,
        settings_store: &ModuleSettingsStore,
        cipher: &dyn DpapiCipher,
        hooks: &dyn PluginPlatformHooks,
    ) -> Vec<String> {
        let mut logs = Vec::new();
        if !ModuleSettingsStore::is_valid_id(id) {
            return logs;
        }
        let values = settings_store.load(id, cipher);
        let mut folders: Vec<PathBuf> = Vec::new();
        if let Some(m) = manifest {
            for s in &m.settings {
                if s.kind == "folder" {
                    if let Some(val) = values.get(&s.key) {
                        let p = PathBuf::from(val);
                        if p.is_absolute() {
                            folders.push(p);
                        }
                    }
                }
            }
        }
        if !save_folder.is_empty() {
            let p = PathBuf::from(save_folder);
            if p.is_absolute() {
                folders.push(p);
            }
        }
        let mut seen = HashSet::new();
        for f in folders {
            let key = f.to_string_lossy().to_ascii_lowercase();
            if seen.insert(key) {
                hooks.revoke_folder_acl(&f, id);
            }
        }

        if let Err(e) = settings_store.delete(id) {
            logs.push(format!("plugin {id}: its settings not removed: {e}"));
        }
        let data = data_root.join(id);
        if data.exists() {
            if let Err(e) = fs::remove_dir_all(&data) {
                logs.push(format!("plugin {id}: its data not removed: {e}"));
            }
        }
        hooks.teardown_plugin(id);
        logs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    struct MockHooks {
        setups: Arc<Mutex<Vec<String>>>,
        teardowns: Arc<Mutex<Vec<String>>>,
        fail_setup_for: Option<String>,
    }

    impl PluginPlatformHooks for MockHooks {
        fn setup_plugin(&self, manifest: &PluginManifest, _folder: &Path) -> Result<(), String> {
            self.setups.lock().unwrap().push(manifest.id.clone());
            if self.fail_setup_for.as_deref() == Some(manifest.id.as_str()) {
                return Err("mock setup failure".into());
            }
            Ok(())
        }
        fn teardown_plugin(&self, module_id: &str) {
            self.teardowns.lock().unwrap().push(module_id.to_string());
        }
    }

    #[test]
    fn apple_id_plus_module_changes_track_root_trust_and_roll_back_on_error() {
        struct Trust {
            calls: Mutex<Vec<bool>>,
            reject: Option<bool>,
        }
        impl PluginPlatformHooks for Trust {
            fn setup_plugin(&self, _: &PluginManifest, _: &Path) -> Result<(), String> {
                Ok(())
            }
            fn teardown_plugin(&self, _: &str) {}
            fn apple_id_plus_trust(&self, _: &Path, install: bool) -> Result<(), String> {
                self.calls.lock().unwrap().push(install);
                if self.reject == Some(install) {
                    Err("mock trust failure".into())
                } else {
                    Ok(())
                }
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("modules.json");
        let set = |ids, hooks: &Trust| PluginInstaller::set_modules(ids, dir.path(), hooks);
        let fail_install = Trust {
            calls: Mutex::default(),
            reject: Some(true),
        };
        assert!(set("radar,appleidplus", &fail_install).is_err());
        assert!(!load_enabled_modules(&path).has(Modules::APPLE_ID_PLUS));
        let ok = Trust {
            calls: Mutex::default(),
            reject: None,
        };
        set("radar,appleidplus", &ok).unwrap();
        set("radar,appleidplus", &ok).unwrap();
        assert!(load_enabled_modules(&path).has(Modules::APPLE_ID_PLUS));
        let fail_remove = Trust {
            calls: Mutex::default(),
            reject: Some(false),
        };
        assert!(set("radar", &fail_remove).is_err());
        assert!(load_enabled_modules(&path).has(Modules::APPLE_ID_PLUS));
        set("radar", &ok).unwrap();
        assert!(!load_enabled_modules(&path).has(Modules::APPLE_ID_PLUS));
        assert_eq!(*ok.calls.lock().unwrap(), [true, false]);
    }

    fn build_test_windropplugin(path: &Path, id: &str, version: &str) -> String {
        let f = File::create(path).unwrap();
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default();
        let manifest = serde_json::json!({
            "api": 2,
            "id": id,
            "name": { "en": "Test Plugin" },
            "description": "Test plugin package",
            "version": version,
            "kind": "transport",
            "category": "protocol",
            "minWindrop": "3.2.0",
            "entry": { "type": "exe", "program": "plugin.exe" },
            "permissions": ["lan", "send-files"],
            "publisher": "Example"
        })
        .to_string();
        zip.start_file("plugin.json", opts).unwrap();
        std::io::Write::write_all(&mut zip, manifest.as_bytes()).unwrap();
        zip.start_file("plugin.exe", opts).unwrap();
        std::io::Write::write_all(&mut zip, b"MZ-test").unwrap();
        zip.finish().unwrap();
        PluginInstaller::file_sha256(path).unwrap()
    }

    #[test]
    fn extract_zip_stops_when_an_entry_is_larger_than_it_declares() {
        let tmp = tempfile::tempdir().unwrap();
        let package = tmp.path().join("bad.windropplugin");
        let real = 1024 * 1024usize;
        let mut zip = ZipWriter::new(File::create(&package).unwrap());
        zip.start_file("plugin.exe", SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut zip, &vec![0u8; real]).unwrap();
        zip.finish().unwrap();
        // Declare 10 bytes in both headers. The data still unpacks to 1 MiB.
        let mut bytes = fs::read(&package).unwrap();
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        for at in [22, central + 24] {
            assert_eq!(bytes[at..at + 4], (real as u32).to_le_bytes());
            bytes[at..at + 4].copy_from_slice(&10u32.to_le_bytes());
        }
        fs::write(&package, bytes).unwrap();

        let target = tmp.path().join("out");
        let result = PluginInstaller::extract_zip(&package, &target, &|_| true);
        let written = fs::metadata(target.join("plugin.exe")).map_or(0, |m| m.len());
        assert!(result.is_err() && written <= 10, "{result:?}, wrote {written} bytes");
    }

    #[test]
    fn extract_zip_refuses_paths_outside_the_folder() {
        for name in [
            "../evil.txt",
            "a/../../evil.txt",
            "..\\evil.txt",
            "/evil.txt",
            "\\evil.txt",
            "C:\\evil.txt",
            "plugin.exe:stream",
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let package = tmp.path().join("bad.windropplugin");
            let mut zip = ZipWriter::new(File::create(&package).unwrap());
            let opts = SimpleFileOptions::default();
            zip.start_file("plugin.json", opts).unwrap();
            zip.start_file(name, opts).unwrap();
            zip.finish().unwrap();

            let target = tmp.path().join("out");
            let err = PluginInstaller::extract_zip(&package, &target, &|_| true).unwrap_err();
            assert!(err.contains("outside its folder"), "{name}: {err}");
            // Every name is checked before the first file is written.
            assert_eq!(fs::read_dir(&target).unwrap().count(), 0, "{name}");
            assert!(!tmp.path().join("evil.txt").exists(), "{name}");
        }
    }

    #[test]
    fn install_update_partly_done_and_remove_flow() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_root = tmp.path().join("plugins");
        let app_dir = tmp.path().join("app");
        fs::create_dir_all(&app_dir).unwrap();

        let pkg1 = tmp.path().join("a.windropplugin");
        let sha1 = build_test_windropplugin(&pkg1, "com.example.alpha", "1.0.0");

        let hooks = MockHooks {
            setups: Arc::new(Mutex::new(vec![])),
            teardowns: Arc::new(Mutex::new(vec![])),
            fail_setup_for: None,
        };

        let result_file = tmp.path().join("res.txt");
        let (code, msg) = PluginInstaller::run_op(
            &[
                "--plugin-op".into(),
                "install".into(),
                pkg1.to_string_lossy().into(),
                sha1.clone(),
                "official".into(),
                "reviewed".into(),
                "--result".into(),
                result_file.to_string_lossy().into(),
            ],
            &plugins_root,
            &app_dir,
            &hooks,
        );
        assert_eq!(code, 0, "install msg: {msg}");
        assert!(plugins_root.join("com.example.alpha/plugin.exe").exists());
        assert_eq!(fs::read_to_string(&result_file).unwrap(), msg);

        // Update one valid and one mismatched SHA -> exit code PARTLY_DONE (2)
        let pkg2 = tmp.path().join("a2.windropplugin");
        let sha2 = build_test_windropplugin(&pkg2, "com.example.alpha", "1.1.0");
        let (ucode, _) = PluginInstaller::run_op(
            &[
                "update".into(),
                pkg2.to_string_lossy().into(),
                sha2,
                "official".into(),
                "reviewed".into(),
                pkg1.to_string_lossy().into(),
                "0".repeat(64),
                "official".into(),
                "reviewed".into(),
            ],
            &plugins_root,
            &app_dir,
            &hooks,
        );
        assert_eq!(ucode, PluginInstaller::PARTLY_DONE);

        // Modules write
        let (mcode, _) = PluginInstaller::run_op(
            &["modules".into(), "quickshare,list".into()],
            &plugins_root,
            &app_dir,
            &hooks,
        );
        assert_eq!(mcode, 0);
        assert!(app_dir.join("modules.json").exists());

        // Remove
        let (rcode, _) = PluginInstaller::run_op(
            &["remove".into(), "com.example.alpha".into()],
            &plugins_root,
            &app_dir,
            &hooks,
        );
        assert_eq!(rcode, 0);
        assert!(!plugins_root.join("com.example.alpha").exists());
        assert_eq!(hooks.teardowns.lock().unwrap().len(), 1);
    }

    #[test]
    fn rollback_restores_previous_plugin_when_setup_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let plugins_root = tmp.path().join("plugins");

        let pkg_v1 = tmp.path().join("v1.windropplugin");
        let sha_v1 = build_test_windropplugin(&pkg_v1, "com.example.rollback", "1.0.0");
        let ok_hooks = MockHooks {
            setups: Arc::new(Mutex::new(vec![])),
            teardowns: Arc::new(Mutex::new(vec![])),
            fail_setup_for: None,
        };
        PluginInstaller::install(&pkg_v1, &sha_v1, None, false, &plugins_root, &ok_hooks).unwrap();

        let pkg_v2 = tmp.path().join("v2.windropplugin");
        let sha_v2 = build_test_windropplugin(&pkg_v2, "com.example.rollback", "2.0.0");
        let bad_hooks = MockHooks {
            setups: Arc::new(Mutex::new(vec![])),
            teardowns: Arc::new(Mutex::new(vec![])),
            fail_setup_for: Some("com.example.rollback".into()),
        };
        assert!(
            PluginInstaller::install(&pkg_v2, &sha_v2, None, false, &plugins_root, &bad_hooks)
                .is_err()
        );
        let rolled_back =
            PluginManifest::parse(&fs::read_to_string(plugins_root.join("com.example.rollback/plugin.json")).unwrap(), false)
                .unwrap();
        assert_eq!(rolled_back.version, "1.0.0");
    }
}
