// SPDX-License-Identifier: GPL-2.0-only
//! Resident middle-layer JSON-Lines daemon dispatcher (`windrop-cli daemon`).
//!
//! Allows the thin WPF UI shell (`RustCoreBridge.cs`) to drive `windrop-core`
//! over a single long-lived `stdin`/`stdout` JSON-Lines session without FFI
//! lifetime hazards.

use crate::persistence::AppPaths;
use crate::plugin_runtime;
use crate::runtime::CoreRuntime;
use crate::sandbox;
use crate::store;
use crate::system::{self, QuickMode};
use crate::updater::{self, NumericVersion};
use serde_json::{json, Value};
use std::path::Path;

pub struct DaemonState {
    runtime: CoreRuntime,
}

impl DaemonState {
    pub fn open() -> std::io::Result<Self> {
        Ok(Self {
            runtime: CoreRuntime::open()?,
        })
    }

    pub fn new(paths: AppPaths) -> Self {
        Self {
            runtime: CoreRuntime::new(paths, Vec::new()),
        }
    }

    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.runtime.subscribe()
    }

    pub async fn handle_ordered(&self, req: &Value) -> Value {
        let reply = self.handle_request(req);
        if req["method"] == "protocol.stop" && reply["ok"] == true {
            if let Some(name) = req["params"]["protocol"].as_str() {
                self.runtime.wait_stopped(name).await;
            }
        }
        reply
    }

    pub async fn shutdown(self) {
        self.runtime.shutdown().await;
    }

    /// Handles one JSON-Lines RPC request `{"id": ..., "method": "...", "params": {...}}`
    /// and returns a JSON response `{"id": ..., "ok": true/false, "result": ... | "error": ...}`.
    pub fn handle_request(&self, req: &Value) -> Value {
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        match self.dispatch(method, &params) {
            Ok(result) => json!({ "id": id, "ok": true, "result": result }),
            Err(err) => json!({ "id": id, "ok": false, "error": err }),
        }
    }

    fn dispatch(&self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "ping" => Ok(json!({ "pong": true, "version": env!("CARGO_PKG_VERSION") })),
            "quickshare.proxy" | "quickshare.peer" | "quickshare.nudge" | "plugin.reply" | "plugin.action" | "protocol.start"
            | "protocol.yield" | "protocol.stop" | "protocol.look" | "transfer.send"
            | "transfer.answer" | "transfer.cancel" => self.runtime.protocol(method, params),
            "runtime.status" => Ok(self.runtime.status()),
            "desktop.load" => self.runtime.desktop_settings().map_err(|e| e.to_string()),
            "desktop.save" => {
                self.runtime
                    .save_desktop(params)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"saved":true}))
            }
            "history.save" => {
                let items: Vec<crate::history::TransferRecord> =
                    serde_json::from_value(params["items"].clone()).map_err(|e| e.to_string())?;
                self.runtime
                    .save_history(&items)
                    .map_err(|e| e.to_string())?;
                Ok(json!({"saved":true}))
            }
            "settings.get" => {
                serde_json::to_value(self.runtime.settings().map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())
            }
            "settings.set" => {
                self.runtime
                    .update_settings(params)
                    .map_err(|e| e.to_string())?;
                Ok(json!({ "saved": true }))
            }
            "history.list" => {
                let items = self.runtime.history();
                serde_json::to_value(items).map_err(|e| e.to_string())
            }
            "sandbox.info" => {
                let module_id = params
                    .get("moduleId")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| "moduleId is required".to_string())?;
                let fw = plugin_runtime::lan_firewall_spec(module_id);
                Ok(json!({
                    "moduleId": module_id,
                    "containerName": sandbox::container_name(module_id),
                    "containerSid": sandbox::derive_container_sid(module_id).ok(),
                    "firewallRule": fw,
                }))
            }
            "plugins.list" => Ok(self
                .runtime
                .plugins(params.get("dir").and_then(Value::as_str).map(Path::new))),
            "plugins.reload" => Ok(self.runtime.reload_plugins()),
            "updater.parse" => {
                let current_raw = params
                    .get("currentVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("0.0.0");
                let cur = NumericVersion::parse(current_raw)
                    .ok_or_else(|| format!("invalid currentVersion: {current_raw}"))?;
                let releases_json = params
                    .get("releasesJson")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "releasesJson is required".to_string())?;
                let include_preview = params
                    .get("includePreview")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let rel = updater::parse_releases(releases_json, cur, include_preview)?;
                Ok(json!({ "release": rel }))
            }
            "store.verify" => {
                let index_json = params
                    .get("indexJson")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "indexJson is required".to_string())?;
                let sig = params
                    .get("signature")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let verified = store::verify_index_signature(index_json.as_bytes(), sig, None);
                let mut problems = Vec::new();
                let plugins =
                    store::parse_index(index_json, store::OFFICIAL_SOURCE, verified, &mut problems)
                        .unwrap_or_default();
                let themes = store::parse_themes(
                    index_json,
                    store::OFFICIAL_SOURCE,
                    verified,
                    &mut problems,
                );
                Ok(json!({
                    "verified": verified,
                    "pluginCount": plugins.len(),
                    "themeCount": themes.len(),
                    "problems": problems,
                }))
            }
            "mode.select" => {
                let req_str = params
                    .get("requested")
                    .and_then(Value::as_str)
                    .unwrap_or("concurrent");
                let req = match req_str {
                    "dedicated" => QuickMode::Dedicated,
                    "ondemand" => QuickMode::OnDemand,
                    "off" => QuickMode::Off,
                    _ => QuickMode::Concurrent,
                };
                let supports_concurrent = params
                    .get("supportsConcurrent")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let has_fallback = params
                    .get("hasFallback")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let chosen = system::select_quick_mode(req, supports_concurrent, has_fallback);
                Ok(json!({ "mode": chosen.as_wire_str() }))
            }
            other => Err(format!("unknown method: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_rpc_ping_sandbox_and_mode() {
        let dir = tempfile::tempdir().unwrap();
        let d = DaemonState::new(AppPaths::new(dir.path(), dir.path()));
        let pong = d.handle_request(&json!({"id": 1, "method": "ping"}));
        assert_eq!(pong["ok"], true);
        assert_eq!(pong["result"]["pong"], true);

        let sb = d.handle_request(&json!({
            "id": 2,
            "method": "sandbox.info",
            "params": { "moduleId": "org.example.demo" }
        }));
        assert_eq!(sb["ok"], true);
        assert_eq!(
            sb["result"]["containerName"],
            "windrop.module.org.example.demo"
        );

        let mode = d.handle_request(&json!({
            "id": 3,
            "method": "mode.select",
            "params": { "requested": "concurrent", "supportsConcurrent": false }
        }));
        assert_eq!(mode["result"]["mode"], "ondemand");
    }

    #[test]
    fn settings_survive_restart_and_preserve_other_fields() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let make = || DaemonState::new(AppPaths::new(&data, dir.path()));
        let d = make();
        let set = |params: Value| json!({"method":"settings.set","params":params});
        let get = json!({"method":"settings.get"});
        assert_eq!(d.handle_request(&set(json!({"Language":"zh"})))["ok"], true);
        let path = data.join("settings.json");
        std::fs::write(&path,json!({"Ask":false,"Language":"zh","CustomSaveFolder":"D:/Drop","PluginSettings":{"demo":{"key":"value"}}}).to_string()).unwrap();
        assert_eq!(
            d.handle_request(&get)["result"]["AutoAcceptMode"],
            "everyone"
        );
        assert_eq!(
            d.handle_request(&set(json!({"DeviceName":"猫","AutoAcceptMode":"off"})))["ok"],
            true
        );
        let loaded = make().handle_request(&get);
        assert_eq!(loaded["result"]["DeviceName"], "猫");
        assert_eq!(loaded["result"]["Language"], "zh");
        assert_eq!(loaded["result"]["SaveFolder"], "D:/Drop");
        assert_eq!(loaded["result"]["Ask"], true);
        let doc: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(doc["PluginSettings"]["demo"]["key"], "value");
    }

    #[test]
    fn invalid_settings_and_io_errors_never_report_saved() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::new(dir.path(), dir.path());
        let path = paths.settings.clone();
        let d = DaemonState::new(paths);
        let set = json!({"method":"settings.set","params":{"Language":"en"}});
        assert_eq!(
            d.handle_request(&json!({"method":"settings.set","params":{"Language":42}}))["ok"],
            false
        );
        assert!(!path.exists());
        std::fs::write(&path, "broken").unwrap();
        assert_eq!(d.handle_request(&set)["ok"], false);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
        let blocked = DaemonState::new(AppPaths::new(&path, dir.path()));
        assert_eq!(blocked.handle_request(&set)["ok"], false);
    }

    #[test]
    fn desktop_settings_roundtrip_unknown_fields_optional_reset_and_corrupt_guard() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("中文数据");
        let make = || DaemonState::new(AppPaths::new(&data, dir.path()));
        let d = make();
        let path = data.join("settings.json");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            &path,
            json!({
                "DeviceName": "旧设备",
                "SaveFolder": "D:\\旧目录",
                "CustomSaveFolder": "D:\\中文下载\\旧",
                "PluginSettings": { "demo": { "k": "v" } },
                "FutureUiFlag": { "nested": true }
            })
            .to_string(),
        )
        .unwrap();

        let loaded = d.handle_request(&json!({"id": 1, "method": "desktop.load"}));
        assert_eq!(loaded["ok"], true);
        assert_eq!(loaded["result"]["FutureUiFlag"]["nested"], true);

        // Save with CustomSaveFolder and PluginSettings omitted (reset to default) and Chinese folder.
        let saved = d.handle_request(&json!({
            "id": 2,
            "method": "desktop.save",
            "params": {
                "settings": {
                    "DeviceName": "测试电脑",
                    "Language": "zh",
                    "Ask": true,
                    "AutoAcceptMode": "off"
                },
                "folder": "D:\\用户\\下载目录"
            }
        }));
        assert_eq!(saved["ok"], true);

        let reloaded = make().handle_request(&json!({"id": 3, "method": "desktop.load"}));
        assert_eq!(reloaded["ok"], true);
        assert_eq!(reloaded["result"]["DeviceName"], "测试电脑");
        assert_eq!(reloaded["result"]["FutureUiFlag"]["nested"], true);
        assert!(reloaded["result"].get("SaveFolder").is_none());
        assert!(reloaded["result"].get("CustomSaveFolder").is_none());
        assert!(reloaded["result"].get("PluginSettings").is_none());

        // Corrupt settings must never be overwritten by desktop.load or desktop.save.
        std::fs::write(&path, "{corrupt").unwrap();
        assert_eq!(
            d.handle_request(&json!({"id": 4, "method": "desktop.load"}))["ok"],
            false
        );
        assert_eq!(
            d.handle_request(&json!({
                "id": 5,
                "method": "desktop.save",
                "params": { "settings": { "DeviceName": "不会覆盖" } }
            }))["ok"],
            false
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{corrupt");
    }

    #[test]
    fn history_rpc_roundtrip_chinese_paths_and_corrupt_read() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("中文历史");
        let make = || DaemonState::new(AppPaths::new(&data, dir.path()));
        let d = make();
        let items = json!([
            {
                "Id": "rec001",
                "Direction": "received",
                "Peer": "测试手机",
                "Name": "文档.pdf",
                "Paths": ["D:\\接收\\文档.pdf"],
                "Url": "",
                "Bytes": 12345,
                "Status": "done",
                "Error": "",
                "LivePhoto": false,
                "When": "2026-12-12T10:00:00Z"
            }
        ]);
        let save = d.handle_request(&json!({
            "id": 1,
            "method": "history.save",
            "params": { "items": items }
        }));
        assert_eq!(save["ok"], true);

        let listed = make().handle_request(&json!({"id": 2, "method": "history.list"}));
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["result"][0]["Id"], "rec001");
        assert_eq!(listed["result"][0]["Paths"][0], "D:\\接收\\文档.pdf");

        // Corrupt history returns empty list instead of crashing.
        std::fs::write(data.join("history.json"), "not-json").unwrap();
        let fallback = d.handle_request(&json!({"id": 3, "method": "history.list"}));
        assert_eq!(fallback["ok"], true);
        assert_eq!(fallback["result"], json!([]));
    }
}
