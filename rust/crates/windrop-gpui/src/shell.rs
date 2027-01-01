// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
use super::*;
use live::{Action, Snapshot};
use windrop_core::{l10n::L, settings::Settings};
use windrop_win_shell::{
    contract::{ShellEvent as E, ShellLocalizedStrings, ShellPeerCard, ShellUiSnapshot},
    host::NativeHost,
};
use serde_json::json;
use std::{sync::mpsc, time::Duration};

#[cfg(windows)]
mod anchor;

// GPUI on Windows posts WM_QUIT when its last HWND disappears.
struct Anchor;
impl Render for Anchor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
/// Staged paths the drag-float window must flag as unsupported: links stay valid,
/// everything else must be an existing regular file (WPF `IsInvalidPath` / `SendRules.Check`).
pub(super) fn invalid_staged(files: &[String]) -> Vec<String> {
    files
        .iter()
        .filter(|p| {
            if windrop_core::transfers::is_sendable_url(p) {
                return false;
            }
            let path = std::path::Path::new(p.as_str());
            path.is_dir() || !path.is_file()
        })
        .cloned()
        .collect()
}
pub(super) fn snapshot(s: &Settings, state: &Snapshot) -> ShellUiSnapshot {
    let mut devices = Vec::new();
    let mut tray_only = Vec::new();
    let cards=linked::cards(&state.links,&state.devices,&state.ignored_links);
    for p in &cards {
        let ask = &p["ask"];
        let get = |k: &str| p[k].as_str().unwrap_or_default().to_owned();
        let card = ShellPeerCard {
            id: if p["canCancel"]==true && p["rawId"].is_string(){get("rawId")}else{get("id")},
            name: get("name"),
            model: get("model"),
            protocol: get("protocol"),
            protocol_label: get("protocolLabel"),
            status: get("status"),
            state: get("state"),
            is_default: p["isDefault"] == true,
            busy: p["busy"] == true,
            progress: p["progress"].as_f64().unwrap_or_default(),
            can_cancel: p["canCancel"] == true,
            confirm_cancel: p["confirmCancel"] == true,
            for_ask: p["forAsk"] == true,
            receive_waiting: ask.is_object() && ask["receiving"] != true,
            receive_receiving: ask["receiving"] == true,
            receive_progress: ask["progress"].as_f64().unwrap_or_default().clamp(0., 1.),
            receive_progress_known: ask["receiveProgressKnown"] == true,
        };
        if card.for_ask || p["presence"]=="offline" || p["stale"] == true || p["unsupported"] == true {
            if card.receive_waiting || card.receive_receiving || card.is_busy() {
                tray_only.push(card)
            }
        } else {
            devices.push(card)
        }
    }
    ShellUiSnapshot {
        theme:skin::native(state),
        default_targets:windrop_core::default_target::DefaultDevices::load(&s.default_devices)
            .into_iter().map(|d|windrop_win_shell::contract::ShellDefaultTarget{
                name:d.name,protocol:d.protocol,key:d.key
            }).collect(),
        strings: ShellLocalizedStrings::from_core_l10n(),
        air_state: state.wifi["radio"]
            .as_str()
            .unwrap_or("service_stopped")
            .into(),
        plugin_tray_menus: state.tray_groups.clone(),
        tray_icon_mode: s.tray_icon.clone(),
        allow_discoverable: s.discoverable,
        mode: state.wifi["mode"].as_str().unwrap_or("off").into(),
        auto_accept_mode: s.auto_accept_mode.clone(),
        finder_look: state.finder_look,
        drag_float_enabled: state.options.get(preferences::FLOAT_OPTION).copied().unwrap_or(false),
        drag_float_pinned: s.drag_float_pinned,
        drag_float_anchor: s.drag_float_anchor,
        drag_float_dock: s.drag_float_dock.clone(),
        drag_float_x: s.drag_float_x,
        drag_float_y: s.drag_float_y,
        staged: state.files.clone(),
        invalid_staged: invalid_staged(&state.files),
        devices,
        tray_only,
        ..Default::default()
    }
}
fn open_anchor(cx: &mut App) -> Task<gpui::Result<WindowHandle<Anchor>>> {
    let bounds = Bounds::centered(None, size(px(4.), px(4.)), cx);
    cx.open_window(
        WindowOptions {
            show: false,
            focus: false,
            kind: WindowKind::PopUp,
            titlebar: None,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        },
        |win, cx| {
            #[cfg(windows)]
            if !anchor::protect(placement::handle(win) as _) {
                eprintln!("Could not protect the hidden tray window");
            }
            cx.new(|_| Anchor)
        },
    )
}

