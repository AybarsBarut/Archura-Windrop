use super::*;
use windrop_core::modules::{load_enabled_modules, Modules};
pub(super) fn module_file() -> std::path::PathBuf {
    std::env::current_exe()
        .expect("executable path")
        .with_file_name("modules.json")
}
fn camel(input: Value) -> Value {
    match input {
        Value::Object(obj) => Value::Object(
            obj.into_iter()
                .map(|(mut key, val)| {
                    if let Some(first) = key.get_mut(..1) {
                        first.make_ascii_lowercase();
                    }
                    (key, camel(val))
                })
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.into_iter().map(camel).collect()),
        value => value,
    }
}
impl Desktop {
    pub(super) fn locale(&self) -> Reply {
        let code = L::code();
        Ok(json!({"code":code,"strings":L::strings_for(code)}))
    }
    pub(super) fn snapshot(&self) -> Reply {
        let settings = self.core.settings().map_err(err)?;
        let (bars, menus) = self.plugin_ui.lock().unwrap().snapshot();
        let (devices, looking, pulse, auto) = {
            let x = self.transfers.lock().unwrap();
            (
                x.devices(&settings),
                x.is_looking(),
                x.pulse,
                x.auto_status.clone(),
            )
        };
        let mut public = serde_json::to_value(&settings).map_err(err)?;
        if let Some(obj) = public.as_object_mut() {
            obj.remove("PluginSettings");
        }
        public["SaveFolder"] = json!(settings.effective_save_folder());
        let status = self.core.status();
        let service = &status["serviceState"];
        let raw = self
            .core
            .service_link()
            .and_then(|v| v.last_state())
            .unwrap_or_default();
        let air = match service["radio"].as_str() {
            Some("on") => "ready",
            Some(v) => v,
            None if self.core.lan_only() => "no_adapter",
            None => "service_stopped",
        };
        let (update, preview) = self
            .catalog
            .lock()
            .unwrap()
            .release
            .as_ref()
            .filter(|r| {
                settings.check_updates
                    && (!r.preview || settings.preview_updates)
                    && r.version.to_string() != settings.skip_version
            })
            .map(|r| (r.version.to_string(), r.preview))
            .unwrap_or_default();
        let modules = load_enabled_modules(&module_file());
        let active = settings.mta_on
            || settings.mta_v1_on
            || settings.local_send_on
            || settings.quick_share_on
            || settings.huawei_share_on
            || settings.xiaomi_share_on;
        Ok(json!({
            "model":{"status":air,"detail":"","looking":looking,"discoveryBeaconUnavailable":false,
            "contactsOnly":0,"radioOn":!matches!(air,"off"|"service_stopped"|"no_adapter"),"air":air,
            "mode":service["mode"].as_str().unwrap_or_default(),"modeChanging":service["modeChanging"]==true,
            "modeNotice":"","radioDeaf":service["deaf"]==true,"channel":service["channel"].as_u64().unwrap_or(0),
            "ssid":raw["ssid"].as_str().unwrap_or_default(),"update":update,"updatePreview":preview,
            "allow":settings.discoverable&&settings.receive!="off","mtaOn":settings.mta_on,
            "localSendOn":settings.local_send_on,"quickShareOn":settings.quick_share_on,
            "huaweiShareOn":settings.huawei_share_on,"xiaomiOn":settings.xiaomi_share_on,
            "relayOn":settings.relay_on,"otherProtocolOn":active,"savedPulseSeq":pulse},
            "settings":camel(public),"devices":devices,"defaultAuto":auto,"files":*self.staged.lock().unwrap(),
            "history":camel(json!(self.core.history())),"pluginBars":bars,"pluginPeerMenus":menus,
            "modules":{"managed":modules.is_managed(),"clashAuto":modules.clash_auto(),
            "enabled":modules.enabled_list(),"installedViews":modules.installed_views()},"isElevated":windrop_win_platform::uac::is_elevated()
        }))
    }
    pub(super) fn bundle(&self, app: &AppHandle) -> Reply {
        let (cards, models) = self.hardware();
        let snapshot = self.snapshot()?;
        let s = &snapshot["settings"];
        let enabled = load_enabled_modules(&module_file());
        let builtins = Modules::ALL
            .iter()
            .map(|id| {
                json!({"id":id,"name":id,"description":"",
            "installed":enabled.listed(id),"enabled":enabled.has(id),"experimental":false})
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"settings":s,"themes":self.themes(),"plugins":self.installed()?,"builtInModules":builtins,
        "relayRules":s["relayRules"],"defaultTargets":self.transfers.lock().unwrap().targets(&self.core.settings().map_err(err)?),"hardwareCards":cards,"hardwareModels":models,
        "appleIdentity":accounts::apple(),
        "xiaomiAccount":accounts::xiaomi(),
        "version":app.package_info().version.to_string(),"platform":"Windows","hotkeyDisplay":s["hotkeyKeys"]}),
        )
    }
    pub(super) fn publish(&self, app: &AppHandle) -> Result<(), String> {
        // No page to receive the event while resident in the tray. The next
        // app_ready reads a fresh projection, including history and modules.
        if app.webview_windows().is_empty() {
            return Ok(());
        }
        app.emit("nd://state", self.snapshot()?).map_err(err)
    }
}
