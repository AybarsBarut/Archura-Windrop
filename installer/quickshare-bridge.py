# SPDX-License-Identifier: GPL-2.0-only
"""Windrop UI bridge for Quick Share (multi-NIC LAN + BLE v2 / Bluetooth RFCOMM)."""
from collections import deque
from dataclasses import dataclass
from contextlib import contextmanager, ExitStack
import argparse
import hmac
import ipaddress
import json
import os
import queue
import re
import select
import selectors
import shutil
import socket
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

_HERE = Path(__file__).resolve().parent
_PYDEPS = _HERE.parent / "pydeps"
# Own folder first, then shared crypto wheels; never expose sibling worker folders.
for _p in (str(_PYDEPS), str(_HERE)):
    if _p not in sys.path:
        sys.path.insert(0, _p)
import ifaddr
from google.protobuf.message import DecodeError
from quickshare import discover, framing, mdns, receive, send, server, ukey2
from quickshare.secure_frame import SecureChannel, SecureFrameError

PORT = 53318
BT_CHUNK_SIZE = 16 * 1024
BT_LOOPBACK_BUF = 16 * 1024
LAN_CHUNK_SIZE = 64 * 1024
MAX_FILES, MAX_TOTAL, MAX_CONTROL = 64, 128 << 30, 1 << 20
MAX_TEXT = 64 << 10
IDLE_REANNOUNCE_S = 30.0
LOOKING_REANNOUNCE_S = 3.0
BURST_DELAYS_S = (0.0, 1.5, 3.0)
LAN_TTL_S = 15.0
BLE_TTL_S = 20.0
WIRE = receive.off_pb2.PayloadTransferFrame
OFF = receive.off_pb2
V1 = OFF.V1Frame
BWU = OFF.BandwidthUpgradeNegotiationFrame
HOTSPOT = BWU.UpgradePathInfo.WIFI_HOTSPOT
WIFI_LAN = BWU.UpgradePathInfo.WIFI_LAN
PRINT_LOCK = threading.Lock()


def emit(event, **data):
    with PRINT_LOCK:
        print(json.dumps(dict(event=event, protocol="quickshare", **data)), flush=True)


def safe_name(name):
    name = receive.sanitize_offered_name(name)
    name = re.sub(r'[<>:"/\\|?*\x00-\x1f\x7f]', "_", name).strip(" .")
    name = name[:140].rstrip(" .") or "file"
    stem = name.split(".", 1)[0].rstrip(" ")
    if re.fullmatch(r"(CON|CONIN\$|CONOUT\$|PRN|AUX|NUL|COM[1-9¹²³]|LPT[1-9¹²³])", stem, re.IGNORECASE):
        name = "_" + name
    return name


def peer_name(raw):
    text = "".join(ch for ch in (raw or "")[:90] if ch.isprintable()).strip()
    return "" if text == "(unnamed device)" else text


def clean_device_name(raw):
    return peer_name(raw) or "Quick Share"


def model_label(device_type):
    if int(device_type) == int(mdns.ShareTargetType.TABLET):
        return "Quick Share Tablet"
    return "Quick Share"


@dataclass
class PeerEntry:
    endpoint_id: bytes
    device_name: str = "Quick Share"
    device_type: int = int(mdns.ShareTargetType.PHONE)
    lan_address: str = ""
    lan_port: int = 0
    lan_seen: float = float("-inf")
    bt_mac: str = ""
    bt_seen: float = float("-inf")

    def has_fresh_lan(self, now):
        return bool(self.lan_address and self.lan_port > 0 and (now - self.lan_seen) <= LAN_TTL_S)

    def has_fresh_bt(self, now):
        return bool(self.bt_mac and (now - self.bt_seen) <= BLE_TTL_S)

    def is_alive(self, now):
        return self.has_fresh_lan(now) or self.has_fresh_bt(now)

    def update_identity(self, name, device_type):
        if name := peer_name(name):
            self.device_name = name
            self.device_type = int(device_type)


def received_text_name(text):
    return "Quick Share link.txt" if text.type == receive.wf_pb2.TextMetadata.Type.URL else "Quick Share text.txt"


class BoundedReceive(receive.ReceiveSession):
    introduced = False
    rejected = False
    rx_chunks = 0
    rx_bytes = 0
    rx_started = 0.0

    def _handle_introduction(self, offer):
        if self.introduced:
            raise receive.ReceiveError("a second introduction is not allowed")
        self.introduced = True
        files = list(offer.file_metadata)
        texts = list(offer.text_metadata)
        attachments = files + texts
        text_types = receive.wf_pb2.TextMetadata.Type
        payload_ids = {item.payload_id for item in attachments}
        total = sum(item.size for item in attachments)
        if (not attachments or len(attachments) > MAX_FILES or
                any(not 0 <= t.size <= MAX_TEXT or t.type not in (text_types.TEXT, text_types.URL) for t in texts) or
                sum(t.size for t in texts) > MAX_CONTROL or any(f.size < 0 for f in files) or total > MAX_TOTAL or
                len(payload_ids) != len(attachments) or payload_ids.intersection(self._bytes_reassembly) or
                total > shutil.disk_usage(self.output_dir).free):
            self.rejected = True
            self._send_frames(receive.build_connection_response_frame(False))
            return
        used = set()
        for meta in files:
            base = name = safe_name(meta.name)
            n = 0
            while name.casefold() in used or (name + ".part").casefold() in used:
                n += 1
                name = f"{n}-{base}"
            used.update((name.casefold(), (name + ".part").casefold()))
            meta.name = name
        super()._handle_introduction(offer)
        self.rejected = not self._offer_accepted
        if self._offer_accepted:
            for inc in self.files_by_payload_id.values():
                if inc._fh is not None:
                    inc._fh.close()
                    inc._fh = open(inc.partial_path, "wb", buffering=1 << 20)
                    def _seq_write(offset, data, _inc=inc):
                        if offset != _inc.bytes_written:
                            _inc._fh.seek(offset)
                        _inc._fh.write(data)
                        _inc.bytes_written += len(data)
                    inc.write_chunk = _seq_write

    def _handle_sharing_frame(self, sharing_bytes):
        frame = receive.wf_pb2.Frame()
        frame.ParseFromString(sharing_bytes)
        if frame.v1.type == receive.wf_pb2.V1Frame.FrameType.CANCEL:
            print("Quick Share peer sent sharing CANCEL frame", file=sys.stderr)
            self.rejected = True
            return
        super()._handle_sharing_frame(sharing_bytes)

    def _handle_payload_transfer(self, pt):
        h, c = pt.payload_header, pt.payload_chunk
        if pt.packet_type != WIRE.PacketType.CONTROL:
            if h.type == WIRE.PayloadHeader.PayloadType.BYTES:
                if h.id in self.files_by_payload_id:
                    raise receive.ReceiveError("wrong payload type for file")
                size = sum(map(len, self._bytes_reassembly.values()))
                if size + len(c.body) > MAX_CONTROL or (h.id not in self._bytes_reassembly and len(self._bytes_reassembly) >= 8):
                    raise receive.ReceiveError("control message budget exceeded")
                text = self.texts_by_payload_id.get(h.id)
                if text is not None:
                    offset = len(self._bytes_reassembly.get(h.id, b""))
                    end = offset + len(c.body)
                    if (text.received or c.offset != offset or end > text.size or
                            h.HasField("total_size") and h.total_size != text.size or
                            c.flags & WIRE.PayloadChunk.Flags.LAST_CHUNK and end != text.size):
                        raise receive.ReceiveError("unexpected text range")
            elif h.type == WIRE.PayloadHeader.PayloadType.FILE:
                incoming = self.files_by_payload_id.get(h.id)
                if (incoming is None or h.HasField("total_size") and h.total_size != incoming.size or c.offset != incoming.bytes_written or
                        len(c.body) > incoming.size - incoming.bytes_written):
                    raise receive.ReceiveError("unexpected file range")
                if c.flags & WIRE.PayloadChunk.Flags.LAST_CHUNK and c.offset + len(c.body) != incoming.size:
                    raise receive.ReceiveError("partial file")
                if c.body:
                    if not self.rx_started:
                        self.rx_started = time.monotonic()
                    self.rx_chunks += 1
                    self.rx_bytes += len(c.body)
        return super()._handle_payload_transfer(pt)

    def _handle_text_payload(self, text, data):
        try:
            data.decode("utf-8")
        except UnicodeDecodeError as err:
            raise receive.ReceiveError("text payload is not valid UTF-8") from err
        return super()._handle_text_payload(text, data)

    def _completion_result(self):
        if any(not f.finalized for f in self.files_by_payload_id.values()):
            return None
        return super()._completion_result()

    def publish_received(self, target, files):
        ready = [(file, safe_name(file.name)) for file in files]
        for text in self.texts_by_payload_id.values():
            with tempfile.NamedTemporaryFile(dir=self.output_dir, delete=False) as staged:
                staged.write(text.body.encode("utf-8"))
            # Treat URLs as text so the completion event never opens or previews them.
            ready.append((Path(staged.name), received_text_name(text)))
        saved = []
        for source, name in ready:
            dest = receive.unique_destination(target, name)
            source.rename(dest)
            saved.append(dest)
        return saved


def lan_handshake(sock, first_raw=None):
    if first_raw is None:
        first_raw = framing.recv_frame(sock)
    first = parse_v1(first_raw)
    if first.type != V1.CONNECTION_REQUEST:
        raise ukey2.Ukey2Error("expected ConnectionRequest as the first frame")
    client_init_bytes = framing.recv_frame(sock)
    result = ukey2.run_server_handshake(
        client_init_bytes,
        lambda raw: framing.send_frame(sock, raw),
        lambda: framing.recv_frame(sock),
    )
    framing.send_frame(sock, receive.build_connection_response_accept())
    accept_connection_response(parse_v1(framing.recv_frame(sock)))
    keys = result.keys
    return SecureChannel(
        encrypt_key=keys.encrypt_key, decrypt_key=keys.decrypt_key,
        send_hmac_key=keys.send_hmac_key, recv_hmac_key=keys.recv_hmac_key,
    ), keys.pin


def _decode_lan_v1(channel, raw):
    try:
        return parse_v1(channel.decrypt(raw))
    except (SecureFrameError, DecodeError) as err:
        try:
            frame = parse_v1(raw)
        except (framing.FrameError, DecodeError):
            raise err
        if frame.type in (V1.KEEP_ALIVE, V1.DISCONNECTION):
            return frame
        raise err


def receive_on(sock, target, offer, progress, *, bluetooth=None, first_frame=None, on_handshake=None, poll_offer=None):
    with sock, ExitStack() as stack, tempfile.TemporaryDirectory(dir=target, prefix=".quickshare-") as tmp:
        lan_input = None
        if bluetooth is None:
            channel, pin = lan_handshake(sock, first_frame)
            lan_input = SocketInput(sock, chunk=262144)
            send_encrypted = lambda data: framing.send_frame(sock, data)
        else:
            make_session, endpoint_id = bluetooth
            channel, pin, request = bt_handshake(sock)
            print(f"Quick Share BT RFCOMM peer mediums={list(request.mediums)}", file=sys.stderr)
            transport = stack.enter_context(make_session(sock, channel, endpoint_id, request.endpoint_id))
            channel = transport
            send_encrypted = transport.write_encrypted
            if poll_offer is not None:
                poll_offer(transport)
        if on_handshake is not None:
            on_handshake()
        session = BoundedReceive(channel=channel, pin=pin, output_dir=Path(tmp), on_offer=offer,
                                 on_progress=lambda f: progress(f.payload_id, f.bytes_written),
                                 on_text=lambda t: progress(t.payload_id, t.size),
                                 channel_send=send_encrypted)
        try:
            session.start()
            if bluetooth is not None:
                transport.offer_hotspot(request)
            while not session.rejected:
                if bluetooth is None:
                    frame = _decode_lan_v1(channel, lan_input.read(sock.gettimeout() or 25))
                    if frame.type == V1.KEEP_ALIVE:
                        if not frame.keep_alive.ack:
                            send_encrypted(channel.encrypt(offline(V1.KEEP_ALIVE, keep_alive=OFF.KeepAliveFrame(
                                ack=True, seq_num=frame.keep_alive.seq_num))))
                        continue
                    if frame.type == V1.BANDWIDTH_UPGRADE_NEGOTIATION:
                        neg = frame.bandwidth_upgrade_negotiation
                        path = neg.upgrade_path_info
                        print(f"Quick Share LAN BWU frame: event={neg.event_type} medium={path.medium}", file=sys.stderr)
                        if neg.event_type in (BWU.UPGRADE_PATH_AVAILABLE, BWU.UPGRADE_PATH_REQUEST):
                            send_encrypted(channel.encrypt(bwu_frame(BWU.UPGRADE_FAILURE, upgrade_path_info=path)))
                        continue
                    if frame.type == V1.DISCONNECTION:
                        raise framing.ConnectionClosedImmediately("peer disconnected from Quick Share")
                    if frame.type != V1.PAYLOAD_TRANSFER:
                        print(f"Quick Share LAN ignoring V1 frame type={frame.type}", file=sys.stderr)
                        continue
                    complete = session._handle_payload_transfer(frame.payload_transfer)
                else:
                    frame = transport.read()
                    complete = (session._handle_payload_transfer(frame.payload_transfer)
                                if frame.type == V1.PAYLOAD_TRANSFER else None)
                if complete == receive.SENDER_CANCELED:
                    return None
                if complete is not None:
                    if session.rx_chunks and session.rx_started:
                        dt = max(time.monotonic() - session.rx_started, 1e-6)
                        mbps = session.rx_bytes / (1024 * 1024) / dt
                        avg = session.rx_bytes // session.rx_chunks
                        mode = "BT->LAN" if (bluetooth is not None and transport.upgraded) else ("BT" if bluetooth is not None else "LAN")
                        print(f"Quick Share {mode} received {session.rx_bytes} B in {dt:.2f}s ({mbps:.1f} MB/s, {session.rx_chunks} chunks, avg {avg} B)", file=sys.stderr)
                    return session.publish_received(target, complete)
            return None
        finally:
            for incoming in session.files_by_payload_id.values():
                incoming.close()


def offline(kind, **body):
    return OFF.OfflineFrame(version=OFF.OfflineFrame.V1, v1=V1(type=kind, **body)).SerializeToString()


def bwu_frame(event, **body):
    return offline(V1.BANDWIDTH_UPGRADE_NEGOTIATION,
                   bandwidth_upgrade_negotiation=BWU(event_type=event, **body))


def parse_v1(raw):
    frame = OFF.OfflineFrame.FromString(raw)
    if frame.version != OFF.OfflineFrame.V1 or not frame.HasField("v1"):
        raise framing.FrameError("expected a Nearby V1 OfflineFrame")
    return frame.v1


def accept_connection_response(peer):
    if peer.type != V1.CONNECTION_RESPONSE or not peer.HasField("connection_response"):
        raise framing.FrameError(f"expected Nearby ConnectionResponse, got frame type {peer.type}")
    reply = peer.connection_response
    # Nearby gives the modern enum precedence over the deprecated integer.
    accepted = reply.response == OFF.ConnectionResponseFrame.ACCEPT if reply.HasField("response") else reply.status == 0
    if not accepted:
        raise framing.FrameError(f"peer rejected Nearby connection (response={reply.response}, status={reply.status})")