pub fn start(
    base: &mut Ui,
    cx: &mut App,
    tx: mpsc::Sender<E>,
    rx: mpsc::Receiver<E>,
) -> Result<Option<Task<Result<(), String>>>, String> {
    let Some(l) = base.live.clone() else {
        return Ok(None);
    };
    let path = AppPaths::discover().map_err(|e| e.to_string())?.settings;
    let repo = SettingsRepository(path);
    let mut settings = repo.load().map_err(|e| e.to_string())?;
    // The actor publishes the effective Finder state after loading modules.json.
    settings.finder_look = base.state.finder_look;
    settings.drag_float_window = false; // wait for the module-filtered snapshot
    L::use_lang(&settings.language);
    use windrop_win_shell::shell_reg;
    shell_reg::set_identity();
    if std::env::current_exe().is_ok_and(|exe| {
        exe.with_file_name("windrop-engine.exe").is_file()
            || exe.with_file_name("windrop-service-rs.exe").is_file()
    }) {
        shell_reg::register_shell(settings.start_with_windows, L::code(), &L::t("verb"));
        shell_reg::register_identity();
    }
    let events = tx.clone();
    let host = NativeHost::start_with_menu(
        settings.clone(),
        snapshot(&settings, &base.state),
        move |e| {
            let _ = tx.send(e);
        },
        true,
    )?;
    base.shell_events = Some(events);
    let anchor = open_anchor(cx);
    let ui = base.clone();
    Ok(Some(cx.spawn(async move |cx| {
        // The anchor only keeps the process alive after closing the last
        // window. Even without it, keep the native host and live UI working.
        let ready = anchor.await.map(|_| ()).map_err(|e| format!("Could not initialize the tray: {e}"));
        cx.update(move |cx| {
            cx.spawn(async move |cx| {
                drive(cx, ui, l, settings, repo, host, rx).await;
            }).detach();
        });
        ready
    })))
}
// The settings editor shares the Main window. It must not count as a
// discovery panel just because the host HWND is open or has focus.
fn discovery_panel(page: Page, tab: Option<usize>) -> bool {
    page == Send || (page == Main && tab.is_none())
}

// Windows that accept dropped files, so the floating pill is not needed there.
fn drop_panels(cx: &App) -> Vec<AnyWindowHandle> {
    cx.windows().into_iter()
        .filter(|h| h.downcast::<crate::finder::Finder>().is_some()
            || h.downcast::<Ui>().is_some_and(|h|
                h.read(cx).is_ok_and(|u| discovery_panel(u.page, u.nav.tab))))
        .collect()
}

fn with_panels(mut s: ShellUiSnapshot, panels: &[(AnyWindowHandle, isize)]) -> ShellUiSnapshot {
    s.drop_windows = panels.iter().map(|(_, raw)| *raw).collect();
    s
}

/// Hand a double-clicked package to the settings page, which reports the result.
/// The page may still be loading its own data, so wait until it is idle.
fn install_opened(action: &'static str, path: String, cx: &mut App) {
    let Some(editor) = cx.windows().iter().filter_map(|h| h.downcast::<Ui>())
        .find_map(|h| h.read(cx).ok().and_then(|u| u.nav.editor.clone())) else { return };
    let editor = editor.downgrade();
    cx.spawn(async move |cx| {
        for _ in 0..100 {
            let started = editor.update(cx, |ui, cx| {
                let idle = !ui.prefs.busy;
                if idle { ui.perform(action, json!({"path": path}), cx) }
                idle
            });
            if started.unwrap_or(true) { return }
            cx.background_executor().timer(Duration::from_millis(100)).await;
        }
    }).detach();
}

