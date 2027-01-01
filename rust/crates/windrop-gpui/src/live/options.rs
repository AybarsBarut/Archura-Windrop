// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_contracts::plugin_manifest::PluginSetting;
use windrop_core::{modules::ModuleSettingsStore, plugin_host::PluginHost};

impl Desktop {
    fn option_store(&self) -> ModuleSettingsStore {
        ModuleSettingsStore::new(self.core.paths().settings.with_file_name("module-settings"))
    }
    // Values are returned only to the local settings editor, never published to
    // tray snapshots, the online catalogue or other plugins.
    pub(super) fn installed_with_options(&self) -> Result<Vec<Value>, String> {
        let mut list = self.installed()?;
        let host = PluginHost::load(&self.core.paths().plugins);
        let store = self.option_store();
        let cipher = windrop_win_platform::dpapi_cipher();
        for plugin in &mut list {
            let Some(m) = host
                .engines
                .iter()
                .map(|p| &p.manifest)
                .find(|m| plugin["id"] == m.id)
            else {
                continue;
            };
            if m.settings.is_empty() {
                continue;
            }
            let stored = store.load(&m.id, cipher.as_ref());
            let values = windrop_win_platform::hooks::plugin_config_values(m, &stored);
            if let Some(rows) = plugin["settings"].as_array_mut() {
                for row in rows {
                    let Some(setting) = m.settings.iter().find(|s| s.key == row["key"]) else {
                        continue;
                    };
                    row["value"] = json!(PluginSetting::display_value(&values[&setting.key]));
                    row["maxLength"] = json!(setting.max_length);
                    row["min"] = json!(setting.min);
                    row["max"] = json!(setting.max);
                }
            }
        }
        Ok(list)
    }

    pub(super) fn save_option(&self, a: &Value, looking: bool) -> Reply {
        let host = PluginHost::load(&self.core.paths().plugins);
        let p = host
            .engines
            .iter()
            .find(|p| a["id"] == p.manifest.id)
            .ok_or_else(|| L::t("plugin.uninstalled"))?;
        let m = &p.manifest;
        let field = m
            .settings
            .iter()
            .find(|s| a["key"] == s.key && !s.key.starts_with('$'))
            .ok_or_else(|| L::t("plugin.settingMissing"))?;
        let raw = a["value"].as_str().ok_or_else(|| L::t("plugin.valueMissing"))?;
        let value = field.parse_stored(raw).ok_or_else(|| L::t("plugin.valueInvalid"))?;
        let normalized = PluginSetting::display_value(&value);
        let store = self.option_store();
        let cipher = windrop_win_platform::dpapi_cipher();
        let stored = store.load(&m.id, cipher.as_ref());
        if stored.get(&field.key) == Some(&normalized) {
            return Ok(Value::Null);
        }
        // Secrecy is declared by the installed manifest, not by the caller.
        store
            .save(
                &m.id,
                &field.key,
                &normalized,
                field.kind == "secret",
                cipher.as_ref(),
            )
            .map_err(err)?;
        let protocol = p.protocol_name();
        if self.core.status()["protocols"]
            .as_array()
            .is_some_and(|v| v.iter().any(|n| n == &protocol))
        {
            return reload_saved(&protocol, looking, |method, args| {
                self.core.protocol(method, args)
            });
        }
        Ok(Value::Null)
    }
}

// Persistence already succeeded. A restart failure must not roll the
// editor back to an obsolete value while the new value remains on disk.
fn reload_saved(
    protocol: &str,
    looking: bool,
    mut call: impl FnMut(&str, &Value) -> Reply,
) -> Reply {
    let args = json!({"protocol":protocol});
    let result = (|| {
        call("protocol.stop", &args)?;
        call("protocol.start", &args)?;
        if looking {
            call("protocol.look", &json!({"protocol":protocol,"on":true}))?;
        }
        Ok::<(), String>(())
    })();
    Ok(match result {
        Ok(()) => Value::Null,
        Err(error) => json!({"warning": L::f("plugin.savedReloadFailed", &[&error])}),
    })
}

#[cfg(test)]
#[test]
fn restarting_after_save_restores_discovery_only_while_visible() {
    for looking in [true, false] {
        let mut log = Vec::new();
        let reply = reload_saved("plugin:test", looking, |method, args| {
            assert_eq!(args["protocol"], "plugin:test");
            if method == "protocol.look" {
                assert_eq!(args["on"], true);
            }
            log.push(method.to_string());
            Ok(Value::Null)
        })
        .unwrap();
        assert_eq!(reply, Value::Null);
        assert_eq!(log[..2], ["protocol.stop", "protocol.start"]);
        assert_eq!(
            log.get(2).map(String::as_str),
            looking.then_some("protocol.look")
        );
    }
    let reply = reload_saved("plugin:test", true, |_, _| Err("offline".into())).unwrap();
    assert!(reply["warning"].as_str().unwrap().contains("offline"));
}

