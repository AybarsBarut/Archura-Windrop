# SPDX-License-Identifier: GPL-2.0-only
"""Refresh the offline AirDrop display names from a reviewed LibRaw cameralist.cpp."""
from pathlib import Path
import hashlib
import json
import re
import sys

# Only import camera families. The upstream table also covers phones and sensors.
MAKES = set("""
    AgfaPhoto BlackMagic Canon Casio Contax DJI Epson FujiFilm GITUP GoPro
    Hasselblad Kodak Leica Mamiya Minolta Nikon Olympus OM Panasonic Pentax
    PhaseOne Ricoh Samsung Sigma Sony Zeiss Zenit
""".split())
EXCLUDED = (
    "Samsung Galaxy", "Sony Xperia", "Sony IMX", "Nikon Coolscan", "Kodak KAI-",
    "DJI 4384x", "Panasonic DMC-CM1", "Ricoh GXR ",
)

# Only these specific GR models may omit the brand. Never infer a camera
# from a generic short name like "Z8", "A7", "X100" or a brand prefix.
EXTRA = {
    "GR III", "GR IIIx", "GR IV",
    "Ricoh GR III HDF", "Ricoh GR IIIx HDF", "Ricoh GR IV HDF",
    "Ricoh GRIII", "Ricoh GRIIIx", "Ricoh GRIV",
    "Panasonic DC-S5M2", "Panasonic DC-S5M2X", "Panasonic DC-S1RM2",
    "DJI Osmo Pocket 3", "DJI Pocket 2", "DJI Osmo Action 4", "DJI Osmo Action 5 Pro",
    "GoPro HERO13 Black", "Leica M11-P", "Leica M11-D", "Leica SL3-S", "Leica D-Lux 8",
    "Lumix S5 II", "Lumix S5 IIX", "Lumix S1R II",
}


def variants(name):
    make, _, model = name.partition(" ")
    if make not in MAKES or not model or name.startswith(EXCLUDED):
        return
    if re.search("phone|galaxy|ipad|pixel|xperia|android|tablet|mobile", name, re.I):
        return
    if make == "Samsung" and not model.upper().startswith(
        ("EX", "GX", "HZ", "NX", "PRO815", "S85", "TL", "WB")
    ):
        return
    # Strip decoder notes; expand regional names, not arbitrary substrings.
    base = model.partition(" (")[0]
    if base in ("HS10/HS11", "K2000/K-m"):
        base = base.replace("/", " / ")
    if base == "Phantom4 Pro/Pro+":
        base = "Phantom 4 Pro / Phantom 4 Pro+"
    if base.startswith("Alpha/Dynax/Maxxum "):
        base = " / ".join(f"{a} {base.split()[1]}" for a in ("Alpha", "Dynax", "Maxxum"))
    if make == "Sony" and base.endswith("(V)"):
        base = base[:-3] + " / " + base[:-3] + "V"
    if make == "Panasonic":
        family = base.partition("-")[0] + "-"
        for alias in re.split(r"\s*[,/]\s*", base):
            if alias.startswith(family):
                alias = alias[len(family):]
            alias = alias.replace("MkII(X)", "MkIIX")
            yield "Panasonic " + family + alias
            yield "Lumix " + alias
        code = re.search(r"\((DC-[A-Za-z0-9]+)\)", model)
        if code:
            yield "Panasonic " + code[1]
        return

    for alias in base.split(" / "):
        if make == "Canon" and base.startswith("EOS ") and not alias.startswith("EOS "):
            alias = "EOS " + alias
        if make == "Sony" and alias == "3500":
            alias = "ILCE-3500"
        if alias.startswith("Agfa "):
            yield alias
            continue
        yield make + " " + alias

    if make == "Nikon" and model.startswith("Z "):
        yield "Nikon " + model.replace(" ", "")
        yield "Nikon Z" + model[2:]
    if make == "Sony":
        alpha = re.search(r"\((A[\dA-Z -]+)\)", model)
        if alpha:
            yield "Sony " + alpha[1]
            yield "Sony " + alpha[1].replace(" ", "")
            yield "Sony α" + alpha[1][1:]
        if re.fullmatch(r"ILCE-[3-6]\d{3}A?", base):
            yield "Sony A" + base[5:]
            yield "Sony α" + base[5:]
    if make == "GoPro" and base.startswith("HERO"):
        yield "GoPro " + base + " Black"
    if make == "OM" and base.startswith("Digital Solutions "):
        yield "OM System " + base.removeprefix("Digital Solutions ")
    if make == "FujiFilm" and base.startswith("GFX "):
        yield "Fujifilm GFX" + base[4:]


if __name__ == "__main__":
    source = Path(sys.argv[1]).read_text(encoding="utf-8")
    block = source.split("static_camera_list[] = {", 1)[1].split("};", 1)[0]
    entries = re.findall(r'^\s*"((?:\\.|[^"\\])+)"', block, re.M)
    if not entries:
        raise ValueError("Missing LibRaw camera list")
    names = {s for entry in entries for s in variants(entry)}
    names.update(EXTRA)
    # Fold only ASCII, just like the Rust lookup. Keep Sony's Greek alpha.
    fold = str.maketrans("abcdefghijklmnopqrstuvwxyz", "ABCDEFGHIJKLMNOPQRSTUVWXYZ")
    rows = sorted({s.translate(fold) for s in names})
    data = "\n".join(rows) + "\n"
    bundled = Path(__file__).with_name("names.txt")
    if len(sys.argv) == 2:
        bundled.write_bytes(data.encode())
    else:
        # The live table extends the reviewed baseline; ignore upstream removals.
        baseline = set(bundled.read_text(encoding="utf-8").splitlines())
        if len(baseline.difference(rows)) > 50:
            raise ValueError("Upstream layout changed; review before publishing")
        rows = sorted(baseline.union(rows))
        for row in rows:
            if (len(row.encode()) > 96 or not re.fullmatch(r"[A-Z]+ [A-Z0-9α.*/+ -]+", row)
                    or row.strip() != row or "  " in row
                    or re.search("PHONE|GALAXY|IPAD|PIXEL|XPERIA|ANDROID|TABLET|MOBILE", row)):
                raise ValueError("Invalid camera name")
        data = "\n".join(rows) + "\n"
        feed = json.dumps(dict(version=1, sha256=hashlib.sha256(data.encode()).hexdigest(),
                               names=data), ensure_ascii=False).encode()
        if not 1000 <= len(rows) <= 4096 or len(feed) > 120 * 1024:
            raise ValueError("Invalid camera table size")
        Path(sys.argv[2]).write_bytes(feed)
    print(f"{len(rows)} distinct display names from {len(entries)} upstream rows and local aliases")