async fn drive(
    cx: &mut AsyncApp,
    mut ui: Ui,
    l: live::Live,
    mut settings: Settings,
    repo: SettingsRepository,
    host: NativeHost,
    rx: mpsc::Receiver<E>,
) {
    let mut visible = false;
    let mut looking = false;
    let mut prompt=None;
    let mut foreground = false;
    let mut main_was_open = false;
    let mut login: Option<(usize,Instant,u64)>=None;
    let mut main_closed = None;
    let mut panels: Vec<(AnyWindowHandle, isize)> = Vec::new();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let mut open = None;
        let mut tab = None;
        let mut package = None;
        let mut toggle = false;
        let mut finder_sync = false;
        if let Some(state) = l.changed(ui.state.version) {
            if state.saved != ui.state.saved {
                if let Ok(s) = repo.load() {
                    let language_changed = settings.language != s.language;
                    if language_changed {
                        L::use_lang(&s.language);
                    }
                    if settings.start_with_windows != s.start_with_windows || language_changed {
                        if let Ok(exe)=std::env::current_exe(){
                            if exe.with_file_name("windrop-engine.exe").is_file() ||
                               exe.with_file_name("windrop-service-rs.exe").is_file(){
                                if language_changed {
                                    windrop_win_shell::shell_reg::register_shell(s.start_with_windows, L::code(), &L::t("verb"));
                                } else {
                                    windrop_win_shell::shell_reg::register_startup(&exe.to_string_lossy(),s.start_with_windows);
                                }
                            }
                        }
                    }
                    settings = s
                }
            }
            // Do not treat the initial snapshot as an instruction to open
            // a Finder window on a background launch.
            finder_sync = ui.state.version != 0 && ui.state.finder_look != state.finder_look;
            settings.finder_look = state.finder_look;
            settings.drag_float_window = state.options.get(preferences::FLOAT_OPTION).copied().unwrap_or(false);
            host.update(settings.clone(), with_panels(snapshot(&settings, &state), &panels));
            if skin::changed(&ui.state, &state) && skin::activate(&state) {
                let _ = cx.update(|cx| cx.refresh_windows());
            }
            let _=cx.update(|cx|plugin_views::sync_prompt(&mut prompt,state.plugin_dialog.as_ref(),&l,cx));
            if ui.state.control_page.0 != state.control_page.0 {
                login=None;
                match state.control_page.1.as_str() {
                    kind @ ("apple_login"|"xiaomi_login")=>{
                        let i=if kind=="apple_login" {2}else{3};
                        login=Some((i,Instant::now(),state.control_page.0));
                        open=Some(Page::Settings);
                        tab=Some(i);
                    }
                    "home" => open=Some(Main),
                    "send" => open=Some(Send),
                    "wifi" => open=Some(Wifi),
                    "history" => open=Some(History),
                    page => {
                        tab=["general","network","account","sharing","plugins","store","adapter","updates","assistant"]
                            .iter().position(|&p|p==page);
                        if tab.is_some() { open=Some(Page::Settings); }
                    }
                }
            }
            ui.apply(state);
        }
        while let Ok(e) = rx.try_recv() {
            match e{
 E::TrayQuit=>{host.stop();let _=cx.update(|cx|cx.quit());return}
 E::TrayLeftClick=>toggle=true,
 E::TrayOpenMain=>open=Some(Main),
 E::TrayOpenWifi=>open=Some(Wifi),E::TrayOpenSettings(target)=>{open=Some(Page::Settings);tab=Some(match target.as_str(){"network"=>1,"appleid"=>2,"share"|"mta"=>3,"plugins"=>4,"store"=>5,"advanced"|"hardware"=>6,"about"|"updates"=>7,_=>0})},
 E::TrayPluginAction{plugin_id,action_id}=>l.send(Action::PluginAction(json!({"source":"tray","pluginId":plugin_id,"actionId":action_id}))),
 E::TrayRunReport=>l.send(Action::Report),
 E::TrayToggleDiscoverable(on)=>l.send(Action::Settings(json!({"Discoverable":on}))),
 E::TrayToggleAutoAccept=>{
 if settings.auto_accept_mode=="off" {
     let l=l.clone();
     let _=cx.update(|cx|super::confirm::ask(cx,L::t("recv.autoAcceptAsk"),L::t("dialog.confirm"),
         move |_|l.send(Action::Settings(json!({"AutoAcceptMode":"everyone","Ask":false})))));
 } else {
     l.send(Action::Settings(json!({"AutoAcceptMode":"off","Ask":true})))
 }
 }
 E::TraySelectMode(mode)=>l.send(Action::Service(json!({"do":"mode","mode":mode}))),
 E::DragFloatLookingChanged(on)=>{looking=on;l.send(Action::Look(visible||looking,visible))}
 E::DragFloatClear=>l.send(Action::Clear),
 E::DragFloatRemoveStaged(path)=>l.send(Action::Unstage(path)),
 E::DragFloatStripInvalid=>{
 for path in invalid_staged(&ui.state.files){l.send(Action::Unstage(path))}
 }
 E::DragFloatPinChanged(on)=>l.send(Action::Settings(json!({"DragFloatPinned":on}))),
 // RegisterHotKey failed because another process owns the combo; surface it
 // the way the WPF settings page does instead of silently keeping the old key.
 E::HotkeyRejected(combo)=>{
 let _=windrop_win_shell::toast::show_toast(&windrop_win_shell::contract::ToastPayload::Copied{title:"Archura Windrop".to_owned(),body:L::f("set.hotkeyTaken",&[&combo])});
 }
 E::DragFloatPlacementChanged{dock,anchor,x,y}=>l.send(Action::Settings(json!({"DragFloatDock":dock,"DragFloatAnchor":anchor,"DragFloatX":x,"DragFloatY":y}))),
 E::DragFloatCancelDevice(id)=>l.send(Action::Transfer("arm_or_cancel_transfer",json!({"deviceId":id}))),
 E::DragFloatSend{items,target_ids}=>{
 if target_ids.is_empty() {
     // Keep dropped files on the native card. Only the explicit open
     // command (empty payload) switches to the full send window.
     if items.is_empty() { open=Some(Send) } else { ui.stage_files(items) }
 }
 else if linked::is_group_drop(&ui.state.links,&ui.state.raw_peers,&target_ids){
     ui.float_links(&target_ids,items);
     open=Some(Send);
 }
 else{l.send(Action::Transfer("send_to_devices",json!({"deviceIds":target_ids,"files":if items.is_empty(){serde_json::Value::Null}else{json!(items)}})))}
 }
 E::DragFloatAddFiles=>ui.pick(None),
 E::HotkeyTriggered{selected_files}=>{
 if selected_files.is_empty(){open=Some(Main)}else{
    l.send(Action::Explorer(selected_files.iter().map(|p|p.to_string_lossy().into_owned()).collect(),true));
    open=Some(Send)
 }
 }
 E::SecondInstanceArgs(args)=>{
 if let Some(uri)=args.iter().find(|a|a.starts_with("windrop:")){
     match toast_action(uri,&settings) {
         Some(ToastAction::Answer(token,accept,always))=>l.send(Action::Transfer("answer_toast",json!({"token":token,"accept":accept,"alwaysAccept":always}))),
         Some(ToastAction::Link(url))=>{let _=cx.update(|cx|cx.open_url(&url));}
         Some(ToastAction::Folder(path))=>{let _=std::process::Command::new("explorer.exe").arg(super::pages::shell_display_path(&path)).spawn();}
         Some(ToastAction::Copy(record))=>{std::thread::spawn(move || copy_received(record));}
         Some(ToastAction::Update)=>{open=Some(Settings);tab=Some(7);}
         _=>open=Some(Main),
     }
 } else if let Some((action,path))=package_arg(&args) {
     open=Some(Settings);
     tab=Some(if action=="theme_file"{0}else{4});
     package=Some((action,path));
 } else {
 let (send,files)=send_args(&args);
 if files.is_empty(){open=Some(if send{Send}else{Main})}else{l.send(Action::Explorer(files,send));open=Some(Send)}
 }
 }
 // The WebView drag callbacks are only emitted by the Tauri drop hook, and the
 // native host never deactivates the app; accept them so the match stays exhaustive.
 E::WebViewDropQuery{..}|E::WebViewDragLeft{..}|E::WebViewDropped{..}|E::AppDeactivated{..}=>{}
 }
        }
        let moved = cx.update(|cx| {
            let open = drop_panels(cx);
            if open.iter().eq(panels.iter().map(|(h, _)| h)) {
                return false;
            }
            panels = open.into_iter()
                .filter_map(|h| h.update(cx, |_, w, _| placement::handle(w)).ok().map(|raw| (h, raw)))
                .collect();
            true
        });
        if moved {
            host.update(settings.clone(), with_panels(snapshot(&settings, &ui.state), &panels));
        }
        cx.update(|cx| {
                let main = cx
                    .windows()
                    .iter()
                    .filter_map(|h| h.downcast::<Ui>())
                    .find(|h| h.read(cx).is_ok_and(|s| s.page == Main));
                if main_was_open && main.is_none() {
                    main_closed = Some(Instant::now());
                }
                main_was_open = main.is_some();
                if toggle && open.is_none() && settings.finder_look {
                    if crate::finder::is_open(cx) {
                        crate::finder::close(cx);
                    } else {
                        crate::finder::open(&ui, cx);
                    }
                } else if toggle && open.is_none() {
                    if let Some(h) = main {
                        let _ = h.update(cx, |s, w, cx| {
                            if s.panel.shown.elapsed() > Duration::from_millis(600) {
                                s.close_panel(w, cx);
                            } else if s.panel.closing.is_none() {
                                placement::show_main(w,cx);
                            }
                        });
                    } else if main_closed
                        .is_none_or(|at| at.elapsed() >= Duration::from_millis(400))
                    {
                        open = Some(Main);
                    }
                }
                if finder_sync {
                    if settings.finder_look {
                        if let Some(h) = cx
                            .windows()
                            .iter()
                            .filter_map(|h| h.downcast::<Ui>())
                            .find(|h| h.read(cx).is_ok_and(|u| u.page == Main))
                        {
                            let _ = h.update(cx, |_, w, _| w.remove_window());
                        }
                        crate::finder::open(&ui, cx);
                    } else {
                        crate::finder::close(cx);
                    }
                }
                if let Some(page) = open {
                    if settings.finder_look && matches!(page, Main | Send) {
                        crate::finder::open(&ui, cx);
                    } else {
                        main_was_open |= page == Main;
                        ui.open_tab(page, tab.filter(|_| page == Page::Settings), cx);
                    }
                    if let Some((action, path)) = package {
                        install_opened(action, path, cx);
                    }
                    if page==Send {ui.links_ui.close();}
                    cx.activate(true)
                }
                if let Some((i,at,id))=login {
                    if at.elapsed()>Duration::from_secs(5) || !ui.state.mcp.write {
                        l.send(Action::LoginRequest(id, if ui.state.mcp.write { "timeout" } else { "cancelled" }));
                        login=None;
                    } else if let Some(h)=main {
                        let _=h.update(cx,|owner,w,cx|{
                            if let Some(editor)=owner.nav.editor.as_ref().filter(|_|owner.nav.tab==Some(i)) {
                                login=None;
                                editor.update(cx,|pane,cx|{
                                    if i==2 {pane.open_login(false,false,w,cx)} else {pane.xiaomi_begin(cx)}
                                    l.send(Action::LoginRequest(id, "dispatched"));
                                    cx.notify();
                                });
                            }
                        });
                    }
                }
                let now = crate::finder::is_open(cx) || cx
                    .windows()
                    .iter()
                    .filter_map(|h| h.downcast::<Ui>())
                    .any(|h| h.read(cx).is_ok_and(|u| discovery_panel(u.page, u.nav.tab)));
                let active = cx.active_window().is_some_and(|h| h.downcast::<crate::finder::Finder>().is_some())
                    || cx.active_window().and_then(|h| h.downcast::<Ui>())
                    .is_some_and(|h| h.read(cx).is_ok_and(|u| discovery_panel(u.page, u.nav.tab)));
                if active != foreground {
                    foreground = active;
                    l.send(Action::Foreground(active));
                }
                if now != visible {
                    visible = now;
                    l.send(Action::Look(visible || looking, visible))
                }
            });
    }
}

