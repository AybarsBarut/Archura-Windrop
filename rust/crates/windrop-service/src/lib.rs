// SPDX-License-Identifier: GPL-2.0-only
//! Rust microkernel daemon library for Windrop (`windrop-service`), shared by
//! standalone `windrop-service` and the unified `windrop-engine` multi-call binary.

#![allow(dead_code)]
mod awdl_ipv6;
mod awdl_policy;
mod card;
mod card_catalog;
mod config;
mod control_parser;
mod control_pipe;
mod icmp;
mod known_networks;
mod network_category;
mod passive_wake_gate;
mod process_runner;
mod radio_backends;
mod radio_launch_dump;
mod radio_plugin_host;
mod recovery;
mod service_log;
mod station_dns;
mod storage;
mod supervisor;
mod tap_mac;
mod tap_net;
mod wifi_selection;
mod wlan;
mod wlan_backup;
mod wlan_ipv4;
mod wlan_user_data;
mod wlan_wake;

use config::ServiceConfig;
use control_pipe::ControlPipeServer;
use radio_plugin_host::RadioPluginHost;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use supervisor::Supervisor;
use tracing_subscriber::EnvFilter;

const SERVICE_NAME: &str = "WinDropService";

fn default_config_path() -> PathBuf {
    let base = std::env::var_os("ProgramData")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
    base.join("windrop").join("service.json")
}

fn default_data_dir() -> PathBuf {
    default_config_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData\windrop"))
}

fn apply_manual_card(cfg: &ServiceConfig) {
    card::set_manual_selection(cfg.manual_card.clone(), cfg.manual_model.clone());
}

fn load_system_radio_plugins(cfg: &ServiceConfig) -> RadioPluginHost {
    if cfg.allow_unsigned_local_radio_plugins {
        tracing::warn!(
            "ignoring allowUnsignedLocalRadioPlugins in service.json: the SYSTEM service requires signed radio plugins"
        );
    }
    RadioPluginHost::load_trusted(&RadioPluginHost::default_root(), None)
}

fn run_give_back() -> ExitCode {
    let cfg = ServiceConfig::load(&default_config_path());
    apply_manual_card(&cfg);
    let plugins = load_system_radio_plugins(&cfg);
    let sup = Supervisor::new(cfg, &plugins);
    sup.shutdown();
    if sup.state() == supervisor::RadioState::Error {
        eprintln!("Could not confirm that Windows' Wi-Fi driver started.");
        return ExitCode::FAILURE;
    }
    #[cfg(windows)]
    if let Some(c) = card::find(None) {
        if let Some(wlan_id) = c.network_interface_id {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            let _ =
                wlan_backup::restore(&default_data_dir(), wlan_id, &c.instance_id, None, &|| {
                    std::time::Instant::now() >= deadline
                });
        }
    }
    ExitCode::SUCCESS
}

