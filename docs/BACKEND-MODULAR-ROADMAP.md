# RFC: Backend Microkernel, Dual Plugin Protocol & Slimming Roadmap / 后端微内核化、双轨插件协议与架构瘦身路线

> **Status / 状态**: Historical RFC (pre-v3.3 .NET era) / 历史提案。当前 `v3.3.4+` 已转向 Rust 工作区（`windrop-gpui` + 统一 `windrop-engine.exe` + `windrop-plugin-host.exe`），现行架构见 [ARCHITECTURE.md](ARCHITECTURE.md) / [ARCHITECTURE.zh-CN.md](ARCHITECTURE.zh-CN.md)。
> **Follows**: [`ALPHA-ARCHITECTURE.md`](ALPHA-ARCHITECTURE.md) (Steps 6–7), [`PLUGINS.md`](PLUGINS.md), [`ADDING-A-CARD.md`](ADDING-A-CARD.md), and bugfix PR #423.

---

## 1. Motivation / 背景与核心痛点

`v2.7.4`–`v2.9.5` already established a strong modular direction: `ProtocolHost` (`IShareProtocol`), AppContainer-sandboxed `.windropplugin` modules (`plugin.json` API v2), an ECDSA-signed store (`windrop-store`), and vendor/chip adapters in `app/service/Radio/`.

