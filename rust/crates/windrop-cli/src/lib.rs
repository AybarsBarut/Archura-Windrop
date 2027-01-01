// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Headless Rust CLI runner for Windrop backend diagnostics, manifest validation,
//! on-demand Wi-Fi firmware fetching, and live service queries.

use windrop_contracts::plugin_manifest::PluginManifest;
use windrop_contracts::radio_manifest::{RadioBus, RadioPluginManifest};
use windrop_contracts::service_protocol;
use windrop_core::firmware::{self, FetchOptions};
use windrop_core::plugin_host::PluginHost;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

pub fn run_from_args(args: Vec<String>) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("status") => run_async(cmd_status()),
        Some("verify-manifests") => {
            let root = args.get(1).map(String::as_str).unwrap_or(".");
            cmd_verify_manifests(Path::new(root))
        }
        Some("plugins") => {
            let root = args.get(1).map(String::as_str).unwrap_or(".");
            cmd_plugins(Path::new(root))
        }
        Some("sandbox-info") => {
            let module_id = args.get(1).map(String::as_str).unwrap_or("");
            cmd_sandbox_info(module_id)
        }
        Some("store-verify") => {
            let index = args.get(1).map(String::as_str).unwrap_or("");
            let sig = args.get(2).map(String::as_str).unwrap_or("");
            cmd_store_verify(Path::new(index), Path::new(sig))
        }
        Some("update-parse") => {
            let file = args.get(1).map(String::as_str).unwrap_or("");
            let cur = args.get(2).map(String::as_str).unwrap_or("0.0.0");
            let preview = args.iter().any(|a| a == "--preview");
            cmd_update_parse(Path::new(file), cur, preview)
        }
        Some("firmware-plan") => cmd_firmware_plan(&args[1..]),
        Some("fetch-firmware") => cmd_fetch_firmware(&args[1..]),
        Some("daemon") => run_async(cmd_daemon(args.get(1).is_some_and(|a| a == "--events"))),
        Some("export-locale-source") => cmd_export_locale_source(Path::new(args.get(1).map(String::as_str).unwrap_or("en.json"))),
        Some("selftest") => cmd_selftest(),
        _ => {
            println!("Usage: windrop-cli <status | verify-manifests [repo-root] | plugins <dir> | sandbox-info <module-id> | store-verify <index.json> <index.json.sig> | update-parse <releases.json> <current-ver> [--preview] | firmware-plan --device <VID:PID> [--json] | fetch-firmware --device <VID:PID> --dest <dir> [--cache <dir>] [--mirror <url>] [--dry-run] [--json] | daemon [--events] | export-locale-source <out.json> | selftest>");
            ExitCode::SUCCESS
        }
    }
}

