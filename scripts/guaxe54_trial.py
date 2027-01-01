# SPDX-License-Identifier: GPL-2.0-only
"""Opt-in Windows GUAXE54 channel experiment. See docs/GUAXE54.md."""
import argparse
import ctypes
from ctypes import wintypes
import json
import os
from pathlib import Path
import re
import subprocess
import time

CARD = r"USB\VID_0DB0&PID_991D"
BASE, FAST = (6, False), (149, True)
WAIT = 22
UNICAST = re.compile(r"\| unicast rx (\d+)\b")


def profile(s):
    return s.get("pinChannel"), s.get("highThroughput")


def eligible(s):
    return (s.get("hardwareId") == CARD and s.get("effectiveMode") == "ondemand"
            and s.get("idleSeconds") == 180 and s.get("quickReleaseOnDemand") is False
            and s.get("channelWidth") == 0 and "highThroughput" in s.get("supportedOptions", [])
            and "radioTrial" in s and s["radioTrial"] is None
            and s.get("modeChanging") is False and s.get("scanning") is False
            and s.get("stationRetained") is False)


def released(s):
    return eligible(s) and s.get("radio") == "off" and s.get("channel") == 0


def ready(s):
    return (eligible(s) and profile(s) == FAST and s.get("radio") == "on"
            and s.get("channel") == 149 and s.get("deaf") is False)


