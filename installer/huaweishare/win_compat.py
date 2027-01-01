# SPDX-License-Identifier: GPL-3.0-only
"""Run anDrop's Huawei Share modules on Windows without editing them.

anDrop (https://github.com/TakeruF/androp, GPL-3.0-only) is written for macOS:
it reaches the phone through /usr/bin/nc, checks the route with /sbin/route,
reads sockets with os.read, opens files with O_NOFOLLOW and renames with
renamex_np. Each of those is replaced here, before its modules are loaded, by
the Windows equivalent; the protocol code itself stays byte for byte upstream.
"""
import errno
import json
import os
import platform
import re
import signal
import socket
import subprocess
import sys
import threading
from pathlib import Path

# Receive listeners use this port range so the firewall opens a range, not
# python.exe (anDrop lets the kernel pick a port).
LISTEN_PORTS = range(38790, 38820)
_applied = False


def identity_path():
    base = os.environ.get('LOCALAPPDATA') or str(Path.home())
    return Path(base) / 'windrop' / 'huawei' / 'identity.pem'


class SocketHandle(int):
    """Selectable Winsock handle with its owning socket for anDrop's fd calls.

    Windows sockets and C runtime file descriptors use separate number spaces.
    An ordinary file descriptor can have the same number as a live socket.
    """
    def __new__(cls, sock):
        handle = super().__new__(cls, sock.fileno())
        handle.socket = sock
        return handle


class NcSocket:
    """What anDrop asks of `/usr/bin/nc -G 3 -w N host port`: a connected TCP
    stream whose stdin and stdout are the socket, with a Popen-like lifetime."""
    pid = None

    def __init__(self, host, port, connect_timeout=3.0):
        self.returncode = None
        self.stdin = self.stdout = self
        # The sender advertises its selected LAN address in the channel handshakes.
        # An automatic Windows route can choose a different source on a multihomed PC.
        local = os.environ.get('WINDROP_HUAWEI_ADDRESS')
        source = (local, 0) if local is not None else None
        try:
            self._sock = socket.create_connection((host, int(port)), timeout=connect_timeout, source_address=source)
            self._sock.settimeout(None)
        except OSError as e:
            # Like nc that could not connect: it has exited, its stdout is at
            # EOF and writing to it breaks the pipe. anDrop reports that itself,
            # as a bare BrokenPipeError (#172: a tablet accepted, then "the
            # computer cancelled"): say why the connection failed, without the address.
            print(f'huawei: connect failed: {type(e).__name__} errno={getattr(e, "errno", None)} '
                  f'target={address_kind(host)} port={port}', file=sys.stderr, flush=True)
            self._sock, other = socket.socketpair()
            other.close()
            self.returncode = 1

    def fileno(self):
        return SocketHandle(self._sock)

    def write(self, data):
        if self.returncode is not None:
            raise BrokenPipeError(32, 'nc has exited')
        self._sock.sendall(data)
        return len(data)

    def read(self, size=-1):
        return self._sock.recv(65536 if size is None or size < 0 else size)

    def flush(self):
        pass

    def poll(self):
        return self.returncode

    def close(self):
        if self.returncode is None:
            self.returncode = 0
            try:
                self._sock.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        try:
            self._sock.close()
        except OSError:
            pass

    terminate = kill = close

    def wait(self, timeout=None):
        return 0 if self.returncode is None else self.returncode


def address_kind(host):
    """What kind of address a peer gave, never the address itself."""
    import ipaddress
    try:
        ip = ipaddress.ip_address(str(host).split('%')[0])
    except ValueError:
        return 'unreadable'
    if ip.is_link_local:
        return f'link-local-ipv{ip.version}'
    if ip.version == 4 and ip in ipaddress.ip_network('100.64.0.0/10'):
        return 'shared-100.64/10'
    if ip.is_private:
        return f'private-ipv{ip.version}'
    return f'public-ipv{ip.version}' if ip.is_global else f'other-ipv{ip.version}'


def _nc_target(args):
    """`nc [-G n] [-w n] host port` -> (host, port); None for any other use."""
    if not args or str(args[0]) != '/usr/bin/nc':
        return None
    rest, i = [str(a) for a in args[1:]], 0
    positional = []
    while i < len(rest):
        if rest[i] in ('-G', '-w'):
            i += 2
            continue
        if rest[i].startswith('-'):
            return None  # e.g. `nc -l`: anDrop's runtime passes TCPListener instead
        positional.append(rest[i])
        i += 1
    return (positional[0], positional[1]) if len(positional) == 2 else None