fn run_status() -> ExitCode {
    let cfg = ServiceConfig::load(&default_config_path());
    apply_manual_card(&cfg);
    match tap_net::station_tap_find(cfg.station_tap_id) {
        None => println!("station TAP: no windrop TAP-Windows adapter found"),
        Some(tap) => println!(
            "station TAP: {} {} ({})",
            tap.name,
            tap.id,
            if tap.up { "Up" } else { "Down" }
        ),
    }
    let found = card::find(None);
    match &found {
        None => println!("card: none found"),
        Some(c) => {
            println!(
                "card: {}\n  driver service {}, INF {}, taken by windrop: {}",
                c.instance_id,
                c.service,
                c.inf_path,
                card::taken_by_proxy(c)
            );
            let p = &c.profile;
            let caps = &p.capabilities;
            let vendor = radio_backends::vendor_of(p.chip)
                .map(|v| format!("{v:?}"))
                .unwrap_or_else(|| "Plugin".into());
            println!(
                "  profile: {} {} ({}:{}), radio {:?} ({} backend), concurrent Wi-Fi {}, register BAR >= 0x{:x}",
                p.vendor_name,
                p.family_name,
                p.vendor_id,
                p.device_id,
                p.chip,
                vendor,
                caps.supports_concurrent_wifi,
                caps.min_bar_bytes
            );
            let bound = if card::bound_to_proxy(c) {
                "windrop's register proxy".to_string()
            } else if card_catalog::is_vendor_provider_match(p, &c.provider) {
                format!("{}'s driver", p.vendor_name)
            } else {
                "not recognised as the vendor's driver".to_string()
            };
            println!("  bound driver provider \"{}\": {}", c.provider, bound);
        }
    }
    #[cfg(windows)]
    {
        let net = found
            .as_ref()
            .and_then(|c| c.network_interface_id)
            .and_then(|wlan_id| wlan::current(false, Some(wlan_id)));
        match net {
            None => println!("wifi: not connected or no Windows WLAN interface"),
            Some(n) => println!(
                "wifi: \"{}\" {} channel {}, {}",
                n.ssid, n.bssid, n.channel, n.security
            ),
        }
    }
    println!(
        "mode {}, start channel {}, country \"{}\", peer channel {}",
        cfg.mode.as_wire_str(),
        cfg.start_channel,
        cfg.country,
        cfg.peer_channel
    );
    ExitCode::SUCCESS
}

