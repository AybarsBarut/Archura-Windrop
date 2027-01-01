# SPDX-License-Identifier: GPL-2.0-only
"""Offline adapter lab. No service, device binding or network access."""
import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INDEX = "sdk/radio/catalog.json"
PCI = "driver/regproxy/winawdl_regproxy.inf"
USB = "driver/winusb/windrop_winusb.inf"
SVC = "rust/crates/windrop-service/src/"
BUILDS = {"aicradio":"aic", "iwmradio":"iwm", "iwxradio":"intel", "mtkradio":"mtk", "mtradio":"mt",
          "qcaradio":"qca", "rtw89radio":"rtw89", "devourer":"rtl"}
COMMON = [SVC+"card_catalog.rs", SVC+"card.rs", SVC+"radio_backends.rs",
          "app/service/CardCatalog.cs", "rust/crates/windrop-core/src/firmware.rs",
          "installer/install.ps1", "installer/report.ps1", "installer/restore.ps1",
          "scripts/driver-settings.ps1"]


def read(name):
    return (ROOT / name).read_text(encoding="utf-8-sig")


def parse_id(raw):
    """Keep the board and revision, reject instance serials and partial IDs."""
    value = raw.strip().upper()
    if len(value) > 96:
        raise ValueError("Hardware ID too long")
    base, *tail = value.split("&")
    bus = base[:3]
    if bus not in ("PCI", "USB") or not tail:
        raise ValueError("Use a full PCI or USB hardware ID, not a device name")
    prefixes = ("PCI\\VEN_", "DEV_") if bus == "PCI" else ("USB\\VID_", "PID_")
    widths = {"SUBSYS":8, "REV":2} if bus == "PCI" else {"REV":4, "MI":2}
    vid, pid = base[len(prefixes[0]):], tail[0][4:]
    if not base.startswith(prefixes[0]) or not tail[0].startswith(prefixes[1]) or not all(
            re.fullmatch("[0-9A-F]{4}", n) for n in [vid, pid]):
        raise ValueError("Expected exactly four hex digits per vendor and device")
    fields = {}
    for token in tail[1:]:
        key, _, val = token.partition("_")
        if key not in widths or key in fields or not re.fullmatch("[0-9A-F]{%d}" % widths[key], val):
            raise ValueError("Use Hardware Ids, not the instance path; keep valid SUBSYS/REV/MI")
        fields[key] = val
    return bus+":"+vid+":"+pid, fields.get("SUBSYS", fields.get("MI", "")), fields.get("REV", "")


def table():
    """Only index declared bindings. This index never grants driver support."""
    rows = {}
    for directory in BUILDS:
        if directory == "devourer":
            continue
        adapters = json.loads(read(directory+"/radio.json"))["adapters"]
        for item in adapters:
            bus = "USB:" if item.get("bus", "").lower() == "usb" else "PCI:"
            key = bus+item["vendorId"]+":"+item["deviceId"]
            if "subsystemPattern" not in item:
                rows[key] = {"backend":directory, "family":item["familyName"]}
        for item in adapters:
            bus = "USB:" if item.get("bus", "").lower() == "usb" else "PCI:"
            key = bus+item["vendorId"]+":"+item["deviceId"]
            if "subsystemPattern" in item and (key not in rows or "verifiedBoards" in rows[key]):
                match = re.search(r"SUBSYS_([0-9A-F]{8})", item["subsystemPattern"], re.IGNORECASE)
                if not match:
                    raise ValueError("Missing SUBSYS_XXXXXXXX in subsystemPattern for "+key)
                row = rows.setdefault(key, {"backend":directory, "family":item["familyName"], "verifiedBoards":{}})
                row["verifiedBoards"][match[1].upper()] = item["familyName"]
    install = read("installer/install.ps1")
    pci_ids = set()
    pci_boards = {}
    for source in [PCI, USB]:
        for hw in re.findall(r"(?im)^[^;\r\n]+=\s*(?:RegProxy|WinUSB_Install),\s*((?:PCI|USB)\\[^\s;]+)",read(source)):
            key, suffix, _ = parse_id(hw)
            if source == PCI:
                pci_ids.add(key)
                # Keep the empty suffix: a board-only manifest must reject a
                # chip-wide INF entry even when all exact board IDs are present.
                pci_boards.setdefault(key, set()).add(suffix)
            if key in rows:
                continue
            match = re.search(r"'"+key[4:]+r"' = @\('supported-rtl(?:-usb)?', '([^']+)'",install)
            if not match:
                raise ValueError("Missing radio manifest or external RTL declaration for "+key)
            rows[key] = {"backend":"devourer","family":match[1]}
            if suffix:
                rows[key]["mi"] = suffix
    if {k for k in rows if k.startswith("PCI:")} != pci_ids:
        raise ValueError("PCI manifest and regproxy INF disagree")
    for key, row in rows.items():
        if key.startswith("PCI:") and row.get("verifiedBoards"):
            if pci_boards.get(key, set()) != set(row["verifiedBoards"]):
                raise ValueError("PCI manifest verifiedBoards and regproxy INF SUBSYS disagree for "+key)
    # The service owns Intel board-level exceptions. Do not infer RF from DEV alone.
    service = read(SVC+"card_catalog.rs")
    families = {"A840":"AX211 (Bz/GF)", "7740":"BE201 (FM)", "E440":"AX211 (Sc/GF)",
                "7AF0":"AX201 (SoF/HR2)", "7A70":"AX201 (SoF/HR2)"}
    for dev, sub in re.findall(r'PCI\\VEN_8086&DEV_(\w{4})&SUBSYS_(\w{8})"',service.split("pub enum ChipKind")[0]):
        rows["PCI:8086:"+dev].setdefault("boards",{})[sub] = families[dev]
    if any(not rows["PCI:8086:"+d].get("boards") for d in families):
        raise ValueError("Review board rules against card_catalog.rs")
    return {"bindings":rows, "routes":json.loads(read("sdk/radio/routes.json")),
            "files":{"common":COMMON, "PCI":PCI, "USB":USB},"builds":BUILDS}