def client_idle(mcp):
    calls = [
        ("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                        "clientInfo": {"name": "guaxe54-trial", "version": "1"}}),
        ("notifications/initialized", {}),
        ("tools/call", {"name": "overview", "arguments": {}}),
    ]
    lines = []
    for i, (method, params) in enumerate(calls, 1):
        msg = {"jsonrpc": "2.0", "method": method, "params": params}
        if i != 2:
            msg["id"] = i
        lines.append(json.dumps(msg))
    out = subprocess.run([str(mcp), "--stdio"], input="\n".join(lines) + "\n",
                         encoding="utf8", capture_output=True, timeout=5, check=True)
    for line in out.stdout.splitlines():
        reply = json.loads(line)
        if reply.get("id") == 3:
            d = json.loads(reply["result"]["content"][0]["text"])
            return (d.get("online") is True and d.get("service_connected") is True
                    and d.get("busy") is False and d.get("error_present") is False
                    and "airdrop" in d.get("active_protocols", []))
    return False


def link_pending(table):
    # The client may still report idle during TLS negotiation. Protect any
    # link-local TCP session, including non-default AirDrop listener ports.
    rows = [line.lower().split() for line in table.splitlines()
            if line.strip().lower().startswith("tcp ")]
    return not rows or any(len(row) < 5 or (
        row[3] not in ("time_wait", "closed", "listening")
        and any(host.startswith("[fe80:") for host in row[1:3])) for row in rows)


def connected():
    exe = Path(os.environ["SystemRoot"]) / "System32" / "netstat.exe"
    out = subprocess.run([str(exe), "-ano", "-p", "TCPv6"], capture_output=True,
                         check=True, timeout=3)
    return link_pending(out.stdout.decode("ascii", "ignore"))


class Trial:
    """A confirmed hand-back is the only way to clear a session lock."""
    def __init__(self):
        self.state = {}
        self.reset()

    def reset(self):
        self.locked = False
        self.start = self.last = None
        self.samples = 0

    def observe(self, msg, now):
        if msg.get("event") == "state":
            self.state = msg
            if released(msg):
                self.reset()
            elif ready(msg) and self.start is None:
                self.start = now
                print("149 ready")
            elif self.start is not None and not ready(msg):
                self.locked = True
        elif msg.get("event") == "log" and ready(self.state) and not self.locked:
            match = UNICAST.search(msg.get("line", ""))
            if match:
                if int(match[1]) > 0:
                    self.locked = True
                    print("Direct traffic. Keeping 149.")
                if self.last is None or now - self.last > 6:
                    self.samples = 0
                self.last = now
                self.samples += 1

    def target(self, now):
        if released(self.state) and profile(self.state) == BASE:
            return FAST
        if (not self.locked and ready(self.state) and self.start is not None
                and now - self.start >= WAIT and self.samples >= 4 and now - self.last < 4):
            return BASE
        return None

    def step(self, pipe, mcp):
        dest = self.target(time.monotonic())
        if dest is None:
            return
        if not client_idle(mcp) or (dest == BASE and connected()):
            if dest == FAST:
                raise RuntimeError("Client not idle. Stopping.")
            self.locked = True
            print("Client or link busy. Skipping fallback.")
            return
        # Drain any traffic received during the external checks before acting.
        pipe.refresh(self)
        if self.target(time.monotonic()) != dest:
            return
        if dest == BASE:
            self.locked = True
        pipe.set_profile(self, dest)


class Pipe:
    def __init__(self, stream):
        import msvcrt
        self.stream = stream
        self.handle = wintypes.HANDLE(msvcrt.get_osfhandle(stream.fileno()))
        self.pending = b""
        self.states = 0

    def send(self, **command):
        data = (json.dumps(command) + "\n").encode()
        if self.stream.write(data) != len(data):
            raise OSError()

    def drain(self, trial):
        size = wintypes.DWORD()
        for _ in range(1024):
            if not ctypes.windll.kernel32.PeekNamedPipe(
                    self.handle, None, 0, None, ctypes.byref(size), None):
                raise OSError()
            if not size.value:
                return
            data = self.stream.read(min(65536, size.value))
            if not data or len(self.pending) > 1024 * 1024:
                raise OSError()
            *lines, self.pending = (self.pending + data).split(b"\n")
            for line in lines:
                if line.strip():
                    msg = json.loads(line)
                    trial.observe(msg, time.monotonic())
                    if msg.get("event") == "state":
                        self.states += 1
        raise OSError()

    def refresh(self, trial):
        self.drain(trial)
        seq = self.states
        self.send(do="status")
        deadline = time.monotonic() + 3
        while self.states == seq:
            if time.monotonic() > deadline:
                raise TimeoutError()
            time.sleep(.04)
            self.drain(trial)

    def set_profile(self, trial, dest):
        self.send(do="radio-profile", card=CARD,
                  options={"pinChannel": dest[0], "highThroughput": dest[1]})
        self.refresh(trial)
        if profile(trial.state) != dest:
            raise RuntimeError("Service did not confirm the requested profile.")
        print("Profile confirmed:", dest[0])


def run(pipe, args):
    trial = Trial()
    pipe.refresh(trial)
    s = trial.state
    if not released(s) or profile(s) not in (BASE, FAST):
        raise RuntimeError("Expected an idle GUAXE54 with a supported profile.")
    if not args.apply and not args.restore:
        print("Idle GUAXE54. Current pin:", profile(s)[0])
        if args.mcp:
            print("Client idle:", client_idle(args.mcp))
        return
    if args.restore:
        if profile(s) == FAST:
            if not client_idle(args.mcp):
                raise RuntimeError("Client not idle.")
            pipe.refresh(trial)
            if not released(trial.state) or profile(trial.state) != FAST:
                raise RuntimeError("State changed. Restore skipped.")
            pipe.set_profile(trial, BASE)
        return
    if profile(s) != BASE:
        raise RuntimeError("Start from pin 6 with high throughput off.")
    pipe.send(do="logs", on=True)
    expected = BASE
    try:
        while True:
            pipe.refresh(trial)
            if profile(trial.state) != expected or trial.state.get("hardwareId") != CARD:
                raise RuntimeError("Profile or adapter changed outside this trial.")
            trial.step(pipe, args.mcp)
            expected = profile(trial.state)
            time.sleep(1)
    finally:
        print("After hand-back, run --restore with the same --mcp path.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--apply", action="store_true", help="run until Ctrl+C, changes saved profiles")
    modes.add_argument("--restore", action="store_true", help="restore pin 6 and high throughput off")
    parser.add_argument("--mcp", type=Path, help="absolute path to your trusted windrop-mcp.exe")
    args = parser.parse_args()
    if os.name != "nt":
        parser.error("Requires Windows.")
    if args.apply or args.restore or args.mcp:
        if not (args.mcp and args.mcp.is_absolute() and args.mcp.is_file()
                and args.mcp.name.lower() == "windrop-mcp.exe"):
            parser.error("Supply --mcp with the installed executable's absolute path.")
    try:
        with open(r"\\.\pipe\windrop", "r+b", buffering=0) as stream:
            run(Pipe(stream), args)
    except KeyboardInterrupt:
        return
    except RuntimeError as exc:
        parser.exit(1, f"{exc}\n")
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, IndexError, TypeError, AttributeError):
        parser.exit(1, "Cannot verify client or radio state. Check the current profile.\n")


if __name__ == "__main__":
    main()
