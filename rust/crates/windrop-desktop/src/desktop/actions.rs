use super::*;
use windrop_core::modules::ModuleSettingsStore;
use std::path::PathBuf;
fn text<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args[key].as_str().ok_or_else(|| format!("{key} required"))
}
fn strings(v: &Value) -> Result<Vec<String>, String> {
    serde_json::from_value(v.clone()).map_err(err)
}
fn folder(path: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(err)?;
    std::process::Command::new("explorer.exe")
        .arg(path.canonicalize().map_err(err)?)
        .spawn()
        .map_err(err)?;
    Ok(())
}
impl Desktop {
    pub(super) fn patch(&self, app: &AppHandle, patch: &Value) -> Reply {
        let mut doc = json!({});
        for (key, val) in patch.as_object().ok_or("settings object required")? {
            let mut k = key.clone();
            k.get_mut(..1).ok_or("invalid key")?.make_ascii_uppercase();
            if k == "PluginSettings" {
                return Err("use the plugin settings store".into());
            }
            doc[k] = val.clone();
        }
        self.core.update_settings(&doc).map_err(err)?;
        let settings = self.core.settings().map_err(err)?;
        self.warm.store(settings.warm_standby, Ordering::Relaxed);
        if doc.get("Language").is_some() {
            L::use_lang(&settings.language);
            app.emit("nd://locale", self.locale()?).map_err(err)?;
        }
        if doc.get("StartWithWindows").is_some() || doc.get("Language").is_some() {
            native::register(&settings);
        }
        if doc.get("Accent").is_some() {
            let payload = self.theme()?;
            if let Some(t) = app.try_state::<theme::Active>() {
                *t.0.lock().unwrap() = theme::tokens(&payload);
                for w in app.webview_windows().values() {
                    theme::sync(app, w)
                }
                native::update(app, &self.core);
            }
            app.emit("nd://theme", payload).map_err(err)?;
        }
        Ok(json!({"saved":true,"hotkeyTaken":false}))
    }

