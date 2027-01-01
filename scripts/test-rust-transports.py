# SPDX-License-Identifier: GPL-2.0-only
"""Windows smoke test after building the debug CLI and Windrop.PluginHost."""
import concurrent.futures
import http.client
import socket
import ssl
import sys
import time
import urllib.parse
import ctypes
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import tempfile
import threading
import uuid

ROOT = Path(__file__).resolve().parents[1]
DEBUG = ROOT / "rust/target/debug"
HOST = DEBUG / "windrop-plugin-host.exe"
FIXTURE = r"""
use std::io::{self,BufRead};
fn main() {
    let mta = std::env::current_exe().unwrap().ends_with("windrop-mta.exe");
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        let event = if line.contains("\"quit\"") {break}
        else if line.contains("\"crash\"") {std::process::exit(1)}
        else if line.contains("\"config\"") {r#"{"call":"notify","seq":7,"text":"fixture"}"#}
        else if mta && line.contains("\"look\"") {r#"{"event":"peer","id":"mta:test"}"#}
        else if mta && line.contains("\"send\"") && !line.contains("\"mta:test\"") {break}
        else if line.contains("\"look\"") {r#"{"event":"peer","id":"test","address":"private"}"#}
        else if line.contains("\"send_urls\"") {r#"{"event":"send","state":"sent","id":"tx"}"#}
        else if line.contains("\"send\"") {r#"{"event":"send","state":"sending","id":"tx"}"#}
        else if line.contains("\"answer\"") {r#"{"event":"incoming","id":"rx"}"#}
        else if line.contains("\"cancel\"") {r#"{"event":"send","state":"cancelled","id":"tx"}"#}
        else {continue};
        println!("{}",event);
    }
}
"""


def resolve_plugin_host():
    for i, arg in enumerate(sys.argv[1:], start=1):
        if arg == "--plugin-host-dir" and i + 1 < len(sys.argv):
            return Path(sys.argv[i + 1]) / "windrop-plugin-host.exe"
        if arg.startswith("--plugin-host-dir="):
            return Path(arg.split("=", 1)[1]) / "windrop-plugin-host.exe"
    if env_dir := os.environ.get("WINDROP_PLUGIN_HOST_DIR"):
        return Path(env_dir) / "windrop-plugin-host.exe"
    return HOST


