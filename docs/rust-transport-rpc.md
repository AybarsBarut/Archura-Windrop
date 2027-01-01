# Rust transport RPC

Start `windrop-cli.exe daemon --events` and read stdout continuously as UTF-8 JSON Lines.
Match responses by their top-level `id`. Events may arrive before a response. A transport
starts only after an explicit request, so inspecting settings never starts discovery.
Use one owner for each protocol to avoid port conflicts with the desktop client.

## Commands

Every command takes a `params.protocol` string. Built-ins are `airdrop`, `localsend`,
`quickshare`, `huaweishare`, `mta` and `xiaomi`. For an installed third-party module,
use `plugin:<manifest.id>`. The respective settings switch must be enabled. AirDrop
uses `Discoverable`. A disabled or missing executable returns an error.

| Method | Additional params | Meaning |
| --- | --- | --- |
| `desktop.load` | none | Load the full `settings.json` object (preserving unknown/UI fields); fails on corrupt JSON without overwriting |
| `desktop.save` | `settings` object, optional `folder` string | Atomically merge WPF settings while preserving unknown fields and clearing omitted optional keys (`SaveFolder`, `CustomSaveFolder`, `PluginSettings`) |
| `history.list` | none | Load up to 200 persisted `TransferRecord` entries |
| `history.save` | `items` array | Atomically persist up to 200 `TransferRecord` entries |
| `protocol.start` | optional `folder` string | Request supervised startup |
| `protocol.look` | `on` boolean | Set discovery, restored on worker restart |
| `protocol.yield` | `on` boolean | Yield radio-heavy work (e.g. BLE scanning) while AirDrop is active |
| `protocol.stop` | none | Remove the registration and wait until the worker exits |
| `quickshare.proxy` | `port` (1..65535), `token` (32 hex chars) | Configure the authenticated loopback Bluetooth proxy for Quick Share |
| `quickshare.peer` | `id`, `name`, `mac`, `type` | Report a BLE-discovered Quick Share peer to the worker |
| `transfer.send` | `id`, `peer`, either `files` or `urls`, optional `icon` (AirDrop) | Queue absolute file paths or HTTP(S) URLs |
| `transfer.answer` | `id`, `accept` boolean | Answer a received request |
| `transfer.cancel` | `id` | Cancel a send or incoming request |
| `plugin.reply` | `id`, `ok`, optional `text`, `button`, `error` | Answer a permission-checked host call once |

Use the peer and request identifiers exactly as emitted. For outbound transfers generate
a unique string ID separate from the RPC request ID. Wait for `protocol.started` before
submitting transfers. A queued response only acknowledges the local command queue.
Track `protocol.event` frames by protocol and `data.id` for the final outcome.

```json
{"id":1,"method":"protocol.start","params":{"protocol":"localsend"}}
{"id":2,"method":"protocol.look","params":{"protocol":"localsend","on":true}}
```

## Keeping an AirDrop selection

On an AirDrop `peer` event, keep `data.id` for roster updates. Capture
`data.targetId` when the user selects the receiver, before preparing a preview
or queueing work. Pass that opaque value unchanged as `params.peer` for files
or links. For example, given a selected event with the handle below:

```json
{"id":3,"method":"transfer.send","params":{"protocol":"airdrop","id":"send-1","peer":"airdrop:90dce044-66e6-4e9a-a9fd-a3267cc93ba9","files":["C:\\Share\\photo.jpg"]}}
```

Discard the handle on `peer_gone`, discovery stop or worker restart. A stale
handle fails with `gone`. Every connection must present the same leaf certificate
as discovery before the engine sends file metadata, a preview or a URL.
A mismatch fails with `receiver_changed`. Restart discovery and ask the user
to select again. Never substitute a display name or a saved network address.

A new port at the same address retires the old handle before a fresh
`/Discover`. If two addresses present the same leaf certificate, the latest
mDNS announcement wins. A `peer_gone` with `superseded: true` lets a client
remove the old idle row immediately. Use the new event for future selections.
A pending send can follow a new endpoint with the original certificate before
acceptance. No name-based retry is performed.

Legacy callers can still pass `data.id`, which selects the current peer at
dispatch time. Older workers omit `targetId`. If preserving a prior selection
is required, stop when it is missing. The handle protects continuity after
selection. It cannot verify who owns the device, distinguish devices sharing
the same certificate and key, or identify a receiver across sessions.