pub fn run_from_args(args: Vec<String>) -> ExitCode {
    let _ = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse().unwrap()))
        .try_init();

    if args.iter().any(|a| a == "--selftest") {
        return match run_selftest() {
            Ok(msg) => {
                println!("{msg}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("windrop-service selftest failed: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--dump-radio-launches") {
        use std::io::{self, Write};
        let mut out = io::BufWriter::new(io::stdout().lock());
        for line in radio_launch_dump::lines() {
            let _ = writeln!(out, "{line}");
        }
        let _ = out.flush();
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--dump-profiles") {
        let cfg = ServiceConfig::load(&default_config_path());
        let plugins = load_system_radio_plugins(&cfg);
        println!(
            "{}",
            serde_json::to_string_pretty(&Supervisor::dump(&plugins)).unwrap()
        );
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--recover-orphan") {
        return match recovery::boot(&default_data_dir()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                tracing::error!("boot recovery failed: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--give-back") {
        let Ok(_lease) = recovery::lease(&default_data_dir(), std::time::Duration::from_secs(90)) else {
            return ExitCode::FAILURE;
        };
        return run_give_back();
    }

    if args.iter().any(|a| a == "--status") {
        return run_status();
    }

    // A previous installation can leave a manually startable SCM entry.
    if std::env::current_exe().is_ok_and(|exe| exe.with_file_name("lan-share-only").is_file()) {
        eprintln!("AirDrop disabled: Windows manages this adapter");
        return ExitCode::FAILURE;
    }

    if args.iter().any(|a| a == "--console") {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        return match rt.block_on(run_service_loop(None, tokio::sync::watch::channel(None).1, None)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                tracing::error!("console service failed: {e}");
                ExitCode::FAILURE
            }
        };
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "Usage: windrop-service [--selftest | --dump-radio-launches | --dump-profiles | --give-back | --status | --console]"
        );
        return ExitCode::SUCCESS;
    }

    #[cfg(windows)]
    {
        if let Err(e) = run_windows_service() {
            tracing::error!(
                "Windows Service dispatcher failed (use --console for interactive mode): {e}"
            );
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }
    #[cfg(not(windows))]
    {
        let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
        let _ = rt.block_on(run_service_loop(None, tokio::sync::watch::channel(None).1, None));
        ExitCode::SUCCESS
    }
}

async fn run_service_loop(
    external_stop: Option<tokio::sync::watch::Receiver<bool>>,
    mut wake: tokio::sync::watch::Receiver<Option<std::time::Instant>>,
    power_supervisor: Option<Arc<std::sync::OnceLock<(Arc<Supervisor>, tokio::runtime::Handle)>>>,
) -> std::io::Result<()> {
    let _lease = tokio::task::spawn_blocking(|| {
        recovery::lease(&default_data_dir(), std::time::Duration::from_secs(100))
    })
    .await
    .map_err(std::io::Error::other)??;
    let cfg_path = default_config_path();
    let cfg = ServiceConfig::load(&cfg_path);
    let plugins = load_system_radio_plugins(&cfg);
    tracing::info!(
        "windrop-service (rust) starting: {} built-in profiles, {} radio plugin(s), {} broken",
        card_catalog::builtin_profiles().len(),
        plugins.plugins.len(),
        plugins.broken.len()
    );

    let pipe = Arc::new(ControlPipeServer::new());
    let pipe_for_cb = pipe.clone();
    let logs = pipe.clone();
    let file = Arc::new(service_log::ServiceLog::open(default_data_dir()));
    file.line("service starting");
    let lines = file.clone();
    let sup = Arc::new(
        Supervisor::new(cfg, &plugins)
            .with_log_callback(Arc::new(move |line| {
                lines.line(line);
                logs.broadcast_log(line)
            }))
            .with_state_callback(Arc::new(move |snap| pipe_for_cb.broadcast_state(snap))),
    );
    if let Some(power_supervisor) = power_supervisor {
        let _ = power_supervisor.set((sup.clone(), tokio::runtime::Handle::current()));
    }

    let (stop_tx, stop_rx) = match external_stop {
        Some(rx) => (None, rx),
        None => {
            let (tx, rx) = tokio::sync::watch::channel(false);
            (Some(tx), rx)
        }
    };

    if let Some(tx) = stop_tx {
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            let _ = tx.send(true);
        });
    }

    #[cfg(windows)]
    {
        tokio::task::spawn_blocking({
            let driver = sup.clone();
            move || driver.boot()
        })
        .await
        .map_err(std::io::Error::other)?;

        let sup_snap = sup.clone();
        let sup_cmd = sup.clone();
        let sup_disc = sup.clone();
        let done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finish = done.clone();
        let driver = sup.clone();
        let mut stop = stop_rx.clone();
        let worker = tokio::task::spawn_blocking(move || {
            while !finish.load(std::sync::atomic::Ordering::Acquire) && !*stop.borrow_and_update() {
                driver.tick(std::time::Instant::now());
                let rest = std::time::Instant::now();
                std::thread::sleep(std::time::Duration::from_millis(200));
                if rest.elapsed() > std::time::Duration::from_secs(30) {
                    driver.woke(rest)
                }
                if wake.has_changed().unwrap_or(false) {
                    if let Some(at) = *wake.borrow_and_update() {
                        driver.woke(at)
                    }
                }
            }
            driver.shutdown()
        });
        let result = pipe
            .run(
                Arc::new(move || sup_snap.snapshot()),
                Arc::new(move |cid, cmd| sup_cmd.handle_command(cid, cmd)),
                Arc::new(move |cid| sup_disc.on_client_disconnect(cid)),
                stop_rx,
            )
            .await;
        done.store(true, std::sync::atomic::Ordering::Release);
        let stopped = worker.await;
        file.line("service stopped");
        file.close();
        stopped.map_err(std::io::Error::other)?;
        result
    }
    #[cfg(not(windows))]
    {
        let _ = (sup, stop_rx);
        Ok(())
    }
}

#[cfg(windows)]
fn run_windows_service() -> windows_service::Result<()> {
    use std::ffi::OsString;
    use std::time::Duration;
    use windows_service::service::{
        PowerEventParam, ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState,
        ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    define_windows_service!(ffi_service_main, my_service_main);

    fn my_service_main(_arguments: Vec<OsString>) {
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let (wake_tx, wake_rx) = tokio::sync::watch::channel(None);
        let stopping = Arc::new(std::sync::OnceLock::<
            service_control_handler::ServiceStatusHandle,
        >::new());
        let stop_status = stopping.clone();
        let power_supervisor = Arc::new(std::sync::OnceLock::<(Arc<Supervisor>, tokio::runtime::Handle)>::new());
        let power_handler = power_supervisor.clone();
        let status_handle =
            match service_control_handler::register(SERVICE_NAME, move |ev| match ev {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    if let Some(h) = stop_status.get() {
                        let _ = h.set_service_status(ServiceStatus {
                            service_type: ServiceType::OWN_PROCESS,
                            current_state: ServiceState::StopPending,
                            controls_accepted: ServiceControlAccept::empty(),
                            exit_code: ServiceExitCode::Win32(0),
                            checkpoint: 1,
                            wait_hint: Duration::from_secs(120),
                            process_id: None,
                        });
                    }
                    let _ = stop_tx.send(true);
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::PowerEvent(event) => {
                    if matches!(event, PowerEventParam::Suspend) {
                        if let Some((sup, runtime)) = power_handler.get() {
                            // SCM invokes this callback on its own thread. The
                            // daemon stop path needs the service's Tokio reactor.
                            let _runtime = runtime.enter();
                            sup.suspend();
                        }
                    }
                    if matches!(event, PowerEventParam::ResumeAutomatic) {
                        let _ = wake_tx.send(Some(std::time::Instant::now()));
                    }
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            }) {
                Ok(h) => h,
                Err(_) => return,
            };
        let _ = stopping.set(status_handle);

        let _ = status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::STOP
                | ServiceControlAccept::SHUTDOWN
                | ServiceControlAccept::POWER_EVENT,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        });

        if let Ok(rt) = tokio::runtime::Runtime::new() {
            let _ = rt.block_on(run_service_loop(Some(stop_rx), wake_rx, Some(power_supervisor)));
        }

        let _ = status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        });
    }

    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
}

