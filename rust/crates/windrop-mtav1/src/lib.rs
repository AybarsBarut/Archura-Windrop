// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

//! MTA v1 (Mutual Transfer Alliance) discovery, brand recognition, and v2 deduplication.

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[cfg(windows)]
mod ble_peripheral;
#[cfg(windows)]
mod bluetooth;
pub mod crypto;
mod device_id;
#[cfg(any(windows, test))]
mod offer_resend;
pub mod protocol;
pub mod selftest;
pub mod transfer;
#[cfg(windows)]
mod wfd;
#[cfg(windows)]
mod wifi_sta;

pub fn run() -> Result<()> {
    run_with_args(&std::env::args().skip(1).collect::<Vec<_>>())
}

pub fn run_with_args(args: &[String]) -> Result<()> {
    #[cfg(windows)]
    {
        bluetooth::run_with_args(args)
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        Err("MTA v1 needs WinRT".into())
    }
}

pub fn run_from_args(args: Vec<String>) -> std::process::ExitCode {
    if args.iter().any(|s| s == "--help" || s == "-h") {
        println!("Usage: windrop-mtav1 [--selftest]");
        return std::process::ExitCode::SUCCESS;
    }
    if args.iter().any(|s| s == "--selftest") {
        return match selftest::run() {
            Ok(()) => {
                println!(r#"{{"mtav1_selftest":"passed"}}"#);
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    match run_with_args(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
