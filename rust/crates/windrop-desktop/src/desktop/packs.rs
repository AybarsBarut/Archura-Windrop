//! Theme packs are never extracted as executable content. Only admitted raster
//! resources are converted to data URLs, after checking compressed/decoded budgets.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use windrop_core::store::StoreCatalog;
use std::{
    collections::HashSet,
    fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};
include!("packs_shared.rs");
impl Desktop {
    fn pack_dir(&self) -> PathBuf {
        self.core.paths().settings.with_file_name("themes")
    }
    pub(super) fn custom_packs(&self) -> Vec<Value> {
        let mut list = vec![];
        let Ok(files) = fs::read_dir(self.pack_dir()) else {
            return list;
        };
        for entry in files.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(id) = name
                .strip_suffix(".windroptheme")
                .or_else(|| name.strip_suffix(".windroptheme.json"))
            else {
                continue;
            };
            if safe_id(id) && entry.file_type().is_ok_and(|t| t.is_file()) {
                if let Ok(pack) = validate(&path) {
                    if pack["id"] == id {
                        list.push(pack);
                    }
                }
            }
        }
        list.sort_by_key(|t| t["order"].as_i64().unwrap_or(100));
        list
    }
    pub(super) async fn theme_action(&self, app: &AppHandle, cmd: &str, a: &Value) -> Reply {
        let folder = self.pack_dir();
        if cmd == "remove_custom_theme" {
            let id = a["id"]
                .as_str()
                .filter(|v| safe_id(v))
                .ok_or("invalid custom theme")?;
            for suffix in [".windroptheme", ".windroptheme.json"] {
                let path = folder.join(format!("{id}{suffix}"));
                if path.is_file() {
                    fs::remove_file(path).map_err(err)?;
                }
            }
            if self.core.settings().map_err(err)?.accent == id {
                self.patch(app, &json!({"Accent":""}))?;
            }
            return Ok(Value::Null);
        }
        let tmp = tempfile::tempdir().map_err(err)?;
        let path = match cmd {
            "import_theme_dialog" => match rfd::AsyncFileDialog::new()
                .add_filter("Windrop", &["windroptheme", "json"])
                .pick_file()
                .await
            {
                Some(p) => p.path().to_owned(),
                None => return Ok(Value::Null),
            },
            "install_store_theme" => {
                let v = &a["entry"];
                let entry = self
                    .catalog
                    .lock()
                    .unwrap()
                    .themes
                    .iter()
                    .find(|e| v["id"] == e.id && v["sha256"] == e.sha256 && safe_id(&e.id))
                    .cloned()
                    .ok_or("refresh the theme catalog")?;
                StoreCatalog::download_theme(&entry, tmp.path(), None)
                    .await
                    .ok_or("theme download failed")?
            }
            _ => PathBuf::from(a["path"].as_str().ok_or("missing theme path")?),
        };
        let bytes = read_limit(fs::File::open(path).map_err(err)?, PACK)?;
        let pack = parse(&bytes)?;
        let id = pack["id"].as_str().ok_or("theme id required")?;
        if cmd == "install_store_theme"
            && (a["entry"]["id"] != id || a["entry"]["version"] != pack["version"])
        {
            return Err(L::t("store.theme.mismatch"));
        }
        if a["confirm"] == true {
            let prompt = L::f("store.installAsk", &[&id]);
            let answer = rfd::AsyncMessageDialog::new()
                .set_title("Windrop")
                .set_description(prompt)
                .set_buttons(rfd::MessageButtons::OkCancel)
                .show()
                .await;
            if answer != rfd::MessageDialogResult::Ok {
                return Ok(Value::Null);
            }
        }
        fs::create_dir_all(&folder).map_err(err)?;
        let mut file = tempfile::NamedTempFile::new_in(&folder).map_err(err)?;
        file.write_all(&bytes).map_err(err)?;
        file.persist(folder.join(format!("{id}.windroptheme")))
            .map_err(err)?;
        self.patch(app, &json!({"Accent":id}))?;
        Ok(json!(L::t("store.installed")))
    }
}
