# SPDX-License-Identifier: GPL-2.0-only
"""Independent loopback-only ShareMe sender for windrop-xiaomi. Test dependency: cryptography."""
import asyncio
import base64
import hashlib
import json
from pathlib import Path
import secrets
import sys
import tempfile
import urllib.parse

from cryptography.hazmat.decrepit.ciphers.algorithms import TripleDES
from cryptography.hazmat.primitives.ciphers import Cipher, modes
from cryptography.hazmat.primitives.padding import PKCS7

HOST = "127.0.0.1"
ROOT = Path(__file__).resolve().parents[1]
EXE = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "rust/target/debug/windrop-xiaomi.exe"
P = int("ad2da572b49028ecd6e5ac40eeaf0d0a834805ba11e0aaee1357f8177a2190a3", 16)
G = int("5c6a17022bddf71c64b656da3896a97753af89782888653e6491031f19e46b70", 16)


def integer(value):
    b = value.to_bytes((value.bit_length() + 8) // 8, "big")
    return bytes([2, len(b)]) + b


def tlv(tag, data):
    assert len(data) < 128
    return bytes([tag, len(data)]) + data


def key(y):
    alg = tlv(48, bytes.fromhex("06092a864886f70d010301") + tlv(48, integer(P) + integer(G)))
    return base64.b64encode(tlv(48, alg + tlv(3, b"\0" + integer(y)))).decode()


def param(obj):
    return urllib.parse.quote(json.dumps(obj), safe="")


def line(obj):
    return json.dumps(obj).encode() + b"\n"


async def run(exe, root):
    proc = await asyncio.create_subprocess_exec(str(exe), "--address", HOST, "--folder", str(root),
                stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE)

    async def event(*kinds):
        while True:
            obj = json.loads(await proc.stdout.readline())
            if obj["event"] in kinds:
                return obj

    try:
        port = (await event("pairing_ready"))["port"]
        for case in ("accept", "decline", "bad-md5", "short", "oversize", "cancel"):
            body = secrets.token_bytes(262145)
            requests = []
            blocked = asyncio.Event()

            async def download(rx, tx):
                try:
                    uri = await rx.readuntil(b"\r\n\r\n")
                    requests.append(uri)
                    data = b"" if b"/empty " in uri else body
                    tx.write(f"HTTP/1.0 200 OK\r\nContent-Length: {len(data)}\r\n\r\n".encode())
                    if case == "cancel":
                        tx.write(data[:3])
                        await tx.drain()
                        blocked.set()
                        try:
                            await rx.read()
                        except ConnectionResetError:
                            pass  # the cancelled download can close with RST on Windows
                    else:
                        tx.write(data[:-1] if case == "short" else data + (b"!" if case == "oversize" else b""))
                        await tx.drain()
                finally:
                    tx.close()

            async with await asyncio.start_server(download, HOST, 0) as http:
                hp = http.sockets[0].getsockname()[1]
                rx, tx = await asyncio.open_connection(HOST, port)
                private = secrets.randbelow(P - 4) + 2
                tx.write(line({"iq": {"action": "send_pk", "from": "测试手机", "param": param({"pk": key(pow(G, private, P))})}}))
                ack = json.loads(await rx.readline())["iq"]
                assert ack["action"] == "send_pk_ack"
                pk = base64.b64decode(json.loads(urllib.parse.unquote(ack["param"]))["pk"])
                start = 4 + pk[3]
                y = int.from_bytes(pk[start + 5:], "big")
                assert key(y) == base64.b64encode(pk).decode()
                shared = pow(y, private, P).to_bytes(32, "big")
                cipher = Cipher(TripleDES(shared[:8] * 3), modes.ECB())

                def packet(obj):
                    pad, enc = PKCS7(64).padder(), cipher.encryptor()
                    return base64.b64encode(enc.update(pad.update(json.dumps(obj).encode()) + pad.finalize()) + enc.finalize()) + b"\n"

                tx.write(packet({"ping": {"id": 123}}))
                dec, unpad = cipher.decryptor(), PKCS7(64).unpadder()
                msg = dec.update(base64.b64decode(await rx.readline())) + dec.finalize()
                assert json.loads(unpad.update(msg) + unpad.finalize())["pong"]["id"] == 123
                files = [dict(name="测试.bin", sze=len(body), uri=f":{hp}/file",
                              md5="0"*32 if case == "bad-md5" else hashlib.md5(body).hexdigest()),
                         dict(name="empty", sze=0, uri=f"http://{HOST}:{hp}/empty")]
                tx.write(packet({"iq": {"action": "send_files2", "param": param({"list": files})}}))
                ask = await event("asked")
                assert not requests
                proc.stdin.write(line({"do": "answer", "id": ask["id"], "accept": case != "decline"}))
                if case == "cancel":
                    await blocked.wait()
                    proc.stdin.write(line({"do": "cancel", "id": ask["id"]}))
                result = await event("stored", "lost")
                assert result["id"] == ask["id"]
                if case == "accept":
                    assert result["event"] == "stored"
                    assert (root / "测试.bin").read_bytes() == body and (root / "empty").read_bytes() == b""
                    (root / "测试.bin").unlink()
                    (root / "empty").unlink()
                else:
                    assert result["event"] == "lost" and not list(root.iterdir()), result
                    if case == "decline":
                        assert not requests
                tx.close()
                print("PASS ShareMe Python -> Rust:", case, flush=True)
    finally:
        proc.stdin.close()
        try:
            await asyncio.wait_for(proc.wait(), 4)
        except asyncio.TimeoutError:
            proc.kill()
            await proc.wait()
            raise


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as temp:
        asyncio.run(asyncio.wait_for(run(EXE, Path(temp)), 40))