# The pinned sender records these milestones even when its parent reports only
# BrokenPipeError. Only the milestone and a fixed error category go in the log.
SEND_STEPS = (
    'offer_sent', 'receiver_accepted', 'network_request_sent', 'network_response_received',
    'logical_lan_sent', 'logical_peer_matches_test_phone', 'pc_metadata_sent', 'metadata_ack_sent',
    'lan_port_request_sent', 'lan_port_verified', 'byte_handshake_sent', 'byte_channel_acknowledged',
    'file_channel_request_sent', 'file_channel_acknowledged', 'dfile_settings_sent', 'dfile_settings_verified',
    'file_preview_sent', 'file_preview_ack_verified', 'batch_header_sent', 'file_data_queued',
)
SEND_CAUSES = ('BrokenPipeError', 'ConnectionResetError', 'ConnectionAbortedError', 'TimeoutError',
               'ValueError', 'OSError', 'incomplete_frame_or_timeout', 'receiver_cancelled', 'other')


def send_failure_note(state):
    if not isinstance(state, dict) or state.get('offer_sent') is not True or state.get('dfile_transfer_done_received'):
        return None
    last = next(step for step in reversed(SEND_STEPS) if state.get(step) is True)
    queued = state.get('data_bytes_queued')
    if type(queued) is int and queued > 0:
        last = 'file_data_queued'
    error = state.get('error_type')
    if state.get('status') == 'receiver_declined_or_cancelled':
        if state.get('receiver_accepted') is not True:
            return None
        error = 'receiver_cancelled'
    elif error == 'ValueError' and state.get('error_reason') == 'incomplete frame or response deadline':
        error = 'incomplete_frame_or_timeout'
    if error not in SEND_CAUSES:
        error = 'other'
    return f'huawei: send stopped: last={last} cause={error}'


def log_send_result(path):
    try:
        note = send_failure_note(json.loads(path.read_text(encoding='utf-8')))
        if note:
            print(note, file=sys.stderr, flush=True)
    except (OSError, ValueError):
        pass


def _forward_send_diagnostics(stream):
    # The send helper can also write tracebacks with filenames. Only forward
    # the address-free connect diagnostic and known milestone/cause pairs.
    pattern = re.compile(rb'huawei: connect failed: [A-Za-z]{1,32} errno=(?:-?[0-9]{1,10}|None) '
                         rb'target=(?:(?:link-local|private|public|other)-ipv[46]|shared-100\.64/10|unreadable) '
                         rb'port=[0-9]{1,5}')
    with stream:
        for line in stream:
            line = line.rstrip(b'\r\n')
            match = re.fullmatch(rb'huawei: send stopped: last=([a-z_]+) cause=([A-Za-z_]+)', line)
            if (pattern.fullmatch(line) or
                    (match and match[1].decode('ascii') in SEND_STEPS and match[2].decode('ascii') in SEND_CAUSES)):
                print(line.decode('ascii'), file=sys.stderr, flush=True)