use windrop_core::history::TransferRecord;
#[derive(Debug,PartialEq)]
enum ToastAction {
    Answer(String,bool,bool),
    Link(String),
    Folder(std::path::PathBuf),
    Copy(TransferRecord),
    Update,
}

fn toast_action(uri: &str, settings: &Settings) -> Option<ToastAction> {
    // Read persisted history, including on a cold launch before the first actor snapshot.
    let history = if uri.starts_with("windrop:openurl?") || uri.starts_with("windrop:copy?") || uri.starts_with("windrop:folder?") {
        TransferHistory::load(&AppPaths::discover().ok()?.history)
    } else { Vec::new() };
    resolve_action(uri, &history, &settings.effective_save_folder())
}

fn resolve_action(uri: &str, history: &[TransferRecord], inbox: &std::path::Path) -> Option<ToastAction> {
    let rest = uri.strip_prefix("windrop:")?;
    let (path, query) = rest.split_once('?').unwrap_or((rest,""));
    let param = |key: &str| query.split('&').filter_map(|kv| kv.split_once('='))
        .find(|(k,_)| *k == key).map(|(_,v)| percent_decode(v));
    match path {
        "answer" => {
            let id = param("id").filter(|id| !id.is_empty())?;
            let accept = match param("accept")?.as_str() { "1" => true, "0" => false, _ => return None };
            Some(ToastAction::Answer(id, accept, accept && param("always").as_deref()==Some("1")))
        }
        "update" => Some(ToastAction::Update),
        "openurl" | "copy" => {
            let id = param("id").filter(|id| !id.is_empty())?;
            let row = history.iter().find(|r| r.id == id && r.is_received() && !r.failed())?;
            if path == "copy" { Some(ToastAction::Copy(row.clone())) }
            else if TransferHistory::is_web_url(&row.url) { Some(ToastAction::Link(row.url.clone())) }
            else { None }
        }
        "folder" => {
            // AirDrop reports its folder with a \\?\ prefix, the settings do not (#735).
            let plain = super::pages::shell_display_path;
            let dir = plain(std::path::Path::new(&param("path")?));
            if dir.is_absolute() && (dir == plain(inbox) || history.iter().filter(|r| r.is_received())
                .flat_map(|r| &r.paths).filter_map(|p| std::path::Path::new(p).parent())
                .any(|p| plain(p) == dir))
                && dir.is_dir() { Some(ToastAction::Folder(dir)) } else { None }
        }
        _ => None,
    }
}

