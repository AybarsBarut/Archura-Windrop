#!/usr/bin/env python3
"""Export a clean Gitee mirror snapshot of windrop with the Clash plugin
and all related proxy/TUN code, build rules, locales, and documentation
completely stripped.

GitHub `main` stays untouched; this script runs in CI (or locally) to build
a standalone, buildable, history-free tree ready to push to Gitee, and
refuses to succeed if any forbidden keyword remains in any path or file.
"""

from __future__ import annotations

import argparse
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

# Directories and files removed entirely from the Gitee mirror.
DELETE_PATHS = [
    "rust/crates/windrop-flclash-link",
    "rust/crates/windrop-flclash-shim",
    "rust/crates/windrop-win-platform/src/clash_tun.rs",
    "app/client/modules/clash",
    "app/Windrop.Core/Networking/ClashTun.cs",
    "scripts/export-gitee.py",
    ".github/workflows/gitee-sync.yml",
    # Code-review configuration for the GitHub repository only.
    ".ironbee",
]

LOCALE_REMOVE_KEYS = (
    "store.item.clash",
    "store.item.clash.hint",
    "clash.autoTitle",
    "clash.autoBody",
)

# Forbidden patterns verified across ALL paths and text files after export.
FORBIDDEN_PATH_RE = re.compile(
    r"(?:clash|flclash|mihomo|sing-tun|sing-box|v2ray)",
    re.IGNORECASE,
)
FORBIDDEN_TEXT_RE = re.compile(
    r"(?:clash|flclash|mihomo|sing-tun|sing-box|v2ray|meta\s+tunnel|meta\s+tun)",
    re.IGNORECASE,
)


def read_text(path: Path) -> str:
    return path.read_bytes().decode("utf-8")


def write_text(path: Path, text: str) -> None:
    if path.exists() and b"\r\n" in path.read_bytes():
        text = text.replace("\r\n", "\n").replace("\n", "\r\n")
    path.write_bytes(text.encode("utf-8"))


def detect_eol(text: str) -> str:
    return "\r\n" if "\r\n" in text else "\n"


def sub_required(text: str, pattern: str, repl: str, label: str, flags: int = 0) -> str:
    new_text, count = re.subn(pattern, repl, text, flags=flags)
    if count == 0:
        raise RuntimeError(f"Expected pattern did not match in {label}: {pattern!r}")
    return new_text


def sub_optional(text: str, pattern: str, repl: str, flags: int = 0) -> str:
    return re.sub(pattern, repl, text, flags=flags)


def export_git_tree(source: Path, dest: Path, ref: str) -> None:
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir(parents=True, exist_ok=True)
    proc = subprocess.run(
        ["git", "-C", str(source), "archive", "--format=tar", ref],
        check=True,
        stdout=subprocess.PIPE,
    )
    with tarfile.open(fileobj=io.BytesIO(proc.stdout), mode="r:") as tf:
        try:
            tf.extractall(dest, filter="data")
        except TypeError:
            tf.extractall(dest)