def apply():
    """Idempotent; called by the bridge and by the send worker it starts."""
    global _applied
    if _applied:
        return
    _applied = True
    for name in ('O_NOFOLLOW', 'O_NONBLOCK'):
        if not hasattr(os, name):
            setattr(os, name, 0)
    if not hasattr(os, 'getuid'):
        os.getuid = lambda: 0  # st_uid is 0 for every file on Windows
    if not hasattr(os, 'killpg'):
        os.killpg = lambda pid, sig: os.kill(pid, signal.SIGTERM)

    # anDrop uses POSIX fd operations on nc streams, including set_blocking
    # before its first outgoing DFile batch header. Keep file and pipe calls native.
    read, write, set_blocking = os.read, os.write, os.set_blocking

    def os_read(fd, size):
        if isinstance(fd, SocketHandle):
            return fd.socket.recv(size)
        return read(fd, size)

    def os_write(fd, data):
        if isinstance(fd, SocketHandle):
            return fd.socket.send(data)
        return write(fd, data)

    def os_set_blocking(fd, blocking):
        if isinstance(fd, SocketHandle):
            return fd.socket.setblocking(blocking)
        return set_blocking(fd, blocking)

    os.read, os.write, os.set_blocking = os_read, os_write, os_set_blocking

    # anDrop fsyncs a received file through a read-only handle before hashing
    # it. Windows flushes only handles opened for writing (EBADF otherwise);
    # the writer was closed just before, so the data is already with the OS.
    fsync = os.fsync

    def os_fsync(fd):
        try:
            return fsync(fd)
        except OSError as error:
            if os.name != 'nt' or error.errno != errno.EBADF:
                raise

    os.fsync = os_fsync

    popen, run = subprocess.Popen, subprocess.run
    no_window = getattr(subprocess, 'CREATE_NO_WINDOW', 0)

    # A subclass, not a function: asyncio's Windows support subclasses
    # subprocess.Popen when it is imported.
    class Popen(popen):
        def __new__(cls, args, *rest, **kw):
            target = _nc_target(args)
            if target is not None:
                return NcSocket(*target)  # not a Popen: __init__ is skipped
            return super().__new__(cls)

        def __init__(self, args, *rest, **kw):
            if os.name == 'nt' and not kw.get('creationflags'):
                kw['creationflags'] = no_window  # the worker has no console to share
            send_worker = (isinstance(args, (list, tuple)) and len(args) >= 3 and args[2] == '--huawei-send'
                           and args[0] == sys.executable and Path(args[1]).name == 'engine.py'
                           and kw.get('stderr') == subprocess.DEVNULL)
            if send_worker:
                kw['stderr'] = subprocess.PIPE
            super().__init__(args, *rest, **kw)
            if send_worker:
                threading.Thread(target=_forward_send_diagnostics, args=(self.stderr,), daemon=True).start()

    def Run(args, *rest, **kw):
        if args and str(args[0]) == '/sbin/route':
            # The bridge only ever serves the adapter it was given, which
            # network_routes reports as en0: the route check passes for it.
            return subprocess.CompletedProcess(args, 0, stdout='   interface: en0\n', stderr='')
        return run(args, *rest, **kw)

    subprocess.Popen, subprocess.run = Popen, Run
    # Device information sent during authentication: the values anDrop is
    # tested with, so phones see the same kind of computer they already accept.
    platform.mac_ver = lambda *a: ('15.0', ('', '', ''), 'arm64')


def load_identity_key(path=None):
    """This PC's RSA-2048 Huawei Share identity, kept in the user's profile.
    Like anDrop's: a name phones remember, never a credential for a phone."""
    from cryptography.hazmat.primitives.asymmetric import rsa
    from cryptography.hazmat.primitives.serialization import (Encoding, NoEncryption, PrivateFormat,
                                                              load_pem_private_key)
    path = Path(path) if path else identity_path()
    if path.is_file():
        data = path.read_bytes()
        if len(data) > 8192:
            raise ValueError('identity key must be a small regular file')
        key = load_pem_private_key(data, password=None)
        if not isinstance(key, rsa.RSAPrivateKey) or key.key_size != 2048:
            raise ValueError('identity key must be RSA-2048')
        return key
    key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
    path.parent.mkdir(parents=True, exist_ok=True)
    partial = path.with_name(f'.{path.name}.{os.getpid()}')
    partial.write_bytes(key.private_bytes(Encoding.PEM, PrivateFormat.PKCS8, NoEncryption()))
    try:
        os.link(partial, path)  # fails if another process created it first
    except FileExistsError:
        partial.unlink(missing_ok=True)
        return load_identity_key(path)
    partial.unlink(missing_ok=True)
    return key


def file_identity(info):
    """anDrop compares (dev, ino, size, mtime, ctime) of lstat and fstat to see
    a file change under it. On Windows Python 3.12 lstat's st_ctime is the
    creation time and fstat's the last metadata change, so the same untouched
    file never matched; the other four still catch a change."""
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns


def patch_module(module):
    """Applied to every protocol module anDrop's runtime loads."""
    transfer = getattr(module, 'transfer', None)
    for owner in (module, getattr(module, 'auth', None), getattr(transfer, 'auth', None)):
        if owner is not None and hasattr(owner, 'load_identity_key'):
            owner.load_identity_key = load_identity_key
    if os.name == 'nt':
        for owner in (getattr(module, 'batch_files', None), getattr(transfer, 'batch_files', None)):
            if owner is not None and hasattr(owner, 'identity'):
                owner.identity = file_identity
    return module