fn run_async<F: std::future::Future<Output = ExitCode>>(fut: F) -> ExitCode {
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt.block_on(fut),
        Err(e) => {
            eprintln!("windrop-cli: failed to start runtime: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_firmware_plan(args: &[String]) -> ExitCode {
    let mut devices = Vec::new();
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--device" | "-d" if i + 1 < args.len() => {
                devices.push(args[i + 1].clone());
                i += 2;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            other if !other.starts_with('-') => {
                devices.push(other.to_string());
                i += 1;
            }
            other => {
                eprintln!("firmware-plan: unknown argument: {other}");
                return ExitCode::from(2);
            }
        }
    }
    if devices.is_empty() {
        eprintln!("Usage: windrop-cli firmware-plan --device <VID:PID|InstanceId|family> [--json]");
        return ExitCode::from(2);
    }
    match firmware::plan_for_devices(&devices) {
        Ok(blobs) => {
            if as_json {
                let items: Vec<_> = blobs
                    .iter()
                    .map(|b| {
                        serde_json::json!({
                            "name": b.name,
                            "sha256": b.sha256,
                            "urls": b.urls(None),
                        })
                    })
                    .collect();
                println!("{}", serde_json::json!({ "files": items }));
            } else if blobs.is_empty() {
                println!("(embedded firmware; no external files required)");
            } else {
                for b in &blobs {
                    println!("{}\t{}", b.name, b.sha256);
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("firmware-plan failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn cmd_fetch_firmware(args: &[String]) -> ExitCode {
    let mut devices = Vec::new();
    let mut dest: Option<PathBuf> = None;
    let mut cache_dir: Option<PathBuf> = None;
    let mut mirror_base: Option<String> = None;
    let mut dry_run = false;
    let mut as_json = false;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--device" | "-d" if i + 1 < args.len() => {
                devices.push(args[i + 1].clone());
                i += 2;
            }
            "--dest" | "-o" if i + 1 < args.len() => {
                dest = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--cache" if i + 1 < args.len() => {
                cache_dir = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            "--mirror" if i + 1 < args.len() => {
                mirror_base = Some(args[i + 1].clone());
                i += 2;
            }
            "--dry-run" => {
                dry_run = true;
                i += 1;
            }
            "--json" => {
                as_json = true;
                i += 1;
            }
            other => {
                eprintln!("fetch-firmware: unknown argument: {other}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(dest) = dest else {
        eprintln!("Usage: windrop-cli fetch-firmware --device <VID:PID|InstanceId> --dest <dir> [--cache <dir>] [--mirror <url>] [--dry-run] [--json]");
        return ExitCode::from(2);
    };
    if devices.is_empty() {
        eprintln!("fetch-firmware: at least one --device is required");
        return ExitCode::from(2);
    }
    let opts = FetchOptions {
        cache_dir,
        mirror_base,
        dry_run,
    };
    match firmware::ensure_firmware(&devices, &dest, &opts) {
        Ok(report) => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string(&report).unwrap_or_else(|_| "{}".into())
                );
            } else if report.entries.is_empty() {
                println!("firmware: embedded in radio daemon (0 external files needed)");
            } else {
                for entry in &report.entries {
                    println!("firmware [{}]: {}", entry.status, entry.name);
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("fetch-firmware failed: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn cmd_status() -> ExitCode {
    #[cfg(windows)]
    {
        match windrop_core::service_link::fetch_one_shot_state(
            service_protocol::CONTROL_PIPE_PATH,
            Duration::from_secs(3),
        )
        .await
        {
            Ok(state) => {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&state).unwrap_or_default()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Cannot query WinDropService: {e}");
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("Windows named pipe status not supported on this OS");
        ExitCode::FAILURE
    }
}

fn cmd_verify_manifests(root: &Path) -> ExitCode {
    let mut errors = 0usize;
    let mut radio_ok = 0usize;
    let mut manifest_pci_ids: BTreeSet<(String, String)> = BTreeSet::new();
    for dir in ["iwxradio", "iwmradio", "mtradio", "mtkradio", "rtw89radio", "qcaradio", "aicradio"] {
        let p = root.join(dir).join("radio.json");
        match std::fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|s| RadioPluginManifest::parse(&s).map_err(|e| e.to_string()))
        {
            Ok(m) => {
                radio_ok += 1;
                for hw in &m.hardware {
                    if hw.bus == RadioBus::Pci {
                        manifest_pci_ids.insert((
                            hw.vid.trim().to_ascii_uppercase(),
                            hw.pid.trim().to_ascii_uppercase(),
                        ));
                    }
                }
                println!("OK radio  : {} ({} hw entries)", m.id, m.hardware.len());
            }
            Err(e) => {
                errors += 1;
                eprintln!("FAIL radio {}: {e}", p.display());
            }
        }
    }

    errors += verify_pci_catalog_consistency(root, &manifest_pci_ids);

    let mut module_ok = 0usize;
    let mod_root = root.join("app").join("modules");
    if let Ok(entries) = std::fs::read_dir(&mod_root) {
        let mut dirs: Vec<_> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
        dirs.sort();
        for d in dirs {
            let p = d.join("plugin.json");
            if !p.exists() {
                continue;
            }
            match std::fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|s| PluginManifest::parse(&s, true).map_err(|e| e.to_string()))
            {
                Ok(m) => {
                    module_ok += 1;
                    println!("OK module : {} (api={}, kind={})", m.id, m.api, m.kind);
                }
                Err(e) => {
                    errors += 1;
                    eprintln!("FAIL module {}: {e}", p.display());
                }
            }
        }
    }

    println!("Verified {radio_ok} radio manifests and {module_ok} built-in module manifests ({errors} errors).");
    if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// External winawdl rtlradio PCIe IDs that live in regproxy INF but have no in-tree radio.json.
fn is_external_rtlradio_pci(vid: &str, pid: &str) -> bool {
    vid == "10EC" && matches!(pid, "B852" | "B85B" | "C821" | "C822" | "C852")
}

/// Extracts uppercase `(VID, PID)` pairs from `PCI\VEN_XXXX&DEV_YYYY` tokens in an INF file.
fn extract_inf_pci_ids(content: &str) -> BTreeSet<(String, String)> {
    let mut ids = BTreeSet::new();
    let upper = content.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    let needle = b"PCI\\VEN_";
    let mut pos = 0usize;
    while let Some(found) = upper[pos..].find("PCI\\VEN_") {
        let start = pos + found + needle.len();
        if start + 13 <= bytes.len() && &bytes[start + 4..start + 9] == b"&DEV_" {
            let vid = &upper[start..start + 4];
            let pid = &upper[start + 9..start + 13];
            if vid.bytes().all(|b| b.is_ascii_hexdigit())
                && pid.bytes().all(|b| b.is_ascii_hexdigit())
            {
                ids.insert((vid.to_string(), pid.to_string()));
            }
        }
        pos = start;
    }
    ids
}

fn verify_pci_catalog_consistency(
    root: &Path,
    manifest_pci_ids: &BTreeSet<(String, String)>,
) -> usize {
    let mut errors = 0usize;
    let inf_path = root.join("driver").join("regproxy").join("winawdl_regproxy.inf");
    if let Ok(inf_text) = std::fs::read_to_string(&inf_path) {
        let inf_ids = extract_inf_pci_ids(&inf_text);
        for (vid, pid) in manifest_pci_ids {
            if !inf_ids.contains(&(vid.clone(), pid.clone())) {
                errors += 1;
                eprintln!(
                    "FAIL drift: PCI {vid}:{pid} in radio.json is missing from {}",
                    inf_path.display()
                );
            }
        }
        for (vid, pid) in &inf_ids {
            if !is_external_rtlradio_pci(vid, pid)
                && !manifest_pci_ids.contains(&(vid.clone(), pid.clone()))
            {
                errors += 1;
                eprintln!(
                    "FAIL drift: PCI {vid}:{pid} in {} is missing from in-tree radio.json manifests",
                    inf_path.display()
                );
            }
            if firmware::blobs_for_vid_pid(vid, pid).is_none() {
                errors += 1;
                eprintln!(
                    "FAIL drift: PCI {vid}:{pid} in {} is missing from windrop_core::firmware catalog",
                    inf_path.display()
                );
            }
        }
        println!(
            "OK pci-inf: {} in-tree radio.json PCI IDs cross-checked against {} INF entries and firmware catalog",
            manifest_pci_ids.len(),
            inf_ids.len()
        );
    }

    for (label, rel) in [
        ("C# CardCatalog.cs", "app/service/CardCatalog.cs"),
        ("Rust card_catalog.rs", "rust/crates/windrop-service/src/card_catalog.rs"),
    ] {
        let path = root.join(rel);
        if let Ok(src) = std::fs::read_to_string(&path) {
            let upper = src.to_ascii_uppercase();
            for (vid, pid) in manifest_pci_ids {
                let quoted_pid = format!("\"{pid}\"");
                if !upper.contains(&quoted_pid) {
                    errors += 1;
                    eprintln!("FAIL drift: PCI {vid}:{pid} in radio.json is missing from {label}");
                }
            }
        }
    }

    errors
}

fn cmd_plugins(root: &Path) -> ExitCode {
    let host = PluginHost::load(root);
    println!("Loaded {} plugin(s), {} broken.", host.engines.len(), host.broken.len());
    for e in &host.engines {
        println!(
            "  {} v{} (api={}, kind={}, sendsUrls={}, dynamicNet={})",
            e.manifest.id,
            e.manifest.version,
            e.manifest.api,
            e.manifest.kind,
            e.sends_urls(),
            e.supports_dynamic_network()
        );
    }
    for (folder, err) in &host.broken {
        eprintln!("  BROKEN {folder}: {err}");
    }
    ExitCode::SUCCESS
}

fn cmd_sandbox_info(module_id: &str) -> ExitCode {
    if module_id.trim().is_empty() {
        eprintln!("Usage: windrop-cli sandbox-info <module-id>");
        return ExitCode::FAILURE;
    }
    let cname = windrop_core::sandbox::container_name(module_id);
    let sid = windrop_core::sandbox::derive_container_sid(module_id).ok();
    println!(
        "{}",
        serde_json::json!({
            "moduleId": module_id,
            "containerName": cname,
            "containerSid": sid,
        })
    );
    ExitCode::SUCCESS
}

fn cmd_store_verify(index_path: &Path, sig_path: &Path) -> ExitCode {
    let Ok(index_bytes) = std::fs::read(index_path) else {
        eprintln!("cannot read {}", index_path.display());
        return ExitCode::FAILURE;
    };
    let Ok(sig_text) = std::fs::read_to_string(sig_path) else {
        eprintln!("cannot read {}", sig_path.display());
        return ExitCode::FAILURE;
    };
    let verified = windrop_core::store::verify_index_signature(&index_bytes, &sig_text, None);
    let mut problems = Vec::new();
    let index_text = String::from_utf8_lossy(&index_bytes);
    let plugins = windrop_core::store::parse_index(
        &index_text,
        windrop_core::store::OFFICIAL_SOURCE,
        verified,
        &mut problems,
    )
    .unwrap_or_default();
    let themes = windrop_core::store::parse_themes(
        &index_text,
        windrop_core::store::OFFICIAL_SOURCE,
        verified,
        &mut problems,
    );
    println!(
        "{}",
        serde_json::json!({
            "verified": verified,
            "pluginCount": plugins.len(),
            "themeCount": themes.len(),
            "problems": problems,
        })
    );
    if verified {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_update_parse(releases_path: &Path, current: &str, preview: bool) -> ExitCode {
    let Some(cur) = windrop_core::updater::NumericVersion::parse(current) else {
        eprintln!("invalid current version: {current}");
        return ExitCode::FAILURE;
    };
    let Ok(json) = std::fs::read_to_string(releases_path) else {
        eprintln!("cannot read {}", releases_path.display());
        return ExitCode::FAILURE;
    };
    match windrop_core::updater::parse_releases(&json, cur, preview) {
        Ok(rel) => {
            println!("{}", serde_json::json!({ "release": rel }));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

// Legacy clients expect one reply per line in input order. The bridge opts
// into multiplexing with --events and correlates responses by id.
async fn cmd_daemon(multiplex: bool) -> ExitCode {
    use serde_json::{json, Value};
    use std::io::{self, BufRead, Write};
    use std::sync::Arc;

    fn emit(frame: Value) -> io::Result<()> {
        let mut out = io::stdout().lock();
        writeln!(out, "{frame}")?;
        out.flush()
    }

    let state = match windrop_core::daemon::DaemonState::open() {
        Ok(state) => Arc::new(state),
        Err(err) => {
            eprintln!("Cannot initialize daemon paths: {err}");
            return ExitCode::FAILURE;
        }
    };
    let event_writer = multiplex.then(|| {
        let mut events = state.subscribe();
        tokio::spawn(async move {
            use tokio::sync::broadcast::error::RecvError;
            loop {
                match events.recv().await {
                    Ok(frame) => emit(frame)?,
                    Err(RecvError::Lagged(_)) => emit(json!({"event":"runtime.resync","data":{}}))?,
                    Err(RecvError::Closed) => return Ok::<(), io::Error>(()),
                }
            }
        })
    });
    let mut jobs = tokio::task::JoinSet::new();
    let mut quit = None;
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            if emit(json!({"id":null,"ok":false,"error":"invalid JSON"})).is_err() {
                break;
            }
            continue;
        };
        let method = req["method"].as_str().unwrap_or_default();
        if method == "quit" {
            quit = Some(req["id"].clone());
            break;
        }
        // Only independent read-only work can pass earlier commands.
        // Settings reads and writes stay on the ordered input lane.
        if multiplex && matches!(method, "plugins.list" | "store.verify" | "updater.parse") {
            if jobs.len() >= 4 && !matches!(jobs.join_next().await, Some(Ok(Ok(())))) {
                return ExitCode::FAILURE;
            }
            let state = state.clone();
            jobs.spawn_blocking(move || emit(state.handle_request(&req)));
            continue;
        }
        if emit(state.handle_ordered(&req).await).is_err() {
            return ExitCode::FAILURE;
        }
    }
    while let Some(result) = jobs.join_next().await {
        if !matches!(result, Ok(Ok(()))) {
            return ExitCode::FAILURE;
        }
    }
    // No worker retains the runtime after the join loop. Close producers
    // before waiting for the event stream to drain and acknowledging quit.
    let Some(state) = Arc::into_inner(state) else {
        return ExitCode::FAILURE;
    };
    state.shutdown().await;
    if let Some(writer) = event_writer {
        if !matches!(writer.await, Ok(Ok(()))) {
            return ExitCode::FAILURE;
        }
    }
    if let Some(id) = quit {
        let _ = emit(json!({"id":id,"ok":true,"result":{"bye":true}}));
    }
    ExitCode::SUCCESS
}

fn cmd_export_locale_source(path: &Path) -> std::process::ExitCode {
    match windrop_core::l10n::L::export_source(path) {
        Ok(count) => {
            println!("exported {count} locale keys to {}", path.display());
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("export-locale-source failed: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn cmd_selftest() -> std::process::ExitCode {
    windrop_transfer::time::register_exif_time_reader(windrop_media::exif::read_shooting_time);
    if windrop_core::APP_VERSION != "2.0.1" {
        eprintln!("windrop-cli selftest failed: APP_VERSION");
        return std::process::ExitCode::FAILURE;
    }
    if let Err(e) = windrop_core::l10n::L::self_test() {
        eprintln!("windrop-cli selftest failed: l10n: {e:?}");
        return std::process::ExitCode::FAILURE;
    }
    if windrop_core::receive_sort::category_for_path("photo.heic") != "Pictures" {
        eprintln!("windrop-cli selftest failed: receive_sort");
        return std::process::ExitCode::FAILURE;
    }
    if windrop_core::identity::normalize_email(" Test@Example.COM ") != "test@example.com" {
        eprintln!("windrop-cli selftest failed: identity::normalize_email");
        return std::process::ExitCode::FAILURE;
    }
    if !windrop_core::networking::is_private_ipv4(std::net::Ipv4Addr::new(192, 168, 1, 10)) {
        eprintln!("windrop-cli selftest failed: networking::is_private_ipv4");
        return std::process::ExitCode::FAILURE;
    }
    let sid = windrop_core::airdrop_engine::generate_service_id();
    if sid.len() != 12 {
        eprintln!("windrop-cli selftest failed: airdrop_engine::generate_service_id");
        return std::process::ExitCode::FAILURE;
    }
    if windrop_core::updater::NumericVersion::parse("v3.0.2-alpha").is_some()
        || windrop_core::updater::NumericVersion::parse("v3.0.2").is_none()
    {
        eprintln!("windrop-cli selftest failed: updater::NumericVersion");
        return std::process::ExitCode::FAILURE;
    }
    if windrop_core::store::normalize_repo("https://github.com/AybarsBarut/Archura-Windrop.git")
        .as_deref()
        != Some("AybarsBarut/Archura-Windrop")
    {
        eprintln!("windrop-cli selftest failed: store::normalize_repo");
        return std::process::ExitCode::FAILURE;
    }
    if windrop_core::sandbox::container_name("org.example.demo")
        != "windrop.module.org.example.demo"
    {
        eprintln!("windrop-cli selftest failed: sandbox::container_name");
        return std::process::ExitCode::FAILURE;
    }
    let mod_count = windrop_core::modules::Modules::ALL.len();
    println!(
        "windrop-cli (rust) selftest: ok ({mod_count} core modules, l10n/sort/identity/net/engine/updater/store/sandbox checks ok)"
    );
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_inf_pci_ids_parses_mixed_case_and_subsys() {
        let sample = r#"
%DeviceDesc% = RegProxy, PCI\VEN_8086&DEV_E440&SUBSYS_00948086
%DeviceDesc% = RegProxy, pci\ven_14c3&dev_7925
%DeviceDesc% = RegProxy, PCI\VEN_10EC&DEV_8922
"#;
        let ids = extract_inf_pci_ids(sample);
        assert!(ids.contains(&("8086".into(), "E440".into())));
        assert!(ids.contains(&("14C3".into(), "7925".into())));
        assert!(ids.contains(&("10EC".into(), "8922".into())));
        assert_eq!(ids.len(), 3);
    }
}
