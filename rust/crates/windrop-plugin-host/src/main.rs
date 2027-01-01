// SPDX-License-Identifier: GPL-2.0-only
//! Headless AppContainer relay host for NPP-User v2/v3 plugins (`windrop-plugin-host.exe`),
//! replacing `app/Windrop.PluginHost/Program.cs` and `PluginSandboxRelay.cs`.
//!
//! Usage: `windrop-plugin-host.exe <id> <address> <prefix>`

use windrop_contracts::plugin_manifest::{capabilities, permissions, PluginManifest};
use windrop_core::modules::ModuleSettingsStore;
use windrop_core::persistence::{AppPaths, SettingsRepository};
use windrop_core::plugin_host::{call_required_permission, PluginBridgeEngine};
use windrop_core::plugin_installer::ModuleCleanup;
use windrop_core::sandbox::capabilities_for;
use windrop_core::settings::Settings;
use windrop_win_platform::ble::PluginBleProxy;
use windrop_win_platform::dpapi::{load_module_settings, WinDpapiCipher};
use windrop_win_platform::firewall;
use windrop_win_platform::hooks::load_plugin_config_values;
use windrop_win_platform::sandbox::{start_appcontainer, SentFileAccess};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;

const DENIED_KEY: &str = "$denied";

fn load_denied_permissions(id: &str) -> Vec<String> {
    let values = load_module_settings(id);
    let Some(raw) = values.get(DENIED_KEY) else {
        return Vec::new();
    };
    raw.split(',')
        .map(str::trim)
        .filter(|p| permissions::OPTIONAL.contains(p))
        .map(str::to_string)
        .collect()
}

fn load_settings() -> Result<Settings, String> {
    let data_dir = AppPaths::data_dir().map_err(|e| e.to_string())?;
    let path = data_dir.join("settings.json");
    if !path.exists() {
        return Ok(Settings::default());
    }
    SettingsRepository(path).load().map_err(|e| e.to_string())
}

fn resolve_entry_program(plugin_dir: &Path, manifest: &PluginManifest) -> Option<PathBuf> {
    if manifest.entry_type != "exe" || manifest.entry.is_empty() {
        return None;
    }
    let dir_abs = std::fs::canonicalize(plugin_dir).ok()?;
    let exe_path = plugin_dir.join(&manifest.entry);
    let exe_abs = std::fs::canonicalize(&exe_path).ok()?;
    if !exe_abs.starts_with(&dir_abs) || !exe_abs.is_file() {
        return None;
    }
    Some(exe_path)
}

fn collect_writable_dirs(
    manifest: &PluginManifest,
    settings: &Settings,
    data_folder: &Path,
) -> Vec<PathBuf> {
    let mut dirs = vec![data_folder.to_path_buf()];
    if manifest.has_permission(permissions::RECEIVE_FILES) && !settings.save_folder.trim().is_empty()
    {
        dirs.push(PathBuf::from(&settings.save_folder));
    }
    let values = ModuleSettingsStore::new(ModuleSettingsStore::default_folder())
        .load(&manifest.id, &WinDpapiCipher);
    for s in &manifest.settings {
        if s.kind == "folder" {
            if let Some(folder) = values.get(&s.key) {
                let p = PathBuf::from(folder);
                if p.is_absolute() && p.is_dir() {
                    dirs.push(p);
                }
            }
        }
    }
    dirs
}

fn write_stdout_line(line: &str) -> io::Result<()> {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    lock.write_all(line.as_bytes())?;
    lock.write_all(b"\n")?;
    lock.flush()
}

/// Validates an incoming JSON call/event from the sandboxed worker against `api: 2/3`
/// rules. Returns `Ok(true)` to forward to stdout, `Ok(false)` if handled/dropped,
/// or `Err((seq, err))` to send an immediate error reply back to the worker.
fn authorize_worker_message(
    engine: &PluginBridgeEngine,
    obj: &Map<String, Value>,
) -> Result<bool, (i64, String)> {
    if let Some(call) = obj.get("call").and_then(Value::as_str) {
        let seq = obj.get("seq").and_then(Value::as_i64).unwrap_or(0);
        let Some(perm) = call_required_permission(call) else {
            return Err((seq, "unknown call".into()));
        };
        if engine.manifest.api < 2 || !engine.allows(perm) {
            return Err((seq, format!("permission: {perm}")));
        }
        return Ok(true);
    }
    Ok(true)
}

