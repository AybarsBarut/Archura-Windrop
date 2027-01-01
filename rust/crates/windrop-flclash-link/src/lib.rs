// SPDX-License-Identifier: GPL-2.0-only
//! Rust implementation of `windrop-flclash-link`, shared by standalone
//! `windrop-flclash-link` and the unified `windrop-engine` multi-call binary.

mod controller;
mod discovery;
mod link_store;
mod station_monitor;
mod win_lifecycle;

use controller::{ControllerApi, DynamicController, EgressReconciler, LoopbackController};
use discovery::{ControllerSettings, ProxyEndpoint};
use link_store::LinkStore;
use station_monitor::StationMonitor;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::EnvFilter;
use uuid::Uuid;

enum CliAction {
    Run { explicit: Option<(u16, String)> },
    Enable,
    Disable,
    Stop,
    Selftest,
    Help,
    Invalid,
}

fn parse_args(args: &[String]) -> CliAction {
    if args.is_empty() {
        return CliAction::Run { explicit: None };
    }
    if args.len() == 1 {
        return match args[0].as_str() {
            "--stop" => CliAction::Stop,
            "--disable" => CliAction::Disable,
            "--enable" => CliAction::Enable,
            "--selftest" => CliAction::Selftest,
            "--help" | "-h" => CliAction::Help,
            _ => CliAction::Invalid,
        };
    }

    let mut port: Option<u16> = None;
    let mut secret: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" if i + 1 < args.len() => {
                port = args[i + 1].parse::<u16>().ok().filter(|&p| p != 0);
                i += 2;
            }
            "--secret" if i + 1 < args.len() => {
                secret = Some(args[i + 1].clone());
                i += 2;
            }
            _ => return CliAction::Invalid,
        }
    }
    match (port, secret) {
        (Some(p), Some(s)) if !s.trim().is_empty() => CliAction::Run {
            explicit: Some((p, s)),
        },
        _ => CliAction::Invalid,
    }
}

struct ManagedTarget {
    reconciler: EgressReconciler,
    discover: Box<dyn Fn() -> Option<ProxyEndpoint> + Send + Sync>,
}

impl ManagedTarget {
    fn new(
        store: LinkStore,
        discover: impl Fn() -> Option<ProxyEndpoint> + Send + Sync + 'static,
    ) -> Self {
        Self {
            reconciler: EgressReconciler::new(store),
            discover: Box::new(discover),
        }
    }

    async fn reconcile_once(&mut self, station_id: Option<Uuid>, target: Option<&str>) -> bool {
        if target.is_none() && !self.reconciler.has_lease() {
            self.reconciler.mark_idle_if_needed();
            return true;
        }
        let Some(endpoint) = (self.discover)() else {
            self.reconciler.mark_waiting("ControllerUnavailable");
            return false;
        };
        let mut ctrl = match DynamicController::from_endpoint(&endpoint) {
            Ok(c) => c,
            Err(e) => {
                self.reconciler.mark_waiting(format!("{e:?}"));
                return false;
            }
        };
        match self.reconciler.reconcile(&mut ctrl, station_id, target).await {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!("reconcile waiting: {e}");
                self.reconciler.mark_waiting("ControllerError");
                false
            }
        }
    }
}

/// Picks the best executable to register in HKCU Run: if running inside
/// `windrop-engine.exe` and a GUI-subsystem `windrop-flclash-link.exe` shim
/// sits beside it, register that shim so sign-in never flashes a console window.
fn autorun_target(current_exe: &std::path::Path) -> PathBuf {
    let is_engine = current_exe
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("windrop-engine"));
    if is_engine {
        if let Some(parent) = current_exe.parent() {
            let shim = parent.join("windrop-flclash-link.exe");
            if shim.is_file() {
                return shim;
            }
        }
    }
    current_exe.to_path_buf()
}