def assess(raw, data):
    key, suffix, rev = parse_id(raw)
    row = data["bindings"].get(key)
    route = data["routes"].get(key+":"+suffix, data["routes"].get(key, {}))
    result = {"key":key, "board_or_mi":suffix, "revision":rev}
    if row:
        if row.get("mi") and suffix != row["mi"]:
            result.update(level="interface-mismatch",next="Select Wi-Fi MI_"+row["mi"]+" only. Do not bind this interface.")
        elif row.get("verifiedBoards") and not suffix:
            result.update(level="need-board",next="Provide the full PCI SUBSYS. Automatic takeover is restricted to verified board(s): "+", ".join(sorted(row["verifiedBoards"]))+".")
        elif row.get("verifiedBoards") and suffix not in row["verifiedBoards"]:
            result.update(level="unsupported-board",next="Unverified OEM board ("+suffix+"). Keep the native driver in place; only verified board(s) "+", ".join(sorted(row["verifiedBoards"]))+" are enabled.")
        elif row.get("boards") and not suffix:
            result.update(level="need-board",next="Provide the full PCI SUBSYS for this shared device ID.")
        else:
            family = row.get("verifiedBoards", row.get("boards", {})).get(suffix, row["family"])
            result.update(level="listed",backend=row["backend"],
                          family=family,
                          next="Check actual service profile and firmware. A listed ID is not a hardware test.")
    else:
        result.update(route or {"level":"research","next":"Collect upstream chip, bus, RF and firmware evidence. No confirmed backend."})
    if "backend" in result:
        backend = result["backend"]
        result["build"] = ".\\dev.ps1 build "+data["builds"][backend]
        result["inspect"] = data["files"]["common"]+[data["files"][key[:3]],
            "scripts/build-radio-rtl.ps1" if backend == "devourer" else backend+"/radio.json"]
    return result


