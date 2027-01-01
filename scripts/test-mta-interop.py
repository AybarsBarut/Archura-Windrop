# SPDX-License-Identifier: GPL-2.0-only
"""Independent MTA v2 loopback peer. Requires aiohttp and cryptography, tests only.
Build: cargo build --locked --manifest-path rust/Cargo.toml -p windrop-mta --example mta_interop
BLE reads and writes cross an anonymous pipe. WSS and HTTPS use real TCP.
"""
import asyncio
import base64
import datetime
import hashlib
import io
import json
from pathlib import Path
import socket
import ssl
import tempfile
import zipfile

from aiohttp import ClientSession, web
from cryptography import x509
from cryptography.hazmat.primitives import hashes, padding, serialization as ser
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes

EXE = Path(__file__).resolve().parents[1] / "rust/target/debug/examples/mta_interop.exe"
HOST = "127.0.0.1"
FILES = {"测试文件.txt": "互传".encode(), "empty.bin": b"", "large.dat": bytes(range(256)) * 8193}


def sha(data):
    return hashlib.sha256(data).hexdigest()


def public(key):
    der = key.public_key().public_bytes(ser.Encoding.DER, ser.PublicFormat.SubjectPublicKeyInfo)
    return base64.b64encode(der).decode()


def transform(key, peer, decrypt=False):
    remote = ser.load_der_public_key(base64.b64decode(peer["key"]))
    secret = base64.b64encode(key.exchange(ec.ECDH(), remote))[:16]
    cipher = Cipher(algorithms.AES(secret), modes.CBC(b"0102030405060708"))

    def apply(text):
        if decrypt:
            d, unpad = cipher.decryptor(), padding.PKCS7(128).unpadder()
            return (unpad.update(d.update(base64.b64decode(text)) + d.finalize()) + unpad.finalize()).decode()
        pad, enc = padding.PKCS7(128).padder(), cipher.encryptor()
        return base64.b64encode(enc.update(pad.update(text.encode()) + pad.finalize()) + enc.finalize()).decode()
    return apply


def context(root, key):
    name = x509.Name([x509.NameAttribute(x509.NameOID.COMMON_NAME, "test")])
    now = datetime.datetime.now(datetime.timezone.utc)
    cert = (x509.CertificateBuilder().issuer_name(name).subject_name(name).public_key(key.public_key())
            .serial_number(1).not_valid_before(now - datetime.timedelta(minutes=1))
            .not_valid_after(now + datetime.timedelta(hours=1)).sign(key, hashes.SHA256()))
    pem = root / "test.pem"
    pem.write_bytes(key.private_bytes(ser.Encoding.PEM, ser.PrivateFormat.PKCS8,
                                      ser.NoEncryption()) + cert.public_bytes(ser.Encoding.PEM))
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.load_cert_chain(pem)
    return ctx


def write(proc, obj):
    proc.stdin.write(json.dumps(obj).encode() + b"\n")


async def read(proc):
    return json.loads(await proc.stdout.readline())


async def udp_burst(sock):
    """What ColorOS does: no bandwidth result until packets arrive on port + 1."""
    loop = asyncio.get_running_loop()
    for _ in range(50):
        assert len(await asyncio.wait_for(loop.sock_recv(sock, 2048), 3)) == 1400


async def python_receive(proc, key, accept, phone):
    write(proc, dict(state=0, key=public(key), version="10014", pv=4, isFast=0))
    init, offer = await read(proc), await read(proc)
    decode = transform(key, init, True)
    assert decode(init["device_name"]) == "电脑" and int(decode(init["number"])) == len(FILES)
    assert decode(offer["ip"]) == HOST
    port = int(decode(offer['port']))
    addr = f"{HOST}:{port}"
    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.setblocking(False)
    udp.bind((HOST, port + 1))
    async with ClientSession() as client:
        async with client.ws_connect(f"wss://{addr}/websocket", ssl=False) as ws:
            assert (await ws.receive_str()).startswith("action:0:wlanBandwidth?")
            if phone != "silent":
                await udp_burst(udp)
                await ws.send_str('ack:0:wlanBandwidth?{"speed":"1.23"}')
            assert (await ws.receive_str()).startswith("action:1:versionNegotiation?")
            await ws.send_str('ack:1:versionNegotiation?{"version":1,"threadLimit":1}')
            header, body = (await ws.receive_str()).split("?", 1)
            assert header == "action:2:sendRequest"
            req = json.loads(body)
            task = req["id"]
            assert req["totalSize"] == sum(map(len, FILES.values()))
            if accept:
                if phone != "silent":
                    await ws.send_str("ack:2:sendRequest")
                async with client.get(f"https://{addr}/download?taskId={task}", ssl=False) as resp:
                    assert resp.status == 200
                    with zipfile.ZipFile(io.BytesIO(await resp.read())) as z:
                        assert len(z.namelist()) == len(FILES)
                        for name, data in FILES.items():
                            assert sha(z.read(name)) == sha(data)
            await ws.send_str("action:101:status?" + json.dumps(dict(taskId=task, type=1 if accept else 3)))
            assert (await ws.receive_str()).startswith("ack:101:status")
    udp.close()