def place_exclusive(source, destination):
    """renamex_np(RENAME_EXCL): on Windows os.rename already refuses to replace."""
    os.rename(source, destination)


def patch_runtime(runtime_module):
    """huawei_runtime and huawei_tcp, after import."""
    import huawei_tcp
    upstream = huawei_tcp.TCPListener

    class TCPListener(upstream):
        def fileno(self):
            return SocketHandle(self._connection or self._listener)

        def __init__(self, source):
            self._lock = upstream.__init__.__globals__['threading'].Lock()
            self._connection = None
            self._closed = False
            last = None
            for port in LISTEN_PORTS:
                listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
                try:
                    if hasattr(socket, 'SO_EXCLUSIVEADDRUSE'):
                        listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
                    listener.bind((source, port))
                    listener.listen(1)
                    listener.setblocking(False)
                except OSError as error:
                    listener.close()
                    last = error
                    continue
                self._listener = listener
                self.port = port
                self.stdin = self.stdout = self
                return
            raise last or OSError(errno.EADDRINUSE, 'no free Huawei Share port')

    huawei_tcp.TCPListener = TCPListener
    runtime_module.TCPListener = TCPListener
    runtime_module.place_exclusive = place_exclusive
    runtime_module.IDENTITY = identity_path()
    load = runtime_module.protocol
    runtime_module.protocol = lambda name: patch_module(load(name))
    runtime_module.decode_advertisement = explained(runtime_module.decode_advertisement)


def mismatch_detail(data, host):
    """What a refused discovery record carried, without addresses or names (#146)."""
    import json
    start = data.find(b'\xff{')
    try:
        value = json.loads(data[start + 1:].rstrip(b'\0').decode('utf-8')) if start >= 0 else None
    except (ValueError, UnicodeDecodeError):
        value = None
    if not isinstance(value, dict):
        return 'payload=unreadable'
    ip = value.get('wlanIp')
    same = 'missing' if ip is None else 'same' if ip == host else 'other'
    # The record's field names (never their values): an older Huawei Share,
    # such as HarmonyOS 3's, may name or lay out its fields differently (#146).
    import re
    keys = ','.join(sorted(k for k in value if isinstance(k, str) and re.fullmatch(r'[A-Za-z0-9_]{1,32}', k))[:40])
    return (f"bType={value.get('bType')!r} wlanIp={same} type={value.get('type')!r} "
            f"capabilityBitmap={value.get('capabilityBitmap')!r} mode={value.get('mode')!r} keys={keys}")


def source_detail(host, local):
    """Why a sender's address was refused, without the address (#146): anDrop
    only takes private IPv4 senders on the selected LAN, so a network on
    100.64.0.0/10 or public addresses is refused every 2 s."""
    import ipaddress
    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        return 'source=unreadable'
    kind = ('private' if ip.version == 4 and ip.is_private
            else 'shared-100.64/10' if ip.version == 4 and ip in ipaddress.ip_network('100.64.0.0/10')
            else 'public' if ip.is_global else 'other')
    try:
        inside = ip in local.network
    except (AttributeError, TypeError):
        inside = None
    own = host == getattr(local, 'address', None)
    return f'source={kind} on-selected-lan={inside} own-address={own}'


def explained(decode):
    """anDrop's discovery parser, telling once a minute per sender why a record
    was refused: the runtime logs only "discovery_address ValueError", which
    did not say whether a phone sent another business type or another address
    (#146: refused every 2 s, no device listed)."""
    import time
    told = {}

    def decode_advertisement(data, host, local):
        try:
            return decode(data, host, local)
        except ValueError as error:
            text = str(error)
            # CoAP shape errors carry option numbers and lengths only, no addresses.
            detail = (mismatch_detail(data, host) if 'mismatch' in text
                      else source_detail(host, local) if text.startswith('discovery source')
                      else text[:200] if text.startswith(('unsupported discovery', 'invalid CoAP', 'truncated discovery'))
                      else None)
            if detail:
                now = time.monotonic()
                if now - told.get(host, -1e9) >= 60:
                    told[host] = now
                    print('huawei: discovery record refused: ' + detail, file=sys.stderr, flush=True)
            raise
    return decode_advertisement
