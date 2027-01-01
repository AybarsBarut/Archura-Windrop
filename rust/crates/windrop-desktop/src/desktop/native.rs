use super::*;
use windrop_core::settings::Settings;
use windrop_win_shell::{
    contract::{ShellEvent, ShellLocalizedStrings, ShellUiSnapshot},
    host::NativeHost,
};

fn native_state(core: &CoreRuntime, s: &Settings) -> ShellUiSnapshot {
    let status = core.status();
    let service = &status["serviceState"];
    ShellUiSnapshot {
        strings: ShellLocalizedStrings::from_core_l10n(),
        air_state: service["radio"]
            .as_str()
            .unwrap_or("service_stopped")
            .into(),
        tray_icon_mode: s.tray_icon.clone(),
        allow_discoverable: s.discoverable,
        mode: service["mode"].as_str().unwrap_or("off").into(),
        auto_accept_mode: s.auto_accept_mode.clone(),
        finder_look: s.finder_look,
        drag_float_enabled: s.drag_float_window,
        drag_float_pinned: s.drag_float_pinned,
        drag_float_anchor: s.drag_float_anchor,
        drag_float_dock: s.drag_float_dock.clone(),
        drag_float_x: s.drag_float_x,
        drag_float_y: s.drag_float_y,
        ..Default::default()
    }
}
pub(super) fn start(
    app: &AppHandle,
    core: &CoreRuntime,
    s: &Settings,
) -> Result<NativeHost, String> {
    let app = app.clone();
    NativeHost::start(s.clone(), native_state(core, s), move |event| {
        let h = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = handle(&h, event).await {
                eprintln!("shell event: {e}");
            }
        });
    })
}
pub(super) fn update(app: &AppHandle, core: &CoreRuntime) {
    if let (Some(host), Ok(s)) = (app.try_state::<NativeHost>(), core.settings()) {
        let mut snap = native_state(core, &s);
        if let Some(t) = app.try_state::<theme::Active>() {
            snap.theme = t.0.lock().unwrap().clone();
        }
        snap.plugin_tray_menus = app.state::<Desktop>().plugin_ui.lock().unwrap().tray();
        let desktop = app.state::<Desktop>();
        snap.devices = desktop
            .transfers
            .lock()
            .unwrap()
            .devices(&s)
            .into_iter()
            .filter(|p| p["forAsk"] != true && p["stale"] != true)
            .map(|p| {
                let get = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
                windrop_win_shell::contract::ShellPeerCard {
                    id: get("id"),
                    name: get("name"),
                    model: get("model"),
                    protocol: get("protocol"),
                    protocol_label: get("protocolLabel"),
                    status: get("status"),
                    state: get("state"),
                    is_default: p["isDefault"] == true,
                    busy: p["busy"] == true,
                    progress: p["progress"].as_f64().unwrap_or_default(),
                    ..Default::default()
                }
            })
            .collect();
        snap.staged = desktop.staged.lock().unwrap().clone();
        host.update(s, snap);
    }
}
async fn handle(app: &AppHandle, event: ShellEvent) -> Result<(), String> {
    let d = app.state::<Desktop>();
    match event {
        ShellEvent::TrayOpenMain | ShellEvent::TrayLeftClick => open(app, "main", None)?,
        ShellEvent::TrayOpenWifi => open(app, "wifi", None)?,
        ShellEvent::TrayOpenSettings(tab) => open(app, "settings", Some(&tab))?,
        ShellEvent::TrayToggleDiscoverable(on) => {
            d.action(app, "set_discoverable", &json!({"on":on})).await?;
        }
        ShellEvent::TrayToggleAutoAccept => {
            let on = d.core.settings().map_err(err)?.auto_accept_mode == "off";
            d.patch(
                app,
                &json!({"AutoAcceptMode":if on{"everyone"}else{"off"},"Ask":!on}),
            )?;
        }
        ShellEvent::TraySelectMode(mode) => {
            d.action(app, "select_quick_mode", &json!({"mode":mode}))
                .await?;
        }
        ShellEvent::TrayRunReport => {
            d.radio_action("run_diagnostic_report", &Value::Null)
                .await?;
        }
        ShellEvent::TrayPluginAction {
            plugin_id,
            action_id,
        } => {
            d.plugin_action(&json!({"pluginId":plugin_id,"actionId":action_id,"source":"tray"}))?;
        }
        ShellEvent::TrayQuit => {
            if let Some(link) = d.core.service_link() {
                link.client_quit(Duration::from_millis(750)).await;
            }
            d.radio.stop();
            app.state::<NativeHost>().stop();
            app.exit(0);
        }
        ShellEvent::HotkeyTriggered { selected_files } => {
            activate(
                app,
                selected_files
                    .into_iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect(),
            );
        }
        ShellEvent::DragFloatLookingChanged(on) => {
            if on
                || !["main", "send", "finder"].iter().any(|kind| {
                    app.get_webview_window(kind)
                        .is_some_and(|w| w.is_visible().unwrap_or(false))
                })
            {
                d.transfers.lock().unwrap().look(&d.core, on);
                d.radio.look(on);
            }
        }
        ShellEvent::DragFloatPlacementChanged { dock, anchor, x, y } => {
            d.patch(app,&json!({"DragFloatDock":dock,"DragFloatAnchor":anchor,"DragFloatX":x,"DragFloatY":y}))?;
        }
        ShellEvent::DragFloatAddFiles => {
            let paths = d.action(app, "pick_files_to_send", &Value::Null).await?;
            if paths.as_array().is_some_and(|v| !v.is_empty()) {
                d.action(app, "add_staged_files", &json!({"paths":paths}))
                    .await?;
            }
            update(app, &d.core);
        }
        ShellEvent::DragFloatClear => {
            d.action(app, "clear_staged_files", &Value::Null).await?;
            update(app, &d.core);
        }
        ShellEvent::DragFloatPinChanged(pin) => {
            d.patch(app, &json!({"DragFloatPinned":pin}))?;
        }
        ShellEvent::DragFloatCancelDevice(id) => {
            d.action(app, "arm_or_cancel_transfer", &json!({"deviceId":id}))
                .await?;
        }
        ShellEvent::DragFloatSend { items, target_ids } => {
            if !target_ids.is_empty() {
                let files = if items.is_empty() {
                    Value::Null
                } else {
                    json!(items)
                };
                d.action(
                    app,
                    "send_to_devices",
                    &json!({"deviceIds":target_ids,"files":files}),
                )
                .await?;
            } else if items.is_empty() {
                open(app, "send", None)?;
            } else {
                d.action(app, "add_staged_files", &json!({"paths":items}))
                    .await?;
            }
            update(app, &d.core);
        }
        _ => {}
    }
    Ok(())
}

// Only the installed client owns Explorer integration. A development build must
// not take over associations from the user's installed release.
pub(super) fn register(s: &Settings) {
    use windrop_win_shell::shell_reg::*;
    if std::env::current_exe()
        .is_ok_and(|exe| exe.with_file_name("windrop-service-rs.exe").is_file())
    {
        register_shell(s.start_with_windows, L::code(), &L::t("verb"));
        register_identity();
    }
}