def bt_handshake(sock, outgoing=None, hotspot=False, wifi_lan=False):
    def write(raw):
        framing.send_frame(sock, raw)

    def read():
        return framing.recv_frame(sock)

    request = None
    if outgoing is None:
        first = parse_v1(read())
        if first.type != V1.CONNECTION_REQUEST:
            raise framing.FrameError("expected ConnectionRequest")
        request = first.connection_request
        result = ukey2.run_server_handshake(read(), write, read)
    else:
        endpoint, endpoint_info = outgoing
        frame = OFF.OfflineFrame.FromString(send.build_connection_request(endpoint, endpoint_info))
        request_out = frame.v1.connection_request
        del request_out.mediums[:]
        request_out.mediums.append(OFF.ConnectionRequestFrame.BLUETOOTH)
        if hotspot:
            request_out.mediums.insert(0, OFF.ConnectionRequestFrame.WIFI_HOTSPOT)
            role = request_out.medium_metadata.medium_role
            role.support_wifi_hotspot_host = True
            role.support_wifi_hotspot_client = True
        if wifi_lan:
            request_out.mediums.insert(0, OFF.ConnectionRequestFrame.WIFI_LAN)
        if (hotspot or wifi_lan) and "supports_5_ghz" in request_out.medium_metadata.DESCRIPTOR.fields_by_name:
            request_out.medium_metadata.supports_5_ghz = True
        write(frame.SerializeToString())
        result = ukey2.run_client_handshake(write, read, write)
    write(offline(V1.CONNECTION_RESPONSE, connection_response=OFF.ConnectionResponseFrame(
        status=0, response=OFF.ConnectionResponseFrame.ACCEPT,
        os_info=OFF.OsInfo(type=OFF.OsInfo.WINDOWS), multiplex_socket_bitmask=0,
        safe_to_disconnect_version=0)))
    accept_connection_response(parse_v1(read()))
    keys = result.keys
    return SecureChannel(encrypt_key=keys.encrypt_key, decrypt_key=keys.decrypt_key,
                         send_hmac_key=keys.send_hmac_key, recv_hmac_key=keys.recv_hmac_key), keys.pin, request


class SocketInput:
    """Keep any partial frame across a select timeout or a shared control/raw read."""

    def __init__(self, sock, chunk=65536):
        self.sock = sock
        self.chunk = chunk
        self.buf = bytearray()

    def fill(self):
        data = self.sock.recv(self.chunk)
        if not data:
            raise framing.ConnectionClosedImmediately("Quick Share stream closed")
        self.buf.extend(data)

    def pop(self, line=False):
        if line:
            end = self.buf.find(b"\n", 0, 8192)
            if end == -1:
                if len(self.buf) >= 8192:
                    raise framing.FrameError("hotspot proxy response too long")
                return None
            start, size = 0, end + 1
        else:
            if len(self.buf) < 4:
                return None
            start, size = 4, 4 + int.from_bytes(self.buf[:4], "big")
            if not 0 < size - 4 <= framing.MAX_FRAME_LENGTH:
                raise framing.FrameError("invalid Quick Share frame length")
            if len(self.buf) < size:
                return None
        data = bytes(self.buf[start:size])
        del self.buf[:size]
        return data

    def read(self, timeout):
        deadline = time.monotonic() + timeout
        while (data := self.pop()) is None:
            if not select.select([self.sock], [], [], max(0, deadline - time.monotonic()))[0]:
                raise socket.timeout("Quick Share frame timed out")
            self.fill()
        return data


@dataclass(frozen=True)
class HotspotProxy:
    port: int
    token: str

    def open(self, sock, role, path):
        request = dict(role=role, token=self.token)
        if role == "join":
            info = path.wifi_hotspot_credentials
            candidates = [dict(address=str(ipaddress.ip_address(c.ip_address)), port=c.port)
                          for c in info.address_candidates
                          if len(c.ip_address) in (4, 16) and 0 < c.port <= 65535]
            if not candidates and info.HasField("gateway") and 0 < info.port <= 65535:
                candidates.append(dict(address=str(ipaddress.IPv4Address(info.gateway)), port=info.port))
            if not info.ssid or not info.password or not candidates:
                raise BwuError("incomplete hotspot credentials")
            request["credentials"] = dict(ssid=info.ssid, password=info.password, frequency=info.frequency,
                                          candidates=candidates[:16])
        sock.settimeout(2)
        sock.connect(("127.0.0.1", self.port))
        sock.sendall(json.dumps(request).encode("ascii") + b"\n")


def hotspot_path(info):
    credentials = BWU.UpgradePathInfo.WifiHotspotCredentials(
        ssid=info["ssid"], password=info["password"], frequency=info["frequency"])
    for candidate in info["candidates"]:
        address = ipaddress.ip_address(candidate["address"])
        credentials.address_candidates.add(ip_address=address.packed, port=candidate["port"])
        if address.version == 4:
            credentials.gateway, credentials.port = str(address), candidate["port"]
    if not credentials.address_candidates:
        raise BwuError("hotspot listener has no address")
    return BWU.UpgradePathInfo(medium=HOTSPOT, wifi_hotspot_credentials=credentials,
                               supports_disabling_encryption=False, supports_client_introduction_ack=True)


def lan_path(candidates, *, allow_loopback=False):
    lan_sock = BWU.UpgradePathInfo.WifiLanSocket()
    for host, port in candidates:
        address = ipaddress.ip_address(host)
        if address.version != 4 or address.is_link_local or address.is_unspecified:
            continue
        if address.is_loopback and not allow_loopback:
            continue
        lan_sock.address_candidates.add(ip_address=address.packed, port=int(port))
        if not lan_sock.ip_address:
            lan_sock.ip_address = address.packed
            lan_sock.wifi_port = int(port)
    if not lan_sock.address_candidates:
        raise BwuError("WIFI_LAN listener has no usable IPv4 address")
    return BWU.UpgradePathInfo(medium=WIFI_LAN, wifi_lan_socket=lan_sock,
                               supports_disabling_encryption=False, supports_client_introduction_ack=True)


def parse_lan_candidates(path, *, allow_loopback=False):
    if not path.HasField("wifi_lan_socket"):
        raise BwuError("missing WifiLanSocket credentials")
    info = path.wifi_lan_socket
    out = []
    for c in info.address_candidates:
        if len(c.ip_address) == 4 and 0 < c.port <= 65535:
            ip = ipaddress.IPv4Address(c.ip_address)
            if ip.is_link_local or ip.is_unspecified or (ip.is_loopback and not allow_loopback):
                continue
            out.append((str(ip), int(c.port)))
    if not out:
        if len(info.ip_address) == 4 and 0 < info.wifi_port <= 65535:
            ip = ipaddress.IPv4Address(info.ip_address)
            if not (ip.is_link_local or ip.is_unspecified or (ip.is_loopback and not allow_loopback)):
                out.append((str(ip), int(info.wifi_port)))
    if not out:
        raise BwuError("no usable IPv4 WifiLanSocket candidate")
    return out


class BwuError(Exception):
    pass


class BwuRejected(BwuError):
    pass