    pub(super) async fn action(&self, app: &AppHandle, cmd: &str, a: &Value) -> Reply {
        let id = || text(a, "id");
        let service = || self.core.service_link().ok_or("service unavailable");
        let ssid = || text(a, "ssid");
        let queued = |ok| {
            if ok {
                Ok(Value::Null)
            } else {
                Err("service disconnected".to_string())
            }
        };
        if matches!(
            cmd,
            "add_staged_files" | "clear_staged_files" | "remove_staged_file"
        ) {
            self.transfers.lock().unwrap().cancel_defaults();
        }
        match cmd {
            key if key.starts_with("appleid_")||key.starts_with("mac_import_")||key.starts_with("xiaomi_lyra_")=>return self.account_action(cmd,a).await,
            "install_theme_file"|"remove_custom_theme"|"import_theme_dialog"|"install_store_theme"=>return self.theme_action(app,cmd,a).await,
            "get_settings_bundle"=>{self.fetch_cards().await;return self.bundle(app)},
            "select_manual_card"|"get_cards"|"mta_bluetooth_diagnostics"|"save_mta_diagnostics"|"run_diagnostic_report"|"start_windows_service"=>return self.radio_action(cmd,a).await,
            "open_url"=>{
                let url=text(a,"url")?;
                if !windrop_core::history::TransferHistory::is_web_url(url){return Err("invalid web URL".into())}
                std::process::Command::new("explorer.exe").arg(url).spawn().map_err(err)?;
            }
            "save_settings_patch"=>return self.patch(app,&a["patch"]),
            "select_language"=>return self.patch(app,&json!({"Language":text(a,"code")?})),
            "select_theme"=>return self.patch(app,&json!({"Accent":id()?})),
            "set_device_view"=>return self.patch(app,&json!({"DeviceView":text(a,"view")?})),
            "set_receive_mode"=>return self.patch(app,&json!({"Receive":text(a,"mode")?})),
            "set_discoverable"=>return self.patch(app,&json!({"Discoverable":a["on"]})),
            "set_finder_rect"=>return self.patch(app,&json!({"FinderLeft":a["left"],"FinderTop":a["top"],"FinderWidth":a["width"],"FinderHeight":a["height"]})),
            "skip_version"=>return self.patch(app,&json!({"SkipVersion":text(a,"version")?})),
            "set_relay_rules"=>{
                let rules=a["rules"].as_array().ok_or("rules required")?.iter().map(|p|json!({"From":p["from"],"To":p["to"]})).collect::<Vec<_>>();
                return self.patch(app,&json!({"RelayRules":rules}))
            }
            "set_builtin_modules"|"set_plugin_permission"|"fetch_store_catalog"|"install_store_plugin"|"update_all_plugins"|
            "remove_plugin"|"install_plugin_file"|"check_for_updates"|"download_and_install_update"=>return self.catalog_action(app,cmd,a).await,
            "get_plugin_settings"|"save_plugin_setting"=>{
                let store=ModuleSettingsStore::new(ModuleSettingsStore::default_folder());
                let cipher=windrop_win_platform::dpapi_cipher();
                if cmd=="get_plugin_settings"{return Ok(json!(store.load(id()?,cipher.as_ref())))}
                if text(a,"key")?.starts_with('$'){return Err("reserved key".into())}
                store.save(id()?,text(a,"key")?,text(a,"value")?,a["secret"]==true,cipher.as_ref()).map_err(err)?;
            }
            "toggle_plugin_enabled"=>{
                let plugin=id()?;
                let mut off=self.core.settings().map_err(err)?.plugins_off;
                off.retain(|v|v!=plugin);
                if a["enabled"]==false{off.push(plugin.to_string());}
                self.patch(app,&json!({"PluginsOff":off}))?;
                self.core.reload_plugins();
            }
            "select_quick_mode"=>return queued(service()?.set_mode(text(a,"mode")?).await),
            "wifi_scan"=>return queued(service()?.wifi_scan().await),
            "wifi_disconnect"=>return queued(service()?.wifi_disconnect().await),
            "wifi_forget"=>return queued(service()?.wifi_forget(ssid()?).await),
            "wifi_set_auto"=>return queued(service()?.wifi_auto(ssid()?,a["auto"]==true).await),
            "wifi_connect"=>return queued(service()?.wifi_connect(ssid()?,a["password"].as_str(),false).await),
            "browse_save_folder"=>return Ok(json!(rfd::AsyncFileDialog::new().pick_folder().await.map(|p|p.path().to_owned()))),
            "pick_files_to_send"=>return Ok(json!(rfd::AsyncFileDialog::new().pick_files().await.unwrap_or_default().iter().map(|f|f.path()).collect::<Vec<_>>())),
            "can_paste_clipboard"=>return Ok(json!(clipboard::can_paste_clipboard())),
            "paste_from_clipboard"=>return Ok(json!(clipboard::extract_clipboard_payload())),
            "add_staged_files"=>{
                let paths=strings(&a["paths"])?;
                let mut staged=self.staged.lock().unwrap();
                for path in paths{if !path.is_empty()&&!staged.contains(&path){staged.push(path);}}
            }
            "clear_staged_files"=>self.staged.lock().unwrap().clear(),
            "remove_staged_file"=>{
                let index=a["index"].as_u64().ok_or("invalid index")? as usize;
                let mut staged=self.staged.lock().unwrap();
                if index<staged.len(){staged.remove(index);}
            }
            "open_save_folder"=>folder(&self.core.settings().map_err(err)?.effective_save_folder())?,
            "open_themes_folder"=>folder(&self.core.paths().settings.with_file_name("themes"))?,
            "clear_history"=>self.core.save_history(&[]).map_err(err)?,
            "remove_history_item"|"copy_history_item"|"open_history_item"=>{
                let key=id()?;
                let mut items=self.core.history();
                let i=items.iter().position(|r|r.id==key).ok_or("history entry not found")?;
                let r=&items[i];
                if cmd=="remove_history_item"{
                    items.remove(i);self.core.save_history(&items).map_err(err)?;
                }else if cmd=="copy_history_item"{
                    let paths=r.paths.iter().map(PathBuf::from).collect::<Vec<_>>();
                    let result=clipboard::set_clipboard_dual(&paths,r.is_link().then_some(&r.url),r.is_received());
                    if !result.ok{return Err(result.error);}
                }else{
                    let mut explorer=std::process::Command::new("explorer.exe");
                    if r.is_link(){explorer.arg(&r.url);}else{
                        let p=PathBuf::from(r.primary_path()).canonicalize().map_err(err)?;
                        explorer.arg(format!("/select,{}",p.display()));
                    }
                    explorer.spawn().map_err(err)?;
                }
            }
            _=>{
                let result=self.transfers.lock().unwrap().command(self,cmd,a);
                self.publish(app)?;
                return result
            }
        }
        self.publish(app)?;
        Ok(Value::Null)
    }
}
