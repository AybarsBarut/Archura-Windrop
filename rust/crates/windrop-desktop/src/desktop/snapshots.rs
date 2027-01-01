//! Offline render harness. Only the dedicated capture process registers next_frame.
use super::*;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};
use webview2_com::{CapturePreviewCompletedHandler, Microsoft::Web::WebView2::Win32::*};
use windows::{
    core::HSTRING,
    Win32::{System::Com::*, UI::Shell::SHCreateStreamOnFileEx},
};
struct Queue {
    dir: PathBuf,
    last: Option<PathBuf>,
    frames: VecDeque<(String, Value)>,
}
const TIMES: [usize; 10] = [0, 120, 240, 360, 440, 520, 600, 700, 820, 1000];
fn strips(dir: &Path) -> Result<(), String> {
    for kind in ["send", "receive"] {
        let mut frames = vec![];
        for t in TIMES {
            let file = dir.join(format!(".motion-{kind}-{t}.png"));
            frames.push(image::open(&file).map_err(err)?.into_rgba8());
            std::fs::remove_file(file).map_err(err)?;
        }
        let (w, h) = frames[0].dimensions();
        let mut strip = image::RgbaImage::new(w * frames.len() as u32, h);
        for (i, frame) in frames.iter().enumerate() {
            image::imageops::replace(&mut strip, frame, (i as u32 * w) as i64, 0);
        }
        strip
            .save(dir.join(format!("motion-{kind}.png")))
            .map_err(err)?;
    }
    Ok(())
}
async fn capture(w: &WebviewWindow, path: PathBuf) -> Result<(), String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    w.with_webview(move |v| unsafe {
        let start = || -> windows::core::Result<()> {
            let core = v.controller().CoreWebView2()?;
            let stream = SHCreateStreamOnFileEx(
                &HSTRING::from(path.as_os_str()),
                STGM_WRITE.0 | STGM_CREATE.0 | STGM_SHARE_EXCLUSIVE.0,
                0,
                true,
                None,
            )?;
            let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
                let _ = tx.send(result.map_err(err));
                Ok(())
            }));
            core.CapturePreview(
                COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
                &stream,
                &handler,
            )
        };
        if let Err(e) = start() {
            eprintln!("{e}");
        }
    })
    .map_err(err)?;
    tokio::time::timeout(Duration::from_secs(10), rx)
        .await
        .map_err(err)?
        .map_err(err)?
}
#[tauri::command]
async fn next_frame(
    window: WebviewWindow,
    q: tauri::State<'_, tokio::sync::Mutex<Queue>>,
) -> Reply {
    let mut q = q.lock().await;
    let step = async {
        if let Some(last) = q.last.take() {
            capture(&window, last).await?;
        }
        let Some((name, payload)) = q.frames.pop_front() else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            strips(&q.dir)?;
            window.app_handle().exit(0);
            return Ok(Value::Null);
        };
        let kind = payload["view"].as_str().unwrap();
        let (w, h, _) = dimensions(if kind.starts_with("main-") {
            "main"
        } else if kind.starts_with("settings-") {
            "settings"
        } else if kind == "wifi-windows" {
            "wifi"
        } else {
            kind
        })?;
        let h = match name.as_str() {
            "main" | "main-list" => 1000.,
            "settings-general-drag" => 1300.,
            _ => h,
        };
        window
            .set_size(tauri::LogicalSize::new(w, h))
            .map_err(err)?;
        q.last = Some(q.dir.join(format!("{name}.png")));
        Ok(payload)
    }
    .await;
    if let Err(e) = &step {
        eprintln!("snapshot: {e}");
        window.app_handle().exit(1);
    }
    step
}
fn sample(name: &str, mut state: Value) -> Value {
    let air = match name {
        "main-starting" => "starting",
        "main-standby" => "standby",
        "main-off" => "off",
        "main-error" => "error",
        "main-noservice" => "service_stopped",
        "main-nocard" => "no_adapter",
        _ => "ready",
    };
    state["model"]["air"] = json!(air);
    state["model"]["status"] = json!(air);
    state["model"]["mode"] = json!("concurrent");
    state["model"]["radioOn"] = json!(air == "ready");
    state["model"]["looking"] = json!(air == "ready");
    state["settings"]["deviceName"] = json!("Windrop PC");
    state["model"]["ssid"] = json!("Office-5G");
    state["settings"]["saveFolder"] = json!("E:\\windrop");
    state["settings"]["language"] = json!(L::code());
    if name == "send" || name == "finder" {
        state["files"] = json!(["IMG_2048.HEIC", "Plan.pdf"]);
    }
    if name == "main" || name == "main-list" {
        state["model"]["update"] = json!("0.14.0");
    }
    state["history"] = json!([{"id":"1","direction":"received","peer":"iPhone","name":"IMG_0042.jpg","paths":["IMG_0042.jpg"],"url":"","bytes":4200000,"status":"done","error":"","livePhoto":false,"when":"2026-01-01T12:00:00Z"}]);
    for (peer, file, direction, status, url) in [
        (
            "iPhone",
            "b23.tv/BV1xx411c7mD",
            "received",
            "done",
            "https://b23.tv/BV1xx411c7mD",
        ),
        ("MacBook Air", "1 video", "received", "failed", ""),
        ("iPad Pro", "Plan.pdf", "sent", "done", ""),
    ] {
        let label = if file == "1 video" {
            L::f("what.videos", &[&1])
        } else {
            file.to_owned()
        };
        state["history"].as_array_mut().unwrap().push(json!({"id":file,"direction":direction,"peer":peer,"name":label,"paths":[],"url":url,"bytes":0,"status":status,"error":"","livePhoto":false,"when":"2026-01-01T12:00:00Z"}));
    }
    if air == "ready" && name != "main-empty" {
        let mut devices = vec![];
        for (i, (device, kind, status)) in [
            ("iPhone", "phone", ""),
            ("MacBook Air", "laptop", "sending"),
            ("iPad Pro", "tablet", "sent"),
            ("iPhone 15 Pro Max", "phone", "declined"),
        ]
        .iter()
        .enumerate()
        {
            let mut d = json!({"id":format!("peer{i}"),"name":device,"model":device,"address":"","protocol":"airdrop","protocolLabel":"AirDrop","isMta":false,"unsupported":false,"deviceKind":kind,"artIconUrl":null,"status":if i==0{String::new()}else{L::t(&format!("send.{status}")).replace("{0:P0}","42%")},"progress":if i==1{0.42}else{0.0},"busy":i==1,"stale":false,"confirmCancel":false,"isDefault":false,"canCancel":i==1,"state":status,"forAsk":false});
            if i == 1 {
                d["status"] = json!(format!(
                    "{} · 48.5 MB/s",
                    L::t("send.sending").replace("{0:P0}", "42%")
                ));
            }
            if i == 0 && name != "main-done" {
                d["ask"] = json!({"id":"rx","sender":device,"model":device,"what":L::f("what.photos",&[&3]),"wants":L::f("ask.wants",&[&L::f("what.photos",&[&3])]),"status":if name=="main-receiving"{format!("{} · 46.2 MB/s",L::t("req.receivingPct").replace("{0:P0}","60%"))}else{String::new()},"progress":0.6,"receiveProgressKnown":true,"receiving":name=="main-receiving"});
            }
            devices.push(d);
        }
        state["devices"] = Value::Array(devices);
    }
    state
}
pub(super) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let dir = PathBuf::from(args.get(1).ok_or("missing directory")?);
    std::fs::create_dir_all(&dir)?;
    let arg = |k: &str| args.windows(2).find(|p| p[0] == k).map(|p| p[1].as_str());
    L::use_lang(arg("--lang").unwrap_or("en"));
    let tmp = tempfile::tempdir()?;
    let core = CoreRuntime::new(
        windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
        vec![],
    );
    core.update_settings(&json!({"Accent":arg("--accent").unwrap_or("teal"),"DeviceView":arg("--view").unwrap_or("radar")}))?;
    let d = isolated(core);
    let forced = if args.iter().any(|s| s == "--dark") {
        Some(true)
    } else if args.iter().any(|s| s == "--light") {
        Some(false)
    } else {
        None
    };
    let pack = if let Some(file) = arg("--theme") {
        packs::validate(Path::new(file))?
    } else {
        theme::builtins()
            .iter()
            .find(|t| t["id"] == arg("--accent").unwrap_or("teal"))
            .unwrap_or(&theme::builtins()[0])
            .clone()
    };
    let theme = Desktop::theme_from(&pack, forced)?;
    let locale = d.locale()?;
    let state = d.snapshot()?;
    let mut frames = VecDeque::new();
    for name in "send drag-float-pill drag-float-pill-default drag-float-expand drag-float-staged drag-float-pinned warning confirm module-dialog xiaomi-pair appleid finder main main-list settings-general settings-general-drag settings-network settings-appleid settings-plugins settings-mta settings-mta-empty settings-hardware settings-updates history wifi wifi-windows tray main-receiving main-done main-empty main-starting main-standby main-off main-error main-noservice main-nocard".split_whitespace(){
 if name.starts_with("drag-")||name=="tray"{
 std::fs::write(dir.join(format!("{name}.png")),windrop_win_shell::host::snapshot(name,theme::tokens(&theme))?)?;continue
 }
 let extra=match name {
    "wifi-windows"=>json!({"mode":"ondemand"}),
    "wifi"=>json!({"wifi":{"state":"connected","connected":"Office-5G","ip":"192.168.0.5","gateway":"192.168.0.1","scanning":false,
        "networks":[
            {"ssid":"Office-5G","known":true,"connected":true,"signal":100,"dbm":-48,"secure":true,"security":"wpa2-psk"},
            {"ssid":"Home-WiFi","known":true,"connected":false,"signal":78,"dbm":-61,"secure":true,"security":"wpa2/3-psk"},
            {"ssid":"Guest-5G","known":false,"connected":false,"signal":60,"dbm":-70,"secure":true,"security":"wpa2-psk"},
            {"ssid":"CoffeeShop-Free","known":false,"connected":false,"signal":40,"dbm":-80,"secure":false,"security":"open"}],
        "known":[{"ssid":"Office-5G","auto":true,"secure":true},{"ssid":"Home-WiFi","auto":false,"secure":true}],
        "connect":{"ssid":"Office-5G","phase":"connected","error":""}}}),
    "xiaomi-pair"=>{
        use windrop_core::xiaomi_pairing::{XiaomiSharePairing,FIRST_PORT};
        let payload=XiaomiSharePairing::build_pairing_payload("Windrop PC","127.0.0.1",FIRST_PORT,"02:00:00:00:00:01","","");
        json!({"ip":"127.0.0.1","port":FIRST_PORT,"ssid":"","qrDataUrl":windrop_media::qr::generate_png_data_url(&payload)?})
    }
    _=>json!({})
 };
 frames.push_back((name.into(),json!({"view":name,"state":sample(name,state.clone()),"locale":locale,"theme":theme,"extra":extra})));
 }
    for motion in ["send", "receive"] {
        for time in TIMES {
            let view = if motion == "send" {
                "main"
            } else if time < 360 {
                "main-receiving"
            } else {
                "main-done"
            };
            let mut state = sample(view, state.clone());
            if motion == "send" {
                state["devices"][1]["progress"] = json!((time as f64 / 360.).min(1.));
            } else if time < 360 {
                state["devices"][0]["ask"]["progress"] = json!(time as f64 / 360.);
            }
            frames.push_back((format!(".motion-{motion}-{time}"),json!({"view":view,"state":state,"locale":locale,"theme":theme,"extra":{"motion":motion,"time":time}})));
        }
    }
    tauri::Builder::default()
        .manage(tokio::sync::Mutex::new(Queue {
            dir,
            last: None,
            frames,
        }))
        .invoke_handler(tauri::generate_handler![next_frame])
        .setup(move |app| {
            WebviewWindowBuilder::new(
                app,
                "capture",
                WebviewUrl::App("index.html?snapshot".into()),
            )
            .inner_size(440., 650.)
            .position(-20000., -20000.)
            .decorations(false)
            .focused(false)
            .skip_taskbar(true)
            .build()?;
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}

fn isolated(core: CoreRuntime) -> Desktop {
    Desktop {
        core,
        plugin_ui: Mutex::default(),
        radio: Default::default(),
        catalog: Mutex::default(),
        accounts: Default::default(),
        staged: Mutex::default(),
        transfers: Mutex::default(),
        cooling: Mutex::default(),
        warm: AtomicBool::new(false),
        shown: Mutex::new(std::time::Instant::now()),
        last_drag: Mutex::default(),
    }
}

/// Exercise the real WebView lifecycle, without the installation, hardware
/// service, single-instance pipe, radio or the user's settings.
pub(super) fn measure() -> Result<(), Box<dyn std::error::Error>> {
    use windrop_win_shell::host::NativeHost;
    let tmp = tempfile::tempdir()?;
    let core = CoreRuntime::new(
        windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
        vec![],
    );
    core.update_settings(&json!({"Hotkey":false,"DragFloatWindow":false,"Discoverable":false}))?;
    let app=tauri::Builder::default().manage(isolated(core)).invoke_handler(tauri::generate_handler![dispatch])
    .setup(|app|{
        let d=app.state::<Desktop>();
        let mut snap=windrop_win_shell::contract::ShellUiSnapshot::default();
        for name in ["iPhone","MacBook Air","iPad Pro","Pixel"]{
            snap.devices.push(windrop_win_shell::contract::ShellPeerCard{id:name.into(),name:name.into(),model:name.into(),protocol_label:"AirDrop".into(),..Default::default()});
        }
        snap.staged=vec!["IMG_0042.jpg".into(),"Plan.pdf".into()];
        let host=NativeHost::start(d.core.settings()?,snap,|_|{}).map_err(std::io::Error::other)?;
        app.manage(host);
        let window=WebviewWindowBuilder::new(app,"main",WebviewUrl::App("index.html?view=main".into()))
            .inner_size(420.,700.).position(-20000.,-20000.).decorations(false).focused(false).skip_taskbar(true).build()?;
        tauri::async_runtime::spawn(async move{
            tokio::time::sleep(Duration::from_secs(5)).await;
            let h=window.app_handle().clone();
            let hidden=hide(&window);
            drop(window);
            tokio::time::sleep(Duration::from_secs(51)).await;
            let count=h.webview_windows().len();
            let host=h.state::<NativeHost>();
            let panels=host.measure_panels();
            println!("{}",json!({"hidden":hidden.is_ok(),"windowsAfterCooldown":count,"panelsMicrosecondsAndFocus":panels}));
            host.stop();
            let ok=hidden.is_ok()&&count==0&&panels.is_ok_and(|v|v.iter().all(|(_,us,focus)|*us<10000&&*focus));
            h.exit(if ok{0}else{1});
        });
        Ok(())
    }).build(tauri::generate_context!())?;
    app.run(|_, e| {
        if let tauri::RunEvent::ExitRequested {
            api, code: None, ..
        } = e
        {
            api.prevent_exit();
        }
    });
    Ok(())
}

/// Visible, real-time playback. No seek, service, radio or user data.
pub(super) fn motion() -> Result<(), Box<dyn std::error::Error>> {
    L::use_lang("zh");
    let tmp = tempfile::tempdir()?;
    let d = isolated(CoreRuntime::new(
        windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
        vec![],
    ));
    let theme = Desktop::theme_from(&theme::builtins()[4], Some(false))?;
    let payload = json!({"view":"main","state":sample("main-receiving",d.snapshot()?),"locale":d.locale()?,"theme":theme,"extra":{"measure":true}});
    tauri::Builder::default()
        .manage(payload)
        .invoke_handler(tauri::generate_handler![motion_model, motion_result])
        .setup(|app| {
            WebviewWindowBuilder::new(app, "motion", WebviewUrl::App("index.html?snapshot".into()))
                .inner_size(420., 700.)
                .title("Windrop · Animation test")
                .center()
                .always_on_top(true)
                .build()?;
            let h = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(35)).await;
                h.exit(2);
            });
            Ok(())
        })
        .run(tauri::generate_context!())?;
    Ok(())
}
#[tauri::command]
fn motion_model(state: tauri::State<'_, Value>) -> Value {
    state.inner().clone()
}
#[tauri::command]
fn motion_result(app: AppHandle, report: Value) {
    println!("{}", report);
    app.exit(0);
}
