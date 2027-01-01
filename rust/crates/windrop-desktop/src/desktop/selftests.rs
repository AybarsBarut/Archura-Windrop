//! These are executable checks, not a list of test names lifted from a build log.
//! Do not start a service, open the user's settings or replace their clipboard here.
use super::*;
use windrop_core::{
    appleid::*, device_roster::*, media_and_folders::ReceiveFolderRouter, modules::*,
    networking::*, protocols::*, relay::*, settings::Settings, system::*, xiaomi_pairing::*,
};
use windrop_win_platform::{ble::quickshare as qs, sandbox};
use windrop_win_shell::{chrome, contract::RgbaColor, ole_drop, tray};
use std::{fs, path::Path, process::Command};
const NAMES: &[&str] = &[
    "localization",
    "wifi-portal",
    "receive-sort",
    "receive-folder",
    "device-name",
    "timestamps",
    "quick-mode",
    "device-roster",
    "drag-float",
    "drop-data",
    "preview-size",
    "airdrop-icon",
    "clipboard",
    "shell",
    "adi-reset",
    "appleid-import",
    "appleid-signin",
    "tray-glyph",
    "mta-receive",
    "localsend-cancel",
    "relay",
    "oppo-share",
    "lan-address",
    "quickshare",
    "protocol-host",
    "theme",
    "modules",
    "plugin",
    "module-sandbox",
    "xiaomi",
];
type Test = Result<(), Box<dyn std::error::Error>>;
macro_rules! check {
    ($expr:expr) => {
        if !($expr) {
            return Err(concat!("failed: ", stringify!($expr)).into());
        }
    };
}
fn worker(protocol: &str) -> Test {
    let path = std::env::current_exe()?.with_file_name(format!("windrop-{protocol}.exe"));
    let engine=path.with_file_name("windrop-engine.exe");
    let mut cmd=if !path.is_file() && engine.is_file() && matches!(protocol,"airdrop"|"localsend"|"mta"|"xiaomi"|"quickshare"){
        let mut cmd=Command::new(engine);cmd.arg(protocol);cmd
    }else{Command::new(path)};
    let status=cmd.arg("--selftest").status()?;
    check!(status.success());
    Ok(())
}
fn sandbox_check(root: &Path) -> Test {
    use windrop_core::sandbox::{capabilities_for, derive_container_sid};
    let id = format!("org.windrop.sandbox-{}", uuid::Uuid::new_v4().simple());
    check!(derive_container_sid(&id)?.starts_with("S-1-15-2-"));
    check!(capabilities_for(|p| p == "lan", false) == ["S-1-15-3-3"]);
    check!(capabilities_for(|p| p == "notify", false).is_empty());
    let allowed = root.join("writable");
    fs::create_dir(&allowed)?;
    let cmd = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("missing SystemRoot")?)
        .join("System32")
        .join("cmd.exe");
    let result = (|| -> Test {
        let child = sandbox::start_appcontainer(
            &id,
            &[],
            &cmd,
            &[
                "/d".into(),
                "/q".into(),
                "/v:on".into(),
                "/c".into(),
                format!(
                    "set /p L=& echo !L!>{}& echo denied>{}",
                    allowed.join("inside.txt").display(),
                    root.join("outside.txt").display()
                ),
            ],
            cmd.parent().unwrap(),
            &[&allowed],
            &[],
        )
        .map_err(|e| format!("sandbox launch: {e}"))?;
        child.write_line("allowed")?;
        check!(child.wait_for_exit(Duration::from_secs(15)));
        check!(
            fs::read_to_string(allowed.join("inside.txt"))
                .map_err(|e| format!("sandbox write: {e}, exit {:?}", child.exit_code()))?
                .trim()
                == "allowed"
        );
        check!(!root.join("outside.txt").exists());
        Ok(())
    })();
    let _ = sandbox::revoke_folder_acl(&allowed, &id);
    let _ = sandbox::delete_appcontainer_profile(&id);
    result
}
pub(super) fn run(args: &[String]) -> Result<bool, Box<dyn std::error::Error>> {
    let Some(arg) = args.first() else {
        return Ok(false);
    };
    match arg.as_str() {
        "--list-selftests" => {
            for n in NAMES {
                println!("--{n}-selftest");
            }
            return Ok(true);
        }
        "--export-locale-source" => {
            L::export_source(Path::new(args.get(1).ok_or("path required")?))?;
            return Ok(true);
        }
        "--unregister" => {
            windrop_win_shell::shell_reg::unregister_shell();
            return Ok(true);
        }
        _ => {}
    }
    let Some(name) = arg
        .strip_prefix("--")
        .and_then(|v| v.strip_suffix("-selftest"))
    else {
        return Ok(false);
    };
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    match name {
        "localization" => {
            L::self_test().map_err(|e| e.join("\n"))?;
        }
        "wifi-portal" => {
            use wifi_portal::*;
            check!(classify_probe(200, None, EXPECTED_BODY) == PortalState::Online);
            check!(matches!(
                classify_probe(302, Some("https://example.org/"), ""),
                PortalState::CaptivePortal {
                    redirect_url: Some(_)
                }
            ));
            check!(classify_probe(500, None, "") == PortalState::Unreachable);
        }
        "receive-sort" => {
            use windrop_core::receive_sort::*;
            check!(category_for_path("PHOTO.HEIC") == "Pictures");
            let original = root.join("file.zip");
            fs::write(&original, b"test")?;
            let mut batch = vec![original.clone()];
            organize(root, &original, &mut batch, false, None, "en");
            check!(batch[0] != original && fs::read(&batch[0])? == b"test");
        }
        "receive-folder" => {
            let mut router = ReceiveFolderRouter::new(root);
            router.set_device_folder("Pixel", root.join("phone"));
            check!(router.resolve_for("pic.jpg", Some("pixel")) == root.join("phone"));
            check!(router.resolve_for("pic.jpg", None) == root.to_path_buf());
        }
        "device-name" => {
            let mut s = Settings::default();
            s.set_device_name("", "PC");
            check!(s.follow_pc_name("Laptop") && s.device_name == "Laptop");
            s.set_device_name("私のPC", "Laptop");
            check!(!s.follow_pc_name("New"));
            s.save(&root.join("s.json"))?;
            check!(Settings::load(&root.join("s.json")).device_name == "私のPC");
        }
        "timestamps" => {
            use windrop_transfer::time::*;
            let ts = 1_650_000_000.;
            let utc = FileTimestamps::from_unix_seconds(ts).ok_or("timestamp")?;
            check!(
                FileTimestamps::parse_iso_utc(&FileTimestamps::format_iso_utc(utc).ok_or("iso")?)
                    == Some(utc)
            );
            let path = root.join("file");
            fs::write(&path, b"abc")?;
            apply(&path, None, Some(ts), None);
            check!(fs::metadata(path)?.modified()? == utc);
        }
        "quick-mode" => {
            check!(select_quick_mode(QuickMode::Concurrent, false, false) == QuickMode::OnDemand);
            check!(select_quick_mode(QuickMode::Concurrent, true, false) == QuickMode::Concurrent);
            check!(select_quick_mode(QuickMode::Dedicated, false, false) == QuickMode::Dedicated);
            check!(select_quick_mode(QuickMode::Off, true, true) == QuickMode::Off);
        }
        "device-roster" => {
            let mut peers = vec![];
            DeviceRoster::attach(
                &mut peers,
                TransferRequest {
                    id: "lsr:q".into(),
                    sender: "Pixel".into(),
                    model: "7".into(),
                    peer_id: Some("ls:a".into()),
                    peer_address: None,
                },
            );
            peers.push(PeerDevice::new("ls:a", "Pixel", "localsend"));
            DeviceRoster::adopt(&mut peers, 1);
            check!(peers.len() == 1 && peers[0].ask.is_some() && !peers[0].for_ask);
        }
        "drag-float" => {
            check!(
                chrome::clamp_float_origin(-300, 480, 200, 110, -100, 0, 500, 500) == (-100, 390)
            );
            let (x, y) = chrome::compute_float_position(
                "right", 0.5, -1., -1., 3, 200, 100, 0, 0, 1920, 1080, 14,
            );
            check!((0..=1720).contains(&x) && (0..=980).contains(&y));
        }
        "drop-data" => {
            let wide: Vec<_> = "https://example.org/猫\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            check!(ole_drop::decode_clipboard_text_bytes(&wide, true) == "https://example.org/猫");
            check!(ole_drop::parse_file_group_descriptor_w(&[1, 0, 0, 0])
                .0
                .is_empty());
            let mut descriptor = vec![0u8; 596];
            descriptor[0] = 1;
            for (i, b) in "猫.txt\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .enumerate()
            {
                descriptor[76 + i] = b;
            }
            check!(
                ole_drop::parse_file_group_descriptor_w(&descriptor).0
                    == [(0, "猫.txt".to_string())]
            );
        }
        "preview-size" => tokio::runtime::Runtime::new()?.block_on(async {
            use windrop_media::preview::read_bounded_stream;
            let mut a = &b"1234"[..];
            let mut b = &b"12345"[..];
            check!(read_bounded_stream(&mut a, None, 4).await == Some(b"1234".to_vec()));
            check!(read_bounded_stream(&mut b, None, 4).await.is_none());
            Ok(()) as Test
        })?,
        "airdrop-icon" => {
            use windrop_media::{jp2, qr};
            let path = root.join("icon.png");
            fs::write(&path, qr::generate_png("windrop", 8, 4)?)?;
            let bytes = jp2::build_airdrop_file_icon(&[path]).ok_or("no JP2 icon")?;
            let decoded = jp2::decode_jp2_to_rgba(&bytes)?;
            check!(decoded.width() > 0 && decoded.height() > 0);
        }
        "clipboard" => {
            let mut bgra = [20, 10, 30, 0, 0, 0, 0, 0];
            check!(clipboard::repair_legacy_bgra_alpha(&mut bgra) && bgra[3] == 255);
            let png = clipboard::encode_bgra_to_png_exact(2, 1, &bgra).ok_or("PNG encoding")?;
            check!(png.starts_with(b"\x89PNG"));
            check!(clipboard::build_cf_hdrop_bytes(&[root.join("猫.txt")]).ends_with(&[0u8; 4]));
        }
        "shell" => {
            check!(windrop_win_shell::single_instance::current_user_sid().is_some());
            check!(windrop_win_shell::hotkey::try_parse_combo("Win+Shift+D").is_some());
            check!(!chrome::mica_allowed(19041, true, false));
            check!(windrop_win_shell::toast::xml_escape("A&B") == "A&amp;B");
        }
        "adi-reset" => {
            let path = root.join("adi");
            fs::create_dir(&path)?;
            let file = path.join("adi-test.pb");
            fs::write(&file, b"fixture")?;
            check!(AppleIdSession::move_stale_adi(&path).is_none());
            windrop_transfer::time::apply(&file, None, Some(1_650_000_000.), None);
            let moved =
                AppleIdSession::move_stale_adi(&path).ok_or("stale folder was not moved")?;
            check!(moved.join("adi-test.pb").is_file() && !file.exists() && path.is_dir());
        }
        "appleid-import" => {
            let output = root.join("out");
            check!(
                MacImport::import(root, &output, None, None, "1").error
                    == MacImportError::MissingFile
            );
            let vcf = root.join("contacts.vcf");
            fs::write(
                &vcf,
                "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Test\r\nEMAIL:test@example.org\r\nEND:VCARD\r\n",
            )?;
            check!(
                windrop_core::identity::import_contacts_vcf(
                    &vcf,
                    &AppleIdentity::dir(&output),
                    "1"
                )? > 0
            );
            check!(AppleIdentity::contact_count(&output) > 0);
        }
        "appleid-signin" => {
            check!(
                AppleIdSession::parse_sign_in_event(r#"{"ev":"need_code","sent":true}"#)
                    .is_some_and(|(ev, v)| ev == "need_code" && v["sent"] == true)
            );
            check!(AppleIdSession::complete_sign_in(
                root,
                "me@example.org",
                SignInResult::ok(),
                1,
                None,
                None
            )
            .failure
            .is_some());
            check!(
                AppleIdSession::complete_sign_in(
                    root,
                    "me@example.org",
                    SignInResult::pending(),
                    0,
                    None,
                    None
                )
                .pending
            );
        }
        "tray-glyph" => {
            for size in [16, 24, 32, 48] {
                let pixels = tray::draw_glyph_bgra(size, RgbaColor::rgb(0, 110, 220))?;
                check!(
                    pixels.len() == (size * size * 4) as usize
                        && pixels.chunks_exact(4).any(|v| v[3] > 0)
                );
            }
        }
        "mta-receive" => worker("mta")?,
        "localsend-cancel" => worker("localsend")?,
        "relay" => {
            let end = RelayEnd::new("localsend", "ls:abc", "My Phone");
            let out = RelayEnd::parse(Some(&end.serialize())).ok_or("invalid relay")?;
            check!(
                end.same(&out) && !end.same(&RelayEnd::new("localsend", "ls:other", "My Phone"))
            );
        }
        "oppo-share" => {
            worker("mta")?;
            check!(Relay::protocol_of("mr:1") == "mta2");
        }
        "lan-address" => {
            let mask = prefix_to_mask(24);
            check!(mask_to_prefix(mask) == 24 && is_private_ipv4("192.168.1.2".parse()?));
            check!(!same_subnet(
                "192.168.1.2".parse()?,
                mask,
                "192.168.2.5".parse()?
            ));
        }
        "quickshare" => {
            let raw = qs::build_medium_advertisement(b"PC01", "Desktop", 0x94bb43d275b9);
            let p = qs::try_parse_medium_advertisement(&raw)?;
            check!(p.endpoint_id_hex == "50433031" && p.name == "Desktop");
            check!(
                qs::try_parse_advertisement_header(&qs::build_advertisement_header(&raw, true))
                    .is_some()
            );
            worker("quickshare")?;
        }
        "protocol-host" => {
            let mut host = ProtocolHost::new(vec![]);
            host.add(ProtocolSpec {
                name: "test".into(),
                enabled: Box::new(|_| true),
                owns_peer: Box::new(|s| s.starts_with("t:")),
                owns_request: Box::new(|s| s.starts_with("tr:")),
                detect: Box::new(|| Readiness::no("offline")),
                create: Box::new(|| panic!("offline engine started")),
                sends_urls: true,
                untrusted_names: true,
                resident: false,
            })?;
            host.apply(&Settings::default());
            check!(
                !host.is_airdrop_peer("t:1")
                    && !host.is_airdrop_request("tr:1")
                    && host.live_names().is_empty()
            );
            host.remove("test");
            check!(!host.contains("test"));
        }
        "theme" => {
            check!(theme::builtins().len() == 9);
            let path = root.join("test.windroptheme");
            fs::write(
                &path,
                r##"{"id":"sample","schemaVersion":3,"colors":{"Accent":"#ee5588"}}"##,
            )?;
            check!(packs::validate(&path)?["id"] == "sample");
            fs::write(
                &path,
                r#"{"id":"sample","schemaVersion":3,"colors":{"Accent":"url(https://example.org)"}}"#,
            )?;
            // One bad colour costs only itself, and its link must not survive.
            let cleaned = packs::validate(&path)?;
            check!(cleaned["colors"].get("Accent").is_none());
            check!(!cleaned.to_string().contains("example.org"));
            fs::write(
                &path,
                r#"{"id":"sample","schemaVersion":3,"colors":{"Card":"@Accent:0.4","Text":"@x;}body{color:red"}}"#,
            )?;
            let cleaned = packs::validate(&path)?;
            check!(cleaned["colors"]["Card"] == "@Accent:0.4");
            check!(cleaned["colors"].get("Text").is_none());
        }
        "modules" => {
            let path = root.join("modules.json");
            save_enabled_modules(&path, &["mta", "list"])?;
            let modules = load_enabled_modules(&path);
            check!(modules.is_managed() && modules.has("mta") && modules.has("list"));
            check!(ModuleDialog::parse_value(
                &json!({"title":"Example","text":"Confirm?","buttons":["OK"]})
            )
            .is_ok());
        }
        "plugin" => {
            use windrop_contracts::plugin_manifest::PluginManifest;
            use windrop_core::plugin_host::PluginBridgeEngine;
            let manifest = PluginManifest::parse(
                r#"{"api":3,"id":"org.example.selftest","name":"Self-test","version":"1.0.0","kind":"integration","category":"integration","entry":{"type":"exe","program":"bridge.exe"},"permissions":["notify","ui-menu"]}"#,
                false,
            )?;
            let engine = PluginBridgeEngine::new(manifest, root);
            check!(engine.allows("notify") && !engine.allows("clipboard"));
            engine.set_permission_denied("notify", true);
            check!(!engine.allows("notify"));
        }
        "module-sandbox" => sandbox_check(root)?,
        "xiaomi" => {
            let mut q = XiaomiSharePairing::new();
            q.use_name("PC");
            q.ready("127.0.0.1", FIRST_PORT);
            let data = q.pairing_payload("SSID", "")?;
            check!(
                !data.is_empty()
                    && windrop_media::qr::generate_png_data_url(&data)?
                        .starts_with("data:image/png;base64,")
            );
            worker("xiaomi")?;
        }
        _ => return Err(format!("unknown test: {arg}").into()),
    }
    println!("PASS {arg}");
    Ok(true)
}

#[cfg(debug_assertions)]
pub(super) async fn desktop_smoke(mode: &str) -> Test {
    use windrop_core::history::TransferRecord;
    let root = std::env::current_dir()?.canonicalize()?;
    let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("local")?)
        .canonicalize()?;
    check!(root == local && root.starts_with(std::env::temp_dir().canonicalize()?));
    let core = CoreRuntime::open()?;
    match mode {
        "fresh" => {
            check!(core.history().is_empty());
            core.update_settings(&json!({"DeviceName":"全新安装PC"}))?;
            core.save_history(&[TransferRecord {
                name: "首次记录.txt".into(),
                ..Default::default()
            }])?;
        }
        "upgrade" => {
            let legacy = core.settings()?;
            check!(legacy.language == "fr" && legacy.auto_accept_mode == "everyone");
            core.update_settings(
                &json!({"AutoAcceptMode":legacy.auto_accept_mode,"CustomSaveFolder":null}),
            )?;
            core.update_settings(&json!({"Language":"zh","Accent":"smoke","MtaOn":true}))?;
            let mut rx = core.subscribe();
            let mta = json!({"protocol":"mta"});
            core.protocol("protocol.start", &mta)?;
            core.protocol("protocol.look", &json!({"protocol":"mta","on":true}))?;
            let wait = |mut events: tokio::sync::broadcast::Receiver<Value>,
                        event: &'static str| async move {
                loop {
                    let frame = events.recv().await?;
                    if frame["protocol"] == "mta" && frame["data"]["event"] == event {
                        return Ok::<_, Box<dyn std::error::Error>>(frame["data"].clone());
                    }
                }
            };
            let peer = tokio::time::timeout(Duration::from_secs(6), wait(rx, "peer")).await??;
            check!(peer["id"] == "mta:test");
            for tx in ["crash", "tx"] {
                rx = core.subscribe();
                core.protocol("transfer.send",&json!({"protocol":"mta","id":tx,"peer":peer["id"],"files":[std::env::current_exe()?]}))?;
                let frame = tokio::time::timeout(
                    Duration::from_secs(9),
                    wait(rx, if tx == "crash" { "peer" } else { "send" }),
                )
                .await??;
                if tx == "crash" {
                    check!(frame["id"] == peer["id"]);
                } else {
                    check!(frame["state"] == "sending");
                }
            }
            core.save_history(&[TransferRecord {
                name: "桌面测试.txt".into(),
                ..Default::default()
            }])?;
        }
        "missing-cli" => {
            check!(!root.join("windrop-cli.exe").exists());
            check!(core.settings()?.language == "fr");
        }
        _ => return Err("unsupported mode".into()),
    }
    core.shutdown().await;
    Ok(())
}