pub fn run_from_args(args: Vec<String>) -> ExitCode {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse().unwrap()))
        .try_init();

    let action = parse_args(&args);
    match action {
        CliAction::Help => {
            println!("Usage: windrop-flclash-link [--enable | --disable | --stop | --selftest | --port <PORT> --secret <SECRET>]");
            return ExitCode::SUCCESS;
        }
        CliAction::Invalid => return ExitCode::from(2),
        CliAction::Stop => {
            let name = win_lifecycle::instance_name();
            return if win_lifecycle::signal_stop_and_wait(&name, Duration::from_secs(12)) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        CliAction::Disable => {
            match win_lifecycle::disable_autorun() {
                Ok(false) => return ExitCode::SUCCESS,
                Ok(true) => {}
                Err(e) => {
                    tracing::error!("failed to remove autorun entry: {e}");
                    return ExitCode::FAILURE;
                }
            }
            let name = win_lifecycle::instance_name();
            return if win_lifecycle::signal_stop_and_wait(&name, Duration::from_secs(12)) {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            };
        }
        _ => {}
    }

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("windrop-flclash-link: failed to start runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    rt.block_on(async move {
        match action {
            CliAction::Selftest => match run_selftest().await {
                Ok(()) => {
                    println!("windrop-flclash-link (rust) selftest: ok");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("selftest failed: {e}");
                    ExitCode::FAILURE
                }
            },
            CliAction::Enable => {
                let name = win_lifecycle::instance_name();
                if !win_lifecycle::signal_stop_and_wait(&name, Duration::from_secs(12)) {
                    return ExitCode::FAILURE;
                }
                let exe = match std::env::current_exe() {
                    Ok(p) => autorun_target(&p),
                    Err(e) => {
                        tracing::error!("cannot determine executable path: {e}");
                        return ExitCode::FAILURE;
                    }
                };
                if let Err(e) = win_lifecycle::enable_autorun(&exe) {
                    tracing::error!("failed to enable autorun entry: {e}");
                    return ExitCode::FAILURE;
                }
                run_watcher(None).await
            }
            CliAction::Run { explicit } => run_watcher(explicit).await,
            CliAction::Help | CliAction::Invalid | CliAction::Stop | CliAction::Disable => {
                unreachable!()
            }
        }
    })
}

