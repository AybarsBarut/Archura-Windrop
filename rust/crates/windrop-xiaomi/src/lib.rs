// SPDX-License-Identifier: GPL-2.0-only
//! Xiaomi ShareMe QR protocol. Kept separate from the account-based Lyra stack.
use serde_json::{json, Value};
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
mod engine;
mod key;
pub use engine::run;
pub use key::check as selftest;

pub mod lyra;

pub fn run_from_args(args: Vec<String>) -> std::process::ExitCode {
    let opts = windrop_plugin_sdk::PluginLaunchOptions::parse(&args);
    if opts.extra_args.iter().any(|s| s == "--selftest") {
        return match selftest() {
            Ok(()) => {
                println!("PASS Xiaomi QR control");
                std::process::ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if opts.save_folder.is_empty() {
        eprintln!("Error: missing save folder");
        return std::process::ExitCode::FAILURE;
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("Error: {e}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let res = rt.block_on(async move {
        if opts.extra_args.iter().any(|s| s == "--lyra") {
            return lyra::run(opts).await;
        }
        run(opts.address.parse()?, opts.save_folder.into()).await
    });
    match res {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Error: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