class BluetoothSession:
    """Own the RFCOMM and candidate TCP streams with one UKEY2 sequence space."""

    setup_timeout = 55
    lan_host_timeout = 3.5
    lan_dial_timeout = 2.5
    exchange_timeout = 5
    allow_loopback_lan = False

    def __init__(self, sock, secure, endpoint_id, peer_id, proxy, allowed, *,
                 lan_candidates_fn=None, lan_waiter_fn=None, lan_source_fn=None, prefer_client=None):
        self.active = SocketInput(sock)
        self.secure = secure
        self.endpoint_id = endpoint_id.decode("ascii")
        self.peer_id = peer_id
        self.proxy = proxy
        self.allowed = allowed
        self.lan_candidates_fn = lan_candidates_fn or (lambda: [])
        self.lan_waiter_fn = lan_waiter_fn
        self.lan_source_fn = lan_source_fn or (lambda _ip: None)
        self.prefer_client = prefer_client or (lambda: False)
        self.timeout = sock.gettimeout()
        self.encrypted = True
        self.upgraded = False
        self.tried_roles = set()
        self.awaiting_hotspot_delegate = None
        self.join_attempts = 0
        self.candidate = None
        self.cancelled = threading.Event()
        self.socket_lock = threading.Lock()
        self.pending = deque()
        self.pending_bytes = 0

    @property
    def chunk_size(self):
        return LAN_CHUNK_SIZE if self.upgraded else BT_CHUNK_SIZE

    def __enter__(self):
        return self

    def __exit__(self, *_):
        with self.socket_lock:
            self.active.sock.close()
            self._close_candidate()

    def cancel(self):
        self.cancelled.set()
        with self.socket_lock:
            _shutdown(self.active.sock)
            self._close_candidate()

    def _close_candidate(self):
        if self.candidate is not None:
            _shutdown(self.candidate.sock)
            self.candidate.sock.close()
            self.candidate = None

    def can_upgrade(self):
        return not self.upgraded and self.proxy is not None and self.allowed()

    def offer_lan(self, request):
        if self.upgraded or not self.peer_id or self.lan_waiter_fn is None or "lan_host" in self.tried_roles:
            return
        if OFF.ConnectionRequestFrame.WIFI_LAN not in request.mediums:
            print(f"Quick Share BWU WIFI_LAN skipped (peer mediums={list(request.mediums)})", file=sys.stderr)
            return
        candidates = self.lan_candidates_fn()
        if not candidates:
            print("Quick Share BWU WIFI_LAN skipped (no bound LAN candidates)", file=sys.stderr)
            return
        self.tried_roles.add("lan_host")
        path = None
        try:
            path = lan_path(candidates, allow_loopback=self.allow_loopback_lan)
            with self.lan_waiter_fn(self.peer_id) as incoming_q:
                self.write(bwu_frame(BWU.UPGRADE_PATH_AVAILABLE, upgrade_path_info=path))
                self._exchange_lan("host", path, incoming_q=incoming_q)
            print("Quick Share BWU upgraded to WIFI_LAN (host)", file=sys.stderr)
        except BwuError as err:
            print(f"Quick Share BWU WIFI_LAN unavailable ({err})", file=sys.stderr)
            with self.socket_lock:
                self._close_candidate()

    def offer_hotspot(self, request):
        self.offer_lan(request)
        if self.upgraded:
            return
        role = request.medium_metadata.medium_role
        if not (self.can_upgrade() and self.peer_id and OFF.ConnectionRequestFrame.WIFI_HOTSPOT in request.mediums):
            return
        peer_can_host = not request.medium_metadata.HasField("medium_role") or role.support_wifi_hotspot_host
        if self.prefer_client() and peer_can_host and "hotspot_delegate" not in self.tried_roles:
            self.tried_roles.add("hotspot_delegate")
            self.awaiting_hotspot_delegate = request
            path = BWU.UpgradePathInfo(medium=HOTSPOT)
            path.upgrade_path_request.mediums.append(HOTSPOT)
            path.upgrade_path_request.medium_meta_data.medium_role.support_wifi_hotspot_client = True
            if "supports_5_ghz" in path.upgrade_path_request.medium_meta_data.DESCRIPTOR.fields_by_name:
                path.upgrade_path_request.medium_meta_data.supports_5_ghz = True
            self.write(bwu_frame(BWU.UPGRADE_PATH_REQUEST, upgrade_path_info=path))
            print("Quick Share BWU requested peer to host 5 GHz WIFI_HOTSPOT (role switch)", file=sys.stderr)
            return
        if not role.HasField("support_wifi_hotspot_client") or role.support_wifi_hotspot_client:
            self._upgrade("host")

    def encrypt(self, raw):
        return self.secure.encrypt(raw) if self.encrypted else raw

    def decrypt(self, raw):
        return self.secure.decrypt(raw) if self.encrypted else raw

    def _decode_v1(self, raw, *, encrypted=None):
        if not (self.encrypted if encrypted is None else encrypted):
            return parse_v1(raw)
        try:
            return parse_v1(self.secure.decrypt(raw))
        except (SecureFrameError, DecodeError) as err:
            try:
                frame = parse_v1(raw)
            except (framing.FrameError, DecodeError):
                print(f"Quick Share decrypt failed ({len(raw)} bytes, head={raw[:24].hex()})", file=sys.stderr)
                raise err
            if frame.type in (V1.KEEP_ALIVE, V1.DISCONNECTION):
                return frame
            print(f"Quick Share unexpected unencrypted V1 frame type={frame.type} ({len(raw)} bytes) on encrypted channel",
                  file=sys.stderr)
            raise err

    def write_encrypted(self, data):
        framing.send_frame(self.active.sock, data)

    def write(self, raw):
        self.write_encrypted(self.encrypt(raw))

    def _control(self, frame, reply=True):
        if frame.type == V1.KEEP_ALIVE:
            if reply and not frame.keep_alive.ack:
                self.write(offline(V1.KEEP_ALIVE, keep_alive=OFF.KeepAliveFrame(
                    ack=True, seq_num=frame.keep_alive.seq_num)))
            return True
        if frame.type == V1.DISCONNECTION:
            raise framing.ConnectionClosedImmediately("peer disconnected from Quick Share")
        return False

    def _dispatch(self, frame):
        if self._control(frame):
            return True
        if frame.type != V1.BANDWIDTH_UPGRADE_NEGOTIATION:
            return False
        negotiation = frame.bandwidth_upgrade_negotiation
        path = negotiation.upgrade_path_info
        if not self.upgraded and negotiation.event_type == BWU.UPGRADE_PATH_AVAILABLE:
            self.awaiting_hotspot_delegate = None
            if path.medium == WIFI_LAN:
                self._upgrade_lan_join(path)
            elif path.medium == HOTSPOT:
                self._upgrade("join", path)
            else:
                self._failure(path)
        elif not self.upgraded and negotiation.event_type == BWU.UPGRADE_PATH_REQUEST:
            request = path.upgrade_path_request
            if self.peer_id and WIFI_LAN in request.mediums and self.lan_waiter_fn is not None and self.lan_candidates_fn():
                self.offer_lan(OFF.ConnectionRequestFrame(mediums=[OFF.ConnectionRequestFrame.WIFI_LAN]))
            elif (self.peer_id and HOTSPOT in request.mediums and
                    request.medium_meta_data.medium_role.support_wifi_hotspot_client):
                self._upgrade("host", path)
            else:
                self._failure(path)
        elif not self.upgraded and negotiation.event_type == BWU.UPGRADE_FAILURE:
            if self.awaiting_hotspot_delegate is not None and path.medium == HOTSPOT:
                orig_req = self.awaiting_hotspot_delegate
                self.awaiting_hotspot_delegate = None
                role = orig_req.medium_metadata.medium_role
                if (self.can_upgrade() and self.peer_id and
                        (not role.HasField("support_wifi_hotspot_client") or role.support_wifi_hotspot_client)):
                    print("Quick Share BWU peer rejected role switch; falling back to local SoftAP host", file=sys.stderr)
                    self._upgrade("host")
        return True

    def _dial_lan_candidates(self, candidates):
        last_err = OSError("no WIFI_LAN candidates")
        for host, port in candidates:
            sources = []
            preferred = self.lan_source_fn(host)
            if preferred:
                sources.append(preferred)
            sources.append(None)
            for src in sources:
                if self.cancelled.is_set():
                    raise ConnectionAbortedError("Quick Share cancelled")
                sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                try:
                    _tune_lan_socket(sock)
                    sock.settimeout(self.lan_dial_timeout)
                    if src:
                        sock.bind((src, 0))
                    sock.connect((host, port))
                    return sock
                except OSError as err:
                    last_err = err
                    sock.close()
        raise BwuError(f"WIFI_LAN connect failed ({type(last_err).__name__})") from last_err

    def _upgrade_lan_join(self, requested):
        if self.upgraded or "lan_join" in self.tried_roles:
            self._failure(requested)
            return
        self.tried_roles.add("lan_join")
        try:
            candidates = parse_lan_candidates(requested, allow_loopback=self.allow_loopback_lan)
            sock = self._dial_lan_candidates(candidates)
            with self.socket_lock:
                if self.cancelled.is_set():
                    sock.close()
                    raise ConnectionAbortedError("Quick Share cancelled")
                candidate = self.candidate = SocketInput(sock, chunk=262144)
            self._exchange_lan("join", requested, candidate=candidate)
            print("Quick Share BWU upgraded to WIFI_LAN (join)", file=sys.stderr)
        except BwuError as err:
            print(f"Quick Share BWU WIFI_LAN join fallback ({err})", file=sys.stderr)
            if not isinstance(err, BwuRejected):
                self._failure(requested)
            with self.socket_lock:
                self._close_candidate()

    def _exchange_lan(self, role, path, *, incoming_q=None, candidate=None):
        deadline = time.monotonic() + (self.lan_host_timeout if role == "host" else self.exchange_timeout)
        prior = self.active
        connected = candidate is not None
        introduced = False
        remote_last = local_last = local_safe = remote_safe = False
        if role == "join":
            self._write_candidate(candidate, bwu_frame(BWU.CLIENT_INTRODUCTION,
                client_introduction=BWU.ClientIntroduction(
                    endpoint_id=self.endpoint_id, last_endpoint_id=self.endpoint_id,
                    supports_disabling_encryption=False)))
            introduced = not path.supports_client_introduction_ack
        try:
            while not (local_safe and remote_safe):
                if self.cancelled.is_set():
                    raise ConnectionAbortedError("Quick Share cancelled")
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise BwuError("WIFI_LAN negotiation timed out")
                while (raw := prior.pop()) is not None:
                    frame = self._decode_v1(raw, encrypted=True)
                    if frame.type == V1.BANDWIDTH_UPGRADE_NEGOTIATION:
                        bwu = frame.bandwidth_upgrade_negotiation
                        event = bwu.event_type
                        if event == BWU.UPGRADE_FAILURE and bwu.upgrade_path_info.medium == WIFI_LAN:
                            raise BwuRejected("peer reported WIFI_LAN UPGRADE_FAILURE")
                        if event == BWU.UPGRADE_PATH_AVAILABLE and not local_last:
                            self._failure(bwu.upgrade_path_info)
                            if bwu.upgrade_path_info.medium == WIFI_LAN:
                                raise BwuRejected("simultaneous WIFI_LAN offers")
                        elif event == BWU.LAST_WRITE_TO_PRIOR_CHANNEL:
                            remote_last = True
                        elif event == BWU.SAFE_TO_CLOSE_PRIOR_CHANNEL:
                            if not local_last or not remote_last:
                                raise framing.FrameError("out-of-order BWU safe-to-close")
                            remote_safe = True
                            break
                    elif not self._control(frame, reply=not local_last):
                        self._queue(frame)
                        if self.pending_bytes > 8 * MAX_CONTROL:
                            raise BwuError("too much data queued during WIFI_LAN negotiation")
                if not connected and incoming_q is not None:
                    try:
                        sock, intro_frame = incoming_q.get_nowait()
                    except queue.Empty:
                        pass
                    else:
                        with self.socket_lock:
                            if self.cancelled.is_set():
                                sock.close()
                                raise ConnectionAbortedError("Quick Share cancelled")
                            candidate = self.candidate = SocketInput(sock, chunk=262144)
                        connected = True
                        intro = intro_frame.bandwidth_upgrade_negotiation.client_introduction
                        if not intro.endpoint_id or self.peer_id not in (intro.endpoint_id, intro.last_endpoint_id):
                            raise BwuError("WIFI_LAN endpoint ID mismatch")
                        self._write_candidate(candidate, bwu_frame(BWU.CLIENT_INTRODUCTION_ACK))
                        introduced = True
                        deadline = time.monotonic() + self.exchange_timeout
                if connected and not introduced and (frame := self._candidate_frame(candidate)) is not None:
                    bwu = frame.bandwidth_upgrade_negotiation
                    if frame.type != V1.BANDWIDTH_UPGRADE_NEGOTIATION or bwu.event_type != BWU.CLIENT_INTRODUCTION_ACK:
                        raise BwuError("invalid plaintext WIFI_LAN introduction ACK")
                    introduced = True
                if introduced and not local_last:
                    self.write(bwu_frame(BWU.LAST_WRITE_TO_PRIOR_CHANNEL))
                    local_last = True
                    deadline = time.monotonic() + self.exchange_timeout
                if local_last and remote_last and not local_safe:
                    self.write(bwu_frame(BWU.SAFE_TO_CLOSE_PRIOR_CHANNEL))
                    local_safe = True
                if local_safe and remote_safe:
                    break
                inputs = [prior] if not connected or (introduced and candidate.buf) else [prior, candidate]
                readable = select.select([stream.sock for stream in inputs], [], [], min(remaining, 0.1))[0]
                for stream in inputs:
                    if stream.sock not in readable:
                        continue
                    try:
                        stream.fill()
                    except (OSError, framing.FrameError) as err:
                        if stream is prior:
                            raise
                        raise BwuError("WIFI_LAN TCP closed during negotiation") from err
        except (BwuError, OSError, framing.FrameError) as err:
            if local_safe:
                raise ConnectionAbortedError("Quick Share WIFI_LAN failed after prior-channel drain") from err
            if not self.cancelled.is_set() and isinstance(err, BwuError) and not isinstance(err, BwuRejected) and role == "host":
                self._failure(path)
            raise

        self._close_prior(prior)
        with self.socket_lock:
            if self.cancelled.is_set():
                raise ConnectionAbortedError("Quick Share cancelled")
            prior.sock.close()
            candidate.sock.settimeout(self.timeout)
            self.active, self.candidate = candidate, None
            self.upgraded = True

    @staticmethod
    def _close_prior(prior):
        try:
            framing.send_frame(prior.sock, offline(V1.DISCONNECTION, disconnection=OFF.DisconnectionFrame(
                request_safe_to_disconnect=False, ack_safe_to_disconnect=False)))
            _shutdown(prior.sock, socket.SHUT_WR)
            deadline = time.monotonic() + 1.0
            while (wait := deadline - time.monotonic()) > 0:
                if not select.select([prior.sock], [], [], min(wait, 0.2))[0]:
                    continue
                if not prior.sock.recv(16384):
                    break
        except OSError:
            pass
        _shutdown(prior.sock)

    def _pop_pending(self):
        frame = self.pending.popleft()
        self.pending_bytes -= frame.ByteSize()
        return frame

    def _queue(self, frame):
        self.pending.append(frame)
        self.pending_bytes += frame.ByteSize()

    def read(self):
        while not self.pending:
            frame = self._decode_v1(self.active.read(self.timeout))
            if not self._dispatch(frame):
                return frame
        return self._pop_pending()

    def poll(self, *, queued=True):
        """Service complete frames without losing partial reads between file chunks."""
        if queued and self.pending:
            return self._pop_pending()
        while True:
            if (raw := self.active.pop()) is None:
                if not select.select([self.active.sock], [], [], 0)[0]:
                    break
                self.active.fill()
                continue
            frame = self._decode_v1(raw)
            if not self._dispatch(frame):
                if queued:
                    # Control dispatch can queue frames as it drains the prior socket.
                    return frame
                self._queue(frame)
                if self.pending_bytes > 8 * MAX_CONTROL:
                    raise framing.FrameError("excess data while awaiting offer decision")
            if queued and self.pending:
                return self._pop_pending()
        return None

    def _failure(self, path):
        self.write(bwu_frame(BWU.UPGRADE_FAILURE, upgrade_path_info=path))

    def _upgrade(self, role, requested=None):
        try:
            role_exhausted = self.join_attempts >= 2 if role == "join" else role in self.tried_roles
            if not self.can_upgrade() or role_exhausted:
                raise BwuError("hotspot unavailable, busy, or yielded to AirDrop")
            if role == "join":
                self.join_attempts += 1
            else:
                self.tried_roles.add(role)
            with self.socket_lock:
                if self.cancelled.is_set():
                    raise ConnectionAbortedError("Quick Share cancelled")
                candidate = self.candidate = SocketInput(socket.socket(socket.AF_INET, socket.SOCK_STREAM))
            try:
                self.proxy.open(candidate.sock, role, requested)
            except (OSError, ValueError) as err:
                if self.cancelled.is_set():
                    raise
                raise BwuError("could not open hotspot proxy") from err
        except BwuError as err:
            print(f"Quick Share BWU fallback to RFCOMM: {err}", file=sys.stderr)
            if requested is not None:
                self._failure(requested)
            with self.socket_lock:
                self._close_candidate()
            return
        try:
            self._exchange(role, requested, candidate)
            enc_mode = "encrypted" if self.encrypted else "wpa2-plain"
            print(f"Quick Share BWU upgraded to WIFI_HOTSPOT ({role}, {enc_mode})", file=sys.stderr)
        except BwuError as err:
            print(f"Quick Share BWU fallback to RFCOMM: {err}", file=sys.stderr)
        finally:
            with self.socket_lock:
                self._close_candidate()

    def _exchange(self, role, requested, candidate):
        deadline = time.monotonic() + self.setup_timeout
        prior = self.active
        path = requested
        ready = connected = introduced = remote_last = local_last = local_safe = remote_safe = False
        disable_encryption = False
        try:
            while not (local_safe and remote_safe):
                if self.cancelled.is_set():
                    raise ConnectionAbortedError("Quick Share cancelled")
                if not local_last and not self.allowed():
                    raise BwuError("AirDrop radio yield")
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise BwuError("hotspot negotiation timed out")
                while (raw := prior.pop()) is not None:
                    frame = self._decode_v1(raw, encrypted=True)
                    if frame.type == V1.BANDWIDTH_UPGRADE_NEGOTIATION:
                        bwu = frame.bandwidth_upgrade_negotiation
                        event = bwu.event_type
                        if event == BWU.UPGRADE_FAILURE and bwu.upgrade_path_info.medium == HOTSPOT:
                            raise BwuRejected("peer reported UPGRADE_FAILURE")
                        if event == BWU.UPGRADE_PATH_AVAILABLE and not local_last:
                            self._failure(bwu.upgrade_path_info)
                            if bwu.upgrade_path_info.medium == HOTSPOT:
                                raise BwuRejected("simultaneous hotspot offers")
                        elif event == BWU.LAST_WRITE_TO_PRIOR_CHANNEL:
                            remote_last = True
                        elif event == BWU.SAFE_TO_CLOSE_PRIOR_CHANNEL:
                            if not local_last or not remote_last:
                                raise framing.FrameError("out-of-order BWU safe-to-close")
                            remote_safe = True
                            break
                    elif not self._control(frame, reply=not local_last):
                        self._queue(frame)
                        if self.pending_bytes > 8 * MAX_CONTROL:
                            raise BwuError("too much data queued during hotspot negotiation")
                while not connected:
                    try:
                        line = candidate.pop(line=True)
                        if line is None:
                            break
                        message = json.loads(line)
                        state = message["state"]
                        if state == "ready" and role == "host" and not ready:
                            path = hotspot_path(message["credentials"])
                    except (ValueError, KeyError, TypeError, framing.FrameError) as err:
                        raise BwuError("invalid hotspot proxy response") from err
                    if state == "error":
                        raise BwuError(message.get("reason", "hotspot setup failed"))
                    if state == "ready" and role == "host" and not ready:
                        self.write(bwu_frame(BWU.UPGRADE_PATH_AVAILABLE, upgrade_path_info=path))
                        ready = True
                    elif state == "connected" and (role == "join" or ready):
                        connected = True
                        deadline = time.monotonic() + self.exchange_timeout
                        if role == "join":
                            disable_encryption = bool(path.supports_disabling_encryption)
                            self._write_candidate(candidate, bwu_frame(BWU.CLIENT_INTRODUCTION,
                                client_introduction=BWU.ClientIntroduction(
                                    endpoint_id=self.endpoint_id, last_endpoint_id=self.endpoint_id,
                                    supports_disabling_encryption=disable_encryption)))
                            introduced = not path.supports_client_introduction_ack
                    else:
                        raise BwuError("unexpected hotspot proxy response")
                if connected and not introduced and (frame := self._candidate_frame(candidate)) is not None:
                    bwu = frame.bandwidth_upgrade_negotiation
                    expected = BWU.CLIENT_INTRODUCTION if role == "host" else BWU.CLIENT_INTRODUCTION_ACK
                    if frame.type != V1.BANDWIDTH_UPGRADE_NEGOTIATION or bwu.event_type != expected:
                        raise BwuError("invalid plaintext hotspot introduction")
                    if role == "host":
                        intro = bwu.client_introduction
                        if not intro.endpoint_id or self.peer_id not in (intro.endpoint_id, intro.last_endpoint_id):
                            raise BwuError("hotspot endpoint ID mismatch")
                        disable_encryption = bool(path.supports_disabling_encryption and intro.supports_disabling_encryption)
                        self._write_candidate(candidate, bwu_frame(BWU.CLIENT_INTRODUCTION_ACK))
                    introduced = True
                if introduced and not local_last:
                    self.write(bwu_frame(BWU.LAST_WRITE_TO_PRIOR_CHANNEL))
                    local_last = True
                    deadline = time.monotonic() + self.exchange_timeout
                if local_last and remote_last and not local_safe:
                    self.write(bwu_frame(BWU.SAFE_TO_CLOSE_PRIOR_CHANNEL))
                    local_safe = True
                if local_safe and remote_safe:
                    break
                # Once introduction completes, any early TCP data must wait
                # until the RFCOMM sequence space is fully drained.
                inputs = [prior] if introduced and candidate.buf else [prior, candidate]
                readable = select.select([stream.sock for stream in inputs], [], [], min(remaining, 0.2))[0]
                for stream in inputs:
                    if stream.sock not in readable:
                        continue
                    try:
                        stream.fill()
                    except (OSError, framing.FrameError) as err:
                        if stream is prior:
                            raise
                        raise BwuError("hotspot TCP closed during negotiation") from err
        except (BwuError, OSError, framing.FrameError) as err:
            if local_safe:
                # The peer may already have consumed SAFE and closed RFCOMM.
                raise ConnectionAbortedError("Quick Share hotspot failed after prior-channel drain") from err
            if not self.cancelled.is_set() and isinstance(err, BwuError) and not isinstance(err, BwuRejected) and path is not None:
                self._failure(path)
            raise

        # Nearby sends this optional final frame unencrypted, so no sequence number
        # is consumed even when Bluetooth closes before its peer can read it.
        self._close_prior(prior)
        with self.socket_lock:
            if self.cancelled.is_set():
                raise ConnectionAbortedError("Quick Share cancelled")
            prior.sock.close()
            candidate.sock.settimeout(self.timeout)
            self.active, self.candidate = candidate, None
            self.encrypted = not disable_encryption
            self.upgraded = True

    @staticmethod
    def _candidate_frame(candidate):
        try:
            raw = candidate.pop()
            return parse_v1(raw) if raw is not None else None
        except (framing.FrameError, DecodeError) as err:
            raise BwuError("invalid plaintext hotspot frame") from err

    @staticmethod
    def _write_candidate(candidate, frame):
        try:
            framing.send_frame(candidate.sock, frame)
        except OSError as err:
            raise BwuError("hotspot TCP write failed") from err


def read_sharing(transport):
    payloads = {}
    size = 0
    while True:
        frame = transport.read()
        if frame.type != V1.PAYLOAD_TRANSFER:
            continue
        pt = frame.payload_transfer
        if pt.packet_type != WIRE.DATA or pt.payload_header.type != WIRE.PayloadHeader.BYTES:
            continue
        chunk = pt.payload_chunk
        size += len(chunk.body)
        if size > MAX_CONTROL or len(payloads) >= 8 and pt.payload_header.id not in payloads:
            raise framing.FrameError("excess Quick Share control data")
        data = payloads.setdefault(pt.payload_header.id, bytearray())
        data.extend(chunk.body)
        if chunk.flags & WIRE.PayloadChunk.LAST_CHUNK:
            return bytes(data)