async def python_send(proc, key, accept, root, phone):
    done = asyncio.get_running_loop().create_future()
    task = "task01234"
    downloaded = False

    async def websocket(request):
        ws = web.WebSocketResponse()
        await ws.prepare(request)
        try:
            assert (await ws.receive_str()).startswith("ack:0:wlanBandwidth?")
            await ws.send_str('action:1:versionNegotiation?{"versions":[1],"version":1}')
            assert (await ws.receive_str()).startswith("ack:1:versionNegotiation?")
            await ws.send_str("action:2:sendRequest?" + json.dumps(dict(taskId=task,
                              fileName=next(iter(FILES)), fileCount=len(FILES),
                              totalSize=sum(map(len, FILES.values())) + (phone == "chunked"), mimeType="*/*")))
            if accept:
                assert await ws.receive_str() == "ack:2:sendRequest"
            head, body = (await ws.receive_str()).split("?", 1)
            assert head.endswith(":status")
            assert json.loads(body)["type"] == (1 if accept else 3)
            done.set_result(True)
        except Exception as exc:
            done.set_exception(exc)
        return ws

    async def download(request):
        nonlocal downloaded
        assert accept and request.query["taskId"] == task
        buf = io.BytesIO()
        with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_DEFLATED) as z:
            for name, data in FILES.items():
                z.writestr(name, data)
        downloaded = True
        if phone == "chunked":  # OnePlus: no Content-Length
            resp = web.StreamResponse(headers={"Content-Type": "application/zip"})
            resp.enable_chunked_encoding()
            await resp.prepare(request)
            data = buf.getvalue()
            for i in range(0, len(data), 60000):
                await resp.write(data[i:i + 60000])
            await resp.write_eof()
            return resp
        return web.Response(body=buf.getvalue(), content_type="application/zip")

    app = web.Application()
    app.add_routes([web.get("/websocket", websocket), web.get("/download", download)])
    runner = web.AppRunner(app)
    await runner.setup()
    try:
        site = web.TCPSite(runner, HOST, 0, ssl_context=context(root, key))
        await site.start()
        enc = transform(key, await read(proc))
        write(proc, dict(key=public(key), device_name=enc("手机"), number=enc(str(len(FILES))),
                         version=enc("10014"), type=enc("*/*"), pv=4))
        write(proc, dict(wlan="wlan", ip=enc(HOST), port=enc(str(runner.addresses[0][1]))))
        await done
        assert downloaded == accept
        if accept:
            for name, data in FILES.items():
                assert sha((root / "saved" / name).read_bytes()) == sha(data)
        else:
            assert not (root / "saved").exists()
    finally:
        await runner.cleanup()


async def check(role, policy, phone="normal"):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        for name, data in FILES.items():
            (root / name).write_bytes(data)
        proc = await asyncio.create_subprocess_exec(str(EXE), role, policy, str(root / "saved"),
                    *(str(root / name) for name in FILES), stdin=asyncio.subprocess.PIPE,
                    stdout=asyncio.subprocess.PIPE)
        try:
            key = ec.generate_private_key(ec.SECP256R1())
            if role == "send":
                await python_receive(proc, key, policy == "accept", phone)
            else:
                await python_send(proc, key, policy == "accept", root, phone)
            assert await proc.wait() == 0
            print(f"PASS Rust {role} / Python peer: {policy}, {phone}", flush=True)
        finally:
            if proc.returncode is None:
                proc.kill()
                await proc.wait()


async def main():
    for role in ("send", "receive"):
        for policy in ("accept", "decline"):
            await asyncio.wait_for(check(role, policy), 25)
    # A phone that answers neither the bandwidth test nor the request, only downloads.
    await asyncio.wait_for(check("send", "accept", "silent"), 25)
    await asyncio.wait_for(check("receive", "accept", "chunked"), 25)


if __name__ == "__main__":
    asyncio.run(main())