async fn run_sandbox(id: String, address: String, prefix: String) -> i32 {
    if !ModuleSettingsStore::is_valid_id(&id) {
        return 2;
    }

    let Ok(exe) = std::env::current_exe() else {
        return 1;
    };
    let Some(app_dir) = exe.parent() else {
        return 1;
    };
    let plugin_dir = app_dir.join("plugins").join(&id);
    let manifest_raw = match std::fs::read_to_string(plugin_dir.join(PluginManifest::FILE_NAME)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let manifest = match PluginManifest::parse(&manifest_raw, false) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    let settings = match load_settings() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    if manifest.id != id || settings.plugins_off.contains(&id) {
        return 2;
    }

    let engine = Arc::new(PluginBridgeEngine::new(manifest.clone(), &plugin_dir));
    let mut denied = load_denied_permissions(&id);
    if manifest.has_permission(permissions::ANCS)
        && !manifest.ancs_authorized(load_module_settings(&id).get(permissions::ANCS_GRANT).map(String::as_str))
    {
        denied.push(permissions::ANCS.to_owned());
    }
    for perm in &denied {
        engine.set_permission_denied(perm, true);
    }

    if address.is_empty() && !engine.runs_without_lan() {
        return 2;
    }

    let Some(entry_program) = resolve_entry_program(&plugin_dir, &manifest) else {
        return 2;
    };

    let data_folder = ModuleCleanup::default_data_root().join(&id);
    let _ = std::fs::create_dir_all(&data_folder);
    let writable_owned = collect_writable_dirs(&manifest, &settings, &data_folder);
    let writable_refs: Vec<&Path> = writable_owned.iter().map(PathBuf::as_path).collect();

    let kept_to_lan = firewall::keeps_to_lan(&id);
    let caps = capabilities_for(|p| engine.allows(p), kept_to_lan);

    let mut launch_args = manifest.args.clone();
    launch_args.extend([
        "--address".into(),
        address,
        "--name".into(),
        settings.device_name.clone(),
        "--folder".into(),
        settings.save_folder.clone(),
        "--prefix".into(),
        prefix,
        "--data".into(),
        data_folder.to_string_lossy().into_owned(),
    ]);

    let mut child = match start_appcontainer(
        &id,
        &caps,
        &entry_program,
        &launch_args,
        &plugin_dir,
        &writable_refs,
        &[],
    ) {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("plugin {id}: not started, its sandbox could not be made: {e}");
            return 1;
        }
    };

    let mut child_stdout = Arc::get_mut(&mut child)
        .and_then(|c| c.take_stdout())
        .expect("stdout receiver");
    let mut child_stderr = Arc::get_mut(&mut child)
        .and_then(|c| c.take_stderr())
        .expect("stderr receiver");

    let sent_access = match SentFileAccess::new(&id, {
        let id_log = id.clone();
        move |msg| eprintln!("plugin {id_log}: {msg}")
    }) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            eprintln!("plugin {id}: {e}");
            return 1;
        }
    };

    let ble_proxy = Arc::new(PluginBleProxy::new(
        engine.allows(permissions::BLUETOOTH) && engine.allows(permissions::ANCS),
        {
            let c = child.clone();
            move |val| {
                let _ = c.write_line(&val.to_string());
            }
        },
        {
            let c = child.clone();
            move || c.pending_bytes()
        },
        {
            let id_log = id.clone();
            move |msg| eprintln!("plugin {id_log}: {msg}")
        },
    ));

    // Forward child stderr to host stderr.
    let id_err = id.clone();
    tokio::spawn(async move {
        while let Some(line) = child_stderr.recv().await {
            eprintln!("plugin {id_err}: {line}");
        }
    });

    // Send initial config command to child before signaling ready.
    let mut config_cmd = json!({
        "do": "config",
        "values": load_plugin_config_values(&manifest),
        "ancsGranted": engine.allows(permissions::BLUETOOTH) && engine.allows(permissions::ANCS),
    });
    if engine.has_ui() {
        config_cmd["locale"] = windrop_core::l10n::L::resolve(&settings.language).into();
    }
    if let Err(e) = child.write_line(&config_cmd.to_string()) {
        eprintln!("plugin {id}: failed to send config: {e}");
        return 1;
    }

    // Signal readiness to CoreRuntime / daemon.
    let denied_set: HashSet<&str> = denied.iter().map(String::as_str).collect();
    let denied_out: Vec<&str> = manifest
        .permissions
        .iter()
        .filter(|p| denied_set.contains(p.as_str()))
        .map(String::as_str)
        .collect();
    if let Err(e) = write_stdout_line(&json!({ "ready": true, "denied": denied_out }).to_string()) {
        eprintln!("plugin {id}: stdout write failed: {e}");
        return 1;
    }

    // Read host stdin on a dedicated blocking thread so Tokio loop stays non-blocking.
    let (stdin_tx, mut stdin_rx) = mpsc::channel::<String>(128);
    std::thread::Builder::new()
        .name("host-stdin".into())
        .spawn(move || {
            let stdin = io::stdin();
            let mut lock = stdin.lock();
            let mut line = String::new();
            while let Ok(n) = lock.read_line(&mut line) {
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end_matches(&['\r', '\n'][..]).to_string();
                line.clear();
                if stdin_tx.blocking_send(trimmed).is_err() {
                    break;
                }
            }
        })
        .expect("spawn stdin reader");

    let mut exit_code = 0;
    loop {
        tokio::select! {
            maybe_line = child_stdout.recv() => {
                let Some(line) = maybe_line else {
                    break;
                };
                let Ok(Value::Object(mut obj)) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };

                if let Some(call_name) = obj.get("call").and_then(Value::as_str).map(str::to_string) {
                    if PluginBleProxy::handles(&call_name) {
                        let seq = obj.get("seq").and_then(Value::as_i64).unwrap_or(0);
                        let engine_c = engine.clone();
                        let ble_c = ble_proxy.clone();
                        let child_c = child.clone();
                        obj.remove("call");
                        obj.remove("seq");
                        tokio::spawn(async move {
                            let mut answer = if engine_c.manifest.api < 2
                                || !engine_c.allows(permissions::BLUETOOTH)
                            {
                                json!({"ok": false, "error": "permission denied"})
                            } else {
                                match ble_c.handle(&call_name, &obj).await {
                                    Ok(Value::Object(mut map)) => {
                                        map.insert("ok".into(), Value::Bool(true));
                                        Value::Object(map)
                                    }
                                    Ok(_) => json!({"ok": true}),
                                    Err(err) => json!({"ok": false, "error": err}),
                                }
                            };
                            if let Some(m) = answer.as_object_mut() {
                                m.insert("do".into(), Value::String("reply".into()));
                                m.insert("seq".into(), Value::from(seq));
                            }
                            let _ = child_c.write_line(&answer.to_string());
                            if answer["ok"] == true {
                                ble_c.answered(&answer);
                            }
                        });
                        continue;
                    }
                }

                match authorize_worker_message(&engine, &obj) {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err((seq, err)) => {
                        let _ = child.write_line(
                            &json!({"do":"reply","seq":seq,"ok":false,"error":err}).to_string(),
                        );
                        continue;
                    }
                }

                if obj.get("event").and_then(Value::as_str) == Some("send") {
                    if let (Some(send_id), Some(state)) = (
                        obj.get("id").and_then(Value::as_str),
                        obj.get("state").and_then(Value::as_str),
                    ) {
                        if matches!(
                            state,
                            "sent" | "done" | "declined" | "cancelled" | "failed"
                        ) {
                            sent_access.release(send_id);
                        }
                    }
                }

                if write_stdout_line(&Value::Object(obj).to_string()).is_err() {
                    break;
                }
            }
            maybe_cmd = stdin_rx.recv() => {
                let Some(line) = maybe_cmd else {
                    break;
                };
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(Value::Object(cmd)) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                match cmd.get("do").and_then(Value::as_str) {
                    Some("quit") => break,
                    Some("radio_yield") => {
                        let yield_radio = cmd.get("on").and_then(Value::as_bool).unwrap_or(false);
                        ble_proxy.set_yield(yield_radio);
                        if !manifest.has_capability(capabilities::RADIO_YIELD) {
                            continue;
                        }
                    }
                    Some("send") => {
                        if !engine.allows(permissions::SEND_FILES) {
                            exit_code = 2;
                            break;
                        }
                        if let (Some(send_id), Some(files_arr)) = (
                            cmd.get("id").and_then(Value::as_str),
                            cmd.get("files").and_then(Value::as_array),
                        ) {
                            let files: Vec<PathBuf> = files_arr
                                .iter()
                                .filter_map(Value::as_str)
                                .map(PathBuf::from)
                                .collect();
                            sent_access.grant(send_id, &files);
                        }
                    }
                    Some("send_urls") => {
                        if manifest.api < 3 || !engine.allows(permissions::SEND_URLS) {
                            exit_code = 2;
                            break;
                        }
                    }
                    _ => {}
                }
                if child.write_line(&line).is_err() {
                    break;
                }
            }
        }
    }

    if !child.has_exited() {
        let _ = child.write_line(r#"{"do":"quit"}"#);
        if !child.wait_for_exit(Duration::from_millis(700)) {
            child.kill();
        }
    }
    ble_proxy.close();
    sent_access.release_all();
    exit_code
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 3 {
        return ExitCode::from(2);
    }
    let code = run_sandbox(args[0].clone(), args[1].clone(), args[2].clone()).await;
    ExitCode::from(code as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_two_and_three_calls_enforced() {
        let manifest = PluginManifest::parse(
            r#"{
                "api": 3,
                "id": "org.example.hosttest",
                "name": "Host Test",
                "version": "1.0.0",
                "kind": "integration",
                "entry": { "type": "exe", "program": "worker.exe" },
                "permissions": ["ui-bar", "notify", "send-urls"]
            }"#,
            false,
        )
        .unwrap();
        let engine = PluginBridgeEngine::new(manifest, PathBuf::from("."));

        let bar_call = serde_json::from_str::<Map<String, Value>>(
            r#"{"call":"set_bar","seq":1,"text":"hi"}"#,
        )
        .unwrap();
        assert_eq!(authorize_worker_message(&engine, &bar_call), Ok(true));

        let menu_call = serde_json::from_str::<Map<String, Value>>(
            r#"{"call":"set_menu","seq":2,"tray":[]}"#,
        )
        .unwrap();
        assert_eq!(
            authorize_worker_message(&engine, &menu_call),
            Err((2, "permission: ui-menu".into()))
        );

        let dialog_call = serde_json::from_str::<Map<String, Value>>(
            r#"{"call":"show_dialog","seq":3,"title":"T"}"#,
        )
        .unwrap();
        assert_eq!(
            authorize_worker_message(&engine, &dialog_call),
            Err((3, "permission: dialog".into()))
        );
    }
}