@dataclass
class TextToSend:
    text: str
    data: bytes
    payload_id: int
    attachment_id: int


def is_web_url(value):
    return (isinstance(value, str) and value.startswith(("http://", "https://")) and
            not any(ch.isspace() or ord(ch) < 32 or ord(ch) == 127 for ch in value))


def build_text_introduction_frame(texts):
    text_metadata = [
        send.wf_pb2.TextMetadata(
            text_title=t.text[:120],
            type=send.wf_pb2.TextMetadata.Type.URL,
            payload_id=t.payload_id,
            size=len(t.data),
            id=t.attachment_id,
            is_sensitive_text=False,
        )
        for t in texts
    ]
    frame = send.wf_pb2.Frame(
        version=send.wf_pb2.Frame.Version.V1,
        v1=send.wf_pb2.V1Frame(
            type=send.wf_pb2.V1Frame.FrameType.INTRODUCTION,
            introduction=send.wf_pb2.IntroductionFrame(
                text_metadata=text_metadata,
                start_transfer=True,
            ),
        ),
    )
    return receive.wrap_offline_bytes_payload(frame.SerializeToString())


def build_bytes_payload_frames(payload_id, data):
    header = WIRE.PayloadHeader(
        id=payload_id,
        type=WIRE.PayloadHeader.PayloadType.BYTES,
        total_size=len(data),
    )
    data_frame = OFF.OfflineFrame(
        version=OFF.OfflineFrame.Version.V1,
        v1=V1(
            type=V1.PAYLOAD_TRANSFER,
            payload_transfer=WIRE(
                packet_type=WIRE.DATA,
                payload_header=header,
                payload_chunk=WIRE.PayloadChunk(flags=0, offset=0, body=data),
            ),
        ),
    )
    terminator = OFF.OfflineFrame(
        version=OFF.OfflineFrame.Version.V1,
        v1=V1(
            type=V1.PAYLOAD_TRANSFER,
            payload_transfer=WIRE(
                packet_type=WIRE.DATA,
                payload_header=header,
                payload_chunk=WIRE.PayloadChunk(flags=WIRE.PayloadChunk.LAST_CHUNK, offset=len(data), body=b""),
            ),
        ),
    )
    return [data_frame.SerializeToString(), terminator.SerializeToString()]


def send_urls_lan(address, port, endpoint_id, endpoint_info, urls, on_pin=None, on_progress=None, on_socket=None, source_address=None):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    with sock:
        sock.settimeout(50)
        if source_address is not None:
            sock.bind((source_address, 0))
        if on_socket is not None:
            on_socket(sock)
        sock.connect((address, port))
        channel, pin = send._run_client_handshake(sock, endpoint_id, endpoint_info)
        if on_pin:
            on_pin(pin)

        def channel_send(payload):
            framing.send_frame(sock, channel.encrypt(payload))

        for raw in receive.build_paired_key_encryption_frame():
            channel_send(raw)
        send._recv_sharing_frame(sock, channel)
        for raw in receive.build_paired_key_result_frame():
            channel_send(raw)
        send._recv_sharing_frame(sock, channel)

        texts = [TextToSend(u, u.encode("utf-8"), receive._next_bytes_payload_id(), i + 1) for i, u in enumerate(urls)]
        for raw in build_text_introduction_frame(texts):
            channel_send(raw)
        status = send.parse_connection_response(send._recv_sharing_frame(sock, channel))
        if status != send.wf_pb2.ConnectionResponseFrame.ACCEPT:
            return status

        total = sum(len(t.data) for t in texts)
        sent = 0
        try:
            for t in texts:
                if send._check_receiver_canceled(sock, channel):
                    return send.RECEIVER_CANCELED
                for raw in build_bytes_payload_frames(t.payload_id, t.data):
                    channel_send(raw)
                sent += len(t.data)
                if on_progress:
                    on_progress(send.SendProgress(t.text[:120], sent, total))
        except (OSError, framing.ConnectionClosedImmediately):
            return send.RECEIVER_CANCELED
        send._wait_for_received_ack(sock, channel, texts[-1].payload_id)
        return status


def send_bt(sock, transport_factory, endpoint, endpoint_info, peer, files, hotspot, on_pin, on_progress, *, wifi_lan=False, urls=None):
    channel, pin, _ = bt_handshake(sock, (endpoint, endpoint_info), hotspot and not urls, wifi_lan=wifi_lan and not urls)
    with transport_factory(sock, channel, endpoint, peer) as transport:
        if on_pin:
            on_pin(pin)
        for raw in receive.build_paired_key_encryption_frame():
            transport.write(raw)
        read_sharing(transport)
        for raw in receive.build_paired_key_result_frame():
            transport.write(raw)
        read_sharing(transport)
        if urls:
            texts = [TextToSend(u, u.encode("utf-8"), receive._next_bytes_payload_id(), i + 1) for i, u in enumerate(urls)]
            for raw in build_text_introduction_frame(texts):
                transport.write(raw)
            status = send.parse_connection_response(read_sharing(transport))
            if status != send.wf_pb2.ConnectionResponseFrame.ACCEPT:
                return status
            sent, total = 0, sum(len(t.data) for t in texts)
            last_payload_id = texts[-1].payload_id
            try:
                for t in texts:
                    while (frame := transport.poll()) is not None:
                        if receiver_cancelled(frame):
                            return send.RECEIVER_CANCELED
                    for raw in build_bytes_payload_frames(t.payload_id, t.data):
                        transport.write(raw)
                    sent += len(t.data)
                    on_progress(send.SendProgress(t.text[:120], sent, total))
            except (OSError, framing.ConnectionClosedImmediately):
                return send.RECEIVER_CANCELED
            try:
                while True:
                    frame = transport.read()
                    if receiver_cancelled(frame):
                        return send.RECEIVER_CANCELED
                    if received_ack(frame, last_payload_id):
                        break
            except (OSError, framing.FrameError, SecureFrameError):
                if transport.cancelled.is_set():
                    return send.USER_CANCELED
            return status
        transfers = [send.FileToSend(path, receive._next_bytes_payload_id(), i) for i, path in enumerate(files)]
        for raw in send.build_introduction_frame(transfers):
            transport.write(raw)
        status = send.parse_connection_response(read_sharing(transport))
        if status != send.wf_pb2.ConnectionResponseFrame.ACCEPT:
            return status
        sent = 0
        total = sum(file.path.stat().st_size for file in transfers)
        last_payload_id = transfers[-1].payload_id
        try:
            for file in transfers:
                size, offset = file.path.stat().st_size, 0
                with file.path.open("rb") as fh:
                    while True:
                        while (frame := transport.poll()) is not None:
                            if receiver_cancelled(frame):
                                return send.RECEIVER_CANCELED
                            if offset == size and file.payload_id == last_payload_id and received_ack(frame, last_payload_id):
                                return status
                        chunk = fh.read(transport.chunk_size)
                        transport.write(send.build_payload_chunk(
                            file.payload_id, offset, chunk, total_size=size, file_name=file.path.name,
                            is_last=not chunk))
                        if not chunk:
                            break
                        offset += len(chunk)
                        sent += len(chunk)
                        on_progress(send.SendProgress(file.path.name, sent, total))
        except (OSError, framing.ConnectionClosedImmediately):
            return send.RECEIVER_CANCELED
        try:
            while True:
                frame = transport.read()
                if receiver_cancelled(frame):
                    return send.RECEIVER_CANCELED
                if received_ack(frame, last_payload_id):
                    break
        except (OSError, framing.FrameError, SecureFrameError):
            if transport.cancelled.is_set():
                return send.USER_CANCELED
            # The negotiated safe-to-disconnect version does not require a payload ACK.
        return status


def receiver_cancelled(frame):
    pt = frame.payload_transfer
    return (frame.type == V1.PAYLOAD_TRANSFER and pt.packet_type == WIRE.CONTROL and
            pt.control_message.event in (WIRE.ControlMessage.PAYLOAD_CANCELED, WIRE.ControlMessage.PAYLOAD_ERROR))


def received_ack(frame, payload_id):
    pt = frame.payload_transfer
    return (frame.type == V1.PAYLOAD_TRANSFER and pt.packet_type == WIRE.CONTROL and
            pt.payload_header.id == payload_id and pt.control_message.event == WIRE.ControlMessage.PAYLOAD_RECEIVED_ACK)


def parse_addresses(raw):
    items = [raw] if isinstance(raw, str) else list(raw or ())
    out, seen = [], set()
    for item in items:
        if not item:
            continue
        for part in str(item).split(","):
            addr = part.strip()
            if addr and addr not in seen:
                seen.add(addr)
                out.append(addr)
    return out


def all_local_ipv4():
    found = set()
    for adapter in ifaddr.get_adapters():
        for item in adapter.ips:
            if item.is_IPv4 and isinstance(item.ip, str):
                found.add(item.ip)
    return found


def lan_for(address, adapters):
    ip = ipaddress.IPv4Address(address)
    if ip.is_loopback or ip.is_unspecified or ip.is_multicast or ip.is_link_local:
        raise ValueError("unusable local address")
    for adapter in adapters:
        for item in adapter.ips:
            if item.is_IPv4 and item.ip == address and 0 < item.network_prefix <= 32:
                return ipaddress.IPv4Network((ip, item.network_prefix), strict=False)
    raise ValueError("local interface not found")


def _readline_ascii(sock, limit=256):
    buf = bytearray()
    while len(buf) < limit:
        ch = sock.recv(1)
        if not ch or ch == b"\n":
            break
        if ch != b"\r":
            buf.extend(ch)
    return bytes(buf).decode("utf-8", "replace")


def _shutdown(sock, how=socket.SHUT_RDWR):
    try:
        sock.shutdown(how)
    except OSError:
        pass


def _pump_sockets(a, b):
    def copy_one(src, dst):
        try:
            while data := src.recv(16384):
                dst.sendall(data)
        except OSError:
            _shutdown(src)
            _shutdown(dst)
        else:
            _shutdown(dst, socket.SHUT_WR)

    reverse = threading.Thread(target=copy_one, args=(b, a), daemon=True)
    reverse.start()
    copy_one(a, b)
    reverse.join()


def _tune_lan_socket(sock):
    try:
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 1 << 20)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_SNDBUF, 1 << 20)
    except OSError:
        pass


def _tune_bt_loopback(sock):
    for level, opt, val in ((socket.IPPROTO_TCP, socket.TCP_NODELAY, 1),
                            (socket.SOL_SOCKET, socket.SO_SNDBUF, BT_LOOPBACK_BUF),
                            (socket.SOL_SOCKET, socket.SO_RCVBUF, BT_LOOPBACK_BUF)):
        try:
            sock.setsockopt(level, opt, val)
        except OSError:
            pass


@contextmanager
def open_bt_tunnel(bt_proxy_port, bt_mac, on_socket, bt_proxy_token=""):
    """Own one local listener and its proxy connection for the duration of send_files."""
    if not bt_proxy_port or not bt_mac:
        raise OSError("Bluetooth RFCOMM proxy unavailable")
    with socket.socket() as upstream, socket.socket() as gate:
        _tune_bt_loopback(upstream)
        upstream.settimeout(15)
        on_socket(upstream)
        upstream.connect(("127.0.0.1", bt_proxy_port))
        cmd = f"CONNECT {bt_mac} {bt_proxy_token}\n" if bt_proxy_token else f"CONNECT {bt_mac}\n"
        upstream.sendall(cmd.encode("ascii"))
        reply = _readline_ascii(upstream).strip()
        if reply != "OK":
            raise OSError(f"BT dial failed: {reply}")
        upstream.settimeout(None)
        gate.bind(("127.0.0.1", 0))
        gate.listen(1)
        gate.settimeout(0.2)
        finished = threading.Event()
        accept_lock = threading.Lock()
        accepted = None

        def accept_once():
            nonlocal accepted
            try:
                while not finished.is_set():
                    try:
                        conn, _ = gate.accept()
                    except socket.timeout:
                        continue
                    with conn:
                        _tune_bt_loopback(conn)
                        with accept_lock:
                            if finished.is_set():
                                return
                            accepted = conn
                        _pump_sockets(conn, upstream)
                    return
            except OSError:
                _shutdown(upstream)

        pump = threading.Thread(target=accept_once, daemon=True)
        pump.start()
        try:
            yield gate.getsockname()[1]
        finally:
            finished.set()
            # Let normal EOF drain buffered frames before breaking a stuck tunnel.
            pump.join(0.5)
            if pump.is_alive():
                _shutdown(upstream)
                with accept_lock:
                    if accepted is not None:
                        _shutdown(accepted)
                pump.join()


