# SPDX-License-Identifier: GPL-3.0-only
"""windrop UI bridge for Huawei Share, built on anDrop's Huawei runtime.

anDrop (https://github.com/TakeruF/androp, GPL-3.0-only, Copyright (c) 2026
anDrop contributors) implements Huawei Share on the LAN: CoAP discovery on
UDP 5684, RSA identity, AES-GCM and DFile transfers. This worker runs its
modules unchanged on Windows (see win_compat.py), carries the UDP datagrams
anDrop's macOS host would, and speaks windrop's JSON-lines protocol on
stdin/stdout - the same events as the Quick Share worker.
"""
import argparse
import asyncio
import base64
import ipaddress
import json
import os
import socket
import sys
import threading
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent
SOURCES = ROOT / 'androp' / 'Sources'
PYDEPS = ROOT.parent / 'pydeps'
# Shared crypto wheels after own folders; never expose sibling worker folders.
for p in (str(PYDEPS), str(ROOT), str(SOURCES)):
    if p not in sys.path:
        sys.path.insert(0, p)

PRINT_LOCK = threading.Lock()
PORT = 5684
MULTICAST = '224.0.0.1'
def use_chinese():
    lang = os.environ.get('WINDROP_LANG')
    if lang:
        return lang.startswith('zh')
    if sys.platform != 'win32':
        return False
    import ctypes
    return ctypes.windll.kernel32.GetUserDefaultUILanguage() & 0x3FF == 0x04


KINDS = ({'phone': '手机', 'tablet': '平板', 'computer': '电脑'} if use_chinese()
         else {'phone': 'phone', 'tablet': 'tablet', 'computer': 'computer'})


def emit(event, **data):
    with PRINT_LOCK:
        print(json.dumps(dict(event=event, protocol='huawei', **data), ensure_ascii=False), flush=True)


def log(text):
    with PRINT_LOCK:
        print(text, file=sys.stderr, flush=True)


class Engine:
    """The part of anDrop's engine its Huawei runtime calls, mapped to windrop."""

    def __init__(self, name, folder):
        self.name, self.destination = name, folder
        self.discovering = False
        self.huawei_enabled = True
        self.session = None
        self.decisions = {}
        self.sends = {}       # runtime session id (hex) -> windrop job id
        self.tasks = {}       # windrop job id -> asyncio task
        self.shown = {}
        self.runtime = None
        self.loop = None

    @property
    def busy(self):
        return self.session is not None

    # --- discovery
    def publish_peers(self):
        now = {}
        if self.discovering and self.runtime is not None:
            for p in self.runtime.visible_peers():
                now['hw:' + p['id']] = p
        for key, p in now.items():
            label = (p.get('name') or 'Huawei')[:90]
            if self.shown.get(key) != label:
                kind = KINDS.get(p.get('kind') or '', '')
                emit('peer', id=key, name=''.join(c for c in label if c.isprintable()) or 'Huawei',
                     model=f"{p.get('brand') or 'Huawei'} {kind}".strip())
        for key in [k for k in self.shown if k not in now]:
            emit('peer_gone', id=key)
        self.shown = {k: (p.get('name') or 'Huawei')[:90] for k, p in now.items()}

    # --- sessions
    def launch(self, coro):
        return asyncio.ensure_future(coro)

    def read_state(self):
        pass

    def start_outgoing(self, session, peer_id):
        return True

    async def reset(self, session):
        if self.session is session:
            self.session = None
        self.sends.pop(session.get('id'), None)

    async def approve_receive(self, session, offer):
        count = max(1, int(session.get('count') or 1))
        future = self.loop.create_future()
        self.decisions[session['id']] = future
        emit('asked', id='hr:' + session['id'], sender=session.get('peer') or 'Huawei',
             model=f"{session.get('brand') or 'Huawei'} {KINDS.get(session.get('kind') or '', '')}".strip(),
             waits=True, total=int(offer.get('totalSize') or 0),
             files=[{'name': '', 'type': ''} for _ in range(min(count, 999))])
        try:
            return bool(await asyncio.wait_for(future, 45))
        except asyncio.TimeoutError:
            return False
        finally:
            self.decisions.pop(session['id'], None)

    def progress(self, session, done, total):
        if session.get('direction') == 'receive':
            emit('incoming', id='hr:' + session['id'], done=int(done), total=int(total))
        elif session.get('id') in self.sends:
            emit('send', id=self.sends[session['id']], state='sending', done=int(done), total=int(total))

    def complete_received_files(self, session, files, count, total):
        emit('stored', id='hr:' + session['id'], folder=str(self.destination),
             names=[Path(f['path']).name for f in files if isinstance(f, dict) and f.get('path')])

    def update(self, session, state, **kw):
        if session.get('direction') == 'receive':
            if state in ('declined', 'cancelled'):
                emit('lost', id='hr:' + session['id'], reason='cancelled')
            elif state == 'failed':
                emit('lost', id='hr:' + session['id'], reason=kw.get('detail') or 'Huawei Share')
            return
        job = self.sends.get(session.get('id'))
        if job is None:
            return
        if state in ('preparing', 'waiting'):
            emit('send', id=job, state='sending', done=0, total=int(kw.get('total') or 0))
        elif state == 'complete':
            emit('send', id=job, state='sent')
        elif state == 'cancelled':
            emit('send', id=job, state='cancelled')
        elif state == 'declined':
            emit('send', id=job, state='declined')
        elif state == 'failed':
            emit('send', id=job, state='failed', reason=kw.get('detail') or 'Huawei Share')


