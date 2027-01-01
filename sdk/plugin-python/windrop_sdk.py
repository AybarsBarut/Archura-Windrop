# SPDX-License-Identifier: GPL-2.0-only
"""Official zero-dependency Python SDK for Windrop NPP-User v3 plugins.

Handles the JSON-Lines stdin/stdout bridge protocol, CLI launch arguments
(--address, --prefix, --name, --folder, --data), host RPC call/reply
correlation, and NPP-User v3 commands (network, radio_yield, service_state,
send_urls).
"""

from __future__ import annotations

import argparse
import json
import sys
import threading
from dataclasses import dataclass, field
from typing import Any, Callable, Iterable, TextIO


@dataclass(frozen=True)
class LaunchArgs:
    address: str = ""
    prefix: int = 24
    name: str = ""
    folder: str = ""
    data: str = ""
    extra: list[str] = field(default_factory=list)

    @classmethod
    def parse(cls, argv: list[str] | None = None) -> "LaunchArgs":
        parser = argparse.ArgumentParser(add_help=False)
        parser.add_argument("--address", default="")
        parser.add_argument("--prefix", type=int, default=24)
        parser.add_argument("--name", default="")
        parser.add_argument("--folder", default="")
        parser.add_argument("--data", default="")
        ns, extra = parser.parse_known_args(argv)
        return cls(
            address=ns.address,
            prefix=ns.prefix,
            name=ns.name,
            folder=ns.folder,
            data=ns.data,
            extra=extra,
        )


@dataclass(frozen=True)
class ServiceState:
    radio: str = ""
    mode: str = ""
    effective_mode: str = ""
    mode_changing: bool = False
    channel: int = 0
    wifi: str = ""
    deaf: bool = False
    station_tap_id: str = ""
    card: str = ""
    raw: dict[str, Any] = field(default_factory=dict)

    @classmethod
    def from_message(cls, msg: dict[str, Any]) -> "ServiceState":
        return cls(
            radio=str(msg.get("radio", "")),
            mode=str(msg.get("mode", "")),
            effective_mode=str(msg.get("effectiveMode", "")),
            mode_changing=bool(msg.get("modeChanging", False)),
            channel=int(msg.get("channel", 0) or 0),
            wifi=str(msg.get("wifi", "")),
            deaf=bool(msg.get("deaf", False)),
            station_tap_id=str(msg.get("stationTapId", "")),
            card=str(msg.get("card", "")),
            raw=dict(msg),
        )


class RpcError(RuntimeError):
    """Raised when a host RPC call returns ok: false."""


