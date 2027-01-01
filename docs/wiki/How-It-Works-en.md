# How it works

[简体中文](How-It-Works) · English

This page starts with an analogy, then goes into the technical details. If you just want to use windrop, the first section is enough.

## The one-paragraph version

> Apple devices AirDrop over a "wireless dialect" called **AWDL**, after saying hello over **Bluetooth**. Windows' Wi-Fi drivers don't speak that dialect. windrop **temporarily replaces the card's "driver" (in both senses) with itself**, drives the card so it can speak AWDL, and hands the card back to Windows' original driver when it's done.

That directly explains the things users run into most:

| What you see | Why |
|---|---|
| In Concurrent mode Windows' Wi-Fi icon is gone and hotspot won't start | The card's driver is now windrop, so Windows no longer sees a Wi-Fi card. Internet goes through windrop's virtual adapter |
| In On-demand mode the internet drops while sharing | The card is borrowed for a while, and Windows has no card meanwhile |
| With Bluetooth off, iPhones can't see the PC | AirDrop says hello over Bluetooth before switching to Wi-Fi for the transfer |
| Only certain cards work | windrop needs its own driver for each chip family |
| Some cards join only 5 GHz in Concurrent mode | Under windrop's driver these chips can't send acknowledged frames on 2.4 GHz |
| Slower when the router and AirDrop are on different channels | A card can only be on one channel at a time, so it has to hop |

## Overall layout

Since `v3.3.0` (Stable since `v3.3.4`), the desktop client is built natively in **Rust + GPUI** (zero .NET, zero WebView2, installer down to **~19 MB**; the older `v3.2.0` WPF client is kept only as a legacy fallback). AirDrop, OPPO Share, Xiaomi Share, Quick Share, LocalSend, and the background service `WinDropService` all share one native Rust binary, `windrop-engine.exe`, launched as separate processes per role (no Python runtime is bundled).

```
 windrop.exe (Rust + GPUI client, runs in your user session)
   │  · UI, unified sidebar, notifications, "Send with windrop" in Explorer
   │  · Protocol engines (windrop-engine.exe, one process per role)
   │      AirDrop · OPPO Share · Xiaomi Share · Quick Share · LocalSend
   │  · Huawei Share (windrop-huaweishare.exe, standalone process, GPL-3.0)
   │  · Third-party plugins (windrop-plugin-host.exe, Windows AppContainer sandbox)
   │
   │  JSON pipe
   ▼
 WinDropService (also run by windrop-engine.exe, SYSTEM)
   · takes / returns the card, manages Wi-Fi, watchdog
   · binds radio child processes to a Windows Job object (crashes clean up the radio automatically)
   │
   ├── Wi-Fi firmware (downloaded on demand per detected card at setup, SHA-256 verified)
   │
   ├── 5 C/C++ user-mode radio drivers (one selected for your chip)
   │     ├ interface 0: AWDL (for AirDrop)
   │     └ interface 1: ordinary Wi-Fi client to your router (Concurrent mode, on cards that support it)
   │           │
   │           └──► bridged to the "windrop" virtual adapter (TAP) ── Windows' internet
   │
   ├── awdld (AWDL protocol) ──► awdl0 virtual adapter (IPv6) ── the AirDrop engine sends/receives on it
   │
   └── register proxy driver (UMDF, PCIe / CNVi) or WinUSB (supported USB adapters)
```

## Layer by layer

### 1. The register proxy / WinUSB: swapping the driver

- **Built-in PCIe / CNVi cards**: At install time windrop signs, locally on your PC, a very small **UMDF user-mode driver** (the register proxy). When the card is taken, the service binds the card to this proxy instead of the Intel / MediaTek / Realtek driver. The proxy does almost nothing itself: it hands the card's registers and interrupts to the user-mode radio program.
- **Supported USB Wi-Fi adapters** (such as Realtek RTL8832CU and RTL8821CU): instead of the PCIe register proxy, the user-mode radio drives them directly over **WinUSB**, then hands them back to the vendor driver afterward.