class Worker:
    def __init__(self, name, address, folder, *, bt_proxy_port=0, bt_proxy_token="", hotspot_proxy=None,
                 local_addresses=None, lans=None, endpoint_id=None):
        self.name, self.folder = name, folder
        self.bt_proxy_port = int(bt_proxy_port or 0)
        self.bt_proxy_token = str(bt_proxy_token or "")
        self.hotspot_proxy = hotspot_proxy
        self.radio_yield = threading.Event()
        self.prefer_hotspot_client = threading.Event()
        parsed = parse_addresses(address)
        adapters = []
        if (parsed and lans is None) or local_addresses is None:
            try:
                adapters = ifaddr.get_adapters()
            except OSError as err:
                print(f"Quick Share LAN interface snapshot failed: {type(err).__name__}: {err}", file=sys.stderr)
        if lans is not None:
            resolved = list(lans)
        else:
            resolved = []
            for addr in parsed:
                try:
                    resolved.append((addr, lan_for(addr, adapters)))
                except ValueError:
                    continue
        self.addresses = [addr for addr, _ in resolved]
        self.address = self.addresses[0] if self.addresses else ""
        self.lans = []
        seen_nets = set()
        for addr, net in resolved:
            if net not in seen_nets:
                seen_nets.add(net)
                self.lans.append((addr, net))
        self.advertise_addresses = [addr for addr, _ in self.lans]
        self.local_addresses = (set(local_addresses) if local_addresses is not None else {
            item.ip for adapter in adapters for item in adapter.ips if item.is_IPv4 and isinstance(item.ip, str)
        }) | set(self.addresses)
        self.endpoint_id = endpoint_id if endpoint_id is not None else mdns.stable_endpoint_id()
        self.stop = threading.Event()
        self.looking = threading.Event()
        self.announce_nudge = threading.Event()
        self.lock = threading.Lock()
        self.peers: dict[str, PeerEntry] = {}
        self.bound_lan: list[tuple[str, int]] = []
        self.pending_lan_bwu: dict[str, queue.Queue] = {}
        self.rx = None
        self.tx = None

    @contextmanager
    def _register_lan_waiter(self, peer_id):
        q = queue.Queue(maxsize=2)
        with self.lock:
            self.pending_lan_bwu[peer_id] = q
        try:
            yield q
        finally:
            with self.lock:
                if self.pending_lan_bwu.get(peer_id) is q:
                    self.pending_lan_bwu.pop(peer_id, None)
            while True:
                try:
                    extra_sock, _ = q.get_nowait()
                    extra_sock.close()
                except queue.Empty:
                    break

    def _lan_candidates(self):
        with self.lock:
            return list(self.bound_lan)

    def permitted(self, address):
        try:
            if not self.lans or address in self.local_addresses:
                return False
            ip = ipaddress.IPv4Address(address)
            return any(ip in net and ip not in (net.broadcast_address, net.network_address) for _, net in self.lans)
        except ValueError:
            return False

    def source_for(self, address):
        try:
            ip = ipaddress.IPv4Address(address)
            for local_addr, net in self.lans:
                if ip in net:
                    return local_addr
        except ValueError:
            pass
        return self.address or None

    def filter_discovered(self, found_by_iface):
        merged = {}
        for _, devices in found_by_iface:
            for dev in devices:
                if dev.endpoint_id == self.endpoint_id:
                    continue
                if not self.permitted(dev.address) or not 0 < dev.port <= 65535:
                    continue
                if dev.endpoint_id not in merged:
                    merged[dev.endpoint_id] = dev
        return list(merged.values())

    def _emit_peer_locked(self, key, entry):
        data = dict(id=key, name=entry.device_name, model=model_label(entry.device_type))
        if entry.lan_address:
            data["address"] = entry.lan_address
        emit("peer", **data)

    def record_ble_peer(self, ep_hex, name, device_type, bt_mac, now=None):
        try:
            ep_bytes = bytes.fromhex(ep_hex)
        except ValueError:
            return None
        bt_mac = bt_mac.upper()
        if (len(ep_bytes) != 4 or ep_bytes == self.endpoint_id or
                not re.fullmatch(r"(?:[0-9A-F]{2}:){5}[0-9A-F]{2}", bt_mac) or bt_mac == "00:00:00:00:00:00"):
            return None
        name = peer_name(name)
        if not name:
            return None
        now = time.monotonic() if now is None else now
        key = "qs:" + ep_bytes.hex()
        with self.lock:
            entry = self.peers.get(key)
            if entry is None:
                entry = self.peers[key] = PeerEntry(ep_bytes)
            entry.update_identity(name, device_type)
            entry.bt_mac = bt_mac
            entry.bt_seen = now
            if self.looking.is_set():
                self._emit_peer_locked(key, entry)
        return entry

    def _record_lan_peer_locked(self, dev, now):
        name = peer_name(dev.device_name)
        if not name:
            return None
        key = "qs:" + dev.endpoint_id.hex()
        entry = self.peers.get(key)
        if entry is None:
            entry = self.peers[key] = PeerEntry(dev.endpoint_id)
        entry.update_identity(name, dev.device_type)
        entry.lan_address, entry.lan_port, entry.lan_seen = dev.address, dev.port, now
        if self.looking.is_set():
            self._emit_peer_locked(key, entry)
        return entry

    def _sweep_expired_locked(self, now):
        for key in [k for k, p in self.peers.items() if not p.is_alive(now)]:
            del self.peers[key]
            emit("peer_gone", id=key)

    def _browse_all(self):
        addrs = list(self.advertise_addresses)
        if not addrs:
            time.sleep(3.0)
            return []
        if len(addrs) == 1:
            try:
                return [(addrs[0], discover.browse(3.0, address=addrs[0]))]
            except (OSError, ValueError):
                return None
        results = {}
        errors = []
        def run_one(addr):
            try:
                results[addr] = discover.browse(3.0, address=addr)
            except (OSError, ValueError) as err:
                errors.append(err)
                results[addr] = []
        threads = [threading.Thread(target=run_one, args=(a,), daemon=True) for a in addrs]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
        if len(errors) == len(addrs):
            return None
        return [(a, results.get(a, [])) for a in addrs]

    def discover(self):
        while not self.stop.is_set():
            self.looking.wait()
            if self.stop.is_set():
                break
            try:
                self.local_addresses = all_local_ipv4() | set(self.addresses)
            except OSError:
                pass
            found_by_iface = self._browse_all()
            found = self.filter_discovered(found_by_iface or [])
            now = time.monotonic()
            with self.lock:
                for dev in found:
                    self._record_lan_peer_locked(dev, now)
                self._sweep_expired_locked(now)
            self.stop.wait(1)

    def _register_send_socket(self, job, sock):
        with self.lock:
            if job["cancelled"]:
                raise OSError("Quick Share send cancelled")
            job["socket"] = sock

    def _hotspot_allowed(self, job):
        with self.lock:
            other = self.rx if job is self.tx else self.tx
            declined = "decision" in job and job["decision"].is_set() and not job["accept"]
            return (self.hotspot_proxy is not None and not self.radio_yield.is_set() and
                    not job["cancelled"] and not declined and not (other and not other.get("bluetooth")))

    def _bt_session(self, job, sock, secure, endpoint, peer):
        with self.lock:
            if job["cancelled"]:
                raise ConnectionAbortedError("Quick Share cancelled")
            session = BluetoothSession(
                sock, secure, endpoint, peer, self.hotspot_proxy,
                lambda: self._hotspot_allowed(job),
                lan_candidates_fn=self._lan_candidates,
                lan_waiter_fn=self._register_lan_waiter,
                lan_source_fn=self.source_for,
                prefer_client=self.prefer_hotspot_client.is_set,
            )
            job["bwu"] = session
            return session

    def _send_once(self, job, host, port, files, *, source_address=None, bluetooth=False, on_pin_cb=None, urls=None):
        last_progress = 0.0
        def progress(value):
            nonlocal last_progress
            now = time.monotonic()
            if now - last_progress >= 0.18 or value.bytes_sent == value.total_bytes:
                last_progress = now
                emit("send", id=job["id"], state="sending", done=value.bytes_sent, total=value.total_bytes)

        endpoint_info = mdns.build_endpoint_info(self.name, mdns.ShareTargetType.LAPTOP)
        if not bluetooth:
            if urls:
                return send_urls_lan(host, port, self.endpoint_id, endpoint_info, urls, on_pin=on_pin_cb,
                                     on_progress=progress, on_socket=lambda s: self._register_send_socket(job, s),
                                     source_address=source_address)
            return send.send_files(host, port, self.endpoint_id, endpoint_info, files, on_pin=on_pin_cb,
                                   on_progress=progress, on_socket=lambda s: self._register_send_socket(job, s),
                                   source_address=source_address)
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            _tune_bt_loopback(sock)
            sock.settimeout(60)
            self._register_send_socket(job, sock)
            sock.connect((host, port))
            peer = bytes.fromhex(job["peer"][3:]).decode("ascii") if "peer" in job else ""
            has_lan = bool(self.lans or self.addresses or self._lan_candidates())
            return send_bt(sock, lambda *args: self._bt_session(job, *args), self.endpoint_id, endpoint_info,
                           peer, files, self._hotspot_allowed(job), on_pin_cb, progress, wifi_lan=has_lan, urls=urls)

    def sender(self, job, lan_target, bt_mac, files, urls=None):
        pin_emitted = False
        def handle_pin(p):
            nonlocal pin_emitted
            pin_emitted = True
            emit("pin", id=job["id"], pin=p)

        status = None
        state = "failed"
        emit("qs-transfer-active", id=job["id"])
        try:
            if lan_target is not None:
                lan_addr, lan_port = lan_target
                try:
                    status = self._send_once(
                        job, lan_addr, lan_port, files,
                        source_address=self.source_for(lan_addr),
                        on_pin_cb=handle_pin,
                        urls=urls,
                    )
                except Exception as err:
                    if pin_emitted or job["cancelled"] or not bt_mac or not self.bt_proxy_port:
                        raise
                    print(f"Quick Share LAN connect failed ({type(err).__name__}), falling back to Bluetooth RFCOMM", file=sys.stderr)
            if status is None:
                if not bt_mac or not self.bt_proxy_port:
                    raise OSError("No reachable LAN or Bluetooth target")
                with self.lock:
                    job["bluetooth"] = True
                with open_bt_tunnel(self.bt_proxy_port, bt_mac, lambda s: self._register_send_socket(job, s),
                                    bt_proxy_token=self.bt_proxy_token) as port:
                    status = self._send_once(job, "127.0.0.1", port, files, bluetooth=True, on_pin_cb=handle_pin, urls=urls)
            state = ("sent" if status == send.wf_pb2.ConnectionResponseFrame.Status.ACCEPT else
                     "cancelled" if status in (send.RECEIVER_CANCELED, send.USER_CANCELED) else "declined")
        except Exception as err:
            state = "failed"
            if not job["cancelled"]:
                print(f"Quick Share send: {type(err).__name__}: {err}", file=sys.stderr)
        finally:
            with self.lock:
                state = "cancelled" if job["cancelled"] else state
                self.tx = None
                emit("send", id=job["id"], state=state, reason="Quick Share" if state == "failed" else "")
                if (key := job.get("peer")) and (key not in self.peers or not self.peers[key].is_alive(time.monotonic())):
                    self.peers.pop(key, None)
                    emit("peer_gone", id=key)
                emit("qs-transfer-idle", id=job["id"])

    def incoming(self, sock, sender_hint, timeout_s=25, bluetooth=False, source="unknown", first_frame=None, peer_key=None):
        medium = "BT RFCOMM" if bluetooth else "LAN"
        phase = "handshake"
        job = dict(id="qr:" + uuid.uuid4().hex, socket=sock, decision=threading.Event(), accept=False,
                   cancelled=False, bluetooth=bluetooth, peer=peer_key)
        with self.lock:
            if self.rx is not None:
                print(f"Quick Share {medium} receive rejected ({source}): receiver busy", file=sys.stderr)
                sock.close()
                return
            self.rx = job
        emit("qs-transfer-active", id=job["id"])
        sender = clean_device_name(sender_hint)
        sizes, offered = {}, False
        transport = None

        def set_transport(value):
            nonlocal transport
            transport = value

        def handshake_complete():
            nonlocal phase
            phase = "receive"
            print(f"Quick Share {medium} secure channel established ({source})", file=sys.stderr)

        def offer(files, pin, texts):
            nonlocal offered
            offered = True
            sizes.update((f.payload_id, f.size) for f in files)
            sizes.update((t.payload_id, t.size) for t in texts)
            emit("asked", id=job["id"], sender=sender, model="Quick Share", waits=True,
                 pin=pin, files=[f.name for f in files] + [received_text_name(t) for t in texts], peer=job.get("peer"))
            deadline = time.monotonic() + 45
            while time.monotonic() < deadline and not job["decision"].wait(0.2):
                try:
                    if transport is not None:
                        transport.poll(queued=False)
                        continue
                    if not select.select([sock], [], [], 0)[0] or sock.recv(1, socket.MSG_PEEK):
                        continue
                except (OSError, framing.ConnectionClosedImmediately):
                    pass
                with self.lock:
                    job["cancelled"] = True
                raise ConnectionAbortedError("sender disconnected while awaiting a decision")
            accepted = job["accept"] and not job["cancelled"]
            print(f"Quick Share {medium} offer {'accepted' if accepted else 'declined'} ({source})", file=sys.stderr)
            return accepted
        progress_by_id = {}
        last_progress = 0.0
        def progress(payload_id, size):
            nonlocal last_progress
            progress_by_id[payload_id] = size
            now = time.monotonic()
            if now - last_progress >= 0.18:
                last_progress = now
                emit("incoming", id=job["id"], done=sum(progress_by_id.values()), total=sum(sizes.values()),
                     peer=job.get("peer"))
        try:
            sock.settimeout(timeout_s)
            bt = (lambda *args: self._bt_session(job, *args), self.endpoint_id) if bluetooth else None
            files = receive_on(sock, self.folder, offer, progress, bluetooth=bt, first_frame=first_frame,
                               poll_offer=set_transport, on_handshake=handshake_complete)
            if files is not None:
                emit("stored", id=job["id"], folder=str(self.folder), names=[f.name for f in files])
            elif offered:
                emit("lost", id=job["id"], reason="cancelled" if job["cancelled"] or not job["accept"] else "Quick Share")
        except Exception as err:
            print(f"Quick Share {medium} {phase} ({source}): {type(err).__name__}: {str(err)[:240]}", file=sys.stderr)
            if offered:
                emit("lost", id=job["id"], reason="cancelled" if job["cancelled"] else "Quick Share")
        finally:
            sock.close()
            with self.lock:
                if self.rx is job:
                    self.rx = None
                emit("qs-transfer-idle", id=job["id"])

    def handle_lan_tcp(self, sock, address, port, local_addr):
        source = f"{address}:{port}"
        print(f"Quick Share LAN accepted ({source}, local={local_addr})", file=sys.stderr)
        try:
            _tune_lan_socket(sock)
            sock.settimeout(10)
            first_raw = framing.recv_frame(sock)
            first_v1 = parse_v1(first_raw)
        except Exception as err:
            print(f"Quick Share LAN ingress ({source}): {type(err).__name__}: {str(err)[:160]}", file=sys.stderr)
            sock.close()
            return

        if (first_v1.type == V1.BANDWIDTH_UPGRADE_NEGOTIATION and
                first_v1.bandwidth_upgrade_negotiation.event_type == BWU.CLIENT_INTRODUCTION):
            intro = first_v1.bandwidth_upgrade_negotiation.client_introduction
            waiter = None
            with self.lock:
                for key_id in (intro.endpoint_id, intro.last_endpoint_id):
                    if key_id and (waiter := self.pending_lan_bwu.get(key_id)) is not None:
                        break
            if waiter is not None:
                try:
                    waiter.put_nowait((sock, first_v1))
                    return
                except queue.Full:
                    pass
            print(f"Quick Share WIFI_LAN BWU rejected ({source}): no matching session for {intro.endpoint_id!r}",
                  file=sys.stderr)
            sock.close()
            return

        if not self.permitted(address):
            print(f"Quick Share LAN receive rejected ({source}): address outside eligible subnet", file=sys.stderr)
            sock.close()
            return
        with self.lock:
            match = next(((k, p) for k, p in self.peers.items() if p.lan_address == address), None)
            peer_key = match[0] if match else None
            sender = match[1].device_name if match else "Quick Share"
        self.incoming(sock, sender, source=source, first_frame=first_raw, peer_key=peer_key)

    def incoming_bt(self, sock):
        print("Quick Share BT worker connection accepted", file=sys.stderr)
        _tune_bt_loopback(sock)
        try:
            sock.settimeout(10)
            meta = json.loads(_readline_ascii(sock))
            if not isinstance(meta, dict):
                raise ValueError("expected BT bridge metadata object")
            if self.bt_proxy_token and not hmac.compare_digest(str(meta.get("token") or ""), self.bt_proxy_token):
                raise ValueError("unauthorized BT bridge token")
            bt_mac = str(meta.get("bt_mac") or "").upper()
            if bt_mac and not re.fullmatch(r"(?:[0-9A-F]{2}:){5}[0-9A-F]{2}", bt_mac):
                raise ValueError("invalid BT bridge MAC")
        except Exception as err:
            print(f"Quick Share BT bridge header: {type(err).__name__}: {str(err)[:240]}", file=sys.stderr)
            sock.close()
            return
        with self.lock:
            match = next(
                ((k, p) for k, p in self.peers.items() if bt_mac and p.bt_mac == bt_mac),
                None,
            )
            peer_key = match[0] if match else None
            sender = match[1].device_name if match else "Quick Share"
        self.incoming(sock, sender, timeout_s=60, bluetooth=True, source=bt_mac or "unknown", peer_key=peer_key)

    @staticmethod
    def cancel(job):
        job["cancelled"] = True
        if "decision" in job:
            job["decision"].set()
            if not job["accept"]:
                return  # An open offer can answer with a protocol-level decline.
        if (session := job.get("bwu")) is not None:
            session.cancel()
        sock = job.get("socket")
        if sock is not None:
            _shutdown(sock)
            sock.close()

    def commands(self):
        stop_reason = "parent stdin closed"
        try:
            for line in sys.stdin:
                try:
                    cmd = json.loads(line)
                    if not isinstance(cmd, dict):
                        continue
                    action = cmd.get("do")
                    key = cmd.get("id")
                    if action == "look":
                        if cmd.get("on"):
                            was_looking = self.looking.is_set()
                            self.looking.set()
                            if not was_looking:
                                self.announce_nudge.set()
                                with self.lock:
                                    now = time.monotonic()
                                    self._sweep_expired_locked(now)
                                    for pkey, p in self.peers.items():
                                        self._emit_peer_locked(pkey, p)
                        else:
                            self.looking.clear()
                    elif action == "nudge":
                        self.announce_nudge.set()
                    elif action == "radio_yield":
                        if cmd.get("on"):
                            self.radio_yield.set()
                        else:
                            self.radio_yield.clear()
                    elif action == "prefer_hotspot_client":
                        if cmd.get("on"):
                            self.prefer_hotspot_client.set()
                        else:
                            self.prefer_hotspot_client.clear()
                    elif action == "ble_peer":
                        self.record_ble_peer(
                            str(cmd.get("endpoint_id") or ""),
                            str(cmd.get("name") or ""),
                            int(cmd.get("type") or 1),
                            str(cmd.get("bt_mac") or ""),
                        )
                    elif action == "answer":
                        with self.lock:
                            if self.rx and self.rx["id"] == key and not self.rx["decision"].is_set():
                                self.rx["accept"] = cmd.get("accept") is True
                                self.rx["decision"].set()
                    elif action == "cancel":
                        with self.lock:
                            for job in (self.rx, self.tx):
                                if job and job["id"] == key:
                                    self.cancel(job)
                    elif action == "send" and isinstance(key, str):
                        raw_urls = [str(u).strip() for u in (cmd.get("urls") or []) if str(u).strip()]
                        files = [] if raw_urls else [Path(x) for x in cmd.get("files", [])]
                        now = time.monotonic()
                        with self.lock:
                            entry = self.peers.get(cmd.get("peer"))
                            valid_payload = (
                                (0 < len(raw_urls) <= MAX_FILES and all(is_web_url(u) for u in raw_urls))
                                if raw_urls else
                                (0 < len(files) <= MAX_FILES and all(f.is_file() for f in files))
                            )
                            if self.tx is not None or entry is None or not entry.is_alive(now) or not valid_payload:
                                emit("send", id=key, state="failed", reason="Quick Share")
                                continue
                            lan_target = (entry.lan_address, entry.lan_port) if entry.has_fresh_lan(now) else None
                            bt_mac = entry.bt_mac if entry.has_fresh_bt(now) else ""
                            self.tx = dict(id=key, peer=cmd.get("peer"), cancelled=False)
                            threading.Thread(target=self.sender, args=(self.tx, lan_target, bt_mac, files, raw_urls or None), daemon=True).start()
                    elif action == "quit":
                        stop_reason = "parent requested shutdown"
                        break
                except (TypeError, ValueError, OSError):
                    continue
        finally:
            print(f"Quick Share worker stopping ({stop_reason})", file=sys.stderr)
            self.stop.set()
            self.looking.set()
            self.announce_nudge.set()
            with self.lock:
                for job in (self.rx, self.tx):
                    if job is not None:
                        self.cancel(job)

    def _reannounce(self, advertisers):
        if not advertisers:
            return
        infos = [(adv, adv._build_service_info()) for adv in advertisers]
        def broadcast():
            for adv, info in infos:
                try:
                    adv._zeroconf.update_service(info)
                except Exception:
                    pass
        burst = list(BURST_DELAYS_S)
        while not self.stop.is_set():
            if self.announce_nudge.is_set():
                self.announce_nudge.clear()
                burst = list(BURST_DELAYS_S)
            if burst:
                delay = burst.pop(0)
                if delay > 0 and self.stop.wait(delay):
                    break
                broadcast()
                continue
            interval = LOOKING_REANNOUNCE_S if self.looking.is_set() else IDLE_REANNOUNCE_S
            if not self.announce_nudge.wait(interval) and not self.stop.is_set():
                broadcast()

    def run(self):
        self.folder.mkdir(parents=True, exist_ok=True)
        listeners = []
        bound = set()
        sel = selectors.DefaultSelector()
        try:
            bt_listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
            bt_listener.bind(("127.0.0.1", 0))
            bt_listener.listen(5)
            bt_listener.setblocking(False)
            bt_rx_port = bt_listener.getsockname()[1]
            sel.register(bt_listener, selectors.EVENT_READ, "bt")
            listeners.append(bt_listener)

            for addr in self.addresses:
                s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                try:
                    if hasattr(socket, "SO_EXCLUSIVEADDRUSE"):
                        s.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
                    s.bind((addr, PORT))
                    s.listen(5)
                    s.setblocking(False)
                    sel.register(s, selectors.EVENT_READ, addr)
                    listeners.append(s)
                    bound.add(addr)
                except OSError as err:
                    s.close()
                    print(f"Quick Share listen {addr}: {type(err).__name__}", file=sys.stderr)

            with self.lock:
                self.bound_lan = [(a, PORT) for a in self.addresses if a in bound]
            self.advertise_addresses = [a for a in self.advertise_addresses if a in bound]
            print(f"Quick Share worker listening (LAN={','.join(sorted(bound)) or 'none'}, BT={bt_rx_port})",
                  file=sys.stderr)
            emit("qs-bt-ready", port=bt_rx_port, endpoint_id=self.endpoint_id.hex())
            advertisers = []
            try:
                for addr in self.advertise_addresses:
                    adv = None
                    try:
                        adv = server._Advertiser(self.name, PORT, addr)
                        adv._zeroconf.register_service(adv._build_service_info(), allow_name_change=False)
                        advertisers.append(adv)
                    except Exception as err:
                        if adv is not None:
                            try:
                                adv.stop()
                            except Exception:
                                pass
                        print(f"Quick Share advertise {addr}: {type(err).__name__}", file=sys.stderr)
                threading.Thread(target=self._reannounce, args=(advertisers,), daemon=True).start()
                threading.Thread(target=self.commands, daemon=True).start()
                threading.Thread(target=self.discover, daemon=True).start()
                while not self.stop.is_set():
                    for key, _ in sel.select(timeout=0.5):
                        try:
                            sock, (address, port) = key.fileobj.accept()
                        except OSError as err:
                            print(f"Quick Share listener accept ({key.data}): {type(err).__name__}: {err}", file=sys.stderr)
                            continue
                        sock.setblocking(True)
                        if key.data == "bt":
                            threading.Thread(target=self.incoming_bt, args=(sock,), daemon=True).start()
                        else:
                            threading.Thread(target=self.handle_lan_tcp, args=(sock, address, port, key.data),
                                             daemon=True).start()
            finally:
                for adv in advertisers:
                    try:
                        adv.stop()
                    except Exception:
                        pass
        finally:
            sel.close()
            for s in listeners:
                try:
                    s.close()
                except OSError:
                    pass


