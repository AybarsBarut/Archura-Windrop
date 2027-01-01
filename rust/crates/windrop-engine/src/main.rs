// SPDX-License-Identifier: GPL-2.0-only
//! Unified multi-call executable for all GPL-2.0-only Windrop Rust applets.
//!
//! Eliminates 8x duplicate static linking of `std`, `tokio`, `rustls`, `serde`,
//! and `windows-sys` across separate binaries while keeping the GPL-3.0-only
//! `windrop-huaweishare.exe` strictly separate.
//!
//! Dispatch order:
//! 1. `argv[0]` executable stem (BusyBox-style): `windrop-airdrop`, `windrop-cli`,
//!    `windrop-service-rs`, `windrop-service`, `windrop-localsend`, `windrop-mta`,
//!    `windrop-quickshare`, `windrop-xiaomi`, `windrop-flclash-link`.
//! 2. First CLI argument (`argv[1]`): `<applet> [args...]`, `--selftest`, or `--list`.

use std::path::Path;
use std::process::ExitCode;

const APPLETS: &[&str] = &[
    "airdrop",
    "localsend",
    "mta",
    "mtav1",
    "quickshare",
    "xiaomi",
    "service",
    "cli",
    "flclash-link",
];

fn applet_from_argv0(argv0: Option<&str>) -> Option<&'static str> {
    let raw = argv0?;
    let stem = Path::new(raw).file_stem()?.to_str()?;
    match stem.to_ascii_lowercase().as_str() {
        "windrop-airdrop" => Some("airdrop"),
        "windrop-localsend" => Some("localsend"),
        "windrop-mta" => Some("mta"),
        "windrop-mtav1" => Some("mtav1"),
        "windrop-quickshare" => Some("quickshare"),
        "windrop-xiaomi" => Some("xiaomi"),
        "windrop-service" | "windrop-service-rs" => Some("service"),
        "windrop-cli" => Some("cli"),
        "windrop-flclash-link" => Some("flclash-link"),
        _ => None,
    }
}

fn dispatch(applet: &str, args: Vec<String>) -> Option<ExitCode> {
    match applet {
        "airdrop" => Some(windrop_airdrop::cli::run_from_args(args)),
        "localsend" => Some(windrop_localsend::cli::run_from_args(args)),
        "mta" => Some(windrop_mta::run_from_args(args)),
        "mtav1" => Some(windrop_mtav1::run_from_args(args)),
        "quickshare" => Some(windrop_quickshare::cli::run_from_args(args)),
        "xiaomi" => Some(windrop_xiaomi::run_from_args(args)),
        "service" | "service-rs" => Some(windrop_service::run_from_args(args)),
        "cli" => Some(windrop_cli::run_from_args(args)),
        "flclash-link" => Some(windrop_flclash_link::run_from_args(args)),
        _ => None,
    }
}

fn run_all_selftests() -> ExitCode {
    let checks: &[(&str, &[&str])] = &[
        ("airdrop", &["--selftest"]),
        ("flclash-link", &["--selftest"]),
        ("service", &["--selftest"]),
        ("localsend", &["--selftest"]),
        ("quickshare", &["--selftest"]),
        ("mta", &["--selftest"]),
        ("mtav1", &["--selftest"]),
        ("xiaomi", &["--selftest"]),
        ("cli", &["selftest"]),
    ];
    for (applet, args) in checks {
        let owned: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
        let code = dispatch(applet, owned).unwrap_or(ExitCode::FAILURE);
        if code != ExitCode::SUCCESS {
            eprintln!("windrop-engine selftest failed in applet: {applet}");
            return code;
        }
    }
    println!(
        "windrop-engine selftest: all {} applets passed",
        checks.len()
    );
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let mut raw = std::env::args();
    let argv0 = raw.next();
    let rest: Vec<String> = raw.collect();

    if let Some(applet) = applet_from_argv0(argv0.as_deref()) {
        return dispatch(applet, rest).unwrap_or(ExitCode::FAILURE);
    }

    match rest.first().map(String::as_str) {
        Some("--list") => {
            for a in APPLETS {
                println!("{a}");
            }
            ExitCode::SUCCESS
        }
        Some("--selftest") => run_all_selftests(),
        Some("--help" | "-h") | None => {
            println!(
                "Usage: windrop-engine <{}> [args...]\n       windrop-engine --selftest | --list",
                APPLETS.join(" | ")
            );
            ExitCode::SUCCESS
        }
        Some(applet) => match dispatch(applet, rest[1..].to_vec()) {
            Some(code) => code,
            None => {
                eprintln!(
                    "windrop-engine: unknown applet '{applet}' (expected one of: {})",
                    APPLETS.join(", ")
                );
                ExitCode::from(2)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv0_stem_dispatch_matches_legacy_names() {
        assert_eq!(
            applet_from_argv0(Some(r"C:\Program Files\windrop\windrop-airdrop.exe")),
            Some("airdrop")
        );
        assert_eq!(
            applet_from_argv0(Some("windrop-service-rs.exe")),
            Some("service")
        );
        assert_eq!(
            applet_from_argv0(Some("windrop-flclash-link.exe")),
            Some("flclash-link")
        );
        assert_eq!(applet_from_argv0(Some("windrop-engine.exe")), None);
    }

    /// All selftests at the same moment, in one process. LocalSend, Quick Share
    /// and both MTA versions send real files to a second peer on this machine;
    /// AirDrop checks its TLS channel and Xiaomi its keys. No radio is involved.
    #[test]
    fn all_protocols_pass_their_selftests_at_the_same_time() {
        const APPLETS: [&str; 6] = ["airdrop", "localsend", "quickshare", "mta", "mtav1", "xiaomi"];
        for round in 0..3 {
            let start = std::sync::Barrier::new(APPLETS.len());
            let failed: Vec<&str> = std::thread::scope(|scope| {
                APPLETS
                    .map(|applet| {
                        let start = &start;
                        let run = scope.spawn(move || {
                            start.wait();
                            dispatch(applet, vec!["--selftest".into()])
                        });
                        (applet, run)
                    })
                    .into_iter()
                    .filter_map(|(applet, run)| {
                        (run.join().ok().flatten() != Some(ExitCode::SUCCESS)).then_some(applet)
                    })
                    .collect()
            });
            assert!(failed.is_empty(), "round {round}: {failed:?}");
        }
    }
}