def sync(write=False):
    data = table()
    targets = {INDEX:json.dumps(data,indent=2,sort_keys=True)+"\n"}
    installer = read("installer/install.ps1")
    report = read("installer/report.ps1")
    restore = read("installer/restore.ps1")
    # Copy the static lookup block, never an executable function from another file.
    block = r"(?ms)^\$SupportedIntelIds = .*?^\$WifiKinds = @\{.*?^\}"
    src = re.search(block,installer)[0]
    if not src.isascii():
        raise ValueError("Keep installer tables ASCII for Windows PowerShell 5.1")
    targets["installer/report.ps1"], n = re.subn(block,lambda _:src,report)
    if n != 1:
        raise ValueError("Missing report tables")
    restore, n = re.subn(r"(?m)^\$SupportedIntelIds = .*",lambda _:src.splitlines()[0],restore)
    if n != 1:
        raise ValueError("Missing restore Intel IDs")
    usb = [k[4:] for k in data["bindings"] if k.startswith("USB:")]
    targets["installer/restore.ps1"], n = re.subn(r"(?m)^\$KnownUsbCatalogIds = .*",
        lambda _: "$KnownUsbCatalogIds = @("+", ".join(map(repr,usb))+")",restore)
    if n != 1:
        raise ValueError("Missing restore USB IDs")
    drift = []
    for name, expected in targets.items():
        path = ROOT/name
        if path.exists() and read(name) == expected:
            continue
        if not write:
            drift.append(name)
            continue
        previous = path.read_bytes() if path.exists() else b""
        if b"\r\n" in previous:
            expected = expected.replace("\n","\r\n")
        path.write_bytes((b"\xef\xbb\xbf" if previous.startswith(b"\xef\xbb\xbf") else b"")+expected.encode())
        print("generated",name)
    if drift:
        raise ValueError("Run dev.ps1 sync and review: "+", ".join(drift))
    print(len(data["bindings"]),"binding IDs; manifest/INF and generated tables agree")


def handoff(r):
    print("# Windrop · "+r["key"]+" / board or MI: "+(r["board_or_mi"] or "—")+" / REV: "+(r["revision"] or "—"))
    print("Assessment:",r["level"],r.get("family",""),r.get("backend",""))
    if "issue" in r:
        print("Related: #"+str(r["issue"]))
    print("Next:",r["next"])
    print("\nBuild commit / hash: ___  Windows build / driver: ___  Peer / OS: ___")
    print("Evidence or first failing stage: ___  Next owner / next experiment: ___")
    for step in ["offline checks","restore plan ready","radio ready + channel","AWDL RX",
                 "peer observes TX","send + peer opens file","receive + open file",
                 "Wi-Fi returned","sleep / resume","reviewed redacted report"]:
        print("- [ ]",step)


def progress(path):
    # Never echo raw log lines, credentials, network names or local paths.
    state = {"firmware_alive":False, "channel":None, "awdl_rx":False}
    with path.open(encoding="utf-8-sig", errors="replace") as lines:
        for line in lines:
            if "radio: firmware alive" in line:
                state.update(firmware_alive=True, channel=None, awdl_rx=False)
            ready = re.search(r"radio: ready on channel (\d+)\b", line)
            if ready:
                state.update(channel=int(ready[1]), awdl_rx=False)
            if state["channel"] and re.search(r"discovery: first AWDL action frame|rx: \d+ frames, [1-9]\d* (?:AWDL action frames|awdl\b)", line):
                state["awdl_rx"] = True
    state["next"] = ("confirm_tx_on_peer" if state["awdl_rx"] else
                     "awdl_rx" if state["channel"] else "check_radio_start")
    state["scope"] = "Log markers only. False means not observed. Verify both transfers and Windows Wi-Fi separately."
    return state


def scaffold(path):
    if not re.fullmatch("[a-z][a-z0-9-]{2,38}",path.name):
        raise ValueError("Use a lowercase backend name, e.g. demo-radio")
    path.mkdir(exist_ok=False)
    sample = {"api":1, "name":path.name, "id":"lab."+path.name, "version":"0.1.0",
              "entry":{"exe":path.name+".exe"}, "hardware":[]}
    (path/"radio.json").write_text(json.dumps(sample,indent=2)+"\n")
    (path/"README.md").write_text(
        "# "+path.name+"\n\nOffline draft, not installable: hardware intentionally empty.\n"
        "Read sdk/radio/README.md. Supply an evidenced bus/ID, pin firmware, implement the "
        "radio contract, test a near miss and attach a dev.ps1 handoff report.\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command",choices=("check","sync","card","handoff","status","new"))
    parser.add_argument("value",nargs="?")
    args = parser.parse_args()
    if args.command in ("check","sync"):
        sync(args.command=="sync")
        return
    if not args.value:
        parser.error("Supply a full hardware ID or a single-run log for status")
    if args.command == "new":
        if not re.fullmatch("[a-z][a-z0-9-]{2,38}",args.value):
            raise ValueError("Expected a backend name, not a path")
        scaffold(Path.cwd()/args.value)
        return
    if args.command == "status":
        print(json.dumps(progress(Path(args.value)),indent=2))
        return
    result = assess(args.value,table())
    if args.command == "handoff":
        handoff(result)
    else:
        print(json.dumps(result,indent=2))


if __name__ == "__main__":
    try:
        main()
    except (ValueError,OSError,KeyError) as error:
        sys.exit(str(error))