**None of windrop's own code runs in the Windows kernel**, which is why you don't need to turn off Secure Boot or enable test mode. `WinDropService` also binds its radio child processes to a Windows **Job object**, so if the service crashes or exits unexpectedly, Windows cleans up the radio automatically instead of leaving the card stuck until a reboot ([#526](https://github.com/AybarsBarut/Archura-Windrop/issues/526)). If something does go wrong, [one-click restore](Uninstall-and-Restore-Wi-Fi-en) puts the vendor driver back.

> It also means **a card has exactly one driver at a time**. While the proxy or WinUSB holds it, Windows' vendor Wi-Fi driver isn't running, so Windows' Wi-Fi list naturally disappears.

### 2. The user-mode radio & on-demand firmware: windrop's own card driver

The installer no longer bundles firmware for every card. Setup checks your local cache first, downloads **only the Wi-Fi firmware for your detected card on demand**, and verifies its **SHA-256** checksum before stopping the old service ([#501](https://github.com/AybarsBarut/Archura-Windrop/pull/501)).

The card is really driven by one of five C/C++ user-mode programs (radios), chosen by chip family:

| Radio | Program | Cards | Origin |
|---|---|---|---|
| `iwxradio` | `windrop-radio.exe` | Intel AX200 / AX201 / AX210 / AX211 / AX411 / AX203 / 9560, BE200 / BE201 (`A840` / `7740` FM) / BE211 (Panther Lake, experimental) | Port of the OpenBSD / itlwm `iwx` driver (ForbiddenItlwm) |
| `mtradio` | `windrop-radio-mt.exe` | MediaTek MT7902, MT7925 / AMD RZ717, MT7927 / AMD RZ738 | Linux `mt76` ported to user mode |
| `mtkradio` | `windrop-radio-mtk.exe` | MediaTek MT7922 / AMD RZ616, MT7921 / AMD RZ608, MT7920 | Linux `mt76` ported to user mode |
| `devourer` | `windrop-radio-rtl.exe` | Realtek PCIe (RTL8852CE, RTL8852BE, RTL8822CE, RTL8821CE) and USB (RTL8832CU / RTL8852CU, RTL8821CU) | Based on winawdl / devourer |
| `rtw89radio` | `windrop-radio-rtw89.exe` | Realtek RTL8922AE, RTL8922AE-VS (`10EC:892B`, experimental) | Linux `rtw89` ported to user mode |

The radio loads the card's firmware, exchanges data with the card through user-mode DMA (PCIe / CNVi) or WinUSB (USB), and on capable cards runs two "interfaces" at once:

- **Interface 0: AWDL.** Listens for and sends Apple's AWDL frames. AirDrop usually sits on channel 6, 44 or 149.
- **Interface 1: an ordinary Wi-Fi client.** Joins your router like any computer, using the [authentication method of your network](Modes-Concurrent-vs-On-Demand-en). **Only some radios have this**: Intel (BE200 / BE201 / BE211 are experimental) and MediaTek MT7902 / MT7925 / MT7922 / MT7920 do. MT7921 supports this on [one board revision](Supported-Cards-en) at 5 GHz. Other MT7921 boards, Realtek cards (including USB) and MT7927 run on demand only.

The service reads each card's capability list (`CardCatalog`): if a card can't keep Wi-Fi beside AirDrop, it runs on demand; if a card's Wi-Fi client can't do 2.4 GHz (these MediaTek cards), Concurrent mode joins only the router's 5 GHz band; and LAN-share-only cards (like Intel AC 3165) keep Windows' vendor driver untouched without enabling AirDrop.

### 3. awdld: speaking AWDL

`awdld` (based on the open-source OWL, Open Wireless Link) implements Apple's AWDL protocol: it agrees with nearby Apple devices on "when we meet on which channel", and presents the direct link as an IPv6 virtual adapter, **awdl0**.

### 4. The unified Rust protocol engine: moving files

AirDrop, OPPO Share, Xiaomi Share, Quick Share, LocalSend, and `WinDropService` all share one native Rust binary (`windrop-engine.exe`), launched as separate processes per role (no Python runtime is bundled):

- **The AirDrop engine** runs on `awdl0`: device discovery over mDNS, then HTTPS (port 8771 by default) for `/Discover`, `/Ask` and `/Upload`, streaming and unpacking files (including 8 GB+ files) straight to disk, and checking the target device identity on every send and retry so files never go to a different device with the same name ([#507](https://github.com/AybarsBarut/Archura-Windrop/pull/507)).
- **LAN protocols** (OPPO Share, Xiaomi Share, Quick Share, LocalSend) start on demand, unload when turned off, and run over LAN (Windows' Wi-Fi / Ethernet, or the `windrop` virtual adapter in Concurrent mode).
- **Huawei Share** is compiled separately as `windrop-huaweishare.exe` because of its GPL-3.0 license.

### 5. Bluetooth: saying hello

Before any Wi-Fi transfer, AirDrop uses **Bluetooth Low Energy (BLE)**:

- An iPhone with the share sheet open advertises over Bluetooth that it wants to AirDrop. In On-demand mode, windrop's tray app passively listens for exactly this to know when to take the card.
- The PC also sends a Bluetooth beacon to wake nearby iPhones so they start listening for AirDrop and list the PC. If no Apple device appears within 8 seconds it retries (at most twice per window open), and returning to an open window or finishing a send pulses again as needed—never repeatedly in the background.

So **Bluetooth has to be on and working**. If Windows couldn't start Bluetooth advertising, the radar says "Windows did not start Bluetooth advertising. Check Bluetooth, or open AirDrop on the other device."

### 6. Internet: the windrop virtual adapter

In Concurrent mode, interface 1's traffic is bridged to a TAP virtual adapter named **windrop**. Windows treats it as a wired adapter and gets an address by DHCP itself. So:

- the network icon shows "wired";
- proxy tools (such as FlClash / mihomo in TUN mode) may need their outbound interface set to `windrop`, which the **Clash TUN switching** module can do for you; see the [FAQ](FAQ-and-Troubleshooting-en);
- by default it keeps the PC's original Wi-Fi MAC address, so the router still sees the same device.

## Why it can be slow, and why it time-shares

A card can be on only one channel at a time. If your router is on 5 GHz channel 36 and AirDrop is on 149, the card hops between them: some of the time with the router, some with the iPhone. That's why:

- AirDrop and internet are both slower in Concurrent mode than when one has the card alone;
- it's fastest when the router and AirDrop share a channel (AX201, MT7922 and MT7925 have all reached 40–50+ MB/s with high-throughput mode on);
- **Settings → Card & advanced → Experimental** has "Apple-style time sharing when Wi-Fi and AirDrop use different channels", which tells the iPhone when the PC is away, as macOS does. On some machines it fixes "AirDrop stops working once windrop joins Wi-Fi" ([#35](https://github.com/AybarsBarut/Archura-Windrop/issues/35)).

## Optional modules and the sandbox

Android sharing, themes, the floating drop window and other extras are modules you can add or remove. windrop's own modules come with the installer; third-party plugins run in a separate process (`windrop-plugin-host.exe`) inside a Windows AppContainer sandbox and can use only the permissions listed when you install them. See [Plugins, store and themes](Plugins-Store-and-Themes-en).

## Giving the card back

When you pause AirDrop, on-demand goes idle, you quit, uninstall or run the one-click restore, the service stops the radio, binds the card to its original vendor driver again, and puts back the Wi-Fi networks Windows had saved. Windows then reconnects by itself.

## Further reading

- In the repository: [Architecture](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/ARCHITECTURE.md), [How it works and building](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/HOW-IT-WORKS.md)
- Drivers, DMA and risks: [DESIGN.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/DESIGN.md)
- Multi-card architecture: [HARDWARE.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/HARDWARE.md)
- Upstream code and licenses: [Credits](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/CREDITS.md)
