// Modified by Archura (2027) for Archura Windrop v2.0.0.
use super::*;
use windrop_contracts::plugin_manifest::{permissions, PluginManifest};
use windrop_core::{
    modules::{load_enabled_modules, ModuleSettingsStore, Modules},
    plugin_host::PluginHost,
    plugin_installer::PluginInstaller,
    store::{StoreCatalog, StoreEntry, ThemeEntry},
    updater,
};
use windrop_win_platform::{dpapi_cipher, uac};
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub(super) struct Catalog {
    packages: Vec<StoreEntry>,
    pub themes: Vec<ThemeEntry>,
    pub experiments: Vec<Value>,
    #[allow(dead_code)] // Used by the webview update controller only.
    pub(super) release: Option<updater::Release>,
}
fn localized(map: &BTreeMap<String, String>) -> String {
    PluginManifest::pick_text(map, L::code())
        .unwrap_or_default()
        .to_owned()
}
fn manifest(m: &PluginManifest) -> Value {
    json!({"id":m.id,"name":localized(&m.name),"description":localized(&m.description),
        "version":m.version,"author":m.publisher,"runtime":m.entry_type,"category":m.category,"homepage":m.homepage,"permissions":m.permissions})
}
fn denied(id: &str) -> Vec<String> {
    let store = ModuleSettingsStore::new(ModuleSettingsStore::default_folder());
    store
        .load(id, dpapi_cipher().as_ref())
        .get("$denied")
        .map(|v| {
            v.split(',')
                .map(str::trim)
                .filter(|p| permissions::OPTIONAL.contains(p))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
fn elevated(args: Vec<String>) -> Result<String, String> {
    let (success, detail) =
        uac::run_plugin_op_elevated(&std::env::current_exe().map_err(err)?, &args)?;
    if !success {
        return Err(detail.unwrap_or_else(|| "cancelled".into()));
    }
    Ok(detail.unwrap_or_else(|| L::t("store.installed")))
}
pub(super) fn cli(args: &[String]) -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(err)?;
    let root = exe.parent().ok_or("missing installation path")?;
    let (code, msg) = PluginInstaller::run_op(
        args,
        &root.join("plugins"),
        root,
        windrop_win_platform::plugin_platform_hooks().as_ref(),
    );
    println!("{msg}");
    Ok(code)
}
fn find_package(d: &Desktop, v: &Value) -> Result<StoreEntry, String> {
    d.catalog
        .lock()
        .unwrap()
        .packages
        .iter()
        .find(|p| {
            v["id"] == p.manifest.id
                && v["version"] == p.manifest.version
                && v["sha256"] == p.sha256
                && v["source"] == p.source
        })
        .cloned()
        .ok_or_else(|| "catalog entry changed; refresh the store".into())
}
async fn package_args(entry: &StoreEntry, folder: &Path) -> Result<Vec<String>, String> {
    if !ModuleSettingsStore::is_valid_id(&entry.manifest.id)
        || !entry
            .manifest
            .version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".+-_".contains(c))
    {
        return Err("invalid package name".into());
    }
    let file = StoreCatalog::download_entry(entry, folder, None)
        .await
        .ok_or("package download or verification failed")?;
    let m = PluginInstaller::read_manifest(&file)?;
    if m.id != entry.manifest.id
        || m.version != entry.manifest.version
        || m.permissions != entry.manifest.permissions
    {
        return Err("manifest mismatch".into());
    }
    Ok(vec![
        file.to_string_lossy().into_owned(),
        entry.sha256.clone(),
        entry.source.clone(),
        if entry.reviewed {
            "reviewed"
        } else {
            "unreviewed"
        }
        .into(),
    ])
}

impl Desktop {
    pub(super) fn installed(&self) -> Result<Vec<Value>, String> {
        let host = PluginHost::load(&self.core.paths().plugins);
        let settings = self.core.settings().map_err(err)?;
        let mut list = Vec::new();
        for p in host.engines {
            let m = &p.manifest;
            let mut item = manifest(m);
            let mut denied = denied(&m.id);
            if m.has_permission(permissions::ANCS) {
                let values = ModuleSettingsStore::new(ModuleSettingsStore::default_folder())
                    .load(&m.id, dpapi_cipher().as_ref());
                if !m.ancs_authorized(values.get(permissions::ANCS_GRANT).map(String::as_str)) {
                    denied.push(permissions::ANCS.to_owned());
                }
            }
            item["enabled"] = json!(!settings.plugins_off.contains(&m.id));
            item["grantedPermissions"] = json!(m
                .permissions
                .iter()
                .filter(|v| !denied.contains(v))
                .collect::<Vec<_>>());
            item["settings"]=json!(m.settings.iter().map(|s|json!({
                "key":s.key,"label":localized(&s.label),"description":localized(&s.hint),"type":s.kind,
                "default":s.default.as_ref().map(|v|v.as_str().map(str::to_owned).unwrap_or_else(||v.to_string())),
                "choices":s.options.iter().map(|opt|json!({"value":opt.value,"label":localized(&opt.label)})).collect::<Vec<_>>()
            })).collect::<Vec<_>>());
            list.push(item);
        }
        for (name, error) in host.broken {
            list.push(json!({"id":name,"name":name,"error":error,"enabled":false,"description":"","runtime":"",
                "version":"","author":"","permissions":[],"grantedPermissions":[],"settings":[]}));
        }
        Ok(list)
    }
    pub(super) async fn store_action(&self, cmd: &str, a: &Value) -> Reply {
        match cmd {
            "set_plugin_permission" => {
                let id = a["id"].as_str().ok_or("plugin required")?;
                let perm = a["perm"].as_str().ok_or("permission required")?;
                let allowed = a["allowed"].as_bool().ok_or("permission value required")?;
                let host = PluginHost::load(&self.core.paths().plugins);
                if !permissions::OPTIONAL.contains(&perm)
                    || !host
                        .engines
                        .iter()
                        .any(|p| p.manifest.id == id && p.manifest.has_permission(perm))
                {
                    return Err("permission not declared".into());
                }
                if perm == permissions::ANCS {
                    let module = host.engines.iter().find(|p| p.manifest.id == id)
                        .ok_or("unknown plugin")?;
                    let version = module.manifest.version.as_str();
                    if allowed && (a["version"].as_str() != Some(version) || version.is_empty()) {
                        return Err("confirm ANCS for this plugin version".into());
                    }
                    let store = ModuleSettingsStore::new(ModuleSettingsStore::default_folder());
                    if allowed {
                        store.save(id, permissions::ANCS_GRANT, version, true, dpapi_cipher().as_ref()).map_err(err)?;
                    } else {
                        store.remove(id, permissions::ANCS_GRANT).map_err(err)?;
                    }
                    self.core.reload_plugins();
                    return Ok(Value::Null);
                }
                let mut list = denied(id);
                list.retain(|v| v != perm);
                if !allowed {
                    list.push(perm.to_owned());
                }
                ModuleSettingsStore::new(ModuleSettingsStore::default_folder())
                    .save(
                        id,
                        "$denied",
                        &list.join(","),
                        false,
                        dpapi_cipher().as_ref(),
                    )
                    .map_err(err)?;
                self.core.reload_plugins();
                Ok(Value::Null)
            }
            "fetch_store_catalog" => {
                let sources: Vec<String> =
                    serde_json::from_value(a["sources"].clone()).map_err(err)?;
                let mut experiments=Vec::new();
                let (entries, themes, errors) = StoreCatalog::load_collect(&sources,"https://raw.githubusercontent.com/","https://api.github.com/",&mut experiments).await;
                let installed = self.core.plugins(None);
                let host=PluginHost::load(&self.core.paths().plugins);
                let mut updates=Vec::new();
                let version=windrop_core::WINDROP_COMPAT_VERSION.split('-').next().unwrap_or_default();
                for plugin in &host.engines{
                    let path=self.core.paths().plugins.join(&plugin.manifest.id).join(PluginInstaller::SOURCE_FILE);
                    let origin=std::fs::read(path).ok().and_then(|b|serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default();
                    let source=origin["source"].as_str().unwrap_or_default();
                    if let Some(entry)=windrop_core::modules::ModuleUpdates::find_update(&plugin.manifest,source,&entries,version){
                        if entry.reviewed || !source.is_empty(){
                            updates.push((entry.manifest.id.clone(),entry.sha256.clone(),entry.source.clone()));
                        }
                    }
                }
                let plugins = entries
                    .iter()
                    .map(|e| {
                        let mut item = manifest(&e.manifest);
                        item["reviewed"]=json!(e.reviewed);
                        item["update"]=json!(updates.iter().any(|(id,sha,src)|id==&e.manifest.id && sha==&e.sha256 && src==&e.source));
                        item["url"] = json!(e.download);
                        item["size"] = json!(e.size);
                        item["source"] = json!(e.source);
                        item["sha256"] = json!(e.sha256);
                        item["installedVersion"] = installed["plugins"]
                            .as_array()
                            .and_then(|v| v.iter().find(|m| m["id"] == e.manifest.id))
                            .map(|v| v["version"].clone())
                            .unwrap_or_default();
                        item
                    })
                    .collect::<Vec<_>>();
                let local = self.themes();
                let theme_list=themes.iter().map(|e|json!({"id":e.id,"name":e.name,"description":"","author":e.author,"version":e.version,
                    "url":e.download,"source":e.source,"sha256":e.sha256,"size":e.size,"previewUrl":e.preview,
                    "installed":local.iter().any(|t|t["id"]==e.id)})).collect::<Vec<_>>();
                let mut cache = self.catalog.lock().unwrap();
                cache.packages = entries;
                cache.themes = themes;
                cache.experiments=experiments.clone();
                let errors = errors
                    .into_iter()
                    .enumerate()
                    .map(|(i, msg)| (i.to_string(), msg))
                    .collect::<BTreeMap<_, _>>();
                Ok(json!({"plugins":plugins,"themes":theme_list,"experiments":experiments,"errors":errors}))
            }
            "install_store_plugin"
            | "update_all_plugins"
            | "remove_plugin"
            | "install_plugin_file"
            | "set_builtin_modules" => {
                let tmp = tempfile::tempdir().map_err(err)?;
                let mut ids = Vec::new();
                let before_modules = if cmd == "set_builtin_modules" {
                    let path = self.core.paths().plugins.with_file_name("modules.json");
                    Some(load_enabled_modules(&path))
                } else {
                    None
                };
                let args = match cmd {
                    "install_store_plugin" => {
                        let entry = find_package(self, &a["entry"])?;
                        let mut args = vec!["install".into()];
                        ids.push(entry.manifest.id.clone());
                        args.extend(package_args(&entry, tmp.path()).await?);
                        args
                    }
                    "update_all_plugins" => {
                        let mut args = vec!["update".into()];
                        for v in a["entries"].as_array().ok_or("entries required")? {
                            let entry = find_package(self, v)?;
                            ids.push(entry.manifest.id.clone());
                            args.extend(package_args(&entry, tmp.path()).await?);
                        }
                        args
                    }
                    "install_plugin_file" => {
                        let path = Path::new(a["path"].as_str().ok_or("package required")?);
                        let sha = PluginInstaller::file_sha256(path).map_err(err)?;
                        let m = PluginInstaller::read_manifest(path)?;
                        let prompt = format!(
                            "{}\n{}\n{}",
                            L::f("store.installAsk", &[&localized(&m.name)]),
                            L::t("store.unverified"),
                            m.permissions.join(", ")
                        );
                        let answer = rfd::AsyncMessageDialog::new()
                            .set_title("Windrop")
                            .set_description(prompt)
                            .set_buttons(rfd::MessageButtons::OkCancel)
                            .show()
                            .await;
                        if answer != rfd::MessageDialogResult::Ok {
                            return Ok(json!(""));
                        }
                        ids.push(m.id);
                        vec!["install".into(), path.to_string_lossy().into_owned(), sha]
                    }
                    "set_builtin_modules" => {
                        let modules: Vec<String> =
                            serde_json::from_value(a["modules"].clone()).map_err(err)?;
                        if before_modules.as_ref().is_some_and(|m| m.has(Modules::APPLE_ID_PLUS))
                            && !modules.iter().any(|id| id == Modules::APPLE_ID_PLUS)
                            && windrop_core::identity::is_tpm_profile(&windrop_core::appleid::AppleIdentity::default_out_dir())
                        {
                            return Err(L::t("aid.tpmSignOutFirst"));
                        }
                        vec!["modules".into(), modules.join(",")]
                    }
                    _ => {
                        let id = a["id"].as_str().ok_or("plugin required")?;
                        ids.push(id.to_owned());
                        vec!["remove".into(), id.to_owned()]
                    }
                };
                let change = if ids.is_empty() {
                    None
                } else {
                    Some(self.core.begin_plugin_change(&ids).await?)
                };
                let message = tokio::task::spawn_blocking(move || elevated(args))
                    .await
                    .map_err(err)??;
                if change.is_none() {
                    self.core.reload_plugins();
                }
                drop(change);
                if let Some(before) = before_modules {
                    let path = self.core.paths().plugins.with_file_name("modules.json");
                    let after = load_enabled_modules(&path);
                    let patch = module_change_settings_patch(&before, &after);
                    if patch != json!({}) {
                        self.core.update_settings(&patch).map_err(err)?;
                    }
                    if before.listed(Modules::CLASH) != after.listed(Modules::CLASH) {
                        let app = path.parent().ok_or("missing app folder")?.to_owned();
                        let enable = after.listed(Modules::CLASH);
                        if !enable || self.core.settings().map_err(err)?.clash_link != "off" {
                            let ok = tokio::task::spawn_blocking(move || {
                                use windrop_win_platform::clash_tun;
                                if enable { clash_tun::start_watcher(&app) }
                                else { clash_tun::stop_watcher(&app) }
                            }).await.map_err(err)?;
                            if !ok { return Err("Clash TUN watcher update failed".into()); }
                        }
                    }
                }
                Ok(json!(message))
            }
            _ => Err("unknown store command".into()),
        }
    }
}

fn module_change_settings_patch(
    before: &windrop_core::modules::EnabledModules,
    after: &windrop_core::modules::EnabledModules,
) -> Value {
    let mut patch = json!({});
    for (id, key) in [
        (Modules::APPLE_ID_PLUS, "AppleIdPlusOn"),
        (Modules::FINDER, "FinderLook"),
        (Modules::RELAY, "RelayOn"),
        (Modules::LOCAL_SEND, "LocalSendOn"),
        (Modules::QUICK_SHARE, "QuickShareOn"),
        (Modules::HUAWEI, "HuaweiShareOn"),
        (Modules::XIAOMI, "XiaomiShareOn"),
        (Modules::MTA, "MtaOn"),
        (Modules::MTA_V1, "MtaV1On"),
    ] {
        // A fresh account helper installation is not consent.
        if before.has(id) != after.has(id)
            && (!after.has(id) || id == Modules::APPLE_ID_PLUS || id == Modules::FINDER)
        {
            patch[key] = json!(false);
        }
    }
    patch
}

#[cfg(test)]
mod tests {
    use super::*;
    use windrop_core::modules::save_enabled_modules;

    fn modules_with(ids: &[&str]) -> windrop_core::modules::EnabledModules {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("modules.json");
        save_enabled_modules(&path, ids).expect("save modules");
        load_enabled_modules(&path)
    }

    #[test]
    fn removing_mta_or_mtav1_turns_off_matching_setting() {
        let before = modules_with(&["radar", "mta", "mtav1"]);
        let without_mtav1 = modules_with(&["radar", "mta"]);
        let without_mta = modules_with(&["radar", "mtav1"]);
        assert_eq!(
            module_change_settings_patch(&before, &without_mtav1),
            json!({"MtaV1On": false})
        );
        assert_eq!(
            module_change_settings_patch(&before, &without_mta),
            json!({"MtaOn": false})
        );
    }

    #[test]
    fn adding_mtav1_does_not_force_setting_off() {
        let before = modules_with(&["radar"]);
        let after = modules_with(&["radar", "mtav1"]);
        assert_eq!(module_change_settings_patch(&before, &after), json!({}));
    }
}
