use windrop_core::{l10n::L, runtime::CoreRuntime};
use windrop_win_shell::{clipboard, single_instance::*};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{
    AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
mod accounts;
mod actions;
mod catalog;
mod drops;
mod native;
mod packs;
mod plugins;
mod projection;
mod radio;
mod selftests;
mod snapshots;
mod theme;
mod transfers;

struct Desktop {
    core: CoreRuntime,
    plugin_ui: Mutex<plugins::PluginUi>,
    radio: radio::Radio,
    catalog: Mutex<catalog::Catalog>,
    accounts: accounts::Accounts,
    staged: Mutex<Vec<String>>,
    transfers: Mutex<transfers::Transfers>,
    cooling: Mutex<HashMap<String, u64>>,
    warm: AtomicBool,
    shown: Mutex<std::time::Instant>,
    last_drag: Mutex<Option<std::time::Instant>>,
}
type Reply = Result<Value, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn dimensions(kind: &str) -> Result<(f64, f64, Option<(f64, f64)>), String> {
    // Logical dimensions and minimum sizes are the WPF window contracts.
    let (width, height, minimum) = match kind {
        "main" => (420., 700., None),
        "settings" => (560., 720., Some((500., 480.))),
        "history" => (520., 620., Some((440., 420.))),
        "wifi" => (420., 640., Some((380., 460.))),
        "send" => (440., 650., Some((400., 560.))),
        "finder" => (620., 400., Some((520., 320.))),
        "appleid" => (420., 540., None),
        "mac-import" => (460., 480., None),
        "xiaomi-pair" => (660., 620., None),
        "xiaomi-login" => (570., 560., None),
        "module-dialog" | "confirm" => (478., 300., None),
        "warning" => (549., 300., None),
        _ => return Err("unknown window".into()),
    };
    Ok((width, height, minimum))
}
fn open(app: &AppHandle, kind: &str, tab: Option<&str>) -> Result<(), String> {
    let (width, height, minimum) = dimensions(kind)?;
    let floating = matches!(
        kind,
        "confirm" | "warning" | "module-dialog" | "xiaomi-pair" | "xiaomi-login"
    );
    let tab =
        tab.filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
    let state = app.state::<Desktop>();
    *state
        .cooling
        .lock()
        .unwrap()
        .entry(kind.into())
        .or_default() += 1;
    let window = if let Some(window) = app.get_webview_window(kind) {
        window.unminimize().map_err(err)?;
        if let Some(tab) = tab {
            window.emit("nd://tab", tab).map_err(err)?;
        }
        window
    } else {
        let url = match tab {
            Some(t) => format!("index.html?view={kind}&tab={t}"),
            None => format!("index.html?view={kind}"),
        };
        let mut builder = WebviewWindowBuilder::new(app, kind, WebviewUrl::App(url.into()))
            .title("Windrop")
            .inner_size(width, height)
            .decorations(false)
            .resizable(minimum.is_some())
            .visible(false)
            .transparent(floating)
            .shadow(!floating)
            .always_on_top(kind == "module-dialog")
            .skip_taskbar(!matches!(
                kind,
                "finder" | "send" | "settings" | "wifi" | "history" | "module-dialog"
            ))
            .center();
        if let Some((w, h)) = minimum {
            builder = builder.min_inner_size(w, h);
        }
        builder.build().map_err(err)?
    };
    if kind == "main" {
        use windrop_win_shell::chrome::*;
        let pt = cursor_position();
        let scale = dpi_scale_at(pt, Default::default());
        let area = dock_area_at(pt);
        let edge = taskbar_edge_at_cursor();
        let pad = (12. * scale).round() as i32;
        let w = (width * scale).round() as i32;
        let h = ((height * scale).round() as i32)
            .min(area.bottom - area.top - 2 * pad)
            .max(1);
        let left = if edge == 0 {
            area.left + pad
        } else {
            area.right - w - pad
        };
        let top = if edge == 1 {
            area.top + pad
        } else {
            area.bottom - h - pad
        };
        window
            .set_position(tauri::PhysicalPosition::new(left, top))
            .map_err(err)?;
        window
            .set_size(tauri::PhysicalSize::new(w as u32, h as u32))
            .map_err(err)?;
        *state.shown.lock().unwrap() = std::time::Instant::now();
    }
    theme::sync(app, &window);
    window.show().map_err(err)?;
    if matches!(kind, "main" | "finder" | "send") {
        state.transfers.lock().unwrap().look(&state.core, true);
        state.radio.look(true);
    }
    if kind == "main" {
        if let Some(link) = state.core.service_link() {
            link.try_send_command(json!({"do":"panel-visible","on":true}));
        }
    }
    window.set_focus().map_err(err)
}

fn hide(window: &WebviewWindow) -> Result<(), String> {
    window.hide().map_err(err)?;
    let app = window.app_handle().clone();
    let state = app.state::<Desktop>();
    let label = window.label().to_owned();
    if label == "send" {
        state.transfers.lock().unwrap().cancel_defaults();
    }
    if matches!(label.as_str(), "main" | "finder" | "send")
        && !["main", "finder", "send"].iter().any(|k| {
            app.get_webview_window(k)
                .is_some_and(|w| w.is_visible().unwrap_or(false))
        })
    {
        state.transfers.lock().unwrap().look(&state.core, false);
        state.radio.look(false);
    }
    if label == "main" {
        if let Some(link) = state.core.service_link() {
            link.try_send_command(json!({"do":"panel-visible","on":false}));
        }
    }
    let ticket = {
        let mut map = state.cooling.lock().unwrap();
        let id = map.entry(label.clone()).or_default();
        *id += 1;
        *id
    };
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(45)).await;
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let state = handle.state::<Desktop>();
            if state.warm.load(Ordering::Relaxed)
                || state.cooling.lock().unwrap().get(&label) != Some(&ticket)
            {
                return;
            }
            if let Some(w) = handle.get_webview_window(&label) {
                if matches!(w.is_visible(), Ok(false)) {
                    if w.destroy().is_ok() {
                        // Only yield unused resident pages after WebView2 has
                        // actually torn down the last renderer. Never trim on
                        // a timer, while transferring or in warm standby.
                        let app = handle.clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                            let d = app.state::<Desktop>();
                            if !d.warm.load(Ordering::Relaxed)
                                && app.webview_windows().is_empty()
                                && d.transfers.lock().unwrap().idle()
                            {
                                #[link(name = "kernel32")]
                                extern "system" {
                                    fn K32EmptyWorkingSet(
                                        process: windows_sys::Win32::Foundation::HANDLE,
                                    ) -> i32;
                                }
                                unsafe {
                                    K32EmptyWorkingSet(
                                        windows_sys::Win32::System::Threading::GetCurrentProcess(),
                                    );
                                }
                            }
                        });
                    }
                }
            }
        });
    });
    Ok(())
}

