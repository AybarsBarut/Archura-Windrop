// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::commands::packs;
use windrop_core::store::StoreCatalog;
use std::{fs, io::Write, path::PathBuf};

fn package(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
        let name = s.to_ascii_lowercase();
        name.ends_with(".windroptheme") || name.ends_with(".windroptheme.json")
    })
}
fn files(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ty| ty.is_file()) && package(&e.path()))
        .map(|e| e.path())
        .collect();
    files.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    files
}
pub(super) fn discover(folder: &Path) -> Vec<Value> {
    let mut all = crate::skin::builtins();
    let mut custom = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in files(folder) {
        let Ok(mut t) = packs::load(&path) else {
            continue;
        };
        if !seen.insert(crate::skin::id(&t).to_ascii_lowercase()) {
            continue;
        }
        // Snapshots carry palette data, not megabytes of encoded art/fonts.
        if let Some(obj) = t.as_object_mut() {
            obj.retain(|k, _| {
                matches!(
                    k.as_str(),
                    "id" | "order"
                        | "kind"
                        | "name"
                        | "mode"
                        | "base"
                        | "colors"
                        | "light"
                        | "dark"
                        | "accent"
                        | "swatch"
                        | "version"
                        | "geometry"
                        | "chrome"
                        | "layout"
                        | "metrics"
                        | "framedCards"
                        | "colourful"
                        | "brandMark"
                        | "skinStep"
                        | "shadowScale"
                        | "shape"
                        | "radar"
                        | "art"
                        | "icons"
                        | "iconScale"
                        | "images"
                        | "text"
                        | "motion"
                        | "editable"
                        | "_source"
                        | "_warnings"
                )
            });
        }
        t["_custom"] = json!(true);
        custom.push(t);
    }
    custom.sort_by_cached_key(|t| crate::skin::title(t).to_lowercase());
    all.extend(custom);
    all
}
fn install(folder: &Path, path: &Path, expected: Option<(&str, &str)>) -> Result<String, String> {
    if !package(path) {
        return Err(L::t("theme.err.badExt"));
    }
    let (bytes, t) = packs::read_pack(path)?;
    let id = crate::skin::id(&t);
    if let Some((key, version)) = expected {
        if key != id || t["version"] != version {
            return Err(L::t("store.theme.mismatch"));
        }
    }
    fs::create_dir_all(folder).map_err(err)?;
    let dest = folder.join(format!("{id}.windroptheme"));
    if dest.exists()
        && !packs::validate(&dest).is_ok_and(|v| crate::skin::id(&v).eq_ignore_ascii_case(id))
    {
        return Err(L::t("theme.err.exists"));
    }
    let mut f = tempfile::NamedTempFile::new_in(folder).map_err(err)?;
    f.write_all(&bytes).map_err(err)?;
    f.as_file().sync_all().map_err(err)?;
    f.persist(dest).map_err(err)?;
    Ok(id.into())
}
fn uninstall(folder: &Path, id: &str) -> Result<(), String> {
    // Take paths only from validated local manifests, never from the caller.
    let targets: Vec<_> = files(folder)
        .into_iter()
        .filter(|path| {
            packs::validate(path).is_ok_and(|p| crate::skin::id(&p).eq_ignore_ascii_case(id))
        })
        .collect();
    if targets.is_empty() {
        return Err(L::t("theme.err.notFound"));
    }
    for path in targets {
        fs::remove_file(path).map_err(err)?
    }
    Ok(())
}
impl Desktop {
    fn theme_folder(&self) -> PathBuf {
        self.core.paths().settings.with_file_name("themes")
    }
    fn themes_enabled(&self) -> bool {
        self.core.paths().plugins.parent().is_some_and(|root| {
            load_enabled_modules(&root.join("modules.json")).has(Modules::THEMES)
        })
    }
    pub(super) fn themes(&self) -> Vec<Value> {
        if self.themes_enabled() {
            discover(&self.theme_folder())
        } else {
            Vec::new()
        }
    }
    /// Theme authoring for the assistant. It reaches theme files and nothing else.
    pub(super) fn theme_tool(&self, name: &str, args: &Value) -> Result<Value, &'static str> {
        if !self.themes_enabled() {
            return Err("themes_off");
        }
        let folder = self.theme_folder();
        let find = |id: &str| {
            self.themes()
                .into_iter()
                .find(|t| crate::skin::id(t).eq_ignore_ascii_case(id))
                .ok_or("unknown_theme")
        };
        let accent = || self.core.settings().map(|s| s.accent).map_err(|_| "settings_unavailable");
        let select = |id: &str| {
            self.core.update_settings(&json!({"Accent":id})).map_err(|_| "save_failed")
        };
        match name {
            "theme_list" => Ok(json!({"current":accent()?,"themes":self.themes().iter().map(|t| {
                json!({"id":t["id"],"name":t["name"],"installed":t["_custom"] == true,"editable":t["editable"] == true})
            }).collect::<Vec<_>>()})),
            "theme_get" => {
                let t = find(args["id"].as_str().ok_or("invalid_request")?)?;
                let mut files = t["_source"]
                    .as_str()
                    .map(|p| packs::resources(Path::new(p)))
                    .unwrap_or_default();
                let mut manifest = match files.remove("theme.json") {
                    Some(raw) => serde_json::from_slice(raw.strip_prefix(&[239, 187, 191]).unwrap_or(&raw))
                        .map_err(|_| "unknown_theme")?,
                    None => t,
                };
                if let Some(obj) = manifest.as_object_mut() {
                    obj.retain(|k, _| !k.starts_with('_'));
                }
                let mut names: Vec<_> = files.into_keys().collect();
                names.sort();
                let reply = json!({"theme":manifest,"files":names});
                if reply.to_string().len() > 60_000 { Err("theme_too_large") } else { Ok(reply) }
            }
            "theme_check" => {
                let bytes = serde_json::to_vec(&args["theme"]).map_err(|_| "invalid_request")?;
                match packs::check(&bytes) {
                    Ok(t) => {
                        let mut notes: Vec<Value> = t["_warnings"].as_array().cloned().unwrap_or_default();
                        notes.extend(crate::parts::lint(&t).into_iter().map(Value::from));
                        Ok(json!({"usable":true,"notes":notes,"contrast":crate::skin::contrast(&t),
                            "about":"Notes name fields that will be skipped. Contrast is advice. Neither stops the theme."}))
                    }
                    Err(e) => Ok(json!({"usable":false,"reason":e})),
                }
            }
            "theme_apply" => {
                let mut t = args["theme"].clone();
                if !t.is_object() {
                    return Err("invalid_theme");
                }
                let id = t["id"].as_str().filter(|id| packs::allowed(id)).ok_or("theme_id")?.to_owned();
                let old = find(&id).ok();
                // Only a theme made here may be rewritten here.
                if old.as_ref().is_some_and(|o| o["editable"] != true) {
                    return Err("theme_taken");
                }
                t["editable"] = json!(true);
                if t["schemaVersion"].is_null() {
                    t["schemaVersion"] = json!(3);
                }
                let previous = accent()?;
                fs::create_dir_all(&folder).map_err(|_| "save_failed")?;
                let tmp = tempfile::tempdir().map_err(|_| "save_failed")?;
                let pack = tmp.path().join("edit.windroptheme");
                // Pictures the user imported stay with the theme.
                let files = old
                    .and_then(|o| o["_source"].as_str().map(|p| packs::resources(Path::new(p))))
                    .unwrap_or_default();
                theme_edit::save(&t, files, &pack).map_err(|_| "save_failed")?;
                let checked = packs::validate(&pack).map_err(|_| "invalid_theme")?;
                install(&folder, &pack, None).map_err(|_| "save_failed")?;
                select(&id)?;
                let mut notes: Vec<Value> = checked["_warnings"].as_array().cloned().unwrap_or_default();
                notes.extend(crate::parts::lint(&t).into_iter().map(Value::from));
                Ok(json!({"applied":id,"previous":previous,"notes":notes,"verified":accent()? == id,
                    "undo":"theme_select with the previous id"}))
            }
            "theme_select" => {
                let id = args["id"].as_str().ok_or("invalid_request")?;
                let t = find(id)?;
                let previous = accent()?;
                select(crate::skin::id(&t))?;
                Ok(json!({"applied":t["id"],"previous":previous,"verified":accent()? == crate::skin::id(&t)}))
            }
            _ => Err("unknown_action"),
        }
    }
    pub(super) async fn theme_action(&self, name: &str, args: &Value) -> Reply {
        let folder = self.theme_folder();
        if !self.themes_enabled() {
            return Err(L::t("theme.err.moduleRequired"));
        }
        let id = match name {
            "open_themes" => {
                fs::create_dir_all(&folder).map_err(err)?;
                std::process::Command::new("explorer.exe")
                    .arg(folder)
                    .spawn()
                    .map_err(err)?;
                return Ok(Value::Null);
            }
            "remove_custom_theme" => {
                let key = args["id"].as_str().ok_or_else(|| L::t("theme.err.missingId"))?;
                let current = self.core.settings().map_err(err)?.accent;
                uninstall(&folder, key)?;
                if current.eq_ignore_ascii_case(key) {
                    String::new()
                } else {
                    current
                }
            }
            "install_store_theme" => {
                let v = &args["entry"];
                let entry = self
                    .catalog
                    .lock()
                    .unwrap()
                    .themes
                    .iter()
                    .find(|e| {
                        packs::allowed(&e.id)
                            && v["id"] == e.id
                            && v["sha256"] == e.sha256
                            && v["version"] == e.version
                    })
                    .cloned()
                    .ok_or_else(|| L::t("theme.err.refreshStore"))?;
                let tmp = tempfile::tempdir().map_err(err)?;
                let path = StoreCatalog::download_theme(&entry, tmp.path(), None)
                    .await
                    .ok_or_else(|| L::t("theme.err.downloadFailed"))?;
                install(&folder, &path, Some((&entry.id, &entry.version)))?
            }
            "import_theme_dialog" => {
                let Some(f) = rfd::AsyncFileDialog::new()
                    .add_filter("Windrop", &["windroptheme", "json"])
                    .pick_file()
                    .await
                else {
                    return Ok(Value::Null);
                };
                install(&folder, f.path(), None)?
            }
            "theme_asset" => {
                // Settings may be showing a theme that has not been saved yet.
                let accent = match args["theme"].as_str() {
                    Some(id) => id.to_owned(),
                    None => self.core.settings().map_err(err)?.accent,
                };
                let current = self
                    .themes()
                    .into_iter()
                    .find(|t| crate::skin::id(t).eq_ignore_ascii_case(&accent))
                    .ok_or_else(|| L::t("theme.err.notFound"))?;
                let slot = args["slot"].as_str().ok_or_else(|| L::t("theme.err.missingFile"))?;
                fs::create_dir_all(&folder).map_err(err)?;
                let tmp = tempfile::tempdir().map_err(err)?;
                let pack = theme_edit::change(
                    &folder,
                    &current,
                    slot,
                    args["path"].as_str().map(Path::new),
                    &tmp.path().join("edit.windroptheme"),
                )?;
                install(&folder, &pack, None)?
            }
            "theme_export" => {
                // Settings may be showing a theme that has not been saved yet.
                let accent = match args["theme"].as_str() {
                    Some(id) => id.to_owned(),
                    None => self.core.settings().map_err(err)?.accent,
                };
                let themes = self.themes();
                let source = themes
                    .iter()
                    .find(|t| crate::skin::id(t).eq_ignore_ascii_case(&accent))
                    .and_then(|t| t["_source"].as_str())
                    .ok_or_else(|| L::t("theme.err.notFound"))?;
                let Some(to) = rfd::AsyncFileDialog::new()
                    .add_filter("Windrop", &["windroptheme"])
                    .set_file_name(format!("{accent}.windroptheme"))
                    .save_file()
                    .await
                else {
                    return Ok(Value::Null);
                };
                fs::copy(source, to.path()).map_err(err)?;
                return Ok(Value::Null);
            }
            "theme_file" => install(
                &folder,
                Path::new(args["path"].as_str().ok_or_else(|| L::t("theme.err.missingFile"))?),
                None,
            )?,
            _ => return Err(L::t("theme.err.unknownAction")),
        };
        self.core
            .update_settings(&json!({"Accent":id}))
            .map_err(err)?;
        Ok(json!({"accent":id}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windrop_core::persistence::AppPaths;
    use zip::{ZipWriter, write::SimpleFileOptions};
    #[tokio::test]
    async fn upgrade_install_replace_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        let user = tmp.path().join("profile");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&user).unwrap();
        fs::write(app.join("modules.json"), br#"{"modules":["themes"]}"#).unwrap();
        let paths = AppPaths::new(&user, &app);
        fs::write(
            &paths.settings,
            b"\xef\xbb\xbf{\"Accent\":\"Old\",\"unknown\":27}",
        )
        .unwrap();
        let d = Desktop {
            plugin_ui: Mutex::default(),
        accounts: Default::default(),
            catalog: Default::default(),
            core: CoreRuntime::new(paths, vec![]),
            staged: Mutex::default(),
        };
        let folder = d.theme_folder();
        fs::create_dir_all(&folder).unwrap();
        let old = folder.join("legacy.windroptheme.json");
        let data = json!({"id":"old","schemaVersion":1,"accent":{"light":"#123456"}});
        fs::write(&old, format!("\u{feff}{data}")).unwrap();
        assert!(d.themes().iter().any(|v| v["id"] == "old"));
        let path = tmp.path().join("test.windroptheme");
        let pack = |id: &str, version: &str| {
            let mut zip = ZipWriter::new(fs::File::create(&path).unwrap());
            zip.start_file("theme.json", SimpleFileOptions::default())
                .unwrap();
            let manifest =
                json!({"schemaVersion":3,"id":id,"version":version,"accent":{"light":"#8102aa"}});
            zip.write_all(manifest.to_string().as_bytes()).unwrap();
            zip.finish().unwrap();
        };
        let args = json!({"path":path});
        pack("rose", "1");
        assert!(d.call("theme_file", &args).await.is_err());
        assert_eq!(d.core.settings().unwrap().accent, "Old");
        pack("pearl", "1");
        assert!(install(&folder, &path, Some(("pearl", "2"))).is_err());
        assert!(!folder.join("pearl.windroptheme").exists());
        for version in ["1", "2"] {
            pack("pearl", version);
            assert_eq!(
                d.call("theme_file", &args).await.unwrap()["accent"],
                "pearl"
            );
            assert_eq!(d.core.settings().unwrap().accent, "pearl");
            assert_eq!(
                fs::read(&path).unwrap(),
                fs::read(folder.join("pearl.windroptheme")).unwrap()
            );
            assert!(
                d.themes()
                    .iter()
                    .any(|v| v["id"] == "pearl" && v["version"] == version)
            );
        }
        assert!(
            d.call("remove_custom_theme", &json!({"id":"../test"}))
                .await
                .is_err()
        );
        assert!(path.exists());
        d.call("remove_custom_theme", &json!({"id":"OLD"}))
            .await
            .unwrap();
        assert!(!old.exists());
        assert_eq!(d.core.settings().unwrap().accent, "pearl");
        d.call("remove_custom_theme", &json!({"id":"pearl"}))
            .await
            .unwrap();
        assert_eq!(d.core.settings().unwrap().accent, "");
        let doc: Value =
            serde_json::from_slice(&fs::read(&d.core.paths().settings).unwrap()).unwrap();
        assert_eq!(doc["unknown"], 27);
        assert_eq!(d.themes().len(), 9);

        // The assistant's tools: a bad field is reported, not fatal.
        let theme = json!({"id":"pixel","name":"Pixel","colors":{"Card":"nope("},
            "shape":{"all":{"corner":"step"},"typo":{}},"icons":{"settings":"gear"}});
        let check = d.theme_tool("theme_check", &json!({"theme":theme})).unwrap();
        assert_eq!(check["usable"], true);
        assert!(check["notes"].as_array().unwrap().len() >= 3, "{check}");
        let done = d.theme_tool("theme_apply", &json!({"theme":theme})).unwrap();
        assert_eq!((&done["applied"], &done["verified"]), (&json!("pixel"), &json!(true)));
        assert_eq!(d.theme_tool("theme_get", &json!({"id":"pixel"})).unwrap()["theme"]["shape"], theme["shape"]);
        assert_eq!(d.theme_tool("theme_apply", &json!({"theme":{"id":"rose"}})), Err("theme_id"));
        pack("store", "1");
        d.call("theme_file", &args).await.unwrap();
        assert_eq!(d.theme_tool("theme_apply", &json!({"theme":{"id":"store"}})), Err("theme_taken"));
        let back = d.theme_tool("theme_select", &json!({"id":"pixel"})).unwrap();
        assert_eq!(back["previous"], "store");
        assert_eq!(d.theme_tool("theme_select", &json!({"id":"../x"})), Err("unknown_theme"));
    }

    #[test]
    fn layout_validation_and_discovery_preserve_valid_fields() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("themes");
        fs::create_dir_all(&folder).unwrap();
        let write_pack = |name: &str, body: Value| {
            let p = tmp.path().join(name);
            fs::write(&p, body.to_string()).unwrap();
            p
        };
        let valid = write_pack(
            "studio.windroptheme",
            json!({
                "schemaVersion": 3,
                "id": "studio",
                "name": {"en": "Studio", "zh": "工作室"},
                "accent": {"light": "#10776D"},
                "layout": {
                    "rail": "right",
                    "header": "bottom",
                    "sections": ["files", "nearby", "recent"],
                    "gridColumns": 3,
                    "density": "compact"
                }
            }),
        );
        assert_eq!(install(&folder, &valid, None).unwrap(), "studio");
        let list = discover(&folder);
        let found = list.iter().find(|t| t["id"] == "studio").unwrap();
        assert_eq!(found["layout"]["rail"], "right");
        assert_eq!(found["layout"]["header"], "bottom");
        assert_eq!(found["layout"]["gridColumns"], 3);
        assert_eq!(found["layout"]["density"], "compact");
        assert_eq!(
            found["layout"]["sections"],
            json!(["files", "nearby", "recent"])
        );

        // A value that cannot be used costs that value and nothing else.
        for bad in [
            json!({"rail": "center"}),
            json!({"header": "left"}),
            json!({"density": "huge"}),
            json!({"gridColumns": 0}),
            json!({"gridColumns": 5}),
            json!({"gridColumns": "wide"}),
            json!({"sections": []}),
            json!({"sections": ["unknown"]}),
            json!({"unknownField": true}),
            json!("not-an-object"),
        ] {
            let p = write_pack(
                "bad.windroptheme",
                json!({"schemaVersion": 3, "id": "badlayout", "layout": bad,
                    "colors": {"Card": "#123456", "Text": "url(http://x)"}}),
            );
            let t = packs::validate(&p).unwrap();
            assert!(t["layout"].as_object().is_none_or(|l| l.is_empty()), "{bad}");
            assert_eq!(t["colors"]["Card"], "#123456");
            assert!(t["colors"]["Text"].is_null());
            assert!(t["_warnings"].as_array().unwrap().len() >= 2);
        }
    }
}