class Datagrams:
    """The UDP 5684 transport anDrop's macOS host provides (HuaweiLANDiscovery.swift)."""

    def __init__(self, address, network, deliver):
        self.address, self.network, self.deliver = address, network, deliver
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
        if hasattr(socket, 'SO_EXCLUSIVEADDRUSE'):
            s.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
        s.bind(('0.0.0.0', PORT))
        try:
            s.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP,
                         socket.inet_aton(MULTICAST) + socket.inet_aton(address))
            s.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(address))
        except OSError as error:
            log(f'huawei: multicast unavailable ({error.__class__.__name__}); unicast and broadcast still work')
        self.sock = s
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        while True:
            try:
                data, (host, port) = self.sock.recvfrom(8193)
            except OSError:
                return
            try:
                ip = ipaddress.ip_address(host)
            except ValueError:
                continue
            if len(data) > 8192 or host == self.address or ip not in self.network:
                continue
            self.deliver({'host': host, 'port': port, 'local': self.address,
                          'data': base64.b64encode(data).decode()})

    def send(self, host, data):
        if host == 'broadcast':
            target = str(self.network.broadcast_address)
        elif host == 'multicast':
            target = MULTICAST
        else:
            try:
                ip = ipaddress.ip_address(host)
            except ValueError:
                return
            if host == self.address or ip not in self.network:
                return
            target = host
        try:
            self.sock.sendto(data, (target, PORT))
        except OSError as error:
            log(f'huawei: send failed ({error.__class__.__name__})')

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass


def network_for(address, prefix):
    return ipaddress.IPv4Network(f'{address}/{prefix}', strict=False)


async def serve(args):
    import win_compat
    win_compat.apply()
    import huawei_runtime
    win_compat.patch_runtime(huawei_runtime)

    network = network_for(args.address, args.prefix)
    os.environ['WINDROP_HUAWEI_ADDRESS'] = args.address
    os.environ['WINDROP_HUAWEI_NETWORK'] = str(network)
    loop = asyncio.get_running_loop()
    engine = Engine(args.name, args.folder)
    engine.loop = loop
    datagrams = None
    discovery = {'on': None}

    def emit_runtime(event, **data):
        if event == 'huawei_datagram':
            if datagrams is not None:
                datagrams.send(data.get('host', ''), base64.b64decode(data.get('data', '')))
        elif event == 'diagnostic':
            log('huawei: ' + ' '.join(f'{k}={v}' for k, v in data.items()))
        elif event == 'huawei_discovery':
            on = bool(data.get('enabled'))
            if discovery['on'] != on:  # reported every second; logged on change
                discovery['on'] = on
                log(f"huawei: discovery {'on' if on else 'off'}")

    runtime = huawei_runtime.HuaweiRuntime(engine, emit_runtime)
    runtime.identity_path = win_compat.identity_path()
    engine.runtime = runtime
    datagrams = Datagrams(args.address, network, lambda obj: loop.call_soon_threadsafe(runtime.datagram, obj))
    run = asyncio.ensure_future(runtime.run())
    quit_event = asyncio.Event()

    def command(cmd):
        kind = cmd.get('do')
        if kind == 'look':
            engine.discovering = bool(cmd.get('on'))
            engine.publish_peers()
        elif kind == 'answer':
            future = engine.decisions.get(str(cmd.get('id', ''))[3:])
            if future is not None and not future.done():
                future.set_result(bool(cmd.get('accept')))
        elif kind == 'cancel':
            job = str(cmd.get('id', ''))
            if job.startswith('hr:'):
                runtime.cancel_receive()
            elif job in engine.tasks:
                engine.tasks[job].cancel()
        elif kind == 'send':
            job, peer = str(cmd.get('id', '')), str(cmd.get('peer', ''))
            files = [str(f) for f in cmd.get('files') or [] if isinstance(f, str)]
            if not job or not peer.startswith('hw:') or not files:
                emit('send', id=job, state='failed', reason='Huawei Share')
                return
            request = str(uuid.uuid4())
            engine.sends[uuid.UUID(request).hex] = job
            label = engine.shown.get(peer, 'Huawei')
            task = asyncio.ensure_future(runtime.send(peer[3:], files, label, request))
            engine.tasks[job] = task
            task.add_done_callback(lambda _t, j=job: engine.tasks.pop(j, None))
        elif kind == 'quit':
            quit_event.set()

    def stdin_reader():
        for line in sys.stdin:
            try:
                cmd = json.loads(line)
            except ValueError:
                continue
            if isinstance(cmd, dict):
                loop.call_soon_threadsafe(command, cmd)
        loop.call_soon_threadsafe(quit_event.set)

    threading.Thread(target=stdin_reader, daemon=True).start()
    await quit_event.wait()
    runtime.cancel()
    run.cancel()
    await asyncio.gather(run, *engine.tasks.values(), return_exceptions=True)
    datagrams.close()


