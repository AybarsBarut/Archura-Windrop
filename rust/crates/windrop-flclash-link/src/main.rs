// SPDX-License-Identifier: GPL-2.0-only
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    windrop_flclash_link::run_from_args(std::env::args().skip(1).collect())
}
