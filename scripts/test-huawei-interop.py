# SPDX-License-Identifier: GPL-3.0-only
"""Windows test only. Point --reference at the staged, pinned Python bridge
(folder containing win_compat.py and androp/Sources). No LAN advertisements.
Build with cargo build --manifest-path rust/Cargo.toml -p windrop-huaweishare --example interop.
"""
import argparse
import asyncio
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / 'rust/target/debug/examples/interop.exe'
PY, RS = '127.0.0.1', '127.0.0.2'


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def child_receive(dst, policy):
    import network_routes
    import win_compat
    win_compat.apply()
    import huawei_runtime as hw
    win_compat.patch_runtime(hw)
    spec = importlib.util.spec_from_file_location('bridge', Path(win_compat.__file__).with_name('huaweishare-bridge.py'))
    bridge = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bridge)
    events = []
    bridge.emit = lambda event, **data: events.append(event)
    async def run():
        e = bridge.Engine('Python PC', Path(dst))
        e.loop = asyncio.get_running_loop()
        r = hw.HuaweiRuntime(e, lambda event, **kw: print(event, kw, file=sys.stderr))
        e.runtime, r.loop = r, e.loop
        r.local = network_routes.interfaces()[0]
        await r.open_listener()
        print(r.port, flush=True)
        while not await asyncio.to_thread(r.readable):
            await asyncio.sleep(.02)
        r.peers['rust'] = dict(id='rust', last=time.monotonic(), host=RS, name='Rust PC', kind='computer', brand='Huawei')
        async def approve(session, offer):
            events.append('asked')
            return policy == 'accept'
        e.approve_receive = approve
        await r.receive(r.listener, r.children)
        print('receiver events:', sorted(set(events)), file=sys.stderr)
        if 'asked' not in events or ('stored' if policy == 'accept' else 'lost') not in events:
            raise RuntimeError('missing receiver event')
    asyncio.run(asyncio.wait_for(run(), 60))


def test(ref, base, direction, policy, files):
    label = direction + '-' + policy + '-' + (files[0].stem if len(files)==1 else 'batch')
    dst = base / label
    dst.mkdir()
    state = dst.with_suffix('.json')
    key = base / 'rust.pem'
    source = ref / 'androp/Sources'
    env = dict(os.environ, LOCALAPPDATA=str(base), WINDROP_HUAWEI_ADDRESS=PY,
               WINDROP_HUAWEI_NETWORK='127.0.0.0/8', PYTHONUTF8='1',
               PYTHONPATH=os.pathsep.join(map(str, (source, ref, ref.parent / 'pydeps'))))
    py_send = direction == 'py-rust'
    rx = ([EXE, 'rx', key, policy, dst] if py_send else
          [sys.executable, __file__, 'receive', dst, policy])
    print('START', label, flush=True)
    with subprocess.Popen(rx, stdout=subprocess.PIPE, env=env, text=True) as receiver:
        try:
            port = str(int(receiver.stdout.readline()))
            if py_send:
                tx = [sys.executable, source/'engine.py', '--huawei-send', '--peer-ip', RS, '--port', port,
                      '--network-lan', '--seconds', '18', '--display-name', 'Python PC', '--output', state]
                for file in files:
                    tx.extend(['--send-file', file])
            else:
                tx = [EXE, 'tx', key, policy, port, *files]
            sender = subprocess.run(tx, env=env, stdout=subprocess.PIPE, timeout=55)
            rc = receiver.wait(timeout=40)
            if py_send:
                info = json.loads(state.read_bytes())
                print('Python milestones:', {k: v for k,v in info.items() if v is True or k in
                    ('status','error_type','error_reason')}, flush=True)
                if policy == 'accept' and not info.get('dfile_transfer_done_received'):
                    raise ValueError('no DFile acknowledgement')
                if policy == 'decline' and info.get('status') != 'receiver_declined_or_cancelled':
                    raise ValueError('no decline')
            sender.check_returncode()
            if rc:
                raise ValueError('receiver exit ' + str(rc))
            expected = {f.name:sha(f) for f in files} if policy == 'accept' else {}
            got = {f.name:sha(f) for f in dst.iterdir()}
            if got != expected:
                raise ValueError('destination mismatch: ' + repr(got))
            print('PASS', label, json.dumps(got,ensure_ascii=False), flush=True)
        finally:
            if receiver.poll() is None:
                receiver.kill()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--reference', required=True, type=Path)
    parser.add_argument('--direction', choices=['py-rust','rust-py'])
    parser.add_argument('--smoke', action='store_true')
    args = parser.parse_args()
    failures = []
    with tempfile.TemporaryDirectory(prefix='windrop-hw-interop-') as tmp:
        base = Path(tmp)
        ref = base / 'hw'
        shutil.copytree(args.reference, ref)
        shutil.copytree(args.reference.parent / 'pydeps', base / 'pydeps')
        # Change only our test copy of the Windows interface shim. Keep all
        # upstream framing, cryptography and file-transfer code unchanged.
        routes = ref / 'androp/Sources/network_routes.py'
        with routes.open('a', encoding='utf8') as f:
            f.write("\n\ndef private_ipv4(value):\n    return str(value) in ('127.0.0.1','127.0.0.2')\n")
        paths = [base / x for x in ('test.bin','照片 你好.jpg','empty.txt','large.bin')]
        paths[0].write_bytes(bytes(range(256))*5000)
        paths[1].write_bytes(b'hello'*25)
        paths[2].write_bytes(b'')
        paths[3].write_bytes(bytes(range(256)) * 65536)
        for direction in ([args.direction] if args.direction else ['py-rust','rust-py']):
            cases = [('accept',paths[:1])]
            if not args.smoke:
                cases += [('accept',paths[:3]),('decline',paths[:1]),('accept',paths[3:])]
            for policy, files in cases:
                try:
                    test(ref, base, direction, policy, files)
                except Exception as exc:
                    print('FAIL',direction,policy,len(files),str(exc),flush=True)
                    failures.append((direction,policy,len(files)))
    if failures:
        raise SystemExit(str(failures))


if __name__ == '__main__':
    if sys.argv[1:2] == ['receive']:
        child_receive(*sys.argv[2:])
    else:
        main()