fn run_selftest() -> Result<String, String> {
    wlan::selftest();
    wlan_ipv4::selftest();
    wlan_backup::selftest();
    wlan_user_data::selftest();
    wlan_wake::selftest();
    awdl_ipv6::selftest();
    station_dns::selftest();
    tap_net::selftest();
    known_networks::selftest();
    icmp::selftest();
    let profiles = card_catalog::builtin_profiles();
    if profiles.len() != 49 {
        return Err(format!("expected 49 profiles, got {}", profiles.len()));
    }
    let ax210 = card_catalog::classify_instance_id(r"PCI\VEN_8086&DEV_2725&SUBSYS_00248086\4&1")
        .ok_or_else(|| "failed to classify AX210 profile".to_string())?;
    let launch =
        radio_backends::build_radio_launch(&radio_backends::RadioStart::new(ax210.clone(), 149));
    if launch.exe_name != "windrop-radio.exe" {
        return Err(format!("unexpected AX210 radio exe: {}", launch.exe_name));
    }
    let mut gate = passive_wake_gate::PassiveWakeGate::new();
    let now = std::time::Instant::now();
    if !gate.observe(now, false) {
        return Err("passive wake gate should trigger on first burst".into());
    }
    let mac =
        process_runner::stable_awdl_mac_from_parts("selftest-guid", 0x1234_5678, 1_700_000_000);
    if mac.len() != 17 || !mac.starts_with("02:") {
        return Err(format!("invalid stable AWDL MAC: {mac}"));
    }
    let _ = tap_mac::normalize_mac("aa-bb-cc-dd-ee-ff")
        .ok_or_else(|| "tap_mac normalize failed".to_string())?;
    if !wifi_selection::is_open("open") {
        return Err("wifi_selection::is_open(\"open\") returned false".into());
    }
    supervisor::selftest();
    Ok(format!(
        "windrop-service (rust) selftest passed ({} profiles, radio backends, WLAN backup, DPAPI, IPv4, wake, TAP, DNS, ICMP, mock supervisor lifecycle and NPP-Radio v1 checks ok)",
        profiles.len()
    ))
}
