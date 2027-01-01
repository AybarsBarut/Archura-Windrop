# SPDX-License-Identifier: GPL-2.0-only
"""Offline unit tests for sdk/plugin-python/windrop_sdk.py."""

from __future__ import annotations

import io
import json
import threading
import unittest

from windrop_sdk import LaunchArgs, WindropPlugin, RpcError, ServiceState


class RecordingPlugin(WindropPlugin):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.events: list[tuple] = []

    def on_config(self, values):
        self.events.append(("config", values))

    def on_look(self, on):
        self.events.append(("look", on))

    def on_send(self, send_id, peer, files):
        self.events.append(("send", send_id, peer, files))
        self.emit_send(send_id, "sent")

    def on_send_urls(self, send_id, peer, urls):
        self.events.append(("send_urls", send_id, peer, urls))
        self.emit_send(send_id, "sent")

    def on_answer(self, request_id, accept):
        self.events.append(("answer", request_id, accept))

    def on_cancel(self, transfer_id):
        self.events.append(("cancel", transfer_id))

    def on_network(self, address, prefix):
        self.events.append(("network", address, prefix))

    def on_radio_yield(self, on):
        self.events.append(("radio_yield", on))

    def on_service_state(self, state: ServiceState):
        self.events.append(("service_state", state.radio, state.mode, state.station_tap_id, state.channel))

    def on_quit(self):
        self.events.append(("quit",))


class TestWindropSdk(unittest.TestCase):
    def test_launch_args_parse(self):
        args = LaunchArgs.parse(
            ["--address", "192.168.1.5", "--prefix", "24", "--name", "Desk", "--folder", "C:\\DL", "--data", "C:\\Data", "--custom", "1"]
        )
        self.assertEqual(args.address, "192.168.1.5")
        self.assertEqual(args.prefix, 24)
        self.assertEqual(args.name, "Desk")
        self.assertEqual(args.folder, "C:\\DL")
        self.assertEqual(args.data, "C:\\Data")
        self.assertEqual(args.extra, ["--custom", "1"])

    def test_npp_user_v3_dispatch_and_emit(self):
        incoming = "\n".join([
            json.dumps({"do": "config", "values": {"port": 5000}}),
            json.dumps({"do": "look", "on": True}),
            json.dumps({"do": "network", "address": "10.0.0.7", "prefix": 16}),
            json.dumps({"do": "radio_yield", "on": True}),
            json.dumps({"do": "service_state", "radio": "on", "mode": "concurrent", "channel": 149, "stationTapId": "{GUID}"}),
            json.dumps({"do": "send", "id": "s1", "peer": "p1", "files": ["a.txt"]}),
            json.dumps({"do": "send_urls", "id": "u1", "peer": "p1", "urls": ["https://example.org"]}),
            json.dumps({"do": "answer", "id": "r1", "accept": True}),
            json.dumps({"do": "cancel", "id": "r1"}),
            json.dumps({"do": "quit"}),
        ]) + "\n"
        out = io.StringIO()
        err = io.StringIO()
        plugin = RecordingPlugin(LaunchArgs(address="192.168.1.5", prefix=24), stdin=io.StringIO(incoming), stdout=out, stderr=err)
        plugin.emit_peer("p1", "Phone")
        plugin.emit_asked("r1", "Phone", ["photo.jpg"], total_bytes=1234)
        plugin.emit_incoming("r1", 512, 1234)
        plugin.emit_stored("r1", ["photo.jpg"])
        plugin.emit_peer_gone("p1")
        plugin.log("hello stderr")
        plugin.run()

        self.assertEqual(plugin.address, "10.0.0.7")
        self.assertEqual(plugin.prefix, 16)
        self.assertTrue(plugin.looking)
        self.assertTrue(plugin.radio_yield)
        self.assertIsNotNone(plugin.service_state)
        self.assertEqual(plugin.service_state.station_tap_id, "{GUID}")
        self.assertEqual(
            plugin.events,
            [
                ("config", {"port": 5000}),
                ("look", True),
                ("network", "10.0.0.7", 16),
                ("radio_yield", True),
                ("service_state", "on", "concurrent", "{GUID}", 149),
                ("send", "s1", "p1", ["a.txt"]),
                ("send_urls", "u1", "p1", ["https://example.org"]),
                ("answer", "r1", True),
                ("cancel", "r1"),
                ("quit",),
            ],
        )
        emitted = [json.loads(line) for line in out.getvalue().splitlines() if line.strip()]
        self.assertEqual(emitted[0], {"event": "peer", "id": "p1", "name": "Phone"})
        self.assertEqual(emitted[1], {"event": "asked", "id": "r1", "sender": "Phone", "files": ["photo.jpg"], "bytes": 1234})
        self.assertEqual(emitted[5], {"event": "send", "id": "s1", "state": "sent"})
        self.assertEqual(emitted[6], {"event": "send", "id": "u1", "state": "sent"})
        self.assertEqual(err.getvalue().strip(), "hello stderr")

    def test_rpc_call_and_error(self):
        out = io.StringIO()
        plugin = RecordingPlugin(LaunchArgs(), stdin=io.StringIO(""), stdout=out, stderr=io.StringIO())

        def reply_worker():
            while not out.getvalue():
                pass
            req = json.loads(out.getvalue().splitlines()[0])
            plugin.dispatch({"do": "reply", "seq": req["seq"], "ok": True, "text": "clip"})

        t = threading.Thread(target=reply_worker)
        t.start()
        text = plugin.read_clipboard(timeout=2.0)
        t.join(timeout=2.0)
        self.assertEqual(text, "clip")

        out.seek(0)
        out.truncate(0)

        def fail_worker():
            while not out.getvalue():
                pass
            req = json.loads(out.getvalue().splitlines()[0])
            plugin.dispatch({"do": "reply", "seq": req["seq"], "ok": False, "error": "permission: notify"})

        t2 = threading.Thread(target=fail_worker)
        t2.start()
        with self.assertRaises(RpcError):
            plugin.notify("hi", timeout=2.0)
        t2.join(timeout=2.0)


if __name__ == "__main__":
    unittest.main()
