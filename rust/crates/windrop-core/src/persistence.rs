// SPDX-License-Identifier: GPL-2.0-only
//! Paths shared with the desktop client and atomic per-user JSON storage.
use crate::media_and_folders::ReceiveFolders;
use crate::settings::{Settings, KNOWN_SETTINGS_KEYS};
use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

pub struct AppPaths {
    pub settings: PathBuf,
    pub history: PathBuf,
    pub plugins: PathBuf,
}

impl AppPaths {
    pub fn new(data: &Path, app: &Path) -> Self {
        Self {
            settings: data.join("settings.json"),
            history: data.join("history.json"),
            plugins: app.join("plugins"),
        }
    }

    /// The desktop client's per-user data folder (`%LOCALAPPDATA%\windrop`).
    pub fn data_dir() -> io::Result<PathBuf> {
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "missing user data directory")
            })?;
        Ok(local.join("windrop"))
    }

    pub fn discover() -> io::Result<Self> {
        let data = Self::data_dir()?;
        let exe = env::current_exe()?;
        let app = exe
            .parent()
            .ok_or_else(|| io::Error::other("missing executable directory"))?;
        Ok(Self::new(&data, app))
    }
}

pub(crate) fn save_json(path: &Path, value: &(impl Serialize + ?Sized)) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    let bytes = serde_json::to_vec_pretty(value)?;
    use std::io::Write;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

pub struct SettingsRepository(pub PathBuf);

impl SettingsRepository {
    // Keep C#-only and future fields intact. Never overwrite an unreadable document.
    pub fn document(&self) -> io::Result<Map<String, Value>> {
        match fs::read(&self.0) {
            Ok(bytes) => Ok(serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Map::new()),
            Err(e) => Err(e),
        }
    }

    fn decode(doc: &Map<String, Value>) -> io::Result<Settings> {
        let mut settings: Settings = serde_json::from_value(Value::Object(doc.clone()))?;
        if let Some(folder) = doc.get("CustomSaveFolder").and_then(Value::as_str) {
            settings.custom_save_folder = Some(folder.to_owned());
            settings.save_folder = folder.to_owned();
        } else if let Some(folder) = doc.get("SaveFolder").and_then(Value::as_str) {
            let trimmed = folder.trim();
            if !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case(
                    &ReceiveFolders::legacy_default().to_string_lossy(),
                )
            {
                settings.custom_save_folder = Some(folder.to_owned());
                settings.save_folder = folder.to_owned();
            }
        }
        settings.apply_legacy_rules();
        Ok(settings)
    }

    pub fn load(&self) -> io::Result<Settings> {
        Self::decode(&self.document()?)
    }

    // Preserve unknown keys, but clear legacy and optional keys omitted on reset.
    pub fn save_desktop(&self, value: &Value) -> io::Result<Settings> {
        let fields = value
            .as_object()
            .filter(|v| v.contains_key("DeviceName"))
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "expected desktop settings")
            })?;
        let mut doc = self.document()?;
        for key in ["SaveFolder", "CustomSaveFolder", "PluginSettings", "DeviceNameFromPc"] {
            doc.remove(key);
        }
        doc.extend(fields.clone());
        let settings = Self::decode(&doc)?;
        save_json(&self.0, &doc)?;
        Ok(settings)
    }

    pub fn update(&self, patch: &Value) -> io::Result<()> {
        self.update_and_load(patch).map(|_| ())
    }

    pub fn update_and_load(&self, patch: &Value) -> io::Result<Settings> {
        self.update_checked(patch, None)
    }

    pub(crate) fn update_checked(&self, patch: &Value, expected_links: Option<&Value>) -> io::Result<Settings> {
        let invalid = |msg| io::Error::new(io::ErrorKind::InvalidInput, msg);
        let fields = patch
            .as_object()
            .ok_or_else(|| invalid("expected settings object"))?;
        let mut doc = self.document()?;
        if let Some(expected) = expected_links {
            let current = doc.get("LinkedDevices").unwrap_or(&Value::Null);
            if current != expected {
                return Err(io::Error::new(io::ErrorKind::WouldBlock, "LinkedDevices changed"));
            }
        }
        for (key, value) in fields {
            if !KNOWN_SETTINGS_KEYS.contains(&key.as_str()) {
                return Err(invalid("unknown setting"));
            }
            if value.is_null() && matches!(key.as_str(), "DeviceNameFromPc" | "PluginSettings") {
                doc.remove(key);
            } else {
                doc.insert(key.clone(), value.clone());
            }
        }

        // Clearing either SaveFolder or CustomSaveFolder to null removes both keys.
        let cleared_custom = fields.get("CustomSaveFolder").is_some_and(Value::is_null);
        let cleared_legacy = fields.get("SaveFolder").is_some_and(Value::is_null);
        if cleared_custom || cleared_legacy {
            doc.remove("SaveFolder");
            doc.remove("CustomSaveFolder");
        } else if let Some(folder) = fields.get("SaveFolder") {
            doc.insert("CustomSaveFolder".into(), folder.clone());
        }

        if let Some(mode) = fields.get("XiaomiMode") {
            if !matches!(mode.as_str(), Some("account" | "everyone")) {
                return Err(invalid("invalid XiaomiMode"));
            }
        }

        // An explicit mode takes precedence over the legacy Ask flag.
        if let Some(mode) = fields.get("AutoAcceptMode") {
            if !matches!(mode.as_str(), Some("off" | "contacts" | "everyone")) {
                return Err(invalid("invalid AutoAcceptMode"));
            }
            doc.insert("Ask".into(), Value::Bool(mode != "everyone"));
        } else if let Some(ask) = fields.get("Ask").and_then(Value::as_bool) {
            doc.insert(
                "AutoAcceptMode".into(),
                Value::from(if ask { "off" } else { "everyone" }),
            );
        }
        let settings = Self::decode(&doc)?;
        save_json(&self.0, &doc)?;
        Ok(settings)
    }
}

