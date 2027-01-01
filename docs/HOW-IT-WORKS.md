# How it works, status and building

English · [简体中文](HOW-IT-WORKS.zh-CN.md) · [Back to README](../README.md) · [Architecture overview](ARCHITECTURE.md)

## How it works

```
 windrop.exe (Rust + GPUI, user session) ──JSON pipe──► WinDropService (windrop-engine.exe, SYSTEM)
   │  windrop-engine.exe (unified Rust engines)           │ takes/hands back the card (Job-bound cleanup)
   │    AirDrop · OPPO · Xiaomi · Quick Share · LocalSend  │ Wi-Fi manager, watchdogs
   │  windrop-huaweishare.exe (separate process, GPL-3.0) │
   │  windrop-plugin-host.exe (AppContainer sandbox)      ▼
   └── awdl0 (Wintun 8 MiB, IPv6) ◄── awdld (AWDL, OWL) ◄─SHM/pipe─ windrop-radio (user-mode driver)
                                                          ├ MAC 0: AWDL on channel 6/44/149
     "windrop" TAP adapter ◄── Ethernet bridge ◄─────────┤ MAC 1: station, joined to your router
     (Windows' internet)                                  └ UMDF register proxy / WinUSB → Wi-Fi card
```

1. **Register proxy / WinUSB.** For PCIe / CNVi cards, a tiny UMDF driver (`driver/regproxy`) binds to the adapter in place of its vendor driver and maps registers and interrupts into one user-mode process — no kernel code of ours runs. Supported USB adapters use WinUSB instead.
2. **User-mode driver.** For Intel cards, `windrop-radio` (`iwxradio/`) is a user-mode port of OpenBSD/itlwm's `iwx` driver. It loads firmware via user-mode DMA (8 KiB RX buffers + lock-free 4+4 MiB SHM ring to `awdld`) and runs two MACs simultaneously: an AWDL listener/injector and a standard WPA2 Wi-Fi station (4-way handshake, firmware keys, rate control). MediaTek (`mtradio/`, `mtkradio/`) and Realtek (`devourer`, `rtw89radio/`) backends do the same for their chips, sharing the Wi-Fi station stack.
3. **AWDL.** `awdld` (OWL, Open Wireless Link) speaks Apple's AWDL protocol over the SHM / radio pipe and exposes the link as the IPv6 interface `awdl0` (8 MiB Wintun ring, fair-polled `ev_win.c`, TCP GRO, optional high-throughput HE80 + MTU 1500).
4. **Rust protocol engines.** `windrop-engine.exe` dispatches each protocol in its own process via launch arguments. The Rust AirDrop engine (`windrop-airdrop`) handles mDNS discovery (including IPv6-only macOS replies), HTTPS on port `8771` (spare blocks `8772-8779`, `18771-18779`, `28771-28779`), streaming DVZip→CPIO extraction with async disk buffering, certificate-bound target handles ([#507](../../../pull/507)), and BLE wake. LAN protocols (OPPO Share, Xiaomi Share, Quick Share, LocalSend) load only when enabled and release immediately when turned off; Huawei Share builds separately as `windrop-huaweishare.exe` due to its GPL-3.0 license.
5. **Internet.** In Concurrent mode, Ethernet frames from the station MAC bridge to the "windrop" TAP adapter. Windows treats it as Ethernet and gets an IP via DHCP.

Further reading: [Architecture overview](ARCHITECTURE.md) · [Client and service](CLIENT.md) · [Low-level driver design notes](DESIGN.md) · [Throughput test method](TESTING.md).

## Status (as of `v3.4.0` Stable)

| Part | State |
|---|---|
| Native Rust + GPUI desktop client (zero .NET / zero WebView2) | ✅ Stable since `v3.3.4` (**~19 MB** installer, touch gestures, Fluent materials, live corner radius & font validation) |
| Unified Rust protocol engine & on-demand firmware | ✅ `v3.3.0+`: all 6 built-in protocols in Rust; first install downloads only your card's firmware with SHA-256 verification |
| Two-way AirDrop (iPhone / iPad / Mac ⇄ Windows) | ✅ Stable; up to **74.6 MB/s** measured with the Rust v3 engine (40+ MB/s verified on AX201 / MT7922 / MT7925) |
| Six sharing protocols + rule-based relay | ✅ AirDrop, OPPO Share, Xiaomi Share, Quick Share, Huawei Share (experimental), LocalSend v2 + cross-ecosystem relay |
| Contacts Only (Apple ID / Apple ID Plus / Mac cert) | ✅ Standard Apple ID sign-in, encrypted Mac key import, and optional Apple ID Plus security-key module (`v3.3.5+`) |
| Concurrent Wi-Fi, saved networks, hidden SSID, captive portal | ✅ WPA/WPA2/transition & captive portal sign-in; built-in Clash TUN switching plugin |
| Intel Wi-Fi 6 / 6E (AX200, AX201, AX203, AX210, AX211, AX411, 9560) | ✅ Widely tested for Concurrent & On-Demand (including Arrow Lake / Meteor Lake / Lunar Lake / Panther Lake CNVi) |
| Intel Wi-Fi 7 (BE200, BE201, BE211) | 🧪 Experimental: BE200 on-demand A-MPDU ~**32 MB/s** TX; BE201 FM (`7740` untested) On one `A840/00E48086` PC with c107 TX A-MPDU enabled by default, On-Demand TX reached 31.5 MiB/s to an iPhone Duo (HE80) and 15.9 MiB/s to a 2014 iMac (automatic VHT80 fallback). Cross-channel Concurrent (AP 36, AWDL 149) measured 12–15.2 MiB/s TX and 10.2–19.1 MiB/s RX; BE211 (Panther Lake, 24.6 MB/s TX / 23.8 MB/s RX) built in |
| MediaTek (MT7902, MT7920, MT7921, MT7922/RZ616, MT7925/RZ717, MT7927) | ✅ MT7922 promoted to **Diamond** (47.8 MB/s Concurrent), MT7925 up to 52.5 MB/s peak; MT7920 5 GHz Concurrent; MT7921 5 GHz Concurrent limited to `7961` with `SUBSYS_46801A3B&REV_00`. Other MT7921 boards and MT7927 run on demand only |
| Realtek PCIe & USB (RTL8852CE/BE, RTL8822CE, RTL8922AE, USB RTL8832CU/8821CU) | ✅ RTL8922AE 22–33 MB/s, RTL8852BE 32–40 MB/s, USB RTL8832CU promoted to **Gold**; RTL8822CE & USB RTL8821CU experimental on-demand |
| LAN-share-only cards (e.g. Intel AC 3165) | ✅ `v3.3.5+`: keeps native Windows Wi-Fi driver intact for Xiaomi Share, LocalSend, etc. |
| WPA3-only (SAE), OWE | 🧪 Experimental |
| 802.1X Enterprise | ⏳ Not yet supported in Concurrent; falls back to On-Demand (eduroam PEAP notes in [#58](../../../pull/58)) |
| Kernel WiFiCx driver (`kdriver/`) | 🧊 Shelved: **not installed** by setup; see [docs/KERNEL.md](KERNEL.md) |

For the full hardware matrix, see [Card Compatibility](COMPATIBILITY.md) and [Hardware Cards](CARDS.md).

## Building from source

Requires the **Rust toolchain** (`rustup` / `cargo`), **Visual Studio 2022 Build Tools** (C++, Windows SDK, CMake, vcpkg), and **Git**. Inno Setup 6 is optional (without it you get a zip). No WDK installation is needed — the build script fetches the WDK NuGet package automatically. (.NET 8 SDK is only needed if building the legacy WPF rollback installer with `-ClientBackend wpf`.)

```powershell
git clone https://github.com/AybarsBarut/Archura-Windrop.git
cd windrop
.\scripts\fetch-deps.ps1        # fetch winawdl, devourer, firmware metadata, MinGW, WDK NuGet → third_party\
.\scripts\build-installer.ps1   # full build (Rust + GPUI default) → build\windrop-<version>-setup.exe
.\scripts\build-radio.ps1       # Intel user-mode driver + offline self-tests only
.\scripts\build-radio-rtl.ps1   # Realtek radio (devourer) + offline unit tests only
```

Build the Rust client and engines directly:

```powershell
cargo build --manifest-path rust/Cargo.toml --workspace --bins --locked
```

The AWDL daemon and Apple ID helper are compiled from upstream sources with windrop's patches applied first (`scripts/patch-awdl.py`, `scripts/patch-appleid.py`). If `awdld` is built from winawdl without `patch-awdl.py`, it lacks `-H`/`-M`, so the service starts it without high-throughput mode and logs `awdld does not take -H/-M` ([#142](../../../issues/142)).

`awdld` also takes `-a <mac>`: the service derives a boot-scoped AWDL address from MachineGuid, the system volume serial, and boot time. The address stays stable within one Windows boot so peer neighbor and mDNS caches stay valid, and rotates after reboot so the adapter cannot be tracked long-term ([#168](../../../pull/168)).

| Folder | What |
|---|---|
| `rust/crates/windrop-gpui/` | Desktop client (Rust + GPUI, Stable since `v3.3.4`): main panel, Settings, tray, notifications, themes |
| `rust/crates/windrop-engine/` | Unified single-binary dispatcher for AirDrop, OPPO Share, Xiaomi Share, Quick Share, LocalSend, and the service |
| `rust/crates/windrop-service/` | `WinDropService` (Rust): card catalog, Concurrent/On-Demand custody, Wi-Fi manager, watchdogs |
| `rust/crates/windrop-airdrop/` | Native Rust AirDrop engine (mDNS, HTTPS, streaming unpack, target pinning, BLE) |
| `rust/crates/windrop-mta/`, `windrop-xiaomi/`, `windrop-quickshare/`, `windrop-localsend/`, `windrop-huaweishare/` | Rust engines for the five cross-ecosystem sharing protocols |
| `rust/crates/windrop-plugin-host/`, `windrop-core/`, `windrop-transfer/` | AppContainer plugin host, core protocol router, and shared transfer/storage layer |
| `iwxradio/`, `mtradio/`, `mtkradio/`, `rtw89radio/`, `radiocommon/` | Intel, MediaTek, and Realtek user-mode radio drivers (C / C++) |
| `driver/regproxy/`, `driver/winusb/` | UMDF register-proxy driver and USB WinUSB setup |
| `app/shellext/` | Windows 11 Explorer context-menu handler (MSIX sparse package `IExplorerCommand`) |
| `app/service/`, `app/client/` | Legacy C# service and WPF client, kept for reference and not shipped since `v3.3.0`; translations and built-in themes are reused by the Rust client |
| `installer/` | Inno Setup script, install/uninstall scripts, on-demand firmware fetcher, TAP setup, and diagnostic report (`report.ps1`) |
| `kdriver/` | Shelved kernel WiFiCx driver (experimental, not shipped) |