def run(app, module):
    cli = app / "windrop-cli.exe"
    shutil.copy2(DEBUG / cli.name, cli)
    host_exe = resolve_plugin_host()
    shutil.copy2(host_exe, app / "windrop-plugin-host.exe")
    folder = app / "plugins" / module
    folder.mkdir(parents=True)
    (app / "fixture.rs").write_text(FIXTURE)
    exe = folder / "fixture.exe"
    subprocess.run(["rustc", "fixture.rs", "-o", exe], cwd=app, check=True)
    shutil.copy2(exe, app / "windrop-airdrop.exe")
    info = json.loads(subprocess.check_output([cli, "sandbox-info", module]))
    subprocess.run(["icacls", folder, "/grant", "*" + info["containerSid"] + ":(OI)(CI)RX"],
                   stdout=subprocess.DEVNULL, check=True)
    manifest = dict(api=3, id=module, name="Fixture", version="1.0.0",
                    kind="integration", category="integration",
                    entry=dict(type="exe", program=exe.name),
                    permissions=["send-urls", "notify"], capabilities=["send-urls"])
    (folder / "plugin.json").write_text(json.dumps(manifest))
    with socket.socket() as probe:
        probe.bind(("127.0.0.1", 0))
        local_port = probe.getsockname()[1]
    proc = subprocess.Popen([cli, "daemon", "--events"], cwd=app, text=True,
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8",
                            env={**os.environ, "WINDROP_TEST_LOOPBACK_PORT": str(local_port), "LOCALAPPDATA": str(app), "USERPROFILE": str(app)})
    frames = queue.Queue()
    def read():
        for line in proc.stdout:
            frames.put(json.loads(line))
    threading.Thread(target=read, daemon=True).start()
    inbox = []
    def wait(match):
        for frame in list(inbox):
            if match(frame):
                inbox.remove(frame)
                return frame
        while True:
            try:
                frame = frames.get(timeout=10)
            except queue.Empty as exc:
                raise RuntimeError([f.get("event") for f in inbox]) from exc
            if frame.get("event") == "protocol.failed":
                raise RuntimeError(frame)
            if match(frame):
                return frame
            inbox.append(frame)

    seq = 0
    def rpc(method, expected=True, **params):
        nonlocal seq
        seq += 1
        proc.stdin.write(json.dumps(dict(method=method, id=seq, params=params)) + "\n")
        proc.stdin.flush()
        frame = wait(lambda v: v.get("id") == seq)
        assert frame["ok"] == expected, frame
        return frame.get("result")

    def event(name):
        return wait(lambda f: f.get("event") == name and f.get("protocol") == protocol)["data"]

    try:
        rpc("protocol.start", False, protocol="localsend")
        rpc("protocol.start", False, protocol="../fixture")
        protocol = "airdrop"
        rpc("protocol.start", protocol=protocol)
        event("protocol.started")
        rpc("protocol.look", protocol=protocol, on=True)
        assert event("protocol.event")["id"] == "test"
        rpc("transfer.send", protocol=protocol, id="tx", peer="test", files=[str(exe)])
        assert event("protocol.event")["state"] == "sending"
        rpc("transfer.answer", protocol=protocol, id="rx", accept=True)
        assert event("protocol.event")["event"] == "incoming"
        rpc("transfer.cancel", protocol=protocol, id="tx")
        assert event("protocol.event")["state"] == "cancelled"
        rpc("transfer.send", protocol=protocol, id="crash", peer="test", files=[str(exe)])
        assert event("protocol.event")["state"] == "failed"
        event("protocol.stopped")
        event("protocol.started")
        assert event("protocol.event")["id"] == "test"
        rpc("protocol.stop", protocol=protocol)
        event("protocol.stopped")
        print("AirDrop command fixture, restart and discovery recovery passed")
        if "--localsend" in sys.argv:
            protocol = "localsend"
            shutil.copy2(DEBUG / "windrop-localsend.exe", app)
            rpc("settings.set", LocalSendOn=True, DeviceName="Loopback test", SaveFolder=str(app / "drop"))
            rpc("protocol.start", protocol=protocol)
            event("protocol.started")

            def post(endpoint, body):
                # Fresh LocalSend identity, loopback only, no external peers.
                conn = http.client.HTTPSConnection("127.0.0.1", local_port, timeout=8,
                                                   context=ssl._create_unverified_context())
                for _ in range(10):
                    try:
                        conn.connect()
                        break
                    except ConnectionRefusedError:
                        time.sleep(0.15)
                try:
                    conn.request("POST", "/api/localsend/v2/" + endpoint, body)
                    response = conn.getresponse()
                    assert response.status == 200, response.status
                    return json.loads(response.read() or b"{}")
                finally:
                    conn.close()

            content = b"Windrop local runtime test"
            request = json.dumps({"files": {"x": {"fileName": "test.bin", "size": len(content)}}})
            with concurrent.futures.ThreadPoolExecutor() as pool:
                prepare = pool.submit(post, "prepare-upload", request)
                asked = wait(lambda f: f.get("protocol") == protocol and f.get("data", {}).get("event") == "asked")
                rpc("transfer.answer", protocol=protocol, id=asked["data"]["id"], accept=True)
                reply = prepare.result()
                query = urllib.parse.urlencode(dict(sessionId=reply["sessionId"], fileId="x", token=reply["files"]["x"]))
                post("upload?" + query, content)
                wait(lambda f: f.get("protocol") == protocol and f.get("data", {}).get("event") == "stored")
                assert (app / "drop/test.bin").read_bytes() == content
            rpc("protocol.stop", protocol=protocol)
            event("protocol.stopped")
            print("LocalSend runtime TLS loopback passed")
        protocol = "plugin:" + module
        rpc("protocol.start", protocol=protocol)
        event("protocol.started")
        rpc("protocol.look", protocol=protocol, on=True)
        call = event("plugin.call")
        assert call["name"] == "notify"
        rpc("plugin.reply", protocol=protocol, id=call["id"], ok=True)
        rpc("plugin.reply", False, protocol=protocol, id=call["id"], ok=True)
        peer = event("protocol.event")
        assert peer["id"] == protocol + ":test" and "address" not in peer
        rpc("transfer.send", False, protocol=protocol, peer=peer["id"], id="tx", files=[str(exe)])
        rpc("transfer.send", False, protocol=protocol, peer="wrong", id="tx", urls=["https://example.org"])
        rpc("transfer.send", protocol=protocol, peer=peer["id"], id="tx", urls=["https://example.org"])
        assert event("protocol.event")["state"] == "sent"
        rpc("quit")
        assert proc.wait(timeout=6) == 0
        print("AppContainer plugin and shutdown passed")
        if "--desktop" in sys.argv:
            shutil.copy2(DEBUG / "windrop.exe", app / "windrop.exe")
            shutil.copy2(exe, app / "windrop-mta.exe")
            data = app / "windrop"
            settings = data / "settings.json"
            err = app / "smoke-error.txt"
            env = {**os.environ, "LOCALAPPDATA": str(app), "USERPROFILE": str(app)}

            def run_desktop(mode):
                if err.exists():
                    err.unlink()
                res = subprocess.run([app / "windrop.exe", "--rust-desktop-smoke", mode],
                                     env=env, cwd=app, timeout=32)
                assert res.returncode == 0, err.read_text() if err.exists() else res.returncode

            # 1) Fresh install: empty LOCALAPPDATA.
            if data.exists():
                shutil.rmtree(data)
            run_desktop("fresh")
            assert json.loads(settings.read_bytes())["DeviceName"] == "全新安装PC"
            assert json.loads((data / "history.json").read_bytes())[0]["Name"] == "首次记录.txt"

            # 2) Legacy upgrade + reconnect + MTA routing + clean worker exit.
            if (data / "history.json").exists():
                (data / "history.json").unlink()
            settings.write_text(json.dumps({
                "Language": "fr", "Ask": False, "FutureField": "keep",
                "SaveFolder": str(app / "旧默认目录"),
                "CustomSaveFolder": str(app / "中文旧目录"),
            }), encoding="utf-8")
            run_desktop("upgrade")
            doc = json.loads(settings.read_bytes())
            assert doc["Accent"] == "smoke" and doc["Language"] == "zh" and doc["FutureField"] == "keep"
            assert doc["AutoAcceptMode"] == "everyone"
            assert "SaveFolder" not in doc and "CustomSaveFolder" not in doc
            history = json.loads((data / "history.json").read_bytes())
            assert history[0]["Name"] == "桌面测试.txt" and len(history) == 1

            # Verify no lingering worker processes hold locks on the binaries after exit.
            for name in ("windrop-cli.exe", "windrop-airdrop.exe", "windrop-mta.exe"):
                target = app / name
                if target.exists():
                    target.unlink()

            # 3) Missing CLI component: desktop settings are independent of the CLI.
            settings.write_text(json.dumps({"Language": "fr"}), encoding="utf-8")
            run_desktop("missing-cli")
            assert json.loads(settings.read_bytes())["Language"] == "fr"
            print("Rust desktop fresh install, upgrade, reconnect, CLI independence and clean worker exit passed")
    finally:
        if proc.poll() is None:
            proc.stdin.close()
            proc.wait(timeout=10)


if __name__ == "__main__":
    module = "org.test." + uuid.uuid4().hex
    try:
        with tempfile.TemporaryDirectory() as tmp:
            run(Path(tmp), module)
    finally:
        ctypes.windll.userenv.DeleteAppContainerProfile("windrop.module." + module)
        data = Path(os.environ["LOCALAPPDATA"]) / "windrop/plugins" / module
        if data.is_dir():
            data.rmdir()