#[tauri::command]
async fn dispatch(window: WebviewWindow, command: String, args: Value) -> Reply {
    let app = window.app_handle();
    let state = app.state::<Desktop>();
    match command.as_str() {
        "app_ready" => {
            drops::attach(&window)?;
            Ok(json!({"view":window.label(),"state":state.snapshot()?,
            "dialog":if window.label()=="module-dialog"{state.plugin_ui.lock().unwrap().dialog()}else{None},"theme":state.theme()?,"locale":state.locale()?,"wifi":(window.label()=="wifi").then(||state.wifi())}))
        }
        "submit_dialog_result" if window.label() == "module-dialog" => {
            state.answer_dialog(app, &args).await
        }
        "plugin_ui_action" => state.plugin_action(&args),
        "fit_dialog" => {
            let max = match window.label() {
                "xiaomi-pair" => 780.,
                "confirm" | "warning" | "module-dialog" | "appleid" | "mac-import"
                | "xiaomi-login" => 720.,
                _ => return Err("not a dialog".into()),
            };
            let scale = window.scale_factor().map_err(err)?;
            let size = window.inner_size().map_err(err)?;
            let height = (args["height"]
                .as_f64()
                .ok_or("height required")?
                .clamp(100., max)
                * scale)
                .ceil() as u32;
            if size.height != height {
                window
                    .set_size(tauri::PhysicalSize::new(size.width, height))
                    .map_err(err)?;
                window.center().map_err(err)?;
            }
            Ok(Value::Null)
        }
        "window_action" => {
            match args["action"].as_str() {
                Some("close" | "hide") => hide(&window)?,
                Some("minimize") => window.minimize().map_err(err)?,
                Some("toggle_maximize") => if window.is_maximized().map_err(err)? {
                    window.unmaximize()
                } else {
                    window.maximize()
                }
                .map_err(err)?,
                Some("start_drag") => window.start_dragging().map_err(err)?,
                _ => return Err("unknown window action".into()),
            }
            Ok(Value::Null)
        }
        "open_window" => {
            open(
                app,
                args["kind"].as_str().ok_or("window required")?,
                args["tab"].as_str(),
            )?;
            Ok(Value::Null)
        }
        _ => state.action(app, &command, &args).await,
    }
}