However, as community contributions increasingly focus on **adapting new Wi-Fi cards** (e.g. MT7927, RTL8922AE, PR #391 RTL8832CU USB, PR #414 Intel 3165, #420 Broadcom) and **building third-party share/tool plugins**, the backend still has three structural bottlenecks:

1. **No plugin protocol for Wi-Fi radio drivers / 网卡驱动层缺乏独立插件协议**
   - Adding a new card family still requires editing 8–10 core files (`CardCatalog.cs`, `app/service/Radio/`, `winawdl_regproxy.inf`, `install.ps1`, `report.ps1`, `restore.ps1`, `build-installer.ps1`, `Supervisor.*.cs`).
   - `WinDropService` still controls radios via unstructured `stdout`/`stderr` text scraping rather than a versioned control contract (recently causing MediaTek `awdl,` telemetry drift and client-attach mismatches fixed in #423).
   - The 4 in-tree C++ radio backends (`iwxradio/` 18.6k, `mtradio/` 9.7k, `mtkradio/` 7.2k, `rtw89radio/` 13.4k) share no common static library, leading to 3 copies of `RegProxy`, 3 copies of `DmaPool`, 2 copies of `PipeServer`, 2 ~95%-identical MediaTek `StaDevice` adapters (`MtStation` / `MtkStation`), cross-directory `../` includes, and ODR risks.
2. **Built-in non-AirDrop protocols remain compiled into the WPF client / 官方非 AirDrop 协议仍焊死在客户端核心**
   - `app/client/` currently contains 178 flat files (~77k LOC), including ~25k LOC of non-UI backend/protocol code + ~22.8k LOC of Xiaomi generated protobufs + ~4.3k LOC of self-tests mixed directly with XAML views.
   - `app/client/modules/*/plugin.json` marks official protocols as `"builtin": true`, so they bypass the bridge protocol and still require core switches in `Modules.cs`, `ProtocolCatalog.cs`, `Settings.cs`, and `SettingsWindow.xaml.cs`.
   - Core Python workers (`quickshare-bridge.py` 2.8k LOC, `huaweishare/` 0.9k LOC, `windrop_identity.py`, `airdrop-beacon.ps1`) live inside `installer/`, breaking plain `dotnet run` workflows.
3. **Dead code & partial-class god objects / 历史死代码与假拆分**
   - Retired `kdriver/` (3,049 LOC) + `driver/common/` (341 LOC) + `scripts/*kdriver*.ps1` + `iwxradio/src/kdev.{h,cpp}` + `iwxradio/src/radio_backend.h` + `NEKO_KERNEL` macros + `KernelDriver` branches in `app/service/` account for **~4,600+ LOC** of unused code that still constrains `iwxradio` builds.
   - `Supervisor` (9 partial files) and `App` (8 partial files) still share large mutable state bags rather than isolated, independently testable components.
   - `app/flclash-link/FlClashLink.csproj` cross-compiles `../service/StationTap.cs` via `<Compile Include>` and carries two separate WMI implementations (`System.Management` and late-bound COM `SWbemLocator`).

---

## 2. Target Architecture: Microkernel + Dual Plugin Protocol / 目标架构：极简微内核 + 双轨插件协议

From first principles, Windows enforces two distinct privilege boundaries:
- **User session** (unprivileged, user save folders, WinRT BLE, AppContainer sandbox) → **User Plugin Protocol (`NPP-User v3`)**
- **Session 0 `LocalSystem`** (PCIe/USB driver custody, locked DMA pages, Wintun/TAP) → **Radio Plugin Protocol (`NPP-Radio v1`)**

Both tracks share the same core philosophy: **declarative manifest + out-of-process isolation + versioned JSON-Lines control plane + signed store distribution + official SDKs**.

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ Presentation (Thin WPF Shell — minimal UI changes)                      │
│   app/client (WPF Views, Themes, Locales, Tray, dynamic Settings UI)    │
└───────────────────────────────┬─────────────────────────────────────────┘
                                │
┌───────────────────────────────▼─────────────────────────────────────────┐
│ User-Session Microkernel: app/Windrop.Core (Headless .NET 8 Library)   │
│   • AirDrop core engine                                                 │
│   • User Plugin Host (NPP-User v3 + AppContainer sandbox + permissions) │
│   • Shared services: NetworkTopology, ReceivedFileStorage (MotW),       │
│     BLE/GATT/RFCOMM & Dialog proxy, Relay bus, ECDSA Store verifier     │
└───────┬───────────────────────────────────────────────┬─────────────────┘
        │ NPP-User v3 (stdin/stdout JSON-Lines)         │ \\.\pipe\windrop
        ▼                                               │ (Windrop.Contracts)
┌───────────────────────────────────────────┐           │
│ Track A: User Plugins (.windropplugin)       │           │
│   • Third-party protocols & tools         │           │
│   • Official plugins (migrated in phases):│           │
│     Quick Share, Huawei Share, Clash TUN, │           │
│     LocalSend, MTA, Xiaomi Share          │           │
└───────────────────────────────────────────┘           │
                                                        ▼
┌─────────────────────────────────────────────────────────────────────────┐
│ Session-0 Privileged Microkernel: app/service (WinDropService)         │
│   • CardCustodyManager (PCIe RegProxy / USB WinUSB / WLAN backup)       │
│   • RadioPluginHost (NPP-Radio v1 + ECDSA signature check / dev mode)   │
│   • AwdlChannelController · StationWifiController · GatewayMonitor      │
│   • awdld (OWL + Wintun awdl0) · ControlPipe                            │
└───────────────────────────────┬─────────────────────────────────────────┘
                                │ NPP-Radio v1 control (JSON-Lines)
                                │ Data plane: winawdl-radio pipe + 4+4 MiB SHM
                                ▼
┌─────────────────────────────────────────────────────────────────────────┐
│ Track B: Radio Driver Plugins (.nekoradio, linked against radiocommon)  │
│   • radio-intel-iwx · radio-mediatek · radio-rtw89 · radio-rtl8852      │
│   • Community drivers (e.g. RTL8832CU USB, Intel 3165, Broadcom, WiFi7) │
└─────────────────────────────────────────────────────────────────────────┘
```

### 2.1 Track A — User Plugin Protocol (`NPP-User v3`, backwards-compatible with API v2)

Builds directly on existing [`PLUGINS.md`](PLUGINS.md) `api: 2` without breaking existing `.windropplugin` packages, adding four capabilities so official protocols and integrations can run on the exact same contract without `"builtin": true` backdoors:

1. **`kind: "integration"` + `service-state` permission**: allows integrations like Clash TUN egress switching (`flclash-link`) to subscribe to read-only service state updates (`{"do":"service_state","wifi":"connected","stationTapId":"..."}`) instead of maintaining a separate sidecar process.
2. **Host-pushed `network` & `radio_yield` commands**: eliminates per-protocol NIC polling and 6 duplicated IPv4 selectors; the core pushes `{"do":"network","addresses":[...]}` and `{"do":"radio_yield","on":true}`.
3. **Extended capabilities**: opt-in `send-urls` (`{"do":"send_urls",...}`), `qr-pairing` (`{"call":"show_qr",...}`), and `verified-identity` / `relay-eligible` (so cryptographically authenticated protocols such as LocalSend / Xiaomi Lyra can participate cleanly in `Relay`).
4. **Official lightweight SDKs**: zero-dependency Python helper (`sdk/plugin-python/`) and C# `Windrop.PluginSdk` (`sdk/plugin-dotnet/`) so third-party authors implement a typed interface instead of hand-formatting JSON lines.

### 2.2 Track B — Radio Driver Plugin Protocol (`NPP-Radio v1`, new)

Decouples `WinDropService` from specific chipset code so new PCIe or USB Wi-Fi adapters can be developed, tested, and installed independently (aligned with `ALPHA-ARCHITECTURE.md` Step 7.1):

#### Declarative Manifest (`radio.json` inside `.nekoradio`)
```json
{
  "api": 1,
  "id": "org.windrop.radio.rtw89",
  "kind": "radio",
  "vendor": "Realtek",
  "name": { "en": "Realtek RTL8922AE Radio", "zh": "瑞昱 RTL8922AE 无线电驱动" },
  "version": "1.0.0",
  "minService": "2.10.0",
  "entry": { "program": "windrop-radio-rtw89.exe", "firmwareDir": "firmware" },
  "adapters": [
    {
      "family": "RTL8922AE",
      "bus": "pcie-regproxy",
      "match": { "vendorId": "10EC", "deviceId": "8922", "subsys": null, "excludeFriendlyName": [] },
      "vendorProviders": ["Realtek"],
      "capabilities": {
        "concurrentWifi": false,
        "station24GHz": false,
        "fastSend": true,
        "aggregate": true,
        "highThroughput": true,
        "singleStream": false,
        "stopMode": "quit-check-exit"
      }
    }
  ]
}
```
- `bus`: `"pcie-regproxy"` (binds `winawdl_regproxy.inf`), `"usb-winusb"` (for USB adapters like RTL8832CU), or `"none"`.
- `CardCatalog` becomes manifest-driven (`{app}\radios\*\radio.json`), eliminating 6 duplicated PCI ID tables across C#, INF, C++, and PowerShell scripts (validated in CI by a single check script).

#### Structured Control Plane (`stdin`/`stdout` JSON-Lines) + Zero-Copy Data Plane
- **Data plane (unchanged)**: `\\.\pipe\winawdl-radio` (`radio_link.h`) + lock-free 4+4 MiB SHM ring (`radio_shm.h`) directly to `awdld`, plus optional `tap0901` Ethernet bridge.
- **Control plane**:
  - `stderr`: human-readable diagnostic logs only (never parsed by the service).
  - `stdout` (Radio → Service): versioned JSON-Lines (`ready`, `client`, `stats`, `peer`, `channel`, `wifi`, `bss`, `scan`, `fault`).
  - `stdin` (Service → Radio): versioned JSON-Lines (`scan`, `rejoin`, `panel`, `quit`).
  - During migration, `WinDropService` accepts both JSON-Lines and legacy text lines so existing radio binaries continue working without flag-day breakage.

#### Radio Plugin Security Boundary
Because radio drivers run as `LocalSystem` with DMA/device access, they **must NOT** follow the unreviewed user-plugin install path:
- **Production default**: `WinDropService` loads `.nekoradio` plugins **only** from admin-ACL'd `%ProgramFiles%\windrop\radios\` after verifying an **ECDSA P-256 signature** against the same official two-key store trust root used by `windrop-store`.
- **Developer mode**: card developers can enable an explicit admin-only flag (`AllowUnsignedLocalRadioPlugins` in ACL-protected `service.json`, via UAC) to test locally built drivers without signing, clearly badged in UI/logs.

#### Shared C++ Radio SDK (`radiocommon`)
Extract the ~70% chip-agnostic C++ plumbing into a single static CMake library so driver authors only implement chip HAL (registers, firmware load, TXD/RXD, RF/PHY):
- `RegProxy` (single stack-allocated client based on `Rtw89Proxy`, with VID/PID filtering)
- `DmaPool` (unified 64-bit `DmaRuns` + optional `< 4 GiB` AWE allocator)
- `PipeServer` + `RadioShmServer` + `radio_link.h`
- `awdl/` (`awdl_policy`, `awdl_rate`, `awdl_schedule`, `awdl_fcs`, `coex_plan`, `rx_ba_reorder`)
- `station/` (`WifiStation`, `TapAdapter`, `WPA2/WPA3`, `CCMP`, unified `HostStaDevice` merging `MtStation` + `MtkStation`)
- `protocol/radio_json.h` (NPP-Radio v1 JSON command reader & event writer)

---

## 3. Proposed Repository Layout & Dead-Code Removal / 建议目录结构与无用代码清理

### 3.1 Proposed Layout (Option A: Clean Consolidated Tree)
```text
windrop/
├── Windrop.sln
├── driver/regproxy/                  # Only shipping UMDF 2 register proxy (remove driver/common/)
├── sdk/
│   ├── protocol/                     # NPP-User v3 & NPP-Radio v1 schemas + reference docs
│   ├── plugin-python/                # Python plugin SDK + templates
│   └── plugin-dotnet/                # C# plugin SDK
├── radio/
│   ├── CMakeLists.txt
│   ├── common/                       # Shared C++ radiocommon static library / driver SDK
│   ├── iwx/                          # Intel driver + radio.json
│   ├── mt/                           # MediaTek drivers + radio.json (shared mt_common)
│   └── rtw89/                        # Realtek RTL8922AE driver + radio.json
├── app/
│   ├── Windrop.Contracts/           # Shared ControlPipe DTOs, PipeTrust, StationTap, RadioManifest
│   ├── Windrop.Core/                # Headless .NET 8 microkernel (Protocols, Transfers, Identity, Modules, Networking)
│   ├── service/                      # WinDropService (decomposed Supervisor + RadioPluginHost)
│   ├── client/                       # Thin WPF UI shell (XAML / Themes / Locales unchanged)
│   └── shellext/                     # Explorer context menu DLL (unchanged)
├── plugins/                          # First-party plugins decoupled from app/client & installer/
│   ├── quickshare/ · huaweishare/ · clash-egress/ · (later: localsend/ · mta/ · xiaomi/)
├── workers/airdrop/                  # Core AirDrop helper scripts (windrop_identity.py, airdrop-beacon.ps1)
├── installer/                        # Pure setup / uninstall / restore / report scripts
└── scripts/                          # Build, packaging & manifest consistency checks
```
*(Alternative Option B — minimal churn for easier git history: keep existing top-level `iwxradio/`, `mtradio/`, `mtkradio/`, `rtw89radio/` names and add `radiocommon/`, `sdk/`, `app/Windrop.Contracts/`, `app/Windrop.Core/`, `plugins/`.)*

### 3.2 Dead & Duplicated Code Removal (~7,200+ LOC)

| Category | Targets | Est. LOC | Notes |
|---|---|---:|---|
| Retired kernel driver | `kdriver/` (19 files), `driver/common/` (5 files), `scripts/{build-kdriver,kdriver-install,kdriver-restore}.ps1` | ~3,570 | Already removed from releases in PR #214; keep legacy uninstall cleanup in `installer/restore.ps1` only |
| Intel kernel bridge & stubs | `iwxradio/src/kdev.{h,cpp}`, `iwxradio/src/radio_backend.h`, `iwxradio/tests/radio_backend_test.h`, `NEKO_KERNEL` guards, `app/service/` `KernelDriver` branches | ~1,050 | Frees `iwxradio` from kernel `/EHs-c- /GR-` constraints and removes 15 `is_same_v<Dev, IwxDevice>` branches |
| Duplicated C++ radio plumbing | Duplicate `RegProxy`, `DmaPool`, `PipeServer`, `MtStation`/`MtkStation` merged into `radiocommon` | ~2,500 | Eliminates ODR hazards and copy-paste drift |
| Misc redundant code | `flclash-link` duplicate COM `SWbemLocator` WMI, `<Compile Include="../service/StationTap.cs">`, obsolete `scripts/driver-settings.ps1` | ~120 | Replaced by `Windrop.Contracts` and single WMI path |

---

## 4. Phased Implementation Plan / 分阶段落地计划

Every phase ships as an independent, reviewable PR with zero visual UI regressions, zero unverified hardware-register edits, and full CI/offline self-test verification:

| Phase | Scope | Verification Gate |
|---|---|---|
| **Phase 1: Dead-code removal** | Remove `kdriver/`, `driver/common/`, `kdev.*`, `radio_backend.h`, `KernelDriver` service branches, `driver-settings.ps1`, duplicate COM WMI | All 4 C++ builds + offline tests; `WinDropService --selftest`; all 27 client self-tests |
| **Phase 2: `Windrop.Contracts` + `Windrop.Core` extraction** | Add `Windrop.sln`, `Windrop.Contracts` (shared `StationTap`, `PipeTrust`, DTOs), extract headless `Windrop.Core` from `app/client/`, move runtime workers out of `installer/` so `dotnet run` works out of the box | All 3 C# publish outputs pass `build-installer.ps1` shared-runtime SHA-256 check; all 27 client self-tests pass |
| **Phase 3: Decompose `Supervisor` + `NPP-Radio v1` host** | Split `Supervisor` partials into 6 cohesive classes (`CardCustodyManager`, `RadioSessionManager`, `AwdlChannelController`, `StationWifiController`, `GatewayHealthMonitor`, `ServiceLogger`); implement `radio.json` loader, ECDSA signature verifier + dev-mode toggle, and JSON-Lines control reader (with legacy fallback) | `WinDropService --selftest` + `--dump-radio-launches` (67,628 lines) byte-identical |
| **Phase 4: C++ `radiocommon` SDK + `radio.json` manifests** | Extract `radiocommon` static library (`RegProxy`, `DmaPool`, `PipeServer`/`SHM`, `awdl/*`, `station/*`, `radio_json.h`); migrate all 4 in-tree radios to link `radiocommon` and ship `radio.json` | All 4 C++ radio builds + all C++ offline tests pass; hardware spot-check per vendor before release |
| **Phase 5: `NPP-User v3` + SDK + decouple built-in protocols** | Add `integration` state subscription, `network`/`radio_yield` push, `send-urls`/identity capabilities, and Python/C# SDKs; migrate `Clash TUN`, `Quick Share`, `Huawei Share` first, then `Xiaomi`, `LocalSend`, `MTA` into standalone plugins | All self-tests + new NPP-User v3 / NPP-Radio v1 contract tests pass |

---

## 5. Open Questions for Maintainer Review / 待维护者拍板的问题

Before starting Phase 1 implementation, feedback on these four points would help align the PR series with your roadmap:

1. **Top-level directory layout (Option A vs Option B)**: Prefer consolidating into `radio/`, `plugins/`, `sdk/`, `workers/` (cleaner long-term tree) or keeping existing top-level `*radio/` directory names and only adding `radiocommon/` + `Windrop.Contracts` + `Windrop.Core` (smaller git rename diff)?
2. **Phase order after Phase 1**: Would you prefer prioritizing **Radio Plugin Protocol + `radiocommon` (Phases 3–4)** first (to unblock community card PRs like USB RTL8832CU / iwm 3165 / Broadcom), or **Client backend extraction `Windrop.Core` + `NPP-User v3` (Phases 2 & 5)** first?
3. **Retiring `kdriver/` & `driver/common/`**: Confirm removing `kdriver/` and `driver/common/` from `main` (keeping legacy uninstall cleanup in `installer/restore.ps1`) is acceptable?
4. **`quickshare-bridge.py` `HotspotProxy` (~500 LOC)**: Keep as Stage-2 groundwork, or trim until Wi-Fi Direct hotspot BWU is actively scheduled?
