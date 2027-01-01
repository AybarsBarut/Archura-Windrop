// SPDX-License-Identifier: GPL-2.0-only
// Protocol parsing and brand recognition derived from ZenShare / CatShare (MIT):
// Copyright 2025 Midori Kochiya
// Copyright 2026 HumanMus1c

fn main() -> std::process::ExitCode {
    windrop_mtav1::run_from_args(std::env::args().skip(1).collect())
}
