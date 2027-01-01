use super::*;
use windrop_core::{
    history::TransferHistory,
    modules::{sanitize_dialog_text, ModuleDialog, ModuleDialogGate},
};
use windrop_win_shell::{
    contract::{ShellPluginMenuGroup, ShellPluginMenuItem, ToastPayload},
    toast::show_toast,
};
use std::{
    collections::{BTreeMap, HashSet},
    time::Instant,
};
#[derive(Default)]
pub(super) struct PluginUi {
    bars: BTreeMap<String, Value>,
    peers: BTreeMap<String, Value>,
    trays: BTreeMap<String, ShellPluginMenuGroup>,
    gates: HashMap<String, ModuleDialogGate>,
    pending: Option<Value>,
}
fn now() -> i64 {
    static EPOCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as i64
}
fn string<'a>(a: &'a Value, k: &str) -> &'a str {
    a[k].as_str().unwrap_or_default()
}
fn line(a: &Value, k: &str, n: usize) -> String {
    sanitize_dialog_text(string(a, k).trim(), n, false)
}
fn flag(a: &Value, k: &str, default: bool) -> Result<bool, String> {
    if a[k].is_null() {
        Ok(default)
    } else {
        a[k].as_bool().ok_or_else(|| format!("invalid {k}"))
    }
}
fn actions(a: &Value, max: usize, bar: bool) -> Result<Vec<Value>, String> {
    if a.is_null() {
        return Ok(vec![]);
    }
    let list = a
        .as_array()
        .filter(|v| v.len() <= max)
        .ok_or("invalid action count")?;
    let mut seen = HashSet::new();
    list.iter().map(|item|{
        let id=string(item,"id");
        let label=line(item,"label",if bar{24}else{32});
        if label.is_empty()||id.is_empty()||id.len()>32||!id.bytes().all(|c|c.is_ascii_alphanumeric()||b"_.-".contains(&c))||!seen.insert(id){return Err("invalid action".into())}
        Ok(json!({"id":id,"label":label,"enabled":flag(item,"enabled",true)?,"primary":flag(item,"primary",false)?,"checked":flag(item,"checked",false)?}))
    }).collect()
}
impl PluginUi {
    pub fn snapshot(&self) -> (Vec<Value>, Value) {
        (self.bars.values().cloned().collect(), json!(self.peers))
    }
    pub fn tray(&self) -> Vec<ShellPluginMenuGroup> {
        self.trays.values().cloned().collect()
    }
    pub fn dialog(&self) -> Option<Value> {
        self.pending.clone()
    }
    #[allow(dead_code)]
    pub fn retain_granted(&mut self, plugins:&[Value]){
        let ok=|protocol:&str,perm:&str|plugins.iter().any(|p|
            p["enabled"]==true && p["id"]==protocol.trim_start_matches("plugin:") &&
            p["grantedPermissions"].as_array().is_some_and(|items|items.iter().any(|v|v==perm)));
        self.bars.retain(|id,_|ok(id,"ui-bar"));
        self.trays.retain(|id,_|ok(id,"ui-menu"));
        self.peers.retain(|id,_|ok(id,"ui-menu"));
        if let Some(id)=self.pending.as_ref().map(|v|string(v,"pluginId").to_string()).filter(|id|!ok(id,"dialog")){
            self.pending=None;
            if let Some(gate)=self.gates.get(&id){gate.leave(now(),false);}
        }
    }
    pub fn clear(&mut self, protocol: &str) {
        self.bars.remove(protocol);
        self.peers.remove(protocol);
        self.trays.remove(protocol);
        if self
            .pending
            .as_ref()
            .is_some_and(|v| v["pluginId"] == protocol)
        {
            self.pending = None;
            if let Some(gate) = self.gates.get(protocol) {
                gate.leave(now(), false);
            }
        }
    }
    fn set_bar(&mut self, protocol: &str, who: &str, a: &Value) -> Result<(), String> {
        let visible = flag(a, "visible", true)?;
        if !visible {
            self.bars.remove(protocol);
            return Ok(());
        }
        let text = line(a, "text", 80);
        let tone = line(a, "tone", 16).to_ascii_lowercase();
        if !matches!(tone.as_str(), "" | "neutral" | "ok" | "warn" | "error") {
            return Err("invalid tone".into());
        }
        let items = actions(&a["actions"], 3, true)?;
        if text.is_empty() && items.is_empty() {
            self.bars.remove(protocol);
        } else {
            self.bars.insert(protocol.into(),json!({"pluginId":protocol,"pluginName":who,"text":text,"tone":if tone.is_empty(){"neutral"}else{&tone},"actions":items}));
        }
        Ok(())
    }
    fn set_menu(&mut self, protocol: &str, who: &str, a: &Value) -> Result<(), String> {
        let peers = actions(&a["peer"], 4, false)?;
        let tray = actions(&a["tray"], 3, false)?;
        let items = tray
            .iter()
            .map(|v| ShellPluginMenuItem {
                id: string(v, "id").into(),
                label: string(v, "label").into(),
                enabled: v["enabled"] == true,
                checked: v["checked"] == true,
            })
            .collect();
        self.trays.insert(
            protocol.into(),
            ShellPluginMenuGroup {
                plugin_id: protocol.into(),
                display_name: who.into(),
                items,
            },
        );
        self.peers.insert(protocol.into(), json!(peers));
        Ok(())
    }
}
impl Desktop {
    pub(super) fn plugin_action(&self, a: &Value) -> Reply {
        let protocol = string(a, "pluginId");
        if !protocol.starts_with("plugin:") {
            return Err("missing module protocol".into());
        }
        let action = string(a, "actionId");
        let source = string(a, "source");
        let ui = self.plugin_ui.lock().unwrap();
        let ok = match source {
            "tray" => ui
                .trays
                .get(protocol)
                .is_some_and(|group| group.items.iter().any(|i| i.id == action && i.enabled)),
            "bar" | "peer" => {
                let list = if source == "bar" {
                    ui.bars.get(protocol).map(|v| &v["actions"])
                } else {
                    ui.peers.get(protocol)
                };
                list.and_then(Value::as_array)
                    .is_some_and(|v| v.iter().any(|i| i["id"] == action && i["enabled"] == true))
            }
            _ => false,
        };
        if !ok {
            return Err("action is unavailable".into());
        }
        drop(ui);
        self.core.protocol(
            "plugin.action",
            &json!({"protocol":protocol,"source":source,"id":action,"peer":a["peerId"]}),
        )
    }
    pub(super) async fn answer_plugin_dialog(&self, a: &Value) -> Reply {
        let id = string(a, "dialogId");
        let index = a["buttonIndex"].as_i64().unwrap_or(-1);
        let pending = {
            let mut ui = self.plugin_ui.lock().unwrap();
            let v = ui
                .pending
                .as_ref()
                .filter(|v| v["dialogId"] == id)
                .ok_or("expired dialog")?;
            if index < -1 || index >= v["buttons"].as_array().map_or(0, Vec::len) as i64 {
                return Err("unknown button".into());
            }
            let v = ui.pending.take().unwrap();
            if let Some(gate) = ui.gates.get(string(&v, "pluginId")) {
                gate.leave(now(), index >= 0);
            }
            v
        };
        let protocol = string(&pending, "pluginId");
        let input = pending["input"]["maxLength"]
            .as_u64()
            .map(|max| line(a, "inputValue", max.min(200) as usize));
        let result = self.core.protocol(
            "plugin.reply",
            &json!({"protocol":protocol,"id":id,"ok":true,"button":index,"text":input}),
        );
        if a["blocked"] == true {
            self.store_action("set_plugin_permission",&json!({"id":protocol.trim_start_matches("plugin:"),"perm":"dialog","allowed":false})).await?;
        }
        result
    }
    pub(super) async fn dispatch_plugin_call(&self, frame: &Value, show: impl FnOnce(Value) -> Result<(), String>) {
        let protocol = string(frame, "protocol");
        let Some(plugin) = protocol.strip_prefix("plugin:") else {
            return;
        };
        let data = &frame["data"];
        let id = string(data, "id");
        let call = string(data, "name");
        let a = &data["args"];
        let result:Result<Option<Value>,String>=async{
            let p=self.installed()?.into_iter().find(|p|p["id"]==plugin&&p["enabled"]==true).ok_or("inactive module")?;
            let permission=windrop_core::plugin_host::call_required_permission(call).ok_or("unknown call")?;
            if !p["grantedPermissions"].as_array().is_some_and(|v|v.iter().any(|item|item==permission)){return Err("permission denied".into())}
            let who=string(&p,"name");
            match call{
                "set_bar"=>self.plugin_ui.lock().unwrap().set_bar(protocol,who,a)?,
                "set_menu"=>self.plugin_ui.lock().unwrap().set_menu(protocol,who,a)?,
                "notify"=>{
                    let title=line(a,"title",64);
                    if title.is_empty(){return Err("title required".into())}
                    if let Some(e)=show_toast(&ToastPayload::Plugin{plugin:who.into(),title,body:line(a,"text",256)}){return Err(e)}
                }
                "clipboard"=>{
                    let text=string(a,"text").trim().chars().take(65536).collect::<String>();
                    if text.is_empty(){return Err("text required".into())}
                    clipboard::set_clipboard_text(&text)?;
                    show_toast(&ToastPayload::Plugin{plugin:who.into(),title:L::t("plugin.copied"),body:text.chars().take(80).collect()});
                }
                "read_clipboard"=>return Ok(Some(json!(clipboard::read_clipboard_text()?.chars().take(65536).collect::<String>()))),
                "open_url"=>{
                    let url=string(a,"url");
                    if !TransferHistory::is_web_url(url)||url.len()>2048{return Err("invalid URL".into())}
                    let prompt=L::f("plugin.openUrlAsk",&[&who,&url]);
                    let response=rfd::AsyncMessageDialog::new().set_title(who).set_description(prompt)
                        .set_buttons(rfd::MessageButtons::OkCancel).show().await;
                    if response!=rfd::MessageDialogResult::Ok{return Err("declined".into())}
                    std::process::Command::new("explorer.exe").arg(url).spawn().map_err(err)?;
                }
                "show_dialog"=>{
                    let dialog=ModuleDialog::parse_value(a).map_err(|e|e.0)?;
                    let init=json!({"kind":"module-dialog","dialogId":id,"pluginId":protocol,"pluginName":who,"version":p["version"],"author":p["author"],
                        "title":dialog.title,"message":dialog.text,"input":dialog.input,"permissions":[],"canBlock":true,
                        "buttons":dialog.buttons.iter().map(|b|json!({"label":b})).collect::<Vec<_>>()});
                    {
                        let mut ui=self.plugin_ui.lock().unwrap();
                        if ui.pending.is_some(){return Err("busy".into())}
                        ui.gates.entry(protocol.into()).or_default().enter(now())?;
                        ui.pending=Some(init.clone());
                    }
                    if let Err(e)=show(init){
                        self.plugin_ui.lock().unwrap().clear(protocol);return Err(e)
                    }
                    return Ok(None)
                }
                _=>return Err("unknown call".into())
            }
            Ok(Some(Value::Null))
        }.await;
        let reply = match result {
            Ok(None) => return,
            Ok(Some(text)) => json!({"protocol":protocol,"id":id,"ok":true,"text":text}),
            Err(error) => json!({"protocol":protocol,"id":id,"ok":false,"error":error}),
        };
        let _ = self.core.protocol("plugin.reply", &reply);
    }
}