fn activate(app: &AppHandle, args: Vec<String>) {
    let desktop = app.state::<Desktop>();
    if let Some(i) = args.iter().position(|s| s == "--settings") {
        let _ = open(app, "settings", args.get(i + 1).map(String::as_str));
        return;
    }
    if let Some(path) = args
        .windows(2)
        .find(|w| w[0] == "--install-plugin")
        .map(|w| w[1].clone())
    {
        let h = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(e) = h
                .state::<Desktop>()
                .action(&h, "install_plugin_file", &json!({"path":path}))
                .await
            {
                eprintln!("plugin: {e}");
            }
        });
        return;
    }
    if let Some(uri) = args
        .first()
        .filter(|s| s.starts_with("windrop:"))
        .and_then(|s| tauri::Url::parse(s).ok())
    {
        let params: HashMap<_, _> = uri.query_pairs().into_owned().collect();
        let id = params.get("id").map(String::as_str).unwrap_or_default();
        let h = app.clone();
        let run = move |cmd: &'static str, a: Value| {
            tauri::async_runtime::spawn(async move {
                let _ = h.state::<Desktop>().action(&h, cmd, &a).await;
            });
        };
        match uri.path() {
            "answer" => {
                if let Some(request) = desktop.transfers.lock().unwrap().pending_token(id) {
                    run(
                        "answer_request",
                        json!({"requestId":request,"accept":params.get("accept").is_some_and(|v|v=="1"),"alwaysAccept":params.get("always").is_some_and(|v|v=="1")}),
                    );
                    return;
                }
            }
            "update" => {
                let _ = open(app, "settings", Some("updates"));
                return;
            }
            "folder" => {
                run("open_save_folder", Value::Null);
                return;
            }
            "openurl" | "copy" if desktop.core.history().iter().any(|r| r.id == id) => {
                run(
                    if uri.path() == "copy" {
                        "copy_history_item"
                    } else {
                        "open_history_item"
                    },
                    json!({"id":id}),
                );
                return;
            }
            _ => {}
        }
    }
    let start = args.iter().position(|s| s == "--send");
    let send = start.is_some();
    let paths: Vec<_> = args
        .into_iter()
        .skip(start.map_or(0, |i| i + 1))
        .filter(|p| {
            std::path::Path::new(p).exists()
                || windrop_core::history::TransferHistory::is_web_url(p)
        })
        .collect();
    let kind = if paths.is_empty() && !send {
        "main"
    } else {
        let d = app.state::<Desktop>();
        let has_input = !paths.is_empty();
        if has_input {
            let mut transfers = d.transfers.lock().unwrap();
            let mut staged = d.staged.lock().unwrap();
            transfers.merge_batch(&mut staged, paths);
        }
        if send
            && has_input
            && d.core
                .settings()
                .is_ok_and(|s| !s.finder_look && !s.default_devices.is_empty())
        {
            let h = app.clone();
            let batch = d.transfers.lock().unwrap().batch;
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(260)).await;
                loop {
                    let d = h.state::<Desktop>();
                    if !h
                        .get_webview_window("send")
                        .is_some_and(|w| w.is_visible().unwrap_or(false))
                    {
                        break;
                    }
                    let again = d.transfers.lock().unwrap().poll_defaults(&d, batch);
                    let _ = d.publish(&h);
                    if !again {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            });
        }
        let _ = d.publish(app);
        if d.core.settings().is_ok_and(|s| s.finder_look) {
            "finder"
        } else {
            "send"
        }
    };
    if let Err(e) = open(app, kind, None) {
        eprintln!("{e}");
    }
}

pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--measure-motion") {
        return snapshots::motion();
    }
    if args.first().is_some_and(|a| a == "--measure-desktop") {
        return snapshots::measure();
    }
    if args.first().is_some_and(|a| a == "--snapshot") {
        return snapshots::run(&args);
    }
    #[cfg(debug_assertions)]
    if args.first().is_some_and(|v| v == "--rust-desktop-smoke") {
        let result =
            tauri::async_runtime::block_on(selftests::desktop_smoke(args.get(1).ok_or("mode")?));
        if let Err(e) = &result {
            let _ = std::fs::write("smoke-error.txt", e.to_string());
        }
        return result;
    }
    if selftests::run(&args)? {
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--validate-theme") {
        let path = args.get(1).ok_or("--validate-theme requires a file")?;
        let pack = packs::validate(std::path::Path::new(path)).map_err(std::io::Error::other)?;
        println!("{} v{}", pack["id"], pack["schemaVersion"]);
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--plugin-op") {
        std::process::exit(catalog::cli(&args).map_err(std::io::Error::other)?);
    }
    let mut args = args;
    if let Some(i) = args
        .iter()
        .position(|a| a == "--after")
        .filter(|i| i + 1 < args.len())
    {
        if let Ok(pid) = args[i + 1].parse::<u32>() {
            use windows_sys::Win32::{
                Foundation::CloseHandle,
                System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
            };
            unsafe {
                let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
                if !handle.is_null() {
                    WaitForSingleObject(handle, 20_000);
                    CloseHandle(handle);
                }
            }
        }
        args.drain(i..i + 2);
    }
    let args = if args.is_empty() {
        let mut items = windrop_win_shell::shell_reg::shared_files();
        if !items.is_empty() {
            items.insert(0, "--send".into());
        }
        items
    } else {
        args
    };
    let _guard = match acquire_or_forward(&args)? {
        SingleInstanceOutcome::Primary(g) => g,
        SingleInstanceOutcome::ForwardedToExisting => return Ok(()),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let shutdown = stop.clone();
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![dispatch])
        .setup(move |app| {
            let core = tauri::async_runtime::block_on(async { CoreRuntime::open_desktop(true) })?;
            let settings = core.settings()?;
            L::use_lang(&settings.language);
            windrop_win_shell::shell_reg::set_identity();
            native::register(&settings);
            let mut events = core.subscribe();
            app.manage(
                native::start(app.handle(), &core, &settings).map_err(std::io::Error::other)?,
            );
            let mut transfers = transfers::Transfers::default();
            let camera_cache = core.paths().settings.with_file_name("cameras-v1.json");
            transfers.cameras = windrop_core::cameras::Catalog::load(&camera_cache);
            tauri::async_runtime::block_on(async { transfers.reconcile(&core, &settings) });
            app.manage(Desktop {
                catalog: Mutex::default(),
                plugin_ui: Mutex::default(),
                accounts: Default::default(),
                transfers: Mutex::new(transfers),
                core,
                radio: Default::default(),
                staged: Mutex::default(),
                cooling: Mutex::default(),
                warm: AtomicBool::new(settings.warm_standby),
                shown: Mutex::new(std::time::Instant::now()),
                last_drag: Mutex::default(),
            });
            let initial_theme = app
                .state::<Desktop>()
                .theme()
                .map_err(std::io::Error::other)?;
            app.manage(theme::Active(Mutex::new(theme::tokens(&initial_theme))));
            tauri::async_runtime::block_on(async {
                let d = app.state::<Desktop>();
                native::update(app.handle(), &d.core);
                d.radio.start(app.handle(), &d, &settings);
            });
            let h = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut timer = tokio::time::interval(Duration::from_secs(1));
                loop {
                    timer.tick().await;
                    let d = h.state::<Desktop>();
                    let changed = d.transfers.lock().unwrap().sweep();
                    if changed {
                        let _ = d.publish(&h);
                    }
                }
            });
            // Match the WPF startup delay and repeat interval. No WebView needed.
            let h = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(60)).await;
                loop {
                    let d = h.state::<Desktop>();
                    if d.core.settings().is_ok_and(|s| s.check_updates) {
                        let path = camera_cache.clone();
                        let handle = h.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(names) = windrop_core::cameras::Catalog::refresh(&path).await {
                                let d = handle.state::<Desktop>();
                                d.transfers.lock().unwrap().cameras = names;
                                let _ = d.publish(&handle);
                            }
                        });
                        let _ = d
                            .catalog_action(&h, "check_for_updates", &json!({"manual":false}))
                            .await;
                    }
                    tokio::time::sleep(Duration::from_secs(6 * 3600)).await;
                }
            });
            let h = app.handle().clone();
            spawn_arg_pipe_listener(default_pipe_name(), stop, move |args| {
                let h = h.clone();
                tauri::async_runtime::spawn(async move { activate(&h, args) });
            });
            let h = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    let next = events.recv().await;
                    if let Ok(frame) = &next {
                        let d = h.state::<Desktop>();
                        d.radio.on_event(&d.core, frame);
                        if frame["event"] == "service.wifi-connect" {
                            let _ = h.emit_to("wifi", "nd://wifi", d.wifi());
                        }
                    }
                    match next {
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        Ok(event) if event["event"] == "plugin.call" => {
                            let handle = h.clone();
                            tauri::async_runtime::spawn(async move {
                                handle.state::<Desktop>().plugin_call(&handle, &event).await;
                            });
                        }
                        Ok(event) if event["event"] == "protocol.stopped" => {
                            let d = h.state::<Desktop>();
                            if event["protocol"] == "xiaomi-lyra" {
                                d.transfers.lock().unwrap().clear_worker("xiaomi-lyra");
                            }
                            if let Some(id) = event["protocol"].as_str() {
                                d.plugin_ui.lock().unwrap().clear(id);
                            }
                            native::update(&h, &d.core);
                            let _ = d.publish(&h);
                        }
                        Ok(event) if event["event"] == "protocol.log" => continue,
                        Ok(event) if event["event"] == "protocol.event" => {
                            let d = h.state::<Desktop>();
                            let result = d.transfers.lock().unwrap().event(&d.core, &event);
                            native::update(&h, &d.core);
                            match result {
                                Ok(true) => {
                                    let _ = open(&h, "main", None);
                                }
                                Err(e) => eprintln!("transfer: {e}"),
                                _ => {}
                            }
                            let _ = d.publish(&h);
                        }
                        Ok(event)
                            if event["event"] == "settings.changed"
                                || event["event"] == "plugins.changed" =>
                        {
                            let d = h.state::<Desktop>();
                            if let Ok(s) = d.core.settings() {
                                d.transfers.lock().unwrap().reconcile(&d.core, &s);
                                d.radio.configure(&h, &d, &s);
                            }
                            native::update(&h, &d.core);
                            let _ = d.publish(&h);
                        }
                        Ok(event) if event["event"] == "service.wifi" => {
                            let _ = h.emit("nd://wifi", &event["data"]);
                        }
                        _ => {
                            let d = h.state::<Desktop>();
                            native::update(&h, &d.core);
                            let _ = d.publish(&h);
                        }
                    }
                }
            });
            if !args.iter().any(|a| a == "--background") {
                activate(app.handle(), args);
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Focused(false)) {
                let h = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    let Some(main) = h.get_webview_window("main") else {
                        return;
                    };
                    if !main.is_visible().unwrap_or(false) {
                        return;
                    }
                    let since = std::time::Instant::now();
                    let shown = *h.state::<Desktop>().shown.lock().unwrap();
                    let grace = Duration::from_millis(600).saturating_sub(shown.elapsed());
                    tokio::time::sleep(grace.max(Duration::from_millis(80))).await;
                    while windrop_win_shell::chrome::left_button_down() {
                        tokio::time::sleep(Duration::from_millis(80)).await;
                    }
                    if shown != *h.state::<Desktop>().shown.lock().unwrap()
                        || !main.is_visible().unwrap_or(false)
                        || h.webview_windows()
                            .values()
                            .any(|w| w.is_focused().unwrap_or(false))
                    {
                        return;
                    }
                    if !grace.is_zero()
                        || h.state::<Desktop>()
                            .last_drag
                            .lock()
                            .unwrap()
                            .is_some_and(|at| at >= since)
                    {
                        let _ = main.set_focus();
                    } else {
                        let _ = hide(&main);
                    }
                });
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                if let Some(w) = window.get_webview_window(window.label()) {
                    if hide(&w).is_ok() {
                        api.prevent_close();
                    }
                }
            }
        })
        .build(tauri::generate_context!())?;
    app.run(move |_, event| match event {
        tauri::RunEvent::ExitRequested {
            api, code: None, ..
        } => api.prevent_exit(),
        tauri::RunEvent::Exit => shutdown.store(true, Ordering::Release),
        _ => {}
    });
    Ok(())
}