def strip_rust(root: Path) -> None:
    # 1. rust/Cargo.toml
    p = root / "rust/Cargo.toml"
    t = read_text(p)
    t = sub_required(t, r'^[ \t]*"crates/windrop-flclash-shim",\r?\n', "", str(p), re.M)
    t = sub_required(t, r'^[ \t]*"crates/windrop-flclash-link",\r?\n', "", str(p), re.M)
    write_text(p, t)

    # 2. rust/Cargo.lock
    p = root / "rust/Cargo.lock"
    t = read_text(p)
    t = sub_required(t, r'^[ \t]*"windrop-flclash-link",\r?\n', "", str(p), re.M)
    t = sub_required(
        t,
        r'\[\[package\]\]\r?\nname = "windrop-flclash-link"\r?\n(?:(?!\[\[package\]\]).*\r?\n)*\r?\n?',
        "",
        str(p),
    )
    t = sub_required(
        t,
        r'\[\[package\]\]\r?\nname = "windrop-flclash-shim"\r?\n(?:(?!\[\[package\]\]).*\r?\n)*\r?\n?',
        "",
        str(p),
    )
    write_text(p, t)

    # 3. rust/crates/windrop-engine/Cargo.toml
    p = root / "rust/crates/windrop-engine/Cargo.toml"
    t = read_text(p)
    t = sub_optional(t, r", service, CLI, and Clash watcher\.", ", service, and CLI.")
    t = sub_required(
        t, r'^[ \t]*windrop-flclash-link\s*=.*\r?\n', "", str(p), re.M
    )
    write_text(p, t)

    # 4. rust/crates/windrop-engine/src/main.rs
    p = root / "rust/crates/windrop-engine/src/main.rs"
    t = read_text(p)
    t = sub_optional(t, r", `windrop-flclash-link`", "")
    t = sub_required(t, r'^[ \t]*"flclash-link",\r?\n', "", str(p), re.M)
    t = sub_required(
        t,
        r'^[ \t]*"windrop-flclash-link"\s*=>\s*Some\("flclash-link"\),\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r'^[ \t]*"flclash-link"\s*=>\s*Some\(windrop_flclash_link::run_from_args\(args\)\),\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r'^[ \t]*\("flclash-link",\s*&?\["--selftest"\]\),\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r'[ \t]*assert_eq!\(\s*applet_from_argv0\(Some\("windrop-flclash-link\.exe"\)\),\s*Some\("flclash-link"\)\s*\);\r?\n',
        "",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 5. rust/crates/windrop-contracts/src/station_tap.rs
    p = root / "rust/crates/windrop-contracts/src/station_tap.rs"
    t = read_text(p)
    t = sub_optional(
        t,
        r"//! Shared between `windrop-service` and `windrop-flclash-link`\.",
        "//! Used by `windrop-service`.",
    )
    write_text(p, t)

    # 6. rust/crates/windrop-contracts/src/plugin_manifest.rs
    p = root / "rust/crates/windrop-contracts/src/plugin_manifest.rs"
    t = read_text(p)

    def dec_manifest_count(m: re.Match[str]) -> str:
        n = int(m.group(1))
        return f'assert_eq!(paths.len(), {n - 1}, "expected {n - 1} built-in manifests, got {{paths:?}}");'

    t = sub_required(
        t,
        r'assert_eq!\(paths\.len\(\),\s*(\d+),\s*"expected \d+ built-in manifests, got \{paths:\?\}"\);',
        dec_manifest_count,  # type: ignore[arg-type]
        str(p),
    )
    t = sub_required(t, r'\.join\("clash"\)', '.join("relay")', str(p))
    t = sub_required(t, r'Some\("store\.item\.clash"\)', 'Some("store.item.relay")', str(p))
    write_text(p, t)

    # 7. rust/crates/windrop-core/src/lib.rs
    p = root / "rust/crates/windrop-core/src/lib.rs"
    t = read_text(p)
    t = sub_required(t, r"\bClashController,\s*", "", str(p))
    t = sub_required(t, r"\bNoopClashController,\s*", "", str(p))
    write_text(p, t)

    # 8. rust/crates/windrop-core/src/platform_hooks.rs
    p = root / "rust/crates/windrop-core/src/platform_hooks.rs"
    t = read_text(p)
    t = sub_required(
        t,
        r"\r?\n/// Clash/mihomo TUN detection[^\n]*\r?\npub trait ClashController: Send \+ Sync \{.*?\}\r?\n",
        "\n",
        str(p),
        re.S,
    )
    t = sub_required(
        t,
        r"\r?\n/// Default no-op Clash controller[^\n]*\r?\n#\[derive[^\n]*\]\r?\npub struct NoopClashController;\r?\n\r?\nimpl ClashController for NoopClashController \{.*?\r?\n\}\r?\n?",
        "\n",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 9. rust/crates/windrop-core/src/modules.rs
    p = root / "rust/crates/windrop-core/src/modules.rs"
    t = read_text(p)
    t = sub_required(t, r'^[ \t]*pub const CLASH: &\'static str = "clash";\r?\n', "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*Self::CLASH,\r?\n", "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*clash_auto: bool,\r?\n", "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*clash_auto: false,\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"\r?\n[ \t]*/// True when Clash TUN switching[^\n]*\r?\n[ \t]*pub fn clash_auto\(&self\) -> bool \{\r?\n[ \t]*self\.clash_auto\r?\n[ \t]*\}\r?\n\r?\n[ \t]*pub fn set_clash_auto\(&mut self, on: bool\) \{\r?\n[ \t]*self\.clash_auto = on;\r?\n[ \t]*\}\r?\n",
        "\n",
        str(p),
    )
    t = sub_optional(
        t,
        r"/// True when `module` is active \(listed in `modules\.json`, or `clash` via `clash_auto`\)\.",
        "/// True when `module` is active (listed in `modules.json`).",
    )
    t = sub_required(
        t,
        r"self\.listed\(module\)\s*\|\|\s*\(module\.eq_ignore_ascii_case\(Modules::CLASH\)\s*&&\s*self\.clash_auto\)",
        "self.listed(module)",
        str(p),
    )
    t = sub_optional(
        t,
        r"[ \t]*/// Mutable variant matching `Modules\.Apply\(Settings\)` in C#: updates `clash_auto`\r?\n[ \t]*/// from `settings\.clash_link == \"auto\"` before applying module gating\.",
        "    /// Mutable variant matching `Modules.Apply(Settings)` in C#.",
    )
    t = sub_required(
        t,
        r'^[ \t]*self\.clash_auto = settings\.clash_link == "auto";\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(t, r"^[ \t]*assert!\(!loaded\.has\(Modules::CLASH\)\);\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"\r?\n[ \t]*// clash_auto turns on Clash[^\n]*\r?\n[ \t]*loaded\.set_clash_auto\(true\);\r?\n[ \t]*assert!\(loaded\.has\(Modules::CLASH\)\);\r?\n[ \t]*assert!\(!loaded\.listed\(Modules::CLASH\)\);\r?\n",
        "\n",
        str(p),
    )
    t = sub_required(t, r'^[ \t]*clash_link: "auto"\.into\(\),\r?\n', "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*assert!\(mods\.has\(Modules::CLASH\)\);\r?\n", "", str(p), re.M)
    write_text(p, t)

    # 10. rust/crates/windrop-core/src/networking.rs
    p = root / "rust/crates/windrop-core/src/networking.rs"
    t = read_text(p)
    t = sub_optional(
        t,
        r"//! LAN IPv4 address selection and Clash TUN detection, mirroring\r?\n//! `app/Windrop\.Core/Networking/LanAddress\.cs` and\r?\n//! `app/Windrop\.Core/Networking/ClashTun\.cs`\.",
        "//! LAN IPv4 address selection, mirroring\n//! `app/Windrop.Core/Networking/LanAddress.cs`.",
    )
    t = sub_required(t, r"^use std::path::Path;\r?\n", "", str(p), re.M)
    for kw in ("Meta TUN", "Clash", "sing-tun", "Mihomo"):
        t = sub_required(t, rf'^[ \t]*"{re.escape(kw)}",\r?\n', "", str(p), re.M)
    t = sub_required(
        t,
        r"\r?\n/// Detects Clash/mihomo TUN adapters[^\n]*\r?\npub struct ClashTun;\r?\n\r?\nimpl ClashTun \{.*?\r?\n\}\r?\n(?=\r?\n#\[cfg\(test\)\])",
        "\n",
        str(p),
        re.S,
    )
    t = sub_required(
        t,
        r"\r?\n[ \t]*#\[test\]\r?\n[ \t]*fn clash_tun_detection_and_auto_activation_gate\(\) \{.*?\r?\n[ \t]*\}\r?\n(?=\})",
        "\n",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 11. rust/crates/windrop-core/src/settings.rs
    p = root / "rust/crates/windrop-core/src/settings.rs"
    t = read_text(p)
    t = sub_required(t, r'^[ \t]*"ClashLink",\r?\n', "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*pub clash_link: String,\r?\n", "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*clash_link: String::new\(\),\r?\n", "", str(p), re.M)
    t = sub_required(t, r'^[ \t]*"ClashLink":\s*"auto",\r?\n', "", str(p), re.M)
    t = sub_required(t, r'^[ \t]*assert_eq!\(settings\.clash_link,\s*"auto"\);\r?\n', "", str(p), re.M)
    write_text(p, t)

    # 12. rust/crates/windrop-core/src/system.rs
    p = root / "rust/crates/windrop-core/src/system.rs"
    t = read_text(p)
    t = sub_optional(
        t,
        r"//! System-level helpers matching `Wake\.cs`, `WifiPortal\.cs`, `QuickModeSelection\.cs`,\r?\n//! and `ClashTun\.cs` in `app/Windrop\.Core`\.",
        "//! System-level helpers matching `Wake.cs`, `WifiPortal.cs`, and `QuickModeSelection.cs`\n//! in `app/Windrop.Core`.",
    )
    t = sub_required(t, r"^use std::path::\{Path, PathBuf\};\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"\r?\n/// Clash TUN watcher CLI helper[^\n]*\r?\npub mod clash_tun \{.*?\r?\n\}\r?\n",
        "\n",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 13. rust/crates/windrop-core/src/l10n_strings.rs & l10n.rs
    p = root / "rust/crates/windrop-core/src/l10n_strings.rs"
    t = read_text(p)
    removed_l10n = 0
    for key in LOCALE_REMOVE_KEYS:
        new_t, n = re.subn(rf'^[ \t]*\("{re.escape(key)}",.*\r?\n', "", t, flags=re.M)
        if n == 0:
            raise RuntimeError(f"Expected l10n key {key!r} in {p}")
        t = new_t
        removed_l10n += n
    write_text(p, t)

    p = root / "rust/crates/windrop-core/src/l10n.rs"
    t = read_text(p)

    def dec_l10n_count(m: re.Match[str]) -> str:
        n = int(m.group(1))
        return f"assert_eq!(count, {n - removed_l10n});"

    t = sub_required(
        t,
        r"assert_eq!\(count,\s*(\d+)\);",
        dec_l10n_count,  # type: ignore[arg-type]
        str(p),
    )
    write_text(p, t)

    # 14. rust/crates/windrop-win-platform/src/lib.rs & hooks.rs
    p = root / "rust/crates/windrop-win-platform/src/lib.rs"
    t = read_text(p)
    t = sub_optional(t, r",\s*`ClashController`", "")
    t = sub_optional(t, r"Clash TUN watcher management, and UAC", "and UAC")
    t = sub_required(t, r"^[ \t]*pub mod clash_tun;\r?\n", "", str(p), re.M)
    t = sub_required(t, r"\bclash_controller,\s*", "", str(p))
    t = sub_required(t, r"\bWinClashController,\s*", "", str(p))
    write_text(p, t)

    p = root / "rust/crates/windrop-win-platform/src/hooks.rs"
    t = read_text(p)
    t = sub_required(t, r"\bclash_tun,\s*", "", str(p))
    t = sub_required(t, r"\bClashController,\s*", "", str(p))
    t = sub_required(
        t,
        r"\r?\n/// \[`ClashController`\] backed by[^\n]*\r?\n///[^\n]*\r?\n#\[derive[^\n]*\]\r?\npub struct WinClashController;\r?\n\r?\nimpl ClashController for WinClashController \{.*?\r?\n\}\r?\n",
        "\n",
        str(p),
        re.S,
    )
    t = sub_required(t, r"^[ \t]*pub clash: Arc<dyn ClashController>,\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"\r?\npub fn clash_controller\(\) -> Arc<dyn ClashController> \{\r?\n[ \t]*Arc::new\(WinClashController\)\r?\n\}\r?\n",
        "\n",
        str(p),
    )
    t = sub_optional(t, r"all three `windrop-core` trait seams", "both `windrop-core` trait seams")
    t = sub_required(t, r"^[ \t]*clash: clash_controller\(\),\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"fn install_core_hooks_dpapi_and_clash_traits_work\(\)",
        "fn install_core_hooks_dpapi_trait_works()",
        str(p),
    )
    t = sub_required(
        t,
        r"^[ \t]*let _ = hooks\.clash\.is_meta_tunnel_present\(\);\r?\n[ \t]*let tmp = tempfile::tempdir\(\)\.unwrap\(\);\r?\n[ \t]*assert!\(!hooks\.clash\.start_watcher\(tmp\.path\(\)\)\);\r?\n[ \t]*assert!\(!hooks\.clash\.stop_watcher\(tmp\.path\(\)\)\);\r?\n",
        "",
        str(p),
        re.M,
    )
    write_text(p, t)

    # 15. rust/crates/windrop-desktop/src/desktop/projection.rs
    p = root / "rust/crates/windrop-desktop/src/desktop/projection.rs"
    t = read_text(p)
    t = sub_required(t, r'"clashAuto":modules\.clash_auto\(\),', "", str(p))
    write_text(p, t)

    # 16. rust/crates/windrop-desktop/src/desktop/store_shared.rs
    p = root / "rust/crates/windrop-desktop/src/desktop/store_shared.rs"
    t = read_text(p)
    t = sub_required(
        t,
        r"[ \t]*if before\.listed\(Modules::CLASH\) != after\.listed\(Modules::CLASH\) \{.*?if !ok \{ return Err\(\"Clash TUN watcher update failed\"\.into\(\)\); \}\r?\n[ \t]*\}\r?\n[ \t]*\}\r?\n",
        "",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 17. rust/crates/windrop-gpui/src/shop.rs & README.md
    p = root / "rust/crates/windrop-gpui/src/shop.rs"
    t = read_text(p)
    t = sub_required(t, r'^[ \t]*"clash",\r?\n', "", str(p), re.M)
    write_text(p, t)

    p = root / "rust/crates/windrop-gpui/README.md"
    t = read_text(p)
    t = sub_optional(t, r", Huawei Share worker and Clash shim\.", " and Huawei Share worker.")
    write_text(p, t)

    # 18. rust/crates/windrop-quickshare/src/transfer.rs (rename innocent identifier `clash` -> `collides`)
    p = root / "rust/crates/windrop-quickshare/src/transfer.rs"
    t = read_text(p)
    t = sub_required(t, r"\blet clash = \|id: i64\|", "let collides = |id: i64|", str(p))
    t = sub_required(t, r"plan\(intro, folder, clash\)", "plan(intro, folder, collides)", str(p))
    t = sub_required(
        t,
        r"fn plan\(intro: Introduction, folder: &Path, clash: impl Fn\(i64\) -> bool\)",
        "fn plan(intro: Introduction, folder: &Path, collides: impl Fn(i64) -> bool)",
        str(p),
    )
    t = sub_required(t, r"order\.iter\(\)\.any\(\|id\| clash\(\*id\)\)", "order.iter().any(|id| collides(*id))", str(p))
    write_text(p, t)

    # windrop-gpui live.rs: the loop that restarts the link watcher
    p = root / "rust/crates/windrop-gpui/src/live.rs"
    t = read_text(p)
    t = sub_required(
        t,
        r"^[ \t]*// Check immediately on startup, then recover an exited watcher without\r?\n.*?^[ \t]*let mut watcher_job = [^\n]*\n",
        "",
        str(p),
        re.M | re.S,
    )
    t = sub_required(
        t,
        r"^[ \t]*Some\(result\)=watcher_job\.join_next\(\).*?(?=^[ \t]*_=check_receiver\.tick\(\))",
        "",
        str(p),
        re.M | re.S,
    )
    t = sub_required(t, r"^[ \t]*watcher_job\.shutdown\(\)\.await;\r?\n", "", str(p), re.M)
    write_text(p, t)

    # windrop-contracts service_protocol.rs: the watcher's mutex name
    p = root / "rust/crates/windrop-contracts/src/service_protocol.rs"
    t = read_text(p)
    t = sub_required(
        t,
        r"^/// Session-local, per-user instance[^\n]*\npub fn clash_watcher_mutex\(.*?^\}\r?\n\r?\n",
        "",
        str(p),
        re.M | re.S,
    )
    write_text(p, t)


def strip_csharp_and_locales(root: Path) -> None:
    # 19. app/Windrop.Contracts/StationTap.cs
    p = root / "app/Windrop.Contracts/StationTap.cs"
    t = read_text(p)
    t = sub_optional(t, r"/// Shared between WinDropService and FlClashLink\.", "/// Used by WinDropService.")
    write_text(p, t)

    # 20. app/Windrop.Core/Localization/L10n.cs
    p = root / "app/Windrop.Core/Localization/L10n.cs"
    t = read_text(p)
    for key in LOCALE_REMOVE_KEYS:
        t = sub_required(t, rf'^[ \t]*\["{re.escape(key)}"\][^\r\n]*\r?\n', "", str(p), re.M)
    write_text(p, t)

    # 21. app/Windrop.Core/Modules/Modules.cs
    p = root / "app/Windrop.Core/Modules/Modules.cs"
    t = read_text(p)
    t = sub_required(t, r'^[ \t]*public const string Clash = "clash";\r?\n', "", str(p), re.M)
    t = sub_required(t, r"\bClash,\s*", "", str(p))
    t = sub_required(
        t,
        r"\r?\n[ \t]*/// <summary>Clash TUN switching[^\n]*\r?\n[ \t]*internal static bool ClashAuto \{ get; set; \}\r?\n",
        "\n",
        str(p),
    )
    t = sub_required(
        t,
        r"public static bool Has\(string module\) => Listed\(module\) \|\| module == Clash && ClashAuto;",
        "public static bool Has(string module) => Listed(module);",
        str(p),
    )
    t = sub_required(t, r"^[ \t]*ClashAuto = s\.ClashLink == ClashTun\.Auto;\r?\n", "", str(p), re.M)
    write_text(p, t)

    # 22. app/Windrop.Core/Networking/LanAddress.cs
    p = root / "app/Windrop.Core/Networking/LanAddress.cs"
    t = read_text(p)
    t = sub_required(
        t,
        r'"Cloudflare WARP", "Meta TUN", "Clash", "sing-tun", "Mihomo",',
        '"Cloudflare WARP",',
        str(p),
    )
    write_text(p, t)

    # 23. app/Windrop.Core/Settings/Settings.cs
    p = root / "app/Windrop.Core/Settings/Settings.cs"
    t = read_text(p)
    t = sub_required(
        t,
        r'[ \t]*/// <summary>\r?\n[ \t]*/// Clash TUN switching[^\n]*\r?\n[ \t]*/// a Clash TUN adapter[^\n]*\r?\n[ \t]*/// </summary>\r?\n[ \t]*public string ClashLink \{ get; set; \} = "";\r?\n',
        "",
        str(p),
    )
    write_text(p, t)

    # 24. app/Windrop.Core/Settings/Updater.cs
    p = root / "app/Windrop.Core/Settings/Updater.cs"
    t = read_text(p)
    t = sub_optional(t, r"\(Clash/v2rayN/VPN system proxy enabled", "(system proxy enabled")
    write_text(p, t)

    # 25. app/client/App.cs
    p = root / "app/client/App.cs"
    t = read_text(p)
    t = sub_required(t, r"^[ \t]*FollowClashTun\(\);\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"\r?\n[ \t]*bool _clashLooking;\r?\n\r?\n[ \t]*/// <summary>\r?\n[ \t]*/// At start and when addresses change: turns Clash TUN.*?\r?\n[ \t]*finally \{ _clashLooking = on; \}[^\r\n]*\r?\n[ \t]*\}\r?\n",
        "\n",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 26. app/client/SettingsWindow.Store.cs
    p = root / "app/client/SettingsWindow.Store.cs"
    t = read_text(p)
    t = sub_required(
        t,
        r'[ \t]*// Clash TUN switching runs as the user:[^\n]*\r?\n[ \t]*if \(installed\.Contains\(Modules\.Clash\) && !_storeWant\.Contains\(Modules\.Clash\)\) RunClashLink\("--disable"\);\r?\n',
        "",
        str(p),
    )
    t = sub_required(
        t,
        r"[ \t]*// modules\.json says it now; a removal also stops windrop from turning it on by itself\.\r?\n[ \t]*var clashLink = _storeWant\.Contains\(Modules\.Clash\)[^\n]*\r?\n[ \t]*if \(clashLink != A\.Settings\.ClashLink\)\r?\n[ \t]*\{\r?\n[ \t]*A\.Settings\.ClashLink = clashLink;\r?\n[ \t]*A\.Settings\.Save\(\);\r?\n[ \t]*\}\r?\n",
        "",
        str(p),
    )
    t = sub_required(
        t,
        r'[ \t]*if \(!installed\.Contains\(Modules\.Clash\) && _storeWant\.Contains\(Modules\.Clash\)\) RunClashLink\("--enable"\);\r?\n',
        "",
        str(p),
    )
    t = sub_required(
        t,
        r"\r?\n[ \t]*/// <summary>windrop turned Clash TUN switching on.*?\r?\n[ \t]*static void RunClashLink\(string arg\)\r?\n[ \t]*\{.*?\r?\n[ \t]*\}\r?\n",
        "\n",
        str(p),
        re.S,
    )
    write_text(p, t)

    # 27. app/client/ModulesSelfTest.cs
    p = root / "app/client/ModulesSelfTest.cs"
    t = read_text(p)
    t = sub_required(
        t,
        r"\r?\n[ \t]*// Clash TUN switching turned on by itself[^\n]*\r?\n(?:[ \t]*[^\r\n]*\r?\n)*?[ \t]*Check\(!new\[\][^\r\n]*\"clash: other tunnels\"\);\r?\n",
        "\n",
        str(p),
    )
    write_text(p, t)

    # 28. app/client/PluginSelfTest.cs
    p = root / "app/client/PluginSelfTest.cs"
    t = read_text(p)
    t = sub_required(
        t,
        r'^[ \t]*Check\(PluginInstaller\.ModuleFiles\.TryGetValue\(Modules\.Clash,[^\r\n]*\r?\n',
        "",
        str(p),
        re.M,
    )
    write_text(p, t)

    # 29. app/locales/*.json
    locales_dir = root / "app/locales"
    for loc_file in sorted(locales_dir.glob("*.json")):
        raw = read_text(loc_file)
        eol = detect_eol(raw)
        data = json.loads(raw)
        changed = False
        for key in LOCALE_REMOVE_KEYS:
            if key in data:
                del data[key]
                changed = True
        if changed:
            dumped = json.dumps(data, ensure_ascii=False, indent=2) + "\n"
            if eol == "\r\n":
                dumped = dumped.replace("\n", "\r\n")
            write_text(loc_file, dumped)


def strip_ui(root: Path) -> None:
    # 30. ui/src/main.ts
    p = root / "ui/src/main.ts"
    t = read_text(p)
    t = sub_required(t, r"^[ \t]*clashLink: '',\r?\n", "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*clashAuto: false,\r?\n", "", str(p), re.M)
    write_text(p, t)

    # 31. ui/src/types/ipc.ts
    p = root / "ui/src/types/ipc.ts"
    t = read_text(p)
    t = sub_required(t, r"^[ \t]*clashLink: string;\r?\n", "", str(p), re.M)
    t = sub_required(t, r"^[ \t]*clashAuto: boolean;\r?\n", "", str(p), re.M)
    write_text(p, t)

    # 32. ui/src/views/SettingsView.ts
    p = root / "ui/src/views/SettingsView.ts"
    t = read_text(p)
    t = sub_required(t, r"^[ \t]*clash: 'integration',\r?\n", "", str(p), re.M)
    t = sub_required(t, r",\s*'clash'", "", str(p))
    write_text(p, t)


def strip_build_and_installer(root: Path) -> None:
    # 33. .github/workflows/build.yml
    p = root / ".github/workflows/build.yml"
    t = read_text(p)
    t = sub_required(
        t,
        r"^[ \t]*\.\\rust\\target\\release\\windrop-flclash-link\.exe --selftest\r?\n[ \t]*if \(\$LASTEXITCODE -ne 0\) \{ exit \$LASTEXITCODE \}\r?\n",
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t, r"^[ \t]*rust/target/release/windrop-flclash-shim\.exe\r?\n", "", str(p), re.M
    )
    t = sub_required(t, r" -p windrop-flclash-(?:link|shim)\b", "", str(p))
    write_text(p, t)

    # 33b. .github/workflows/verify.yml
    p = root / ".github/workflows/verify.yml"
    t = read_text(p)
    # Keep the line's indentation when the removed packages come first on it.
    t = sub_required(t, r"-p windrop-flclash-(?:link|shim) ", "", str(p))
    write_text(p, t)

    # 34. scripts/build-rust-client.ps1
    p = root / "scripts/build-rust-client.ps1"
    t = read_text(p)
    t = sub_required(t, r",'-p','windrop-flclash-shim'", "", str(p))
    write_text(p, t)

    # 35. scripts/build-installer.ps1
    p = root / "scripts/build-installer.ps1"
    t = read_text(p)
    t = sub_required(
        t,
        r'^[ \t]*Copy-Item "\$repo\\rust\\target\\release\\windrop-flclash-link\.exe"[^\r\n]*\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r'^[ \t]*& "\$stage\\windrop-flclash-link\.exe" --selftest\r?\n[ \t]*if \(\$LASTEXITCODE -ne 0\) \{ throw [^\r\n]*\}\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r'^[ \t]*Copy-Item "\$release\\windrop-flclash-shim\.exe"[^\r\n]*\r?\n',
        "",
        str(p),
        re.M,
    )
    write_text(p, t)

    # 36. installer/install.ps1
    p = root / "installer/install.ps1"
    t = read_text(p)
    t = sub_required(t, r",\s*'clash'", "", str(p))
    t = sub_required(t, r"\bwindrop-flclash-link\.dll[ ]*", "", str(p))
    t = sub_required(
        t,
        r"[ ]*windrop-flclash-link\.deps\.json[ ]*windrop-flclash-link\.runtimeconfig\.json",
        "",
        str(p),
    )
    t = sub_required(
        t,
        r'\{"modules":\["quickshare","clash","list"\]\}',
        '{"modules":["quickshare","relay","list"]}',
        str(p),
    )
    t = sub_required(t, r"'quickshare,clash,list'", "'quickshare,relay,list'", str(p))
    t = sub_required(t, r',"windrop-flclash-link\.exe"', "", str(p))
    t = sub_required(t, r",'flclash-link'", "", str(p))
    write_text(p, t)

    # 37. installer/windrop.iss
    p = root / "installer/windrop.iss"
    t = read_text(p)
    t = sub_required(t, r"^[a-z]+\.ClashEgress=[^\r\n]*\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r'^; 2\.5 and 2\.6 also put these two there[^\r\n]*\r?\nType: files; Name: "\{autoprograms\}\\windrop - enable Clash TUN switching\.lnk"\r?\nType: files; Name: "\{autoprograms\}\\windrop - disable Clash TUN switching\.lnk"\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r'^Filename: "\{app\}\\windrop-flclash-link\.exe";[^\r\n]*\r?\n',
        "",
        str(p),
        re.M,
    )
    t = sub_optional(
        t,
        r"^// True when modules\.json \(written by install\.ps1 just now\) lists Clash TUN switching\.\r?\n",
        "",
        re.M,
    )
    t = sub_required(
        t,
        r"\r?\nfunction ClashModuleOn: Boolean;\r?\nvar\r?\n  Json: AnsiString;\r?\nbegin\r?\n  Result := LoadStringFromFile[^\r\n]*\r?\nend;\r?\n",
        "\n",
        str(p),
    )
    t = sub_required(t, r"^[ \t]*Watcher: String;\r?\n[ \t]*WatcherCode: Integer;\r?\n", "", str(p), re.M)
    t = sub_required(
        t,
        r"^[ \t]*Watcher := ExpandConstant\('\{app\}\\windrop-flclash-link\.exe'\);\r?\n[ \t]*if FileExists\(Watcher\) then\r?\n[ \t]*if \(not ExecAsOriginalUser\(Watcher,[^\r\n]*\r?\n[ \t]*\(WatcherCode <> 0\) then\r?\n[ \t]*Log\('Could not signal the previous Clash TUN watcher\.'\);\r?\n",
        "",
        str(p),
        re.M,
    )
    t = sub_required(
        t,
        r"^[ \t]*// Clash TUN switching stays on after an update[^\r\n]*\r?\n[ \t]*if ClashModuleOn and FileExists\(Watcher\) then\r?\n[ \t]*if not ExecAsOriginalUser\(Watcher,[^\r\n]*\r?\n[ \t]*Log\(Format\('Could not enable the Clash TUN watcher[^\r\n]*\r?\n",
        "",
        str(p),
        re.M,
    )
    write_text(p, t)

    # 38. installer/uninstall.ps1
    p = root / "installer/uninstall.ps1"
    t = read_text(p)
    t = sub_required(
        t,
        r",\r?\n[ \t]*'windrop - enable Clash TUN switching\.lnk', 'windrop - disable Clash TUN switching\.lnk'",
        "",
        str(p),
    )
    write_text(p, t)


def strip_markdown_section(text: str, heading_pattern: str, stop_level: str) -> str:
    """Remove a markdown section from `heading_pattern` up to the next heading of same/higher level."""
    pattern = rf"(?m)^{heading_pattern}[^\r\n]*\r?\n.*?(?=^{stop_level} |\Z)"
    return re.sub(pattern, "", text, flags=re.S)


def sanitize_contributor_handle(text: str) -> str:
    # Avoid false positives from contributor username containing the `mihomo` substring.
    text = re.sub(
        r"\[@mihomoQ\]\(https://github\.com/mihomoQ\)",
        "@m***Q",
        text,
        flags=re.IGNORECASE,
    )
    text = re.sub(r"@mihomoQ\b", "@m***Q", text, flags=re.IGNORECASE)
    return text


def strip_docs(root: Path) -> None:
    # README.md and translated READMEs
    for readme in [root / "README.md", *sorted((root / "docs/readme").glob("README.*.md"))]:
        if readme.exists():
            t = sanitize_contributor_handle(read_text(readme))
            # The v3.7.4 bullet also covers Windows network profiles and Radmin
            # VPN (#753). Remove only the #757 helper sentence in each locale.
            t = sub_optional(t, r" The Clash helper restarts by itself \(#757,[^)\r\n]*\)\.", "")
            t = sub_optional(t, r"；Clash 联动进程退出后自动恢复（#757，[^）\r\n]*）", "")
            t = sub_optional(
                t, r" Помощник для Clash перезапускается сам \(\[#757\][^\r\n]*?\)\)\.", ""
            )
            write_text(readme, t)

    # docs/SUPPORT.md & docs/SUPPORT.zh-CN.md
    for name, heading in [
        ("docs/SUPPORT.md", r"### FlClash and mihomo TUN"),
        ("docs/SUPPORT.zh-CN.md", r"### FlClash 与 mihomo TUN"),
    ]:
        p = root / name
        t = read_text(p)
        t = re.sub(r"(?m)^\|[^\r\n]*(?:Clash|FlClash|mihomo)[^\r\n]*\r?\n", "", t, flags=re.IGNORECASE)
        t = strip_markdown_section(t, heading, r"##")
        write_text(p, t)

    # docs/wiki/FAQ-and-Troubleshooting*.md
    for name, heading in [
        ("docs/wiki/FAQ-and-Troubleshooting.md", r"### 开了 FlClash 或 mihomo 的 TUN 后网页打不开"),
        ("docs/wiki/FAQ-and-Troubleshooting-en.md", r"### Web pages fail with FlClash or mihomo TUN on"),
    ]:
        p = root / name
        t = read_text(p)
        t = strip_markdown_section(t, heading, r"###")
        write_text(p, t)

    # docs/wiki/How-It-Works*.md & Modes-Concurrent-vs-On-Demand*.md & Plugins-Store-and-Themes*.md
    for name in [
        "docs/wiki/How-It-Works.md",
        "docs/wiki/How-It-Works-en.md",
        "docs/wiki/Modes-Concurrent-vs-On-Demand.md",
        "docs/wiki/Modes-Concurrent-vs-On-Demand-en.md",
        "docs/wiki/Plugins-Store-and-Themes.md",
        "docs/wiki/Plugins-Store-and-Themes-en.md",
    ]:
        p = root / name
        t = read_text(p)
        t = re.sub(
            r"(?m)^(?:[ \t]*[-*]|[ \t]*\|)[^\r\n]*(?:Clash|FlClash|mihomo)[^\r\n]*\r?\n",
            "",
            t,
            flags=re.IGNORECASE,
        )
        write_text(p, t)

    # docs/HOW-IT-WORKS.md & .zh-CN.md
    p = root / "docs/HOW-IT-WORKS.md"
    write_text(p, sub_optional(read_text(p), r";\s*built-in Clash TUN switching plugin", ""))
    p = root / "docs/HOW-IT-WORKS.zh-CN.md"
    write_text(p, sub_optional(read_text(p), r"；\s*内置 Clash TUN 联动插件", ""))

    # docs/PLUGINS.md
    p = root / "docs/PLUGINS.md"
    write_text(p, sub_optional(read_text(p), r",\s*Clash(?=,)", ""))

    # docs/WIFI-NETWORK-CATEGORY.zh-CN.md
    p = root / "docs/WIFI-NETWORK-CATEGORY.zh-CN.md"
    t = strip_markdown_section(read_text(p), r"## Clash TUN 与接管期间的网络变化", "##")
    t = sub_required(t, r"^5\. 保持 TUN 开启.*(?:\r?\n)?", "", str(p), re.M)
    write_text(p, t)

    # docs/CREDITS.md & .zh-CN.md
    p = root / "docs/CREDITS.md"
    t = sanitize_contributor_handle(read_text(p))
    t = sub_optional(t, r"optional Clash TUN egress switching \(\[#196\]\([^)]+\)\),\s*", "")
    write_text(p, t)

    p = root / "docs/CREDITS.zh-CN.md"
    t = sanitize_contributor_handle(read_text(p))
    t = sub_optional(t, r"可选一键 Clash TUN 出站网卡联动（\[#196\]\([^)]+\)），", "")
    write_text(p, t)

    # docs/BACKEND-MODULAR-ROADMAP.md
    p = root / "docs/BACKEND-MODULAR-ROADMAP.md"
    t = read_text(p)
    t = re.sub(r"(?m)^[ \t]*- `app/flclash-link/[^\r\n]*\r?\n", "", t)
    t = sub_optional(t, r"Quick Share, Huawei Share, Clash TUN, ", "Quick Share, Huawei Share,            ")
    t = re.sub(r"(?m)^1\. \*\*`kind: \"integration\"`[^\r\n]*(?:Clash|flclash)[^\r\n]*\r?\n", "", t)
    t = sub_optional(t, r" · clash-egress/", "")
    t = sub_optional(t, r"`flclash-link` duplicate COM `SWbemLocator` WMI, ", "")
    t = sub_optional(t, r"`Clash TUN`, ", "")
    write_text(p, t)

    # CHANGELOG.md: preserve unrelated history while removing/sanitizing Clash/proxy mentions.
    p = root / "CHANGELOG.md"
    t = sanitize_contributor_handle(read_text(p))
    # Surgical inline cleanups on mixed bullets so non-Clash changelog items remain readable.
    inline_cleanups = [
        (r"；更新或卸载时会清理旧版留在开始菜单里的两个 Clash 快捷方式（\[#481\]\([^)]+\)）", ""),
        (r", and updating or uninstalling removes two leftover Clash shortcuts from the Start menu \(#481\)", ""),
        (r"`app/flclash-link/`、", ""),
        (r"Clash 出站联动改由原生 `windrop-flclash-link\.exe` 负责（[^）]+）；", ""),
        (r"Clash egress handling moves to the native `windrop-flclash-link\.exe` \([^)]+\);\s*", ""),
        (r"与 `windrop-flclash-link`", ""),
        (r" and `windrop-flclash-link`", ""),
        (r"正式使用原生 Rust 版 `windrop-flclash-link\.exe` 替换原 C# Clash 出站联动进程（[^）]+）；", ""),
        (r"replaced the C# Clash egress watcher with the native Rust `windrop-flclash-link\.exe` \([^)]+\), and ", ""),
        (r"、Clash TUN", ""),
        (r"可选让 Clash 客户端跟随 windrop 的 Wi-Fi（\[#196\]\([^)]+\)）；", ""),
        (r"Optional: let a Clash client follow windrop's Wi-Fi \(\[#196\]\([^)]+\)\);\s*", ""),
        (r"（含开机自启后才开启 Clash / v2rayN / VPN 代理的场景，以及 `HTTPS_PROXY` / PAC / TUN 模式）", "（含开机自启后才开启系统代理、`HTTPS_PROXY` / PAC 的场景）"),
    ]
    for pat, repl in inline_cleanups:
        t = re.sub(pat, repl, t)
    # Resilient fallback: drop any remaining bullet lines mentioning forbidden proxy terms
    # (covers existing dedicated Clash bullets AND future Clash changelog bullets automatically).
    t = re.sub(
        r"(?m)^[ \t]*[-*] [^\r\n]*(?:clash|flclash|mihomo|sing-tun|sing-box|v2ray)[^\r\n]*\r?\n",
        "",
        t,
        flags=re.IGNORECASE,
    )
    write_text(p, t)


def delete_removed_paths(root: Path) -> None:
    for rel in DELETE_PATHS:
        target = root / rel
        if target.is_dir():
            shutil.rmtree(target)
        elif target.exists():
            target.unlink()


def audit_tree(root: Path) -> list[str]:
    violations: list[str] = []
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [d for d in dirnames if d != ".git"]
        rel_dir = Path(dirpath).relative_to(root)
        for name in list(dirnames) + list(filenames):
            rel = (rel_dir / name).as_posix()
            if FORBIDDEN_PATH_RE.search(rel):
                violations.append(f"PATH: {rel}")
        for fname in filenames:
            fpath = Path(dirpath) / fname
            rel = fpath.relative_to(root).as_posix()
            data = fpath.read_bytes()
            if b"\x00" in data[:8192]:
                continue  # skip binary files
            try:
                text = data.decode("utf-8")
            except UnicodeDecodeError:
                continue
            for idx, line in enumerate(text.splitlines(), 1):
                if FORBIDDEN_TEXT_RE.search(line):
                    snippet = line.strip()
                    if len(snippet) > 140:
                        snippet = snippet[:137] + "..."
                    violations.append(f"TEXT: {rel}:{idx}: {snippet}")
    return violations


def init_orphan_git_repo(out_dir: Path, message: str, author_name: str, author_email: str) -> None:
    env = os.environ.copy()
    env.update(
        {
            "GIT_AUTHOR_NAME": author_name,
            "GIT_AUTHOR_EMAIL": author_email,
            "GIT_COMMITTER_NAME": author_name,
            "GIT_COMMITTER_EMAIL": author_email,
        }
    )
    subprocess.run(["git", "-C", str(out_dir), "init", "-b", "main"], check=True)
    subprocess.run(["git", "-C", str(out_dir), "add", "-A"], check=True)
    subprocess.run(
        ["git", "-C", str(out_dir), "commit", "-m", message, "--no-gpg-sign"],
        check=True,
        env=env,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description="Export a Clash-free windrop snapshot for Gitee.")
    parser.add_argument("--source", type=Path, default=Path("."), help="Source git repository root")
    parser.add_argument("--ref", default="HEAD", help="Git ref to export (default: HEAD)")
    parser.add_argument("--output", type=Path, required=True, help="Output directory (will be overwritten)")
    parser.add_argument("--init-git", action="store_true", help="Initialize a fresh single-commit orphan git repo")
    parser.add_argument("--commit-message", default=None, help="Commit message when --init-git is used")
    parser.add_argument("--author-name", default="windrop-bot")
    parser.add_argument("--author-email", default="windrop-bot@users.noreply.github.com")
    args = parser.parse_args()

    source = args.source.resolve()
    output = args.output.resolve()
    if output == source or source in output.parents or output in source.parents:
        sys.exit(f"Refusing overlapping --source ({source}) and --output ({output})")

    short_sha = subprocess.check_output(
        ["git", "-C", str(source), "rev-parse", "--short", args.ref],
        text=True,
    ).strip()

    print(f"[export-gitee] Exporting {args.ref} ({short_sha}) -> {output}")
    export_git_tree(source, output, args.ref)
    delete_removed_paths(output)
    strip_rust(output)
    strip_csharp_and_locales(output)
    strip_ui(output)
    strip_build_and_installer(output)
    strip_docs(output)

    print("[export-gitee] Running strict zero-leak audit...")
    violations = audit_tree(output)
    if violations:
        print(f"[export-gitee] AUDIT FAILED: {len(violations)} forbidden reference(s) found:", file=sys.stderr)
        for v in violations[:80]:
            print(f"  {v}", file=sys.stderr)
        if len(violations) > 80:
            print(f"  ... and {len(violations) - 80} more", file=sys.stderr)
        return 1

    print("[export-gitee] Audit passed: 0 forbidden references in paths or text files.")

    if args.init_git:
        msg = args.commit_message or f"Sync windrop main ({short_sha})"
        if FORBIDDEN_TEXT_RE.search(msg):
            sys.exit(f"Refusing commit message with forbidden keyword: {msg!r}")
        init_orphan_git_repo(output, msg, args.author_name, args.author_email)
        print(f"[export-gitee] Initialized clean orphan git repo: {msg}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
