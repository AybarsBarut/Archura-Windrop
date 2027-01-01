"""Reproduce the Windows client GPUI inventory from the locked Cargo graph."""
import csv
import re
import subprocess
from pathlib import Path

packages = ["desktop", "gpui", "mta", "localsend", "quickshare", "xiaomi"]
cmd = ["cargo", "tree", "--locked", "--manifest-path", "rust/Cargo.toml",
       "--target", "x86_64-pc-windows-msvc", "--no-dedupe", "--prefix", "depth",
       "--format", "{p}|{l}"]
for package in packages:
    cmd += ["-p", "windrop-" + package]

rows = {}
for edges, kind in [("normal,no-proc-macro", "normal"), ("normal", "proc-macro"),
                    ("normal,build", "build")]:
    desktop = subtree = False
    tree = subprocess.check_output([*cmd, "--edges", edges], encoding="utf-8")
    for line in tree.splitlines():
        if not line.strip():
            continue
        match = re.match(r"^(\d+)([\w-]+) v([^ ]+?)(?: .*?)?\|(.*)$", line)
        if not match:
            raise ValueError(line)
        level, name, version, declared = match.groups()
        depth = int(level)
        if not depth:
            desktop = name == "windrop-gpui"
            subtree = False
        if depth == 1:
            subtree = desktop and name in {"gpui", "gpui_platform"}
        if subtree:
            key = name, version
            row = rows.setdefault(key, [depth, kind, declared])
            row[0] = min(row[0], depth)

assert all((root, "0.3.0") in rows for root in ("gpui", "gpui_platform"))
with Path("docs/GPUI-dependencies.csv").open("w", encoding="utf-8", newline="") as stream:
    out = csv.writer(stream, lineterminator="\n")
    out.writerow(["package", "version", "relation_to_gpui", "path", "declared_license"])
    for key, (depth, kind, declared) in sorted(rows.items(), key=lambda item: (min(3, item[1][0]), item[0])):
        out.writerow([*key, ["root", "direct", "transitive"][min(depth, 3)-1], kind, declared])
