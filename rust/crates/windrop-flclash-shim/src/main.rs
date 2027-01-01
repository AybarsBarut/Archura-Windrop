// SPDX-License-Identifier: GPL-2.0-only
//! Minimal GUI-subsystem launcher staged as `windrop-flclash-link.exe`.
//!
//! Because `HKCU\...\Run` starts the Clash TUN watcher at Windows sign-in,
//! a console-subsystem binary would briefly flash a terminal window. This
//! zero-dependency shim uses `windows_subsystem = "windows"` and launches the
//! sibling `windrop-engine.exe flclash-link ...` with `CREATE_NO_WINDOW`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::process::{Command, ExitCode, Stdio};

fn should_wait(args: &[String]) -> bool {
    args.iter()
        .any(|a| matches!(a.as_str(), "--stop" | "--disable" | "--selftest" | "--help" | "-h"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Ok(exe) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let Some(dir) = exe.parent() else {
        return ExitCode::FAILURE;
    };
    let engine = dir.join("windrop-engine.exe");
    let mut cmd = Command::new(&engine);
    cmd.arg("flclash-link").args(&args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    if should_wait(&args) {
        match cmd.status() {
            Ok(status) => match status.code() {
                Some(c) if (0..=255).contains(&c) => ExitCode::from(c as u8),
                _ if status.success() => ExitCode::SUCCESS,
                _ => ExitCode::FAILURE,
            },
            Err(e) => {
                eprintln!("windrop-flclash-link: failed to launch {}: {e}", engine.display());
                ExitCode::FAILURE
            }
        }
    } else {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match cmd.spawn() {
            Ok(_) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        }
    }
}
