// SPDX-License-Identifier: GPL-2.0-only
fn main() -> std::process::ExitCode {
    windrop_xiaomi::run_from_args(std::env::args().skip(1).collect())
}