def selftest():
    """Packaging check, no network: anDrop's own runtime check, discovery
    datagrams both ways and a loopback stream through the Windows adapters."""
    import win_compat
    win_compat.apply()
    import huawei_runtime
    win_compat.patch_runtime(huawei_runtime)
    huawei_runtime.runtime_check()
    os.environ['WINDROP_HUAWEI_ADDRESS'] = '192.168.50.10'
    os.environ['WINDROP_HUAWEI_NETWORK'] = '192.168.50.0/24'
    local = huawei_runtime.interfaces()[0]
    packet = huawei_runtime.advertisement('192.168.50.20', 38790, 'A' * 12, 'windrop selftest')
    peer, _, _ = huawei_runtime.decode_advertisement(packet, '192.168.50.20', local)
    assert peer['host'] == '192.168.50.20' and peer['port'] == 38790, peer
    # Simulate two local addresses: the peer must see the one in our LAN handshake.
    os.environ['WINDROP_HUAWEI_ADDRESS'] = '127.0.0.2'
    listener = huawei_runtime.TCPListener('127.0.0.1')
    assert listener.port in win_compat.LISTEN_PORTS
    client = win_compat.NcSocket('127.0.0.1', listener.port)
    import select
    assert select.select([listener.stdout], [], [], 2)[0]
    assert listener.peer_address() == '127.0.0.2'
    # anDrop's outgoing DFile batch switches both streams of nc into nonblocking
    # mode before writing the first header and polling for acknowledgements.
    os.set_blocking(client.stdin.fileno(), False)
    os.set_blocking(client.stdout.fileno(), False)
    assert not client._sock.getblocking()
    try:
        os.read(client.stdout.fileno(), 4)
    except BlockingIOError:
        pass
    else:
        raise AssertionError('empty nonblocking socket should report would-block')
    assert os.write(client.stdin.fileno(), b'ping') == 4
    assert select.select([listener.stdout], [], [], 2)[0]
    assert os.read(listener.stdout.fileno(), 4) == b'ping'
    listener.write(b'pong')
    assert select.select([client.stdout], [], [], 2)[0]
    assert os.read(client.stdout.fileno(), 4) == b'pong'
    client.close(); listener.close()
    # #172: the connect-failure note names the kind of address, never the address.
    assert win_compat.address_kind('192.168.3.7') == 'private-ipv4'
    assert win_compat.address_kind('fe80::1%12') == 'link-local-ipv6'
    assert win_compat.address_kind('100.70.1.2') == 'shared-100.64/10'
    assert win_compat.address_kind('nope') == 'unreadable'
    import contextlib
    import io
    note = 'huawei: connect failed: ConnectionRefusedError errno=10061 target=private-ipv4 port=38790'
    state = dict(offer_sent=True, receiver_accepted=True, network_request_sent=True,
                 error_type='ValueError', error_reason='incomplete frame or response deadline')
    stopped = win_compat.send_failure_note(state)
    assert stopped == 'huawei: send stopped: last=network_request_sent cause=incomplete_frame_or_timeout'
    assert win_compat.send_failure_note(dict(state, dfile_transfer_done_received=True)) is None
    cancelled = dict(state, status='receiver_declined_or_cancelled')
    assert win_compat.send_failure_note(dict(cancelled, receiver_accepted=False)) is None
    assert win_compat.send_failure_note(cancelled).endswith('cause=receiver_cancelled')
    assert 'last=file_data_queued' in win_compat.send_failure_note(dict(state, data_bytes_queued=1024))
    assert win_compat.send_failure_note(dict(state, error_type='private name')).endswith('cause=other')
    with contextlib.redirect_stderr(io.StringIO()) as logged:
        lines = [note, stopped, note + ' at 192.168.3.7', stopped + ' private filename',
                 'huawei: send stopped: last=private cause=ValueError', 'Traceback: private filename']
        win_compat._forward_send_diagnostics(io.BytesIO('\r\n'.join(lines).encode('ascii')))
    assert logged.getvalue().splitlines() == [note, stopped]
    print(json.dumps({'huaweishare_selftest': 'passed'}), flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--address', default='')
    parser.add_argument('--prefix', type=int, default=24)
    parser.add_argument('--name', default='windrop')
    parser.add_argument('--folder', default=str(Path.home() / 'Downloads'))
    parser.add_argument('--selftest', action='store_true')
    args = parser.parse_args()
    if args.selftest:
        selftest()
        return
    if not args.address or not 8 <= args.prefix <= 30:
        parser.error('--address and a sane --prefix are required')
    Path(args.folder).mkdir(parents=True, exist_ok=True)
    asyncio.run(serve(args))


if __name__ == '__main__':
    main()