async fn run_watcher(explicit: Option<(u16, String)>) -> ExitCode {
    let name = win_lifecycle::instance_name();
    let (_guard, mut external_stop) = match win_lifecycle::SingleInstance::acquire(&name) {
        Ok(Some(pair)) => pair,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("failed to acquire single-instance lock: {e}");
            return ExitCode::FAILURE;
        }
    };

    let dir = LinkStore::default_directory();
    let mut targets: Vec<ManagedTarget> = Vec::new();

    if let Some((port, secret)) = explicit {
        if LoopbackController::new(port, secret.clone(), None).is_err() {
            return ExitCode::FAILURE;
        }
        targets.push(ManagedTarget::new(
            LinkStore::new(&dir, "lease.json", "status.json"),
            move || {
                Some(ProxyEndpoint::Tcp {
                    port,
                    secret: secret.clone(),
                    core_path: None,
                })
            },
        ));
    } else {
        match ControllerSettings::load(&dir) {
            Ok(Some(cfg)) => {
                let lease_file = cfg.lease_file_name();
                targets.push(ManagedTarget::new(
                    LinkStore::new(&dir, &lease_file, "status.json"),
                    move || {
                        let secret = cfg.decrypt_secret().ok()?;
                        Some(ProxyEndpoint::Tcp {
                            port: cfg.port,
                            secret,
                            core_path: Some(cfg.core_path.clone()),
                        })
                    },
                ));
            }
            Ok(None) => {
                targets.push(ManagedTarget::new(
                    LinkStore::new(&dir, "lease.json", "status.json"),
                    discovery::discover_flclash,
                ));
                targets.push(ManagedTarget::new(
                    LinkStore::new(&dir, "lease-verge.json", "status-verge.json"),
                    discovery::discover_verge,
                ));
                targets.push(ManagedTarget::new(
                    LinkStore::new(&dir, "lease-clash.json", "status-clash.json"),
                    discovery::discover_standalone,
                ));
            }
            Err(e) => {
                let mut st = LinkStore::new(&dir, "lease.json", "status.json");
                st.status("waiting", None, None, Some("InvalidControllerSettings".into()));
                tracing::error!("invalid controller.json: {e}");
                return ExitCode::FAILURE;
            }
        }
    }

    let monitor = Arc::new(StationMonitor::new());
    let (pipe_stop_tx, pipe_stop_rx) = tokio::sync::watch::channel(false);

    #[cfg(windows)]
    let reader_task = {
        let mon = monitor.clone();
        tokio::spawn(async move { mon.read_states(pipe_stop_rx).await })
    };
    #[cfg(not(windows))]
    let _ = pipe_stop_rx;

    loop {
        if *external_stop.borrow() {
            break;
        }
        let tap = monitor.read();
        if tap.known {
            for t in &mut targets {
                let _ = tokio::time::timeout(
                    Duration::from_secs(4),
                    t.reconcile_once(tap.id, tap.alias.as_deref()),
                )
                .await;
            }
        }
        tokio::select! {
            _ = monitor.wait_change() => {}
            _ = external_stop.changed() => {
                if *external_stop.borrow() {
                    break;
                }
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }

    let _ = pipe_stop_tx.send(true);
    #[cfg(windows)]
    let _ = reader_task.await;

    let mut all_ok = true;
    for t in &mut targets {
        let ok = tokio::time::timeout(Duration::from_secs(5), t.reconcile_once(None, None))
            .await
            .unwrap_or(false);
        all_ok &= ok;
    }

    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn run_selftest() -> Result<(), String> {
    struct MemCtrl(String);
    impl ControllerApi for MemCtrl {
        async fn get_interface(&mut self) -> Result<String, controller::ControllerError> {
            Ok(self.0.clone())
        }
        async fn set_interface(&mut self, name: &str) -> Result<(), controller::ControllerError> {
            self.0 = name.to_string();
            Ok(())
        }
    }

    if !matches!(parse_args(&["--enable".into()]), CliAction::Enable)
        || !matches!(parse_args(&["--disable".into()]), CliAction::Disable)
        || !matches!(parse_args(&["--stop".into()]), CliAction::Stop)
        || !matches!(parse_args(&["--bogus".into()]), CliAction::Invalid)
    {
        return Err("CLI argument parser mismatch".into());
    }

    let parsed = discovery::parse_clash_yaml(
        "external-controller-pipe: \\\\.\\pipe\\verge-mihomo-sidecar-release-1\nexternal-controller: 127.0.0.1:9097\nsecret: tok\n",
    );
    if parsed.pipe.as_deref() != Some("verge-mihomo-sidecar-release-1")
        || parsed.port != 9097
        || parsed.secret.as_deref() != Some("tok")
    {
        return Err("YAML controller parsing failed".into());
    }

    let tmp = std::env::temp_dir().join(format!("windrop-flclash-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let store = LinkStore::new(&tmp, "lease.json", "status.json");
    let mut rec = EgressReconciler::new(store);
    let mut ctrl = MemCtrl("Wi-Fi".into());
    rec.reconcile(&mut ctrl, Some(Uuid::new_v4()), Some("windrop"))
        .await
        .map_err(|e| e.to_string())?;
    if ctrl.0 != "windrop" {
        return Err("failed to switch to station interface".into());
    }
    rec.reconcile(&mut ctrl, None, None)
        .await
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(&tmp);
    if ctrl.0 != "Wi-Fi" {
        return Err("failed to restore previous interface".into());
    }
    Ok(())
}