def self_test():
    from types import SimpleNamespace
    import subprocess
    from contextlib import redirect_stderr
    from io import StringIO
    from unittest.mock import patch

    assert safe_name("picture.png") == "picture.png"
    assert safe_name("CON") == "_CON"
    assert safe_name("file. ") == "file"
    assert safe_name("a:b") == "a_b"
    assert safe_name("ConOut$.txt") == "_ConOut$.txt"
    assert parse_addresses("192.168.8.233, 192.168.8.231, 192.168.8.233") == ["192.168.8.233", "192.168.8.231"]
    assert parse_addresses(None) == []

    def check_connection_response(**fields):
        accept_connection_response(parse_v1(offline(V1.CONNECTION_RESPONSE,
            connection_response=OFF.ConnectionResponseFrame(**fields))))

    check_connection_response(status=0)
    check_connection_response(response=OFF.ConnectionResponseFrame.ACCEPT, status=9)
    for fields in (dict(status=9), dict(response=OFF.ConnectionResponseFrame.REJECT, status=0)):
        try:
            check_connection_response(**fields)
        except framing.FrameError:
            pass
        else:
            raise AssertionError("accepted a rejected Nearby connection")
    print("PASS Nearby modern ConnectionResponse precedence and legacy status fallback")

    # 1. Zero-LAN Bluetooth-only mode
    w_bt = Worker("LAPTOP-BT", None, Path(tempfile.gettempdir()), bt_proxy_port=12345, local_addresses=set(), lans=[], endpoint_id=b"SELF")
    assert w_bt.addresses == [] and w_bt.advertise_addresses == []
    assert not w_bt.permitted("192.168.8.50")
    assert w_bt.record_ble_peer(b"SELF".hex(), "Self", 3, "AA:BB:CC:DD:EE:FF") is None
    peer_id = b"PHN9".hex()
    assert w_bt.record_ble_peer(peer_id, "(unnamed device)", 1, "") is None
    assert w_bt.record_ble_peer(peer_id, "", 1, "11:22:33:44:55:66") is None
    assert w_bt.record_ble_peer(peer_id, "Pixel 9", 1, "") is None
    assert not w_bt.peers
    ble_entry = w_bt.record_ble_peer(peer_id, "Pixel 9", 1, "11:22:33:44:55:66", now=10)
    assert ble_entry is not None and ble_entry.device_name == "Pixel 9" and ble_entry.bt_mac == "11:22:33:44:55:66"
    assert w_bt.record_ble_peer(peer_id, "", 2, "", now=11) is None
    assert w_bt.record_ble_peer(peer_id, "(unnamed device)", 2, "AA:BB:CC:DD:EE:FF", now=11) is None
    assert w_bt.record_ble_peer(peer_id, "", 2, "11:22:33:44:55:66", now=12) is None
    assert ble_entry.bt_seen == 10 and ble_entry.device_name == "Pixel 9" and ble_entry.device_type == 1
    print("PASS BLE visibility filtering (non-Everyone ignored)")

    # 2. Multi-NIC + self-filter
    w = Worker(
        "LAPTOP-TEST",
        "192.168.8.233,192.168.8.231,10.0.0.5",
        Path(tempfile.gettempdir()),
        local_addresses={"192.168.8.233", "192.168.8.231", "192.168.8.234", "10.0.0.5"},
        lans=[
            ("192.168.8.233", ipaddress.IPv4Network("192.168.8.0/24")),
            ("192.168.8.231", ipaddress.IPv4Network("192.168.8.0/24")),
            ("10.0.0.5", ipaddress.IPv4Network("10.0.0.0/24")),
        ],
        endpoint_id=b"SELF",
    )
    assert w.advertise_addresses == ["192.168.8.233", "10.0.0.5"]
    assert not w.permitted("192.168.8.233")
    assert not w.permitted("192.168.8.231")
    assert not w.permitted("192.168.8.234")
    assert w.permitted("192.168.8.50") and w.permitted("10.0.0.99")
    assert w.source_for("192.168.8.50") == "192.168.8.233"
    assert w.source_for("10.0.0.99") == "10.0.0.5"
    self_dev = discover.DiscoveredDevice(b"SELF", "LAPTOP-TEST", mdns.ShareTargetType.LAPTOP, "192.168.8.50", 53318)
    other_local = discover.DiscoveredDevice(b"ON0R", "LAPTOP-TEST", mdns.ShareTargetType.LAPTOP, "192.168.8.231", 53615)
    phone_eth = discover.DiscoveredDevice(b"PHN1", "Pixel", mdns.ShareTargetType.PHONE, "192.168.8.88", 41234)
    phone_dup = discover.DiscoveredDevice(b"PHN1", "Pixel", mdns.ShareTargetType.PHONE, "10.0.0.88", 41234)
    phone_alt = discover.DiscoveredDevice(b"PHN2", "Galaxy", mdns.ShareTargetType.PHONE, "10.0.0.77", 41235)
    filtered = w.filter_discovered([("192.168.8.233", [self_dev, other_local, phone_eth]), ("10.0.0.5", [phone_dup, phone_alt])])
    assert [(d.endpoint_id, d.address) for d in filtered] == [(b"PHN1", "192.168.8.88"), (b"PHN2", "10.0.0.77")]
    phone_id = phone_eth.endpoint_id.hex()
    private_lan = discover.DiscoveredDevice(b"PRIV", "(unnamed device)", mdns.ShareTargetType.PHONE, "192.168.8.99", 41239)
    with w.lock:
        assert w._record_lan_peer_locked(private_lan, 10) is None
        assert "qs:" + b"PRIV".hex() not in w.peers
        w._record_lan_peer_locked(phone_eth, 10)
    merged = w.record_ble_peer(phone_id, "Pixel", 1, "11:22:33:44:55:66", now=11)
    unnamed_lan = discover.DiscoveredDevice(b"PHN1", "(unnamed device)", mdns.ShareTargetType.UNKNOWN, "192.168.8.88", 41234)
    with w.lock:
        assert w._record_lan_peer_locked(unnamed_lan, 12) is None
    assert merged.device_name == "Pixel" and merged.bt_mac == "11:22:33:44:55:66" and merged.device_type == 1
    assert merged.lan_seen == 10
    assert merged.has_fresh_lan(25) and merged.has_fresh_bt(25)
    assert not merged.has_fresh_lan(27) and merged.has_fresh_bt(27)
    assert not merged.is_alive(32)
    print("PASS multi-NIC self-filter and LAN/Bluetooth merge")

    # 3. Encrypted loopback + simulated Bluetooth RFCOMM proxy tunnel transfer
    with tempfile.TemporaryDirectory() as d:
        base = Path(d)
        with patch.object(ifaddr, "get_adapters", side_effect=OSError("fixture NIC changed")), redirect_stderr(StringIO()) as log:
            transient = Worker("PC-RX", "192.0.2.14", base, endpoint_id=b"RECV")
        assert not transient.addresses and "Quick Share LAN interface snapshot failed" in log.getvalue()
        print("PASS transient network enumeration preserves Bluetooth-only startup")

        for ingress in ("bt-header", "bt-unauth", "bt-handshake", "lan-handshake"):
            client, worker_socket = socket.socketpair()
            with client, worker_socket, redirect_stderr(StringIO()) as log, patch(f"{__name__}.emit") as events:
                transient = Worker("PC-RX", None, base, bt_proxy_token="secret-tok" if ingress == "bt-unauth" else "",
                                   local_addresses=set(), lans=[], endpoint_id=b"RECV")
                if ingress == "bt-header":
                    client.sendall(b"not a bridge header\n")
                    transient.incoming_bt(worker_socket)
                    assert "BT worker connection accepted" in log.getvalue() and "BT bridge header" in log.getvalue()
                elif ingress == "bt-unauth":
                    client.sendall(b'{"bt_mac":"60:B4:A2:04:7F:4D","token":"wrong"}\n')
                    transient.incoming_bt(worker_socket)
                    assert "unauthorized BT bridge token" in log.getvalue()
                elif ingress == "bt-handshake":
                    client.sendall(b'{"bt_mac":"60:B4:A2:04:7F:4D"}\n')
                    framing.send_frame(client, offline(V1.KEEP_ALIVE))
                    transient.incoming_bt(worker_socket)
                    assert "BT RFCOMM handshake (60:B4:A2:04:7F:4D)" in log.getvalue()
                else:
                    framing.send_frame(client, offline(V1.KEEP_ALIVE))
                    transient.incoming(worker_socket, "", source="fixture")
                    assert "LAN handshake (fixture)" in log.getvalue()
                assert not any(call.args[0] == "asked" for call in events.call_args_list)
                assert transient.rx is None and worker_socket.fileno() == -1
        print("PASS pre-offer LAN, RFCOMM and bridge-header error diagnostics")

        f = base / "sample.txt"
        f.write_bytes(b"windrop quick share fixture" * 8192)
        extra = base / "extra"
        extra.mkdir()
        duplicate = extra / f.name
        duplicate.write_bytes(b"second file with the same name")
        target = base / "received"
        target.mkdir()
        existing = target / f.name
        existing.write_bytes(b"existing file")

        def transfer_bt_tunnel(outcome, try_lan=False, bwu=None):
            events, errors, trace, requests = [], [], [], []
            mac = "AA:BB:CC:DD:EE:FF"
            token = "fixture-token"
            candidate_sockets = set()
            current = threading.local()
            send_sequences, receive_sequences = {}, {}
            real_open = HotspotProxy.open
            real_send = framing.send_frame
            real_encrypt = SecureChannel.encrypt
            real_decrypt = SecureChannel.decrypt
            real_offer = BluetoothSession.offer_hotspot

            def track_open(proxy, sock, role, path):
                candidate_sockets.add(sock)
                return real_open(proxy, sock, role, path)

            def track_encrypt(channel, raw):
                encrypted = real_encrypt(channel, raw)
                send_sequences[encrypted] = channel.server_seq
                current.encrypted = (encrypted, parse_v1(raw))
                return encrypted

            def track_decrypt(channel, encrypted):
                plain = real_decrypt(channel, encrypted)
                seq = send_sequences.pop(encrypted)
                assert seq == receive_sequences.get(channel.recv_hmac_key, 0) + 1
                receive_sequences[channel.recv_hmac_key] = seq
                return plain

            def inspect_frame(sock, raw):
                encrypted, frame = getattr(current, "encrypted", (None, None))
                if encrypted != raw:
                    try:
                        frame = parse_v1(raw)
                    except (DecodeError, framing.FrameError):
                        frame = None  # UKEY2
                if frame is not None:
                    lane = "hotspot" if sock in candidate_sockets else "prior"
                    is_secure = encrypted == raw
                    if frame.type == V1.BANDWIDTH_UPGRADE_NEGOTIATION:
                        trace.append((lane, is_secure, frame.bandwidth_upgrade_negotiation.event_type))
                        if bwu == "invalid-ack" and lane == "hotspot" and not is_secure and trace[-1][2] == BWU.CLIENT_INTRODUCTION_ACK:
                            return real_send(sock, offline(V1.KEEP_ALIVE, keep_alive=OFF.KeepAliveFrame()))
                    elif frame.type == V1.PAYLOAD_TRANSFER and frame.payload_transfer.payload_header.type == WIRE.PayloadHeader.FILE:
                        trace.append((lane, is_secure, "file", len(frame.payload_transfer.payload_chunk.body)))
                    elif frame.type in (V1.CONNECTION_REQUEST, V1.CONNECTION_RESPONSE, V1.DISCONNECTION):
                        trace.append((lane, is_secure, frame.type, frame))
                return real_send(sock, raw)

            def switch_role(session, request):
                return real_offer(session, request)

            def proxy_reply(conn, **message):
                conn.sendall(json.dumps(message).encode("ascii") + b"\n")

            def wait_closed(conn):
                assert conn.recv(1) == b"", "worker did not release its hotspot lease"

            def hotspot_loop(proxy, worker):
                expected_calls = 2 if (bwu == "delegate-fallback" and worker is tx) else 1
                for call_idx in range(expected_calls):
                    conn, _ = proxy.accept()
                    with conn:
                        conn.settimeout(6)
                        request = json.loads(_readline_ascii(conn, 8192))
                        requests.append(request["role"])
                        assert request["token"] == token
                        if request["role"] == "host":
                            if bwu == "host-fail" or (bwu == "delegate-fallback" and worker is tx and call_idx == 0):
                                proxy_reply(conn, state="error", reason="fixture SoftAP start failed")
                                wait_closed(conn)
                                continue
                            with socket.socket() as ap:
                                ap.bind(("127.0.0.1", 0))
                                ap.listen(1)
                                proxy_reply(conn, state="ready", credentials=dict(
                                    ssid="DIRECT-AB-Fixture", password="12345678", frequency=-1,
                                    candidates=[dict(address="127.0.0.1", port=ap.getsockname()[1])]))
                                readable = select.select([conn, ap], [], [], 6)[0]
                                assert readable, "listener not released"
                                if conn in readable:
                                    wait_closed(conn)
                                    return
                                peer, _ = ap.accept()
                        else:
                            info = request["credentials"]
                            assert info["ssid"] == "DIRECT-AB-Fixture" and info["password"] == "12345678"
                            [candidate] = info["candidates"]
                            assert candidate["address"] == "127.0.0.1" and info["frequency"] == -1
                            if bwu == "cancel-setup":
                                with worker.lock:
                                    worker.cancel(worker.tx)
                                wait_closed(conn)
                                return
                            if bwu == "join-fail":
                                proxy_reply(conn, state="error", reason="fixture WLAN association failed")
                                wait_closed(conn)
                                return
                            if bwu == "timeout":
                                wait_closed(conn)
                                return
                            peer = socket.create_connection((candidate["address"], candidate["port"]), timeout=5)
                        with peer:
                            conn.settimeout(5)
                            peer.settimeout(5)
                            proxy_reply(conn, state="connected")
                            _pump_sockets(conn, peer)

            receiver = Worker("PC-RX", None, target, local_addresses=set(), lans=[], endpoint_id=b"RECV")
            receiver.record_ble_peer(b"SEND".hex(), "Sender", 3, mac)
            with (socket.socket() as fake_proxy, socket.socket() as closed_lan, socket.socket() as bt_rx,
                  socket.socket() as rx_hotspot, socket.socket() as tx_hotspot):
                for listener in (fake_proxy, closed_lan, bt_rx, rx_hotspot, tx_hotspot):
                    listener.bind(("127.0.0.1", 0))
                    listener.settimeout(3)
                fake_proxy.listen(1)
                bt_rx.listen(1)
                tx = Worker("PC-TX", None, base, bt_proxy_port=fake_proxy.getsockname()[1],
                            local_addresses=set(), lans=[], endpoint_id=b"SEND")
                tx.record_ble_peer(b"RECV".hex(), "Receiver", 3, mac)
                job = tx.tx = dict(id="test", peer="qs:" + b"RECV".hex(), cancelled=False)
                if bwu:
                    tx.hotspot_proxy = HotspotProxy(tx_hotspot.getsockname()[1], token)
                    receiver.hotspot_proxy = HotspotProxy(rx_hotspot.getsockname()[1], token)
                    if bwu == "yield":
                        receiver.radio_yield.set()
                        tx.radio_yield.set()
                    if bwu in ("delegate", "delegate-fallback"):
                        receiver.prefer_hotspot_client.set()
                    rx_hotspot.listen(1)
                    tx_hotspot.listen(2)

                def capture(event, **data):
                    events.append((event, data))
                    if event == "asked" and outcome != "cancelled":
                        with receiver.lock:
                            receiver.rx["accept"] = outcome == "sent"
                            receiver.rx["decision"].set()
                    elif event == "asked":
                        with tx.lock:
                            tx.cancel(job)

                def receive_loop():
                    conn, _ = bt_rx.accept()
                    receiver.incoming_bt(conn)

                def proxy_loop():
                    conn, _ = fake_proxy.accept()
                    with conn:
                        conn.settimeout(5)
                        assert _readline_ascii(conn) == f"CONNECT {mac}"
                        with socket.create_connection(bt_rx.getsockname(), timeout=5) as remote:
                            remote.sendall(json.dumps({"bt_mac": mac}).encode("ascii") + b"\n")
                            conn.sendall(b"OK\n")
                            _pump_sockets(conn, remote)

                def thread(fn):
                    def checked():
                        try:
                            fn()
                        except Exception as err:
                            errors.append(err)
                    return threading.Thread(target=checked, daemon=True)

                fallback = closed_lan.getsockname() if try_lan else None
                threads = [thread(receive_loop), thread(proxy_loop),
                           thread(lambda: tx.sender(job, fallback, mac, [f, duplicate]))]
                if bwu and bwu != "yield":
                    if bwu != "host-fail":
                        threads.append(thread(lambda: hotspot_loop(tx_hotspot, tx)))
                    threads.append(thread(lambda: hotspot_loop(rx_hotspot, receiver)))
                with (patch(f"{__name__}.emit", capture),
                      patch.object(HotspotProxy, "open", track_open),
                      patch.object(SecureChannel, "encrypt", track_encrypt),
                      patch.object(SecureChannel, "decrypt", track_decrypt),
                      patch.object(framing, "send_frame", inspect_frame),
                      patch.object(BluetoothSession, "offer_hotspot", switch_role),
                      patch.object(BluetoothSession, "setup_timeout", 1.5 if bwu == "timeout" else 5)):
                    for t in threads:
                        t.start()
                    for t in threads:
                        t.join(8)
                    assert not any(t.is_alive() for t in threads), outcome
                assert not errors and receiver.rx is None and tx.tx is None, errors
                assert any(event == "send" and data["state"] == outcome for event, data in events), (bwu, events)
                if bwu == "cancel-setup":
                    assert "stored" not in [event for event, _ in events] and sorted(requests) == ["host", "join"]
                    return trace
                [asked] = [data for event, data in events if event == "asked"]
                [pin] = [data["pin"] for event, data in events if event == "pin"]
                assert asked["sender"] == "Sender" and asked["pin"] == pin and pin.isdigit()
                assert ("stored" if outcome == "sent" else "lost") in [event for event, _ in events]
                return trace

        transfer_bt_tunnel("declined")
        transfer_bt_tunnel("cancelled")
        assert list(target.iterdir()) == [existing]
        transfer_bt_tunnel("sent", try_lan=True)
        out = [p for p in target.iterdir() if p != existing]
        assert len(out) == 2 and {p.read_bytes() for p in out} == {f.read_bytes(), duplicate.read_bytes()}
        assert existing.read_bytes() == b"existing file"
        print("PASS encrypted bidirectional Bluetooth tunnel, LAN fallback, decline, and transfer cancel")
        for file in out:
            file.unlink()

        orig_hotspot_path = hotspot_path
        def make_unencrypted_hotspot_path(info):
            p = orig_hotspot_path(info)
            p.supports_disabling_encryption = True
            return p

        for scenario in ("upgrade", "unencrypted-join", "delegate", "delegate-fallback", "host-fail", "join-fail",
                         "invalid-ack", "timeout", "yield", "decline", "cancel-setup"):
            outcome = {"decline": "declined", "cancel-setup": "cancelled"}.get(scenario, "sent")
            if scenario == "unencrypted-join":
                with patch(f"{__name__}.hotspot_path", make_unencrypted_hotspot_path):
                    trace = transfer_bt_tunnel(outcome, bwu="upgrade")
            else:
                trace = transfer_bt_tunnel(outcome, bwu=scenario)
            prior_events = [r[2] for r in trace if len(r) == 3 and r[:2] == ("prior", True)]
            hotspot_events = [r[2] for r in trace if len(r) == 3 and r[:2] == ("hotspot", False)]
            [request] = [r[3].connection_request for r in trace
                         if len(r) == 4 and r[2] == V1.CONNECTION_REQUEST]
            assert (OFF.ConnectionRequestFrame.WIFI_HOTSPOT in request.mediums) == (scenario != "yield")
            assert request.medium_metadata.medium_role.support_wifi_hotspot_host == (scenario != "yield")
            assert request.medium_metadata.medium_role.support_wifi_hotspot_client == (scenario != "yield")
            if "supports_5_ghz" in request.medium_metadata.DESCRIPTOR.fields_by_name:
                assert request.medium_metadata.supports_5_ghz == (scenario != "yield")
            chunks = [r for r in trace if len(r) == 4 and r[2] == "file"]
            if scenario in ("upgrade", "unencrypted-join", "delegate", "delegate-fallback", "decline"):
                assert hotspot_events == [BWU.CLIENT_INTRODUCTION, BWU.CLIENT_INTRODUCTION_ACK], trace
                expected_prefix = ([BWU.UPGRADE_PATH_REQUEST] if scenario == "delegate" else
                                   [BWU.UPGRADE_PATH_REQUEST, BWU.UPGRADE_FAILURE] if scenario == "delegate-fallback" else [])
                assert prior_events == expected_prefix + [
                    BWU.UPGRADE_PATH_AVAILABLE, BWU.LAST_WRITE_TO_PRIOR_CHANNEL, BWU.LAST_WRITE_TO_PRIOR_CHANNEL,
                    BWU.SAFE_TO_CLOSE_PRIOR_CHANNEL, BWU.SAFE_TO_CLOSE_PRIOR_CHANNEL], trace
                disconnects = [r for r in trace if len(r) == 4 and r[2] == V1.DISCONNECTION]
                assert len(disconnects) == 2 and all(r[:2] == ("prior", False) for r in disconnects)
                if outcome == "sent":
                    expected_secure = scenario != "unencrypted-join"
                    assert chunks and {r[:2] for r in chunks} == {("hotspot", expected_secure)}, chunks
                    assert max(r[3] for r in chunks) == LAN_CHUNK_SIZE
            elif outcome == "sent":
                if scenario == "invalid-ack":
                    assert hotspot_events == [BWU.CLIENT_INTRODUCTION, BWU.CLIENT_INTRODUCTION_ACK]
                else:
                    assert not hotspot_events
                assert chunks and {r[:2] for r in chunks} == {("prior", True)}
                assert max(r[3] for r in chunks) == BT_CHUNK_SIZE
                if scenario in ("join-fail", "invalid-ack", "timeout"):
                    assert BWU.UPGRADE_PATH_AVAILABLE in prior_events and BWU.UPGRADE_FAILURE in prior_events
                else:
                    assert not prior_events
            out = [p for p in target.iterdir() if p != existing]
            if outcome == "sent":
                assert len(out) == 2 and {p.read_bytes() for p in out} == {f.read_bytes(), duplicate.read_bytes()}
                for file in out:
                    file.unlink()
            else:
                assert not out and not chunks
            print(f"PASS hotspot BWU: {scenario}")

        with socket.socket() as dial_proxy:
            dial_proxy.bind(("127.0.0.1", 0))
            dial_proxy.listen(1)
            dial_proxy.settimeout(5)
            tx = Worker("PC-TX", None, base, bt_proxy_port=dial_proxy.getsockname()[1],
                        local_addresses=set(), lans=[], endpoint_id=b"SEND")
            job = tx.tx = dict(id="dial", cancelled=False)
            with patch(f"{__name__}.emit") as events:
                dial = threading.Thread(target=tx.sender, args=(job, None, "AA:BB:CC:DD:EE:FF", [f]), daemon=True)
                dial.start()
                conn, _ = dial_proxy.accept()
                with conn:
                    conn.settimeout(5)
                    assert _readline_ascii(conn) == "CONNECT AA:BB:CC:DD:EE:FF"
                    with tx.lock:
                        tx.cancel(job)
                    assert conn.recv(1) == b""
                dial.join(5)
                assert not dial.is_alive() and tx.tx is None
                events.assert_any_call("send", id="dial", state="cancelled", reason="")
        print("PASS cancel during RFCOMM dial")

        # A TCP FIN in one direction must still allow data to drain in reverse.
        left, a = socket.socketpair()
        b, right = socket.socketpair()
        with left, a, b, right:
            for sock in (left, a, b, right):
                sock.settimeout(5)
            pump = threading.Thread(target=_pump_sockets, args=(a, b), daemon=True)
            pump.start()
            left.sendall(b"request\n")
            left.shutdown(socket.SHUT_WR)
            assert _readline_ascii(right) == "request" and right.recv(1) == b""
            right.sendall(b"response\n")
            right.shutdown(socket.SHUT_WR)
            assert _readline_ascii(left) == "response" and left.recv(1) == b""
            pump.join(5)
            assert not pump.is_alive()
        print("PASS TCP half-close drains the reverse direction")

        # Encrypted channel tolerates unencrypted KEEP_ALIVE / DISCONNECTION (BaseEndpointChannel::Read parity),
        # while still rejecting unencrypted payload/BWU injection on an encrypted channel.
        s_a, s_b = socket.socketpair()
        with s_a, s_b:
            key32 = b"\x11" * 32
            sec = SecureChannel(encrypt_key=key32, decrypt_key=key32, send_hmac_key=key32, recv_hmac_key=key32)
            sess = BluetoothSession(s_a, sec, b"SEND", "RECV", None, lambda: False)
            ka = sess._decode_v1(offline(V1.KEEP_ALIVE, keep_alive=OFF.KeepAliveFrame(ack=False, seq_num=7)), encrypted=True)
            assert ka.type == V1.KEEP_ALIVE and ka.keep_alive.seq_num == 7
            dc = sess._decode_v1(offline(V1.DISCONNECTION, disconnection=OFF.DisconnectionFrame()), encrypted=True)
            assert dc.type == V1.DISCONNECTION
            try:
                sess._decode_v1(bwu_frame(BWU.LAST_WRITE_TO_PRIOR_CHANNEL), encrypted=True)
                raise AssertionError("unencrypted BWU frame must not be accepted on encrypted channel")
            except SecureFrameError:
                pass
        print("PASS unencrypted KEEP_ALIVE/DISCONNECTION fallback on encrypted channel")

        # End-to-end WIFI_LAN BWU (shared LAN port demux) + WIFI_LAN -> WIFI_HOTSPOT fallback
        try:
            lan_path([("127.0.0.1", 53318)])
            raise AssertionError("loopback WIFI_LAN should be rejected in production")
        except BwuError:
            pass
        for lan_mode in ("lan-upgrade", "lan-fail-to-hotspot"):
            mac = "AA:BB:CC:DD:EE:FF"
            events, errors = [], []
            with socket.socket() as fake_proxy, socket.socket() as bt_rx, socket.socket() as lan_srv, socket.socket() as dead_lan, \
                    socket.socket() as rx_hs, socket.socket() as tx_hs:
                for s in (fake_proxy, bt_rx, lan_srv, dead_lan, rx_hs, tx_hs):
                    s.bind(("127.0.0.1", 0))
                    s.settimeout(5)
                for s in (fake_proxy, bt_rx, lan_srv, rx_hs, tx_hs):
                    s.listen(2)
                dead_port = dead_lan.getsockname()[1]
            with socket.socket() as fake_proxy, socket.socket() as bt_rx, socket.socket() as lan_srv, \
                    socket.socket() as rx_hs, socket.socket() as tx_hs:
                for s in (fake_proxy, bt_rx, lan_srv, rx_hs, tx_hs):
                    s.bind(("127.0.0.1", 0))
                    s.settimeout(5)
                    s.listen(2)
                token = "lan-bwu-tok"
                receiver = Worker("PC-RX", None, target, hotspot_proxy=HotspotProxy(rx_hs.getsockname()[1], token),
                                  local_addresses=set(), lans=[], endpoint_id=b"RECV")
                receiver.bound_lan = [("127.0.0.1", lan_srv.getsockname()[1] if lan_mode == "lan-upgrade" else dead_port)]
                receiver.record_ble_peer(b"SEND".hex(), "Sender", 3, mac)
                tx = Worker("PC-TX", None, base, bt_proxy_port=fake_proxy.getsockname()[1],
                            hotspot_proxy=HotspotProxy(tx_hs.getsockname()[1], token),
                            local_addresses=set(), lans=[], endpoint_id=b"SEND")
                tx.bound_lan = [("127.0.0.1", 53318)]
                job = tx.tx = dict(id="lan-bwu", peer="qs:" + b"RECV".hex(), cancelled=False)

                def on_emit(event, **data):
                    events.append((event, data))
                    if event == "asked":
                        with receiver.lock:
                            receiver.rx["accept"] = True
                            receiver.rx["decision"].set()

                def rx_bt():
                    conn, _ = bt_rx.accept()
                    receiver.incoming_bt(conn)

                def bt_proxy():
                    conn, _ = fake_proxy.accept()
                    with conn:
                        assert _readline_ascii(conn) == f"CONNECT {mac}"
                        with socket.create_connection(bt_rx.getsockname(), timeout=5) as rem:
                            rem.sendall(json.dumps({"bt_mac": mac}).encode("ascii") + b"\n")
                            conn.sendall(b"OK\n")
                            _pump_sockets(conn, rem)

                def lan_accept():
                    conn, (addr, prt) = lan_srv.accept()
                    receiver.handle_lan_tcp(conn, addr, prt, "127.0.0.1")

                hs_pair = {}
                hs_ready = threading.Event()

                def hs_loop(srv_sock):
                    conn, _ = srv_sock.accept()
                    with conn:
                        req = json.loads(_readline_ascii(conn))
                        if req["role"] == "host":
                            with socket.socket() as data_srv:
                                data_srv.bind(("127.0.0.1", 0))
                                data_srv.listen(1)
                                data_srv.settimeout(5)
                                hs_pair["port"] = data_srv.getsockname()[1]
                                hs_ready.set()
                                conn.sendall(json.dumps({"state": "ready", "credentials": {
                                    "ssid": "DIRECT-AB-Test", "password": "pass", "frequency": 5180,
                                    "candidates": [{"address": "127.0.0.1", "port": hs_pair["port"]}],
                                }}).encode("ascii") + b"\n")
                                peer_sock, _ = data_srv.accept()
                                with peer_sock:
                                    conn.sendall(b'{"state":"connected"}\n')
                                    _pump_sockets(conn, peer_sock)
                        else:
                            assert hs_ready.wait(5)
                            with socket.create_connection(("127.0.0.1", hs_pair["port"]), timeout=5) as peer_sock:
                                conn.sendall(b'{"state":"connected"}\n')
                                _pump_sockets(conn, peer_sock)

                t_list = [
                    threading.Thread(target=rx_bt, daemon=True),
                    threading.Thread(target=bt_proxy, daemon=True),
                    threading.Thread(target=tx.sender, args=(job, None, mac, [f]), daemon=True),
                ]
                if lan_mode == "lan-upgrade":
                    t_list.append(threading.Thread(target=lan_accept, daemon=True))
                else:
                    t_list.append(threading.Thread(target=hs_loop, args=(rx_hs,), daemon=True))
                    t_list.append(threading.Thread(target=hs_loop, args=(tx_hs,), daemon=True))

                with (patch(f"{__name__}.emit", on_emit),
                      patch.object(BluetoothSession, "allow_loopback_lan", True),
                      patch.object(BluetoothSession, "lan_dial_timeout", 0.5),
                      redirect_stderr(StringIO()) as log_buf):
                    for t in t_list:
                        t.start()
                    for t in t_list:
                        t.join(8)
                    assert not any(t.is_alive() for t in t_list)
                logs_text = log_buf.getvalue()
                if lan_mode == "lan-upgrade":
                    assert "upgraded to WIFI_LAN (host)" in logs_text and "upgraded to WIFI_LAN (join)" in logs_text, logs_text
                else:
                    assert "WIFI_LAN unavailable" in logs_text and "upgraded to WIFI_HOTSPOT (host, encrypted)" in logs_text, logs_text
                saved = [p for p in target.iterdir() if p != existing]
                assert len(saved) == 1 and saved[0].read_bytes() == f.read_bytes()
                saved[0].unlink()
                print(f"PASS encrypted {lan_mode}")

        # LAN receive must reply to KEEP_ALIVE and reject BWU frames so Android stays on LAN.
        lan_a, lan_b = socket.socketpair()
        lan_received = []
        lan_err = []

        def lan_rx():
            try:
                res = receive_on(lan_a, target, lambda *_: True, lambda *_: None)
                lan_received.append(res)
            except Exception as e:
                lan_err.append(e)

        t_lan = threading.Thread(target=lan_rx, daemon=True)
        t_lan.start()
        try:
            lan_b.settimeout(5)
            framing.send_frame(lan_b, offline(V1.CONNECTION_REQUEST, connection_request=OFF.ConnectionRequestFrame(
                endpoint_id="LAN1", mediums=[OFF.ConnectionRequestFrame.WIFI_LAN])))
            keys = ukey2.run_client_handshake(
                lambda raw: framing.send_frame(lan_b, raw),
                lambda: framing.recv_frame(lan_b),
                lambda raw: framing.send_frame(lan_b, raw),
            ).keys
            ch = SecureChannel(
                encrypt_key=keys.encrypt_key, decrypt_key=keys.decrypt_key,
                send_hmac_key=keys.send_hmac_key, recv_hmac_key=keys.recv_hmac_key,
            )
            accept_connection_response(parse_v1(framing.recv_frame(lan_b)))
            framing.send_frame(lan_b, receive.build_connection_response_accept())
            # Drain receiver's paired-key encryption (2 frames: data + LAST_CHUNK).
            parse_v1(ch.decrypt(framing.recv_frame(lan_b)))
            parse_v1(ch.decrypt(framing.recv_frame(lan_b)))
            # Send KEEP_ALIVE(ack=False, seq_num=7) and expect KEEP_ALIVE(ack=True, seq_num=7).
            framing.send_frame(lan_b, ch.encrypt(offline(V1.KEEP_ALIVE, keep_alive=OFF.KeepAliveFrame(ack=False, seq_num=7))))
            ka = parse_v1(ch.decrypt(framing.recv_frame(lan_b)))
            assert ka.type == V1.KEEP_ALIVE and ka.keep_alive.ack and ka.keep_alive.seq_num == 7
            # Send BWU UPGRADE_PATH_AVAILABLE and expect UPGRADE_FAILURE.
            bwu_req = bwu_frame(BWU.UPGRADE_PATH_AVAILABLE, upgrade_path_info=BWU.UpgradePathInfo(medium=HOTSPOT))
            framing.send_frame(lan_b, ch.encrypt(bwu_req))
            bf = parse_v1(ch.decrypt(framing.recv_frame(lan_b)))
            assert bf.type == V1.BANDWIDTH_UPGRADE_NEGOTIATION and bf.bandwidth_upgrade_negotiation.event_type == BWU.UPGRADE_FAILURE
            # Close cleanly via DISCONNECTION.
            framing.send_frame(lan_b, ch.encrypt(offline(V1.DISCONNECTION)))
        finally:
            lan_b.close()
        t_lan.join(5)
        assert not t_lan.is_alive() and len(lan_err) == 1 and isinstance(lan_err[0], framing.ConnectionClosedImmediately)
        print("PASS LAN receive KEEP_ALIVE ACK, BWU UPGRADE_FAILURE, and DISCONNECTION handling")

        py_flags = ["-I", "-B"] if (Path(__file__).resolve().parent / "quickshare").exists() else ["-B"]
        worker = subprocess.run(
            [sys.executable, *py_flags, str(Path(__file__).resolve()), "--folder", str(target), "--bt-proxy", "1"],
            input='{"do":"quit"}\n', capture_output=True, text=True, timeout=8, check=True,
        )
        ready = json.loads(worker.stdout.splitlines()[0])
        assert ready["event"] == "qs-bt-ready" and ready["port"] > 0
        assert len(bytes.fromhex(ready["endpoint_id"])) == 4
        print("PASS zero-LAN worker startup and Bluetooth listener readiness")

        # Native URL send framing: TextMetadata(type=URL) + BYTES payload.
        assert is_web_url("https://www.apple.com") and is_web_url("http://example.org/a?b=1")
        assert not is_web_url("file:///C:/Windows/win.ini") and not is_web_url("https://example.com bad")
        url_text = "https://www.apple.com/tw/"
        t_item = TextToSend(url_text, url_text.encode("utf-8"), 987654321, 1)
        intro_frames = build_text_introduction_frame([t_item])
        assert len(intro_frames) == 2
        intro_v1 = parse_v1(intro_frames[0])
        assert intro_v1.type == V1.PAYLOAD_TRANSFER
        assert intro_v1.payload_transfer.payload_header.type == WIRE.PayloadHeader.PayloadType.BYTES
        sharing_frame = send.wf_pb2.Frame()
        sharing_frame.ParseFromString(intro_v1.payload_transfer.payload_chunk.body)
        assert sharing_frame.v1.type == send.wf_pb2.V1Frame.FrameType.INTRODUCTION
        assert len(sharing_frame.v1.introduction.file_metadata) == 0
        assert len(sharing_frame.v1.introduction.text_metadata) == 1
        tm = sharing_frame.v1.introduction.text_metadata[0]
        assert tm.type == send.wf_pb2.TextMetadata.Type.URL and tm.text_title == url_text
        assert tm.payload_id == 987654321 and tm.size == len(t_item.data) and tm.id == 1
        pay_frames = build_bytes_payload_frames(t_item.payload_id, t_item.data)
        assert len(pay_frames) == 2
        p0, p1 = parse_v1(pay_frames[0]).payload_transfer, parse_v1(pay_frames[1]).payload_transfer
        assert p0.payload_header.id == 987654321 and p0.payload_header.type == WIRE.PayloadHeader.PayloadType.BYTES
        assert p0.payload_chunk.body == t_item.data and p0.payload_chunk.flags == 0
        assert p1.payload_chunk.body == b"" and p1.payload_chunk.offset == len(t_item.data)
        assert p1.payload_chunk.flags & WIRE.PayloadChunk.LAST_CHUNK
        print("PASS Quick Share native URL TextMetadata + BYTES payload framing")

        for mixed in (False, True):
            with tempfile.TemporaryDirectory(dir=target) as staging, tempfile.TemporaryDirectory(dir=target) as dest:
                meta = send.wf_pb2.TextMetadata
                body = "Hello, 世界".encode("utf-8") if mixed else t_item.data
                offer = send.wf_pb2.IntroductionFrame(text_metadata=[
                    meta(type=meta.Type.TEXT if mixed else meta.Type.URL, payload_id=101, size=len(body)),
                ])
                if mixed:
                    offer.file_metadata.add(name="empty.txt", payload_id=102, size=0)
                rx = BoundedReceive(channel=SimpleNamespace(encrypt=lambda raw: raw), pin="1234",
                                    output_dir=Path(staging), auto_accept=True, channel_send=lambda _: None)
                rx._handle_introduction(offer)
                assert rx._offer_accepted
                for raw in build_bytes_payload_frames(101, body):
                    complete = rx._handle_payload_transfer(parse_v1(raw).payload_transfer)
                if mixed:
                    assert complete is None
                    complete = rx._handle_payload_transfer(WIRE(
                        packet_type=WIRE.PacketType.DATA,
                        payload_header=WIRE.PayloadHeader(id=102, type=WIRE.PayloadHeader.PayloadType.FILE,
                                                         total_size=0),
                        payload_chunk=WIRE.PayloadChunk(flags=WIRE.PayloadChunk.Flags.LAST_CHUNK),
                    ))
                saved = rx.publish_received(Path(dest), complete)
                assert [path.name for path in saved] == (
                    ["empty.txt", "Quick Share text.txt"] if mixed else ["Quick Share link.txt"])
                assert saved[-1].read_bytes() == body
        print("PASS Quick Share receives native URL and mixed file/text offers")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--name", default="windrop")
    p.add_argument("--address", action="append")
    p.add_argument("--folder")
    p.add_argument("--bt-proxy", type=int, default=0)
    p.add_argument("--hotspot-proxy", type=int, default=0)
    p.add_argument("--selftest", action="store_true")
    a = p.parse_args()
    if a.selftest:
        self_test()
    else:
        token = os.environ.pop("WINDROP_QUICKSHARE_HOTSPOT_TOKEN", "")
        bt_token = os.environ.pop("WINDROP_QUICKSHARE_BT_TOKEN", "")
        proxy = HotspotProxy(a.hotspot_proxy, token) if a.hotspot_proxy and token else None
        Worker(a.name, a.address, Path(a.folder).resolve(), bt_proxy_port=a.bt_proxy,
               bt_proxy_token=bt_token, hotspot_proxy=proxy).run()