fn copy_received(row: TransferRecord) {
    use windrop_win_shell::{clipboard, contract::ToastPayload, toast::show_toast};
    let paths = row.paths.iter().map(std::path::PathBuf::from).collect::<Vec<_>>();
    let result = clipboard::set_clipboard_dual(&paths, row.is_link().then_some(&row.url), true);
    let (title,body) = if result.ok {
        (L::t("clip.copiedTitle"),L::f("clip.copied",&[&result.label]))
    } else { (L::t("clip.failedTitle"),result.error) };
    let _ = show_toast(&ToastPayload::Copied { title,body });
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex_digit(b[i + 1]), hex_digit(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn hex_digit(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod transfer_tests {
    use super::{Settings, Snapshot, json, snapshot};
    use windrop_win_shell::tray::{TrayReceiveState::*, tray_receive_status};
    #[test]
    fn settings_do_not_hold_the_radio_but_returning_to_radar_does() {
        use super::{Page::*, discovery_panel, navigation};
        for tab in 0..=crate::apps::FIRST + 1 {
            assert!(!discovery_panel(Main, Some(tab)));
        }
        assert!(!discovery_panel(Main, Some(navigation::WIFI)));
        assert!(!discovery_panel(Settings, None));
        assert!(!discovery_panel(Wifi, None));
        assert!(!discovery_panel(History, None));
        assert!(discovery_panel(Main, None));
        assert!(discovery_panel(Send, None));
    }

    #[test]
    fn drag_float_requires_a_live_enabled_option() {
        let raw = Settings { drag_float_window: true, ..Default::default() };
        let mut s = Snapshot::default();
        assert!(!snapshot(&raw, &s).drag_float_enabled);
        s.options = vec![true; super::preferences::FLOAT_OPTION+1];
        assert!(snapshot(&raw, &s).drag_float_enabled);
        s.options[super::preferences::FLOAT_OPTION] = false;
        assert!(!snapshot(&raw, &s).drag_float_enabled);
    }

    #[test]
    fn transfer_state_priority_and_cleanup() {
        let mut s = Snapshot {
            wifi: json!({"radio":"ready"}),
            ..Default::default()
        };
        let check = |state: &Snapshot| {
            let v = snapshot(&Settings::default(), state);
            let (kind, text) = tray_receive_status(&v);
            println!("tray: {kind:?} {text}, targets={}", v.devices.len());
            (kind, text, v.devices.len())
        };
        assert_eq!(check(&s).0, Idle);
        s.devices.push(
            json!({"id":"tx","busy":true,"state":"sending","status":"发送中 19%","progress":0.19}),
        );
        assert_eq!(check(&s), (Sending, "发送中 19%".into(), 1));
        s.devices
            .push(json!({"id":"ask","forAsk":true,"ask":{"id":"r1","receiving":false}}));
        let waiting = check(&s);
        assert_eq!((waiting.0, waiting.2), (Waiting, 1));
        s.devices[1]["ask"]["receiving"] = json!(true);
        let unknown = check(&s);
        assert_eq!(unknown.0, Receiving);
        assert!(!unknown.1.contains('%'));
        s.devices[1]["ask"]["receiveProgressKnown"] = json!(true);
        s.devices[1]["ask"]["progress"] = json!(0.42);
        assert!(check(&s).1.contains("42%"));
        s.devices
            .push(json!({"id":"rx2","stale":true,"ask":{"id":"r2","receiving":true}}));
        assert_eq!(check(&s), unknown);
        s.devices.truncate(1);
        assert_eq!(check(&s).0, Sending);
        s.devices[0] = json!({"id":"tx","state":"cancelled","busy":false});
        assert_eq!(check(&s).0, Idle);
    }
}

#[cfg(test)]
mod toast_uri_tests {
    use super::percent_decode;
    #[test]
    fn decodes_toast_answer_ids() {
        assert_eq!(percent_decode("3f1a%2Db"), "3f1a-b");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("%zz%2"), "%zz%2");
    }
}

#[cfg(test)]
mod activation_tests {
    use super::{resolve_action, ToastAction, TransferRecord};
    use std::path::Path;
    #[test]
    fn activation_requires_a_known_inbox_record() {
        let item = TransferRecord { id: "a-b".into(), url: "https://example.com/ok".into(), ..Default::default() };
        let rows = [item.clone()];
        let resolve = |uri| resolve_action(uri, &rows, Path::new("unused"));
        assert_eq!(resolve("windrop:openurl?id=a%2Db"), Some(ToastAction::Link(item.url.clone())));
        assert_eq!(resolve("windrop:copy?id=a-b"), Some(ToastAction::Copy(item)));
        assert_eq!(resolve("windrop:openurl?id=missing&url=https://example.com"), None);
        assert_eq!(resolve("windrop:folder?path=C%3A%5CWindows"), None);
        assert_eq!(resolve("windrop:answer?id=x&accept=1&always=1"), Some(ToastAction::Answer("x".into(),true,true)));
        assert_eq!(resolve("windrop:answer?id=x&accept=0&always=1"), Some(ToastAction::Answer("x".into(),false,false)));
        assert_eq!(resolve("windrop:answer?id=x"), None);
    }

    #[test]
    fn copy_keeps_every_path_and_folder_is_scoped() {
        let folder = tempfile::tempdir().unwrap();
        let row = TransferRecord { id: "files".into(), paths: vec!["1.jpg".into(),"2.mov".into()], ..Default::default() };
        let uri = format!("windrop:folder?path={}",folder.path().display());
        assert_eq!(resolve_action(&uri, &[], folder.path()), Some(ToastAction::Folder(folder.path().into())));
        assert_eq!(resolve_action("windrop:copy?id=files",std::slice::from_ref(&row),folder.path()),Some(ToastAction::Copy(row)));
        let other = tempfile::tempdir().unwrap();
        let uri = format!("windrop:folder?path={}",other.path().display());
        assert_eq!(resolve_action(&uri, &[], folder.path()), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_with_the_long_path_prefix_still_opens() {
        let inbox = tempfile::tempdir().unwrap();
        // Sorted into a subfolder, so only the inbox itself can match.
        let row = TransferRecord { id: "photo".into(),
            paths: vec![format!(r"\\?\{}\Pictures\1.png", inbox.path().display())], ..Default::default() };
        let uri = format!(r"windrop:folder?path=%5C%5C%3F%5C{}", inbox.path().display());
        assert_eq!(resolve_action(&uri, &[row], inbox.path()), Some(ToastAction::Folder(inbox.path().into())));
    }
}