class WindropPlugin:
    """Base class for NPP-User v3 Python plugins.

    Override the on_* hooks you need, then call ``run()`` (or pass custom
    ``stdin``/``stdout``/``stderr`` streams for unit testing).
    """

    def __init__(
        self,
        args: LaunchArgs | None = None,
        *,
        stdin: TextIO | None = None,
        stdout: TextIO | None = None,
        stderr: TextIO | None = None,
    ) -> None:
        self.args = args if args is not None else LaunchArgs.parse()
        self._stdin = stdin if stdin is not None else sys.stdin
        self._stdout = stdout if stdout is not None else sys.stdout
        self._stderr = stderr if stderr is not None else sys.stderr
        self._write_lock = threading.Lock()
        self._rpc_lock = threading.Lock()
        self._next_seq = 1
        self._pending: dict[int, tuple[threading.Event, list[dict[str, Any]]]] = {}
        self.config: dict[str, Any] = {}
        self.address: str = self.args.address
        self.prefix: int = self.args.prefix
        self.looking: bool = False
        self.radio_yield: bool = False
        self.service_state: ServiceState | None = None
        self._stopped = threading.Event()

    # ------------------------------------------------------------ Low-level IO

    def send_json(self, payload: dict[str, Any]) -> None:
        line = json.dumps(payload, ensure_ascii=False, separators=(",", ":"))
        with self._write_lock:
            self._stdout.write(line + "\n")
            self._stdout.flush()

    def log(self, message: str) -> None:
        with self._write_lock:
            self._stderr.write(f"{message}\n")
            self._stderr.flush()

    # ------------------------------------------------------- Protocol emitters

    def emit_peer(self, peer_id: str, name: str, **extra: Any) -> None:
        msg: dict[str, Any] = {"event": "peer", "id": peer_id, "name": name}
        msg.update(extra)
        self.send_json(msg)

    def emit_peer_gone(self, peer_id: str) -> None:
        self.send_json({"event": "peer_gone", "id": peer_id})

    def emit_asked(
        self,
        request_id: str,
        sender: str,
        files: Iterable[str] | None = None,
        *,
        total_bytes: int | None = None,
        **extra: Any,
    ) -> None:
        msg: dict[str, Any] = {"event": "asked", "id": request_id, "sender": sender}
        if files is not None:
            msg["files"] = list(files)
        if total_bytes is not None:
            msg["bytes"] = total_bytes
        msg.update(extra)
        self.send_json(msg)

    def emit_incoming(self, request_id: str, received: int, total: int) -> None:
        self.send_json({"event": "incoming", "id": request_id, "received": received, "total": total})

    def emit_stored(self, request_id: str, files: Iterable[str], **extra: Any) -> None:
        msg: dict[str, Any] = {"event": "stored", "id": request_id, "files": list(files)}
        msg.update(extra)
        self.send_json(msg)

    def emit_lost(self, request_id: str, reason: str = "cancelled") -> None:
        self.send_json({"event": "lost", "id": request_id, "reason": reason})

    def emit_send(
        self,
        send_id: str,
        state: str,
        *,
        sent: int | None = None,
        total: int | None = None,
        reason: str | None = None,
    ) -> None:
        msg: dict[str, Any] = {"event": "send", "id": send_id, "state": state}
        if sent is not None:
            msg["sent"] = sent
        if total is not None:
            msg["total"] = total
        if reason is not None:
            msg["reason"] = reason
        self.send_json(msg)

    # --------------------------------------------------------------- Host RPCs

    def call_async(
        self,
        name: str,
        callback: Callable[[dict[str, Any]], None] | None = None,
        **args: Any,
    ) -> int:
        """Sends an RPC call without blocking the stdin reader thread."""
        with self._rpc_lock:
            seq = self._next_seq
            self._next_seq += 1
            ev = threading.Event()
            box: list[dict[str, Any]] = []
            self._pending[seq] = (ev, box)
        payload = {"call": name, "seq": seq, **args}
        self.send_json(payload)
        if callback is not None:
            def _wait() -> None:
                ev.wait()
                if box:
                    callback(box[0])
            threading.Thread(target=_wait, daemon=True).start()
        return seq

    def call(self, name: str, timeout: float = 10.0, **args: Any) -> dict[str, Any]:
        """Sends a host RPC call and waits for its reply (call from a worker thread)."""
        with self._rpc_lock:
            seq = self._next_seq
            self._next_seq += 1
            ev = threading.Event()
            box: list[dict[str, Any]] = []
            self._pending[seq] = (ev, box)
        self.send_json({"call": name, "seq": seq, **args})
        if not ev.wait(timeout):
            with self._rpc_lock:
                self._pending.pop(seq, None)
            raise TimeoutError(f"host RPC '{name}' (seq={seq}) timed out")
        reply = box[0]
        if not reply.get("ok", False):
            raise RpcError(str(reply.get("error", "rpc failed")))
        return reply

    def notify(self, title: str, text: str = "", *, timeout: float = 10.0) -> dict[str, Any]:
        return self.call("notify", timeout=timeout, title=title, text=text)

    def open_url(self, url: str, *, timeout: float = 30.0) -> dict[str, Any]:
        return self.call("open_url", timeout=timeout, url=url)

    def set_clipboard(self, text: str, *, timeout: float = 10.0) -> dict[str, Any]:
        return self.call("clipboard", timeout=timeout, text=text)

    def read_clipboard(self, *, timeout: float = 10.0) -> str:
        reply = self.call("read_clipboard", timeout=timeout)
        return str(reply.get("text", ""))

    # ------------------------------------------------------- Overridable hooks

    def on_config(self, values: dict[str, Any]) -> None:
        pass

    def on_look(self, on: bool) -> None:
        pass

    def on_send(self, send_id: str, peer: str, files: list[str]) -> None:
        self.emit_send(send_id, "failed", reason="send not implemented")

    def on_send_urls(self, send_id: str, peer: str, urls: list[str]) -> None:
        self.emit_send(send_id, "failed", reason="send_urls not implemented")

    def on_answer(self, request_id: str, accept: bool) -> None:
        pass

    def on_cancel(self, transfer_id: str) -> None:
        pass

    def on_network(self, address: str, prefix: int) -> None:
        pass

    def on_radio_yield(self, on: bool) -> None:
        pass

    def on_service_state(self, state: ServiceState) -> None:
        pass

    def on_event(self, message: dict[str, Any]) -> None:
        """Called for host push messages not matched by a built-in command (e.g. BLE/GATT/RFCOMM)."""

    def on_quit(self) -> None:
        pass

    # --------------------------------------------------------------- Main loop

    def dispatch(self, message: dict[str, Any]) -> bool:
        """Dispatches one parsed JSON message. Returns False when the loop should exit."""
        cmd = message.get("do")
        if cmd == "reply":
            seq = message.get("seq")
            if isinstance(seq, int):
                with self._rpc_lock:
                    waiter = self._pending.pop(seq, None)
                if waiter is not None:
                    ev, box = waiter
                    box.append(message)
                    ev.set()
            return True
        if cmd == "config":
            values = message.get("values")
            self.config = dict(values) if isinstance(values, dict) else {}
            self.on_config(self.config)
            return True
        if cmd == "look":
            self.looking = bool(message.get("on", False))
            self.on_look(self.looking)
            return True
        if cmd == "send":
            self.on_send(
                str(message.get("id", "")),
                str(message.get("peer", "")),
                [str(x) for x in (message.get("files") or [])],
            )
            return True
        if cmd == "send_urls":
            self.on_send_urls(
                str(message.get("id", "")),
                str(message.get("peer", "")),
                [str(x) for x in (message.get("urls") or [])],
            )
            return True
        if cmd == "answer":
            self.on_answer(str(message.get("id", "")), bool(message.get("accept", False)))
            return True
        if cmd == "cancel":
            self.on_cancel(str(message.get("id", "")))
            return True
        if cmd == "network":
            self.address = str(message.get("address", ""))
            self.prefix = int(message.get("prefix", 0) or 0)
            self.on_network(self.address, self.prefix)
            return True
        if cmd == "radio_yield":
            self.radio_yield = bool(message.get("on", False))
            self.on_radio_yield(self.radio_yield)
            return True
        if cmd == "service_state":
            self.service_state = ServiceState.from_message(message)
            self.on_service_state(self.service_state)
            return True
        if cmd == "quit":
            self._stopped.set()
            self.on_quit()
            return False
        self.on_event(message)
        return True

    def run(self) -> None:
        """Reads JSON-Lines from stdin until 'quit' or EOF."""
        for raw in self._stdin:
            line = raw.strip()
            if not line:
                continue
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if not isinstance(msg, dict):
                continue
            if not self.dispatch(msg):
                break
        self._stopped.set()