#[cfg(test)]
mod upgrade_parity {
    use super::*;
    #[test]
    fn quit_on_home_close_is_opt_in_and_survives_other_edits() {
        let dir = tempfile::tempdir().unwrap();
        let repo = SettingsRepository(dir.path().join("settings.json"));
        repo.update(&json!({"StartWithWindows":true})).unwrap();
        assert!(!repo.load().unwrap().quit_on_home_close);
        repo.update(&json!({"QuitOnHomeClose":true})).unwrap();
        repo.update(&json!({"StartWithWindows":false})).unwrap();
        assert!(repo.load().unwrap().quit_on_home_close);
        repo.update(&json!({"QuitOnHomeClose":false})).unwrap();
        assert!(!repo.load().unwrap().quit_on_home_close);
    }

    #[test]
    fn xiaomi_interface_survives_unrelated_edits_and_can_be_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let repo = SettingsRepository(dir.path().join("settings.json"));
        assert!(repo.load().unwrap().xiaomi_interface.is_empty());
        let saved = repo.update_and_load(&json!({"XiaomiInterface":"windrop"})).unwrap();
        assert_eq!(saved.xiaomi_interface, "windrop");
        repo.update(&json!({"ShowTransferSpeed":false})).unwrap();
        assert_eq!(repo.load().unwrap().xiaomi_interface, "windrop");
        assert!(repo.update(&json!({"XiaomiInterface":42})).is_err());
        assert_eq!(repo.load().unwrap().xiaomi_interface, "windrop");
        repo.update(&json!({"XiaomiInterface":""})).unwrap();
        assert!(repo.load().unwrap().xiaomi_interface.is_empty());
        let mut reset = repo.update_and_load(&json!({"XiaomiInterface":"windrop"})).unwrap();
        reset.xiaomi_interface.clear();
        reset.save(&repo.0).unwrap();
        assert!(repo.load().unwrap().xiaomi_interface.is_empty());
    }

    #[test]
    fn linked_settings_stale_save_preserves_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let repo = SettingsRepository(dir.path().join("settings.json"));
        let novel = json!({"version":2,"external":true});
        repo.update(&json!({"LinkedDevices":novel})).unwrap();
        let patch = json!({"LinkedDevices":null});
        let result = repo.update_checked(&patch, Some(&Value::Null));
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(repo.load().unwrap().linked_devices, novel);
    }

    #[test]
    fn every_known_setting_roundtrips_across_an_unrelated_edit() {
        let defaults = serde_json::to_value(Settings::default()).unwrap();
        let mut doc = Map::new();
        for &name in KNOWN_SETTINGS_KEYS {
            if let Some(v) = defaults.get(name) {
                doc.insert(name.into(), v.clone());
            }
        }
        doc.insert("Ask".into(), json!(true));
        doc.insert("AutoAcceptMode".into(), json!("contacts"));
        doc.insert("Receive".into(), json!("contacts"));
        doc.insert("DeviceNameFromPc".into(), json!("PC-OLD"));
        assert!(doc.len() >= 55);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, format!("\u{feff}{}", Value::Object(doc.clone()))).unwrap();
        let repo = SettingsRepository(path.clone());
        let check = |settings: Settings, expected: &Map<String, Value>| {
            let actual = serde_json::to_value(settings).unwrap();
            for (k, v) in expected {
                assert_eq!(&actual[k], v, "Setting field {k}");
            }
        };
        check(repo.load().unwrap(), &doc);
        repo.update(&json!({"WarmStandby":true})).unwrap();
        doc.insert("WarmStandby".into(), json!(true));
        check(SettingsRepository(path).load().unwrap(), &doc);
    }
    use crate::{appleid::AppleIdentity,history::TransferHistory,plugin_host::PluginHost,
        modules::{ModuleSettingsStore,load_enabled_modules},platform_hooks::NoopDpapiCipher};
    use serde_json::json;
    #[test]
    fn legacy_profile_survives_settings_save_and_restart(){
        let temp=tempfile::tempdir().unwrap();
        let data=temp.path().join("用户数据");
        let app=temp.path().join("Program Files/windrop");
        let paths=AppPaths::new(&data,&app);
        let id="org.windrop.sample.folder-drop";
        let plugin=paths.plugins.join(id);
        fs::create_dir_all(&plugin).unwrap();
        let identity=data.join("appleid/identity");
        fs::create_dir_all(&identity).unwrap();
        for name in ["certificate.der","key.pk8.der","validation_record.cms"]{
            fs::write(identity.join(name),b"fixture-not-a-real-identity").unwrap();
        }
        fs::write(identity.join("account.txt"),"qa@example.invalid").unwrap();
        let bom=|text:&str|format!("\u{feff}{text}");
        fs::write(plugin.join("plugin.json"),bom(include_str!("../../../../docs/plugins/folder-drop/plugin.json"))).unwrap();
        fs::write(app.join("modules.json"),bom(r#"{"modules":["grid","localsend"]}"#)).unwrap();
        fs::write(&paths.history,bom(r#"[{"Peer":"历史设备","Name":"测试文件","Bytes":42}]"#)).unwrap();
        let before=json!({"DeviceName":"旧设备","AppleIdOn":true,"Receive":"contacts","DeviceView":"grid",
            "SaveFolder":"E:\\收件箱","PluginsOff":[id],"LegacyUnknown":{"v":7},
            "PluginSettings":{(id):{"old":"原值","existing":"obsolete"}}});
        fs::write(&paths.settings,bom(&before.to_string())).unwrap();
        let store=ModuleSettingsStore::new(data.join("module-settings"));
        fs::create_dir_all(store.folder()).unwrap();
        let path=store.folder().join(format!("{id}.json"));
        fs::write(&path,bom(r#"{"existing":"new","token":"dpapi:untouched"}"#)).unwrap();
        let cipher=NoopDpapiCipher;
        let repo=SettingsRepository(paths.settings.clone());
        let mut settings=repo.load().unwrap();
        assert_eq!(settings.device_name,"旧设备");
        assert!(store.migrate_from_settings(&mut settings,&cipher));
        repo.update(&json!({"PluginSettings":null,"DeviceNameFromPc":null,"DeviceName":"新设备"})).unwrap();
        let after=SettingsRepository(paths.settings.clone()).load().unwrap();
        assert_eq!(after.device_name,"新设备");
        assert!(after.apple_id_on && after.receive=="contacts");
        assert_eq!(after.device_view,"grid");
        assert_eq!(after.save_folder,"E:\\收件箱");
        assert_eq!(after.plugins_off,[id]);
        assert_eq!(repo.document().unwrap()["LegacyUnknown"]["v"],7);
        assert_eq!(TransferHistory::load(&paths.history)[0].peer,"历史设备");
        assert_eq!(PluginHost::load(&paths.plugins).engines.len(),1);
        assert_eq!(load_enabled_modules(&app.join("modules.json")).installed_views(),["grid"]);
        assert_eq!(store.load(id,&cipher)["old"],"原值");
        assert_eq!(store.load(id,&cipher)["existing"],"new");
        assert!(fs::read_to_string(&path).unwrap().contains("dpapi:untouched"));
        assert!(AppleIdentity::present(&data.join("appleid")));
        assert_eq!(AppleIdentity::account(&data.join("appleid")),"qa@example.invalid");
        fs::write(&path,b"{broken").unwrap();
        assert!(store.save(id,"key","value",false,&cipher).is_err());
        assert_eq!(fs::read(&path).unwrap(),b"{broken");
        let mut old:Settings=serde_json::from_value(before).unwrap();
        assert!(!store.migrate_from_settings(&mut old,&cipher));
        assert!(old.plugin_settings.is_some());
    }
}