## Events and recovery

- `protocol.started` indicates the worker process and its command pipe are available.
  A network listener may still be initializing.
- `protocol.waiting`, `protocol.failed` and `protocol.stopped` report unavailable LAN,
  startup errors and process retirement. Crashed workers use a capped retry delay.
  Interrupted sends report failure and are never replayed.
- `protocol.event` wraps engine events under `data`, including `peer`, `asked`,
  `incoming`, `stored`, `lost` and `send`. The envelope identifies the originating protocol.
- For AirDrop sends, declining `/Ask` yields `state: "declined"`. If the receiver
  accepts the offer but rejects `/Upload`, the send ends with `state: "failed"`
  and `reason: "upload_refused"`. Once the entire body has been submitted,
  only HTTP 200 confirms delivery. Other 2xx responses, redirects, HTTP 408
  or 504, and a missing final receipt yield `state: "failed"` with
  `reason: "unconfirmed"`. The peer may already have saved the file.
- `plugin.call` contains `data.id`, `data.name` and `data.args`. Check the requested action
  in the UI before acting. Calls expire after 60 seconds or on worker exit.
- `runtime.status` lists live protocols. After a daemon restart request the desired
  registrations again. Send `quit` or close stdin to stop all workers.
- `desktop.load` and `desktop.save` refuse to overwrite unreadable/corrupt `settings.json`.
  `protocol.stop` waits for worker retirement before replying so host handoffs (such as
  switching Xiaomi QR preview or updating plugins) cannot collide on ports or file locks.
- UI consumers should process `protocol.event` and `protocol.stopped` in strict arrival
  order on the dispatcher thread so final transfer outcomes are never overtaken by
  disconnect cleanup.

Only the installed `windrop-plugin-host.exe` relay may launch third-party modules.
It resolves the installed manifest and uses the existing Windows AppContainer launcher.
A missing relay or sandbox failure leaves the module offline.

## Windows smoke test

Build the debug CLI, LocalSend and sandbox relay, then run the test from the repo root.

```powershell
cargo build --locked --manifest-path rust/Cargo.toml -p windrop-cli -p windrop-localsend
dotnet build app/Windrop.PluginHost
dotnet build app/client
python scripts/test-rust-transports.py --desktop --localsend
```

The test uses a stand-in AirDrop executable and a temporary AppContainer module.
The optional LocalSend check uses a debug-only loopback port and disables
multicast discovery. It can run alongside an installed client on 53317.

## Desktop architecture boundaries

- AirDrop, LocalSend, Quick Share, Huawei Share and MTA v2 are Rust workers.
  Missing CLI: normal startup stops with a repair message. Missing worker:
  that protocol cannot start. Neither path activates a substitute engine.
- Windows adapters in C# include WPF, QuickShareBluetooth (WinRT BLE/GATT/RFCOMM
  relay) and windrop-plugin-host.exe (AppContainer). Third-party packages must
  provide an exe entry. The host does not launch Python.
- MTA v2 scans BLE service data 3333/3334, advertises 8881, negotiates GATT
  service 9999, then uses WSS and HTTPS ZIP on TCP 38771–38779. The C# MtaEngine
  is now static: identifiers, read-only diagnostics and legacy test helpers only.
  The Rust worker does not implement v1 discovery, thumbnail previews, bandwidth
  probes or timestamp preservation yet. It stages ZIPs on disk.
- Xiaomi QR receive is a Rust worker. The WPF pairing dialog displays the address
  and port from its pairing_ready event, including unsaved previews. The UI
  does not open a second listener. Wi-Fi credentials stay in the QR renderer.
  The account-based Lyra session is separate from this legacy QR protocol.

### Offline MTA test

From the repository root, with aiohttp and cryptography installed in a
test environment only:

```powershell
cargo build --locked --manifest-path rust/Cargo.toml -p windrop-mta --example mta_interop
python scripts/test-mta-interop.py
```

An independent Python test peer and the Rust implementation exchange GATT
payloads over pipes, then negotiate via WSS and transfer over HTTPS on loopback.
Both roles exercise accept and decline. The test verifies the SHA-256 of each
file including a Unicode name and an empty file. It cannot validate WinRT
advertising, BLE signal or vendor-specific phone behavior.
