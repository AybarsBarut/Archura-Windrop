# Windrop SDKs

**Adding “Send with windrop” to your own Windows app?** Start with [Connect other apps](integration/README.md) · [与其他应用联动](integration/README.zh-CN.md). No plugin installation or MCP server is needed.

## Plugin SDKs

Windrop exposes two stable out-of-process plugin protocols so third-party developers can add sharing transports, desktop integrations, or Wi-Fi adapter radio drivers without modifying the core codebase.

## 1. User-Mode Plugins (`NPP-User v3`)

- **Manifest schema**: [`protocol/npp-user-v3.schema.json`](protocol/npp-user-v3.schema.json)
- **Python SDK (zero dependencies)**: [`plugin-python/windrop_sdk.py`](plugin-python/windrop_sdk.py)
- **.NET 8 SDK (zero WPF dependencies)**: [`plugin-dotnet/Windrop.PluginSdk/`](plugin-dotnet/Windrop.PluginSdk/)
- **Packaging tool**: `scripts/pack-plugin.ps1 <plugin-dir> -Out build/plugins`

### Optional discovery metadata

Each `peer` event is a complete snapshot. Send it again when status changes.
Use `peer_gone` to remove a peer from discovery.

| Field | Meaning when provided | Missing or invalid |
| --- | --- | --- |
| `presence` | `online`, `offline`, or `unknown` | Unknown availability |
| `stableScope` | SHA-256 of a durable local account or node ID, encoded as 64 hex digits | Session-only identity |

Only provide a scope when the peer ID is durable and unique within it. Consumers
must match the plugin ID, normalized scope (lowercase), and peer ID together.
Never send credentials. These fields grant no trust, relay or auto-accept rights.

The Rust SDK keeps `emit_peer` unchanged. Use
`ctx.emit_peer_status("node-1", "Tablet", None, Some(false), Some(&scope))`
to keep a known offline peer visible. Pass `None` for unknown availability.

### iPhone notifications (3.5.9 Preview)

Declare both `bluetooth` and `ancs` with API 3 and minWindrop 3.5.9. ANCS is off by default. The user must enable ANCS in the installed plugin permissions and confirm for that version. Bluetooth and iOS notification sharing are also required. Check `config.ancsGranted` before connecting; request the ANCS UUID explicitly in `gatt_connect.service`. Unfiltered scans never return ANCS. Revocation restarts the worker. Do not log notification contents.

### What's New in `api: 3` (100% compatible with `api: 1` and `api: 2`)

- **`kind: "integration"`**: Third-party plugins are no longer limited to `"transport"`. Integration plugins run even when no LAN IPv4 address is active.
- **`capabilities` array**:
  - `dynamic-network` (or permission `network-events`): receives `{"do":"network","address":"...","prefix":24}` in place instead of restarting the worker when the PC switches networks.
  - `radio-yield`: receives `{"do":"radio_yield","on":true|false}` while AirDrop is transferring.
  - `send-urls` (with permission `send-urls`): receives `{"do":"send_urls","id":"...","peer":"...","urls":[...]}`.
  - `qr-pairing`, `relay-eligible`: declarative metadata for UI and routing extensions.
- **Permission `service-state`**: receives sanitized `{"do":"service_state","radio":...,"mode":...,"effectiveMode":...,"channel":...,"wifi":...,"stationTapId":...}` updates. Wi-Fi passwords, SSIDs, and scan lists are stripped by the host.

### Quick Start (Python)

```python
from windrop_sdk import WindropPlugin, ServiceState

class MyPlugin(WindropPlugin):
    def on_service_state(self, state: ServiceState) -> None:
        self.log(f"radio={state.radio} mode={state.effective_mode} tap={state.station_tap_id}")

    def on_send_urls(self, send_id: str, peer: str, urls: list[str]) -> None:
        self.emit_send(send_id, "sent")

if __name__ == "__main__":
    MyPlugin().run()
```

### Quick Start (.NET 8)

Reference `sdk/plugin-dotnet/Windrop.PluginSdk/Windrop.PluginSdk.csproj`, subclass `WindropPluginBase`, and call `await new MyPlugin().RunAsync(args);`.

---

## 2. Service-Side Radio Adapter Plugins (`NPP-Radio v1`)

- **Manifest schema**: [`protocol/npp-radio-v1.schema.json`](protocol/npp-radio-v1.schema.json)
- **Shared C++20 SDK**: [`../radiocommon/`](../radiocommon/)
  - `radiocommon/include/proxy.h` — UMDF `RegProxy` client
  - `radiocommon/include/dma.h` — `< 4 GiB` DMA page pool & best-fit allocator
  - `radiocommon/include/pipe_server.h` — AWDL frame named-pipe + shared-memory server
  - `radiocommon/include/radiocommon/radio_json.h` — NPP-Radio v1 JSON-Lines control emitter & stdin command parser

### Trust & Deployment Model

External radio plugins live in `%ProgramData%\windrop\radios\<plugin-id>\` alongside:

1. `radio.json` declaring PCIe (`bus: "pci"`) or USB (`bus: "usb"`) hardware IDs, `entry.exe`, and `entry.exeSha256`.
2. `radio.json.sig` — base64 ECDSA P-256 signature over `radio.json` verified against `ServiceProtocol.TrustedRadioPublicKeys`.

For local development before signing, an administrator can enable `AllowUnsignedLocalRadioPlugins: true` in `%ProgramData%\windrop\config.json`.