#[cfg(test)]
#[test]
#[ignore = "requires pinned signed index and packages in WINDROP_STORE_QA"]
fn signed_store_roundtrip() {
    use windrop_core::{
        persistence::AppPaths, platform_hooks::NoopPluginPlatformHooks,
        plugin_installer::PluginInstaller, store::StoreCatalog,
    };
    use std::fs;
    let src = std::path::PathBuf::from(std::env::var_os("WINDROP_STORE_QA").unwrap());
    let index = StoreCatalog::verify_official_index(
        &fs::read(src.join("index.json")).unwrap(),
        &fs::read_to_string(src.join("index.json.sig")).unwrap(),
        None,
    )
    .unwrap();
    assert!(index.problems.is_empty(), "{:?}", index.problems);
    assert!(!index.entries.is_empty());
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let user = tmp.path().join("user");
    fs::create_dir_all(&user).unwrap();
    let paths = AppPaths::new(&user, &app);
    let mut count = 0;
    for e in &index.entries {
        let pkg = src.join(format!("{}.zip", e.manifest.id));
        assert!(e.reviewed);
        assert_eq!(fs::metadata(&pkg).unwrap().len(), e.size);
        assert_eq!(
            PluginInstaller::file_sha256(&pkg)
                .unwrap()
                .to_ascii_lowercase(),
            e.sha256.to_ascii_lowercase()
        );
        let m = PluginInstaller::read_manifest(&pkg).unwrap();
        assert_eq!(m.settings, e.manifest.settings);
        assert_eq!(m.id, e.manifest.id);
        PluginInstaller::install(
            &pkg,
            &e.sha256,
            Some(&e.source),
            true,
            &paths.plugins,
            &NoopPluginPlatformHooks,
        )
        .unwrap();
        println!("signed {} {} fields={}", m.id, m.version, m.settings.len());
    }
    let probes: Vec<_> = index
        .entries
        .iter()
        .map(|_| Arc::new(super::plugin_tests::Probe::default()))
        .collect();
    let specs = index
        .entries
        .iter()
        .zip(&probes)
        .map(|(e, p)| super::plugin_tests::fake_spec(&e.manifest.id, p.clone()))
        .collect();
    let d = Desktop {
        plugin_ui: Mutex::default(),
        accounts: Default::default(),
        catalog: Default::default(),
        core: CoreRuntime::new(AppPaths::new(&user, &app), vec![]),
        staged: Mutex::default(),
    };
    for e in &index.entries {
        let m = &e.manifest;
        let rows = d.installed_with_options().unwrap();
        let fields = rows.iter().find(|p| p["id"] == m.id).unwrap()["settings"]
            .as_array()
            .unwrap();
        assert_eq!(fields.len(), m.settings.len());
        for f in &m.settings {
            let row = fields.iter().find(|p| p["key"] == f.key).unwrap();
            // Writing defaults back cannot detect a no-op save or a missing reader.
            let before = row["value"].as_str().unwrap();
            let value = match f.kind.as_str() {
                "secret" | "text" | "folder" => if before == "qa" { "qb" } else { "qa" }.to_owned(),
                "switch" => if before == "true" { "false" } else { "true" }.to_owned(),
                "choice" => f
                    .options
                    .iter()
                    .find(|o| o.value != before)
                    .expect("no alternative choice")
                    .value
                    .clone(),
                "number" => [f.min, f.max, Some(0.), Some(1.)]
                    .into_iter()
                    .flatten()
                    .map(|v| v.to_string())
                    .find(|v| v != before && f.parse_stored(v).is_some())
                    .expect("no alternative number"),
                kind => panic!("untested plugin setting type: {kind}"),
            };
            assert_ne!(before, value, "unchanged: {} {}", m.id, f.key);
            let args = json!({"id":m.id,"key":f.key,"value":value});
            d.save_option(&args, false)
                .unwrap_or_else(|err| panic!("{} {} {} {err}", m.id, f.key, f.kind));
            let cipher = windrop_win_platform::dpapi_cipher();
            let persisted = d.option_store().load(&m.id, cipher.as_ref());
            assert_eq!(persisted.get(&f.key), Some(&value), "disk: {}", f.key);
            let config = windrop_win_platform::hooks::plugin_config_values(m, &persisted);
            assert_eq!(
                config[&f.key],
                f.parse_stored(&value).unwrap(),
                "worker: {}",
                f.key
            );
            let fresh = d.installed_with_options().unwrap();
            let fresh = &fresh.iter().find(|p| p["id"] == m.id).unwrap()["settings"];
            let actual = &fresh
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["key"] == f.key)
                .unwrap()["value"];
            assert_eq!(actual, &json!(value), "{}", f.key);
            count += 1;
        }
    }
    println!("GPUI config read/write/reopen fields={count}");
    let d = Desktop {
        core: CoreRuntime::new(paths, specs),
        ..d
    };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for (e, probe) in index.entries.iter().zip(&probes) {
            super::plugin_tests::exercise(&d, &e.manifest.id, probe).await;
            println!(
                "{}: signed manifest + simulated worker bar/menu/dialog RPC OK",
                e.manifest.id
            );
        }
    });
}
