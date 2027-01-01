<p align="center">
  <img src="app/assets/windrop.png" width="128" alt="Archura Windrop: AirDrop for Windows app icon">
</p>

<h1 align="center">Archura Windrop: AirDrop for Windows</h1>

<p align="center">
  <b>Send and receive files between your Windows PC and iPhone, iPad, Mac or Android.</b><br>
  Open-source AirDrop for Windows 10 and 11 that runs on your PC's own Wi-Fi card, with Quick Share, Xiaomi Share, OPPO Share, Huawei Share and LocalSend in the same app.
</p>

<p align="center">
  <a href="https://github.com/AybarsBarut/Archura-Windrop/releases/latest"><img src="https://img.shields.io/github/v/release/AybarsBarut/Archura-Windrop?label=release" alt="Latest release"></a>
  <a href="https://github.com/AybarsBarut/Archura-Windrop/releases"><img src="https://img.shields.io/github/downloads/AybarsBarut/Archura-Windrop/total" alt="Total downloads"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-0078D4" alt="Windows 10 and 11, 64-bit">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--2.0--only-blue" alt="GPL-2.0-only license"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#supported-wi-fi-cards">Supported Wi-Fi cards</a> ·
  <a href="#faq">FAQ</a> ·
  <a href="docs/USAGE.md">User guide</a> ·
  <a href="#türkçe">Türkçe</a>
</p>

With a [supported Wi-Fi card](#supported-wi-fi-cards), your PC shows up in the normal AirDrop sheet on iPhone, iPad and Mac, with nothing to install on the Apple device. Without one, you can still share with Android phones and other computers over your local network.

## Download

Get the installer from [GitHub Releases](https://github.com/AybarsBarut/Archura-Windrop/releases/latest):

**`Archura-Windrop-Setup-v2.0.0-win-x64.exe`**

**Requirements**

- Windows 10 version 2004 (build 19041) or later, or Windows 11, 64-bit
- A [supported Wi-Fi card](#supported-wi-fi-cards) for AirDrop
- Bluetooth turned on, so iPhones can find the PC
- Administrator rights, and internet access on first install to fetch your card's firmware

The installer is unsigned, so Windows SmartScreen may show an **Unknown publisher** warning. Check the file against `SHA256SUMS.txt` in the release before you run it.

> [!NOTE]
> Version 2.0.0 replaces the AirPrint/IPP receiver (`Share → Print`) with a native Rust sharing engine. Upgrading from `v1.0.1` removes the old files, shortcuts and firewall rules for you. The AirPrint version is still available as [`v1.0.1`](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v1.0.1).

## Share files between Windows, iPhone and Android

| Ecosystem / Protocol | Peer Devices | Zero-App on Peer? | Notes |
|---|---|---|---|
| **Apple AirDrop** (native AWDL) | iPhone · iPad · Mac | ✅ Native | Appears directly in Apple's AirDrop sheet; supports **Contacts Only** (Apple ID sign-in or Mac cert import) and iOS / iPadOS 26.x |
| **OPPO Share** (experimental) | OPPO · OnePlus · realme | ✅ Native | BLE radar discovery & bidirectional LAN transfers on the same Wi-Fi, plus legacy **MTA v1** support |
| **Xiaomi Share** (HyperOS / MIUI, experimental) | Xiaomi · Redmi | ✅ Built in | Same-account QR sign-in or **Everyone (no sign-in)** mode over LAN via Lyra / mDNS, plus QR receive fallback |
| **Google Quick Share** (experimental) | Pixel · Samsung · Android | ✅ Native | Bidirectional LAN transfer with PIN confirmation (Everyone visibility) |
| **Huawei Share** (experimental) | Huawei · HarmonyOS | ✅ Native | Bidirectional LAN transfer built on [anDrop](https://github.com/TakeruF/androp) (GPL-3.0) |
| **LocalSend** (v2, experimental) | Android · iOS · macOS · Windows · Linux | LocalSend app | Universal LAN fallback with mutual TLS client certificates |
| **Rule-Based Cross-Ecosystem Relay** | AirDrop ⇄ OPPO Share ⇄ LocalSend | — | Local zero-config per-device relay rules |

A fresh install turns on AirDrop only. Enable the other protocols under **Settings → Plugins**.

## Features

- **Stay online while you share.** On cards with Concurrent mode, AirDrop and your Wi-Fi connection run at the same time. Other cards switch to AirDrop on demand and then return to Windows.
- **Share from Explorer.** Use the Windows 11 right-click menu, Send To, the Windows Share sheet, a global shortcut or the floating drop window.
- **Open iPhone photos on Windows.** Save a `.jpg` copy next to HEIC and Live Photo files, keep their timestamps and sort received files into folders.
- **Relay between ecosystems.** Forward files between AirDrop, OPPO Share and LocalSend with per-device rules.
- **Group your devices.** Link one device's different protocols into a single card.
- **Extend it.** Add themes and sandboxed plugins, or connect an AI assistant through the optional MCP server.
- **Fast native app.** The desktop client is written in Rust with GPUI, and its updater verifies every download with SHA-256.
- **12 languages**: English, Türkçe, 简体中文, 繁體中文, Français, Español, 한국어, 日本語, Русский, Українська, ไทย, العربية

## Supported Wi-Fi cards

AirDrop uses Apple's AWDL wireless protocol, so it needs a card that Windrop has a driver for. To find yours, open **Device Manager → Network adapters**.

- **Intel**: AX200, AX201, AX203, AX210, AX211, AX411, BE200, BE201, BE211, AC 9560, AC 9462, AC 9260, AC 8265
- **MediaTek / AMD**: MT7902, MT7920, MT7921 (RZ608), MT7922 (RZ616), MT7925 (RZ717), MT7927 (RZ738)
- **Realtek**: RTL8852BE, RTL8852CE, RTL8922AE, RTL8822CE, RTL8821CE, and USB adapters with RTL8832CU, RTL8852CU, RTL8821CU, RTL8811CU or RTL8851BU
- **Qualcomm**: selected WCN7850 (FastConnect 7800) boards
- **UGREEN**: AIC8800DC USB

Support varies by exact hardware ID, and some entries are experimental. Check the full list before you install.

<details>
<summary><b>Full compatibility table: hardware IDs, modes and test results</b></summary>

<!-- cards:begin -->
| Vendor | Backend | Model / Hardware ID | Mode | Status & evidence |
| --- | --- | --- | --- | --- |
| **Intel** | `iwxradio` | AX201 · Qu/QuZ<br><sub>8086:02F0 8086:06F0 8086:34F0 8086:3DF0 8086:4DF0 8086:43F0 8086:A0F0</sub> | Concurrent / On demand | <img src="docs/badges/tier-diamond.png" alt="Diamond" height="24"><br><sub>Common CNVi, not SoF/HR2.</sub> |
| **Intel** | `iwxradio` | AX200<br><sub>8086:2723</sub> | Concurrent / On demand | <img src="docs/badges/tier-diamond.png" alt="Diamond" height="24"><br><sub>Both concurrent race averages exceed 20 MB/s. TX / RX: 37.82 / 38.99 MB/s [#1](https://github.com/AybarsBarut/Archura-Windrop/issues/1) [#4](https://github.com/AybarsBarut/Archura-Windrop/issues/4)</sub> |
| **Intel** | `iwxradio` | AX210<br><sub>8086:2725</sub> | Concurrent / On demand | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>The leaderboard groups AX210, AX211 and AX411. [#14](https://github.com/AybarsBarut/Archura-Windrop/issues/14) [#18](https://github.com/AybarsBarut/Archura-Windrop/issues/18)</sub> |
| **Intel** | `iwxradio` | AX211 · So<br><sub>8086:7AF0 8086:7A70 8086:51F0 8086:51F1 8086:54F0 8086:7F70</sub> | Concurrent / On demand | <img src="docs/badges/tier-diamond.png" alt="Diamond" height="24"><br><sub>Standard GF radio. Check subsystem and RF. [#9](https://github.com/AybarsBarut/Archura-Windrop/issues/9) [#133](https://github.com/AybarsBarut/Archura-Windrop/issues/133)</sub> |
| **Intel** | `iwxradio` | AX411 / Killer AX1690 · So<br><sub>8086:7AF0 8086:7A70 8086:51F0 8086:51F1 8086:54F0 8086:7F70</sub> | Concurrent / On demand | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>GF4 radio. Family scores are not model scores. [#7](https://github.com/AybarsBarut/Archura-Windrop/issues/7)</sub> |
| **Intel** | `iwxradio` | AX203 / AX211 · Arrow Lake<br><sub>8086:7740</sub> | Concurrent / On demand | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>HR / GF; see BE201 for FM boards. [#30](https://github.com/AybarsBarut/Archura-Windrop/issues/30)</sub> |
| **Intel** | `iwxradio` | AC 9560 / 9462 · Qu/QuZ<br><sub>8086:02F0 8086:06F0 8086:34F0 8086:3DF0 8086:4DF0 8086:43F0 8086:A0F0</sub> | Concurrent / On demand | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>Supported CNVi platforms only, excluding A370 and 9DF0.</sub> |
| **Intel** | `iwxradio` | AX201 · SoF/HR2<br><sub>8086:7AF0 8086:7A70 · 00748086</sub> | Concurrent / On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>00748086 only. Width limits on 44 / 149; no race RX. TX / RX: 54.86 / — MB/s</sub> |
| **Intel** | `iwxradio` | AX211 · Ma<br><sub>8086:7E40</sub> | Concurrent / On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Retest cross-channel speeds. #551 and #552 pending. [#246](https://github.com/AybarsBarut/Archura-Windrop/issues/246) [#549](https://github.com/AybarsBarut/Archura-Windrop/issues/549) [#551](https://github.com/AybarsBarut/Archura-Windrop/issues/551) [#552](https://github.com/AybarsBarut/Archura-Windrop/issues/552)</sub> |
| **Intel** | `iwxradio` | AX211 · Bz / GF<br><sub>8086:A840 · 00908086 00948086 00988086 009C8086</sub> | Concurrent / On demand | <img src="docs/badges/tier-bronze.png" alt="Bronze" height="24"><br><sub>Built in. Needs two-way evidence for this variant. [#383](https://github.com/AybarsBarut/Archura-Windrop/issues/383)</sub> |
| **Intel** | `iwxradio` | AX211 · Panther Lake GF<br><sub>8086:E440 · 00948086</sub> | Concurrent / On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>GF subsystem; two-way test on one PC. [#428](https://github.com/AybarsBarut/Archura-Windrop/issues/428)</sub> |
| **Intel** | `iwxradio` | BE200<br><sub>8086:272B</sub> | Concurrent / On demand 🧪 | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Experimental concurrent mode; retest cross-channel startup and recovery. [#438](https://github.com/AybarsBarut/Archura-Windrop/issues/438) [#439](https://github.com/AybarsBarut/Archura-Windrop/issues/439) [#528](https://github.com/AybarsBarut/Archura-Windrop/issues/528) [#617](https://github.com/AybarsBarut/Archura-Windrop/issues/617)</sub> |
| **Intel** | `iwxradio` | BE201 · FM<br><sub>8086:A840 8086:7740</sub> | Concurrent / On demand 🧪 | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Exclude AX211 on A840. On 7740: 00E0 / 00E4 / 00E8 / 00EC (8086) only. [#540](https://github.com/AybarsBarut/Archura-Windrop/issues/540) [#656](https://github.com/AybarsBarut/Archura-Windrop/issues/656)</sub> |
| **Intel** | `iwxradio` | BE211 · Panther Lake WH<br><sub>8086:E440</sub> | Concurrent / On demand 🧪 | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Excludes 00948086. Retest long concurrent sessions. TX / RX: 14.85 / 6.02 MB/s [#477](https://github.com/AybarsBarut/Archura-Windrop/issues/477) [#558](https://github.com/AybarsBarut/Archura-Windrop/issues/558) [#572](https://github.com/AybarsBarut/Archura-Windrop/issues/572)</sub> |
| **MediaTek** | `mtkradio` | MT7922 / AMD RZ616<br><sub>14C3:7922 14C3:0616 0B48:7922</sub> | Concurrent / On demand (5 GHz) | <img src="docs/badges/tier-diamond.png" alt="Diamond" height="24"><br><sub>Some systems report hand-back issues. Keep the OEM driver available. [#387](https://github.com/AybarsBarut/Archura-Windrop/issues/387) [#529](https://github.com/AybarsBarut/Archura-Windrop/issues/529) [#620](https://github.com/AybarsBarut/Archura-Windrop/issues/620)</sub> |
| **MediaTek** | `mtradio` | MT7925 / AMD RZ717<br><sub>14C3:7925 14C3:0717</sub> | Concurrent / On demand (5 GHz) | <img src="docs/badges/tier-diamond.png" alt="Diamond" height="24"><br><sub>MT7925 race values; tier based on prior tests, #547 pending. TX / RX: 40.25 / 14.85 MB/s [#547](https://github.com/AybarsBarut/Archura-Windrop/issues/547)</sub> |
| **MediaTek** | `mtradio` | MT7902<br><sub>14C3:7902</sub> | Concurrent / On demand (5 GHz) | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>Concurrent mode requires 5 GHz. [#34](https://github.com/AybarsBarut/Archura-Windrop/issues/34) [#47](https://github.com/AybarsBarut/Archura-Windrop/issues/47)</sub> |
| **MediaTek** | `mtkradio` | MT7920<br><sub>14C3:7920</sub> | Concurrent / On demand (5 GHz) | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>Two Acer Nitro two-way tests; 5 GHz concurrency and driver hand-back verified. [#490](https://github.com/AybarsBarut/Archura-Windrop/issues/490) [#505](https://github.com/AybarsBarut/Archura-Windrop/issues/505)</sub> |
| **MediaTek** | `mtkradio` | MT7921<br><sub>14C3:7961 · SUBSYS_46801A3B&REV_00</sub> | Concurrent / On demand (5 GHz) | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Only this board and revision. Two-way AirDrop on channel 149 with Wi-Fi on 161. Resume and sustained load still need testing. [#537](https://github.com/AybarsBarut/Archura-Windrop/issues/537) [#644](https://github.com/AybarsBarut/Archura-Windrop/issues/644)</sub> |
| **MediaTek** | `mtkradio` | MT7921 / AMD RZ608<br><sub>14C3:7961 14C3:0608</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Other MT7921 boards and RZ608. 7961: 41 TX / 49 RX MB/s in #643. [#623](https://github.com/AybarsBarut/Archura-Windrop/issues/623) [#643](https://github.com/AybarsBarut/Archura-Windrop/issues/643) [#644](https://github.com/AybarsBarut/Archura-Windrop/issues/644)</sub> |
| **MediaTek** | `mtradio` | MT7927 / AMD RZ738<br><sub>14C3:7927 14C3:6639 14C3:0738</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Experimental, one two-way setup.</sub> |
| **Realtek** | `devourer` | RTL8852CE<br><sub>10EC:C852</sub> | On demand | <img src="docs/badges/tier-gold.png" alt="Gold" height="24"><br><sub>Two-way on-demand tests.</sub> |
| **Realtek** | `rtw89radio` | RTL8922AE<br><sub>10EC:8922</sub> | On demand | <img src="docs/badges/tier-gold.png" alt="Gold" height="24"><br><sub>22–33 MB/s. Does not include 892B. [#256](https://github.com/AybarsBarut/Archura-Windrop/issues/256)</sub> |
| **Realtek** | `rtw89radio` | RTL8922AE-VS<br><sub>10EC:892B</sub> | On demand | <img src="docs/badges/tier-bronze.png" alt="Bronze" height="24"><br><sub>Separate ID. Needs two-way and restore tests. [#533](https://github.com/AybarsBarut/Archura-Windrop/issues/533) [#534](https://github.com/AybarsBarut/Archura-Windrop/issues/534)</sub> |
| **Realtek** | `devourer` | RTL8852BE<br><sub>10EC:B852</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>B852: 32–40 MB/s both ways on one device; confirm B85B separately.</sub> |
| **Realtek** | `devourer` | RTL8852BE · B85B<br><sub>10EC:B85B</sub> | On demand | <img src="docs/badges/tier-bronze.png" alt="Bronze" height="24"><br><sub>Built-in ID. Retest this variant separately.</sub> |
| **Realtek** | `devourer` | RTL8822CE<br><sub>10EC:C822</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>One two-way setup. More samples needed.</sub> |
| **Realtek** | `devourer` | RTL8821CE<br><sub>10EC:C821</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Two-way Mac transfer confirmed on 3.5.0 Stable. [#565](https://github.com/AybarsBarut/Archura-Windrop/issues/565)</sub> |
| **Realtek** | `devourer` | RTL8832CU / RTL8852CU · USB<br><sub>2357:0150</sub> | On demand · USB | <img src="docs/badges/tier-gold.png" alt="Gold" height="24"><br><sub>TP-Link, 200 MB both ways. [#531](https://github.com/AybarsBarut/Archura-Windrop/issues/531)</sub> |
| **Realtek** | `devourer` | MSI GUAXE54 · RTL8852CU · USB<br><sub>0DB0:991D</sub> | On demand · USB | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Experimental, on demand only. Two-way AirDrop on channel 6 with a patched 3.8.2 build. Discovery on 149 varied. A later trial confirmed reception and automatic hand-back. [#840](https://github.com/AybarsBarut/Archura-Windrop/issues/840)</sub> |
| **Realtek** | `devourer` | RTL8821CU · USB<br><sub>0BDA:C820 · MI_02</sub> | On demand · USB | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>MI_02 only. Disable onboard MI_00 Bluetooth and use an external BLE adapter with peripheral support. [#525](https://github.com/AybarsBarut/Archura-Windrop/issues/525) [#599](https://github.com/AybarsBarut/Archura-Windrop/issues/599)</sub> |
| **Realtek** | `devourer` | RTL8851BU · USB<br><sub>0BDA:B851 · MI_02</sub> | On demand · USB | <img src="docs/badges/tier-gold.png" alt="Gold" height="24"><br><sub>On demand only. Two-way 1 GB AirDrop measured (PC→iPhone 4.6 MiB/s, iPhone→PC 7.5 MiB/s) and built-in Bluetooth keeps working. On the v3.7.2 release, 3/3 idle hand-backs rejoined the previous Wi-Fi in 16.2–22.2 s; not auto-rejoining when Windows was not on Wi‑Fi is by design. Host-side tuning has no further gain. The old ~5 min wait was a test netsh query issued during hand-back; the service finished in ~2 s, and the probe is fixed. Normal use is unaffected. See RTL8851BU.md. [#775](https://github.com/AybarsBarut/Archura-Windrop/issues/775) [#779](https://github.com/AybarsBarut/Archura-Windrop/issues/779)</sub> |
| **Realtek** | `devourer` | RTL8811CU · USB<br><sub>0BDA:C811</sub> | On demand · USB | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Wi-Fi only. Photos tested both ways; retest large files. [#614](https://github.com/AybarsBarut/Archura-Windrop/issues/614)</sub> |
| **UGREEN** | `aicradio` | AIC8800DC · USB<br><sub>A69C:88DE</sub> | On demand · USB | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Experimental (Stage 3), 2.4 GHz ch 6 / 20 MHz 1SS only; one-PC two-way AirDrop with an iPhone (~0.1–0.2 MB/s) and automatic aicusbwifi hand-back verified. Large-file tuning and sleep/wake pending.</sub> |
| **Intel** | `iwmradio` | AC 9560 · Jefferson Peak<br><sub>8086:A370</sub> | Concurrent / On demand 🧪 | <img src="docs/badges/tier-platinum.png" alt="Platinum" height="24"><br><sub>A370 only. On v3.7.3 at router channel 149, concurrent mode moved the same 1.28 GB file both ways (iPad→PC 34.8 MiB/s, PC→iPad 21.8 MiB/s) with Wi‑Fi connected throughout (12–13 ms ping); switching back restored Wi‑Fi in ~21 s with working Internet (90 s idle on-demand hand-back rejoined in ~15 s). v3.8.1 Preview adds cross-channel operation, tested both ways with a 628 MB file on Wi-Fi channel 40 and AirDrop channel 44. [#653](https://github.com/AybarsBarut/Archura-Windrop/issues/653) [#659](https://github.com/AybarsBarut/Archura-Windrop/issues/659) [#799](https://github.com/AybarsBarut/Archura-Windrop/issues/799) [#809](https://github.com/AybarsBarut/Archura-Windrop/issues/809) [#815](https://github.com/AybarsBarut/Archura-Windrop/issues/815)</sub> |
| **Intel** | `iwmradio` | AC 9260 · Thunder Peak<br><sub>8086:2526</sub> | On demand | <img src="docs/badges/tier-bronze.png" alt="Bronze" height="24"><br><sub>Experimental on-demand, shares the 9560 (A370) backend with the official 9260 firmware. [#777](https://github.com/AybarsBarut/Archura-Windrop/issues/777)</sub> |
| **Intel** | `iwmradio` | AC 8265 · 8000 family<br><sub>8086:24FD</sub> | On demand 🧪 | <img src="docs/badges/tier-bronze.png" alt="Bronze" height="24"><br><sub>8000-family API 36 backend and firmware are wired; startup, two-way transfer, and hand-back remain unverified on 8265 hardware.</sub> |
| **Qualcomm** | `qcaradio` | WCN7850 · FastConnect 7800<br><sub>17CB:1107 · E0F7105B</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>Automatic takeover restricted to verified E0F7105B (BDF: bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0f7,qmi-chip-id=2,qmi-board-id=255); one-PC two-way (23.1 MiB/s RX / 30.8 MiB/s TX) and qcwlan restore. [#670](https://github.com/AybarsBarut/Archura-Windrop/issues/670)</sub> |
| **Qualcomm** | `qcaradio` | WCN7850 · FastConnect 7800<br><sub>17CB:1107 · 80001EAC</sub> | On demand | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>One-PC test: small files both ways with an iPhone (channel 44) and qcwlan restore. Large files and long sessions are untested. [#743](https://github.com/AybarsBarut/Archura-Windrop/issues/743)</sub> |
| **Qualcomm** | `qcaradio` | WCN7850 · FastConnect 7800<br><sub>17CB:1107 · E0E617AA</sub> | Concurrent / On demand 🧪 | <img src="docs/badges/tier-silver.png" alt="Silver" height="24"><br><sub>One-PC test (Lenovo ThinkPad T14s Gen 6 / NCM825): on-demand two-way AirDrop with an iPhone on ch 149 (7.13 MB RX ~5.5 MiB/s, 5.0 MiB TX 11.0 MiB/s); concurrent 5 GHz ch 36 (80 MHz WPA2) beside AWDL ch 149 verified live (VHT80 MCS9 & experimental Wi-Fi 6 HE80 MCS11 LDPC, 100% TX ACK, zero HW CCMP RX errors, 13–16.9 Mbps internet download over TAP, simultaneous 5.0 MiB iPhone AirDrop with 0% Wi-Fi ping loss) plus clean qcwlan restore. Large files, ch 44, and sleep/resume remain untested.</sub> |

**[Adapter status & evidence ↗](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md?lang=en)** · All supported cards / In progress / Not supported · 2026-12-26

TX / RX are top per-direction concurrent AirDrop race averages, not peaks. A dash means no result. Grouped models are not split. [Race](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md) · [Card Lab](docs/CARD-LAB.md)
<!-- cards:end -->

</details>

> **RTL8821CU warning:** Disable the card's built-in `MI_00` Bluetooth and use an external BLE adapter supporting the LE peripheral role.
> Full PCI IDs, firmware, and porting guide: **[Compatibility](docs/COMPATIBILITY.md)** · **[Card Lab](docs/CARD-LAB.md)**.

## FAQ

### Can I use AirDrop on Windows?

Yes, if your PC has a supported Wi-Fi card and Bluetooth. Windows has no built-in AirDrop, so Windrop adds it by running the AirDrop wireless protocol on your existing card.

### Do I need to install an app on my iPhone?

No. Your PC appears in the AirDrop share sheet like any other nearby device. Only LocalSend needs an app on the other side.

### Will I lose internet while using AirDrop?

Not in Concurrent mode. In On demand mode, Wi-Fi disconnects while AirDrop is using the card and comes back afterwards. See [the two modes compared](docs/wiki/Modes-Concurrent-vs-On-Demand-en.md).

### What if my Wi-Fi card is not supported?

AirDrop will not work with that card, but Quick Share, Xiaomi Share, OPPO Share, Huawei Share and LocalSend work over your local network.

### Why did the Windows Wi-Fi icon disappear?

In Concurrent mode Windrop runs the Wi-Fi card, so Windows shows a wired connection. Change networks from the tray menu under **Wi-Fi…**, or switch to On demand mode to get the icon back.

### Does Windrop upload my files?

No. Files go directly to the device you choose. Windrop goes online for things like update checks, firmware downloads and Apple ID sign-in, all listed in the [privacy notes](docs/PRIVACY.md).

More help: [Troubleshooting](docs/wiki/FAQ-and-Troubleshooting-en.md) · [Support](docs/SUPPORT.md) · [Uninstall and restore Wi-Fi](docs/wiki/Uninstall-and-Restore-Wi-Fi-en.md)

## Türkçe

**Archura Windrop, Windows için açık kaynaklı bir AirDrop uygulamasıdır.** iPhone, iPad, Mac ve Android cihazlarla Windows bilgisayarınız arasında kablosuz dosya, fotoğraf ve video aktarır.

### Windows'ta AirDrop nasıl kullanılır?

1. [GitHub Releases](https://github.com/AybarsBarut/Archura-Windrop/releases/latest) sayfasından `Archura-Windrop-Setup-v2.0.0-win-x64.exe` dosyasını indirin ve `SHA256SUMS.txt` ile doğrulayın.
2. Kurulumu yönetici olarak çalıştırın. `v1.0.1` sürümünden yükseltiyorsanız eski AirPrint dosyaları ve güvenlik duvarı kuralları otomatik temizlenir.
3. Uygulamayı açın ve **Ayarlar → Genel → Dil** bölümünden **Türkçe** seçin.
4. Bluetooth'u açın. iPhone'da **Paylaş → AirDrop** menüsünden bilgisayarınızı seçin.

AirDrop için [desteklenen bir Wi-Fi kartı](#supported-wi-fi-cards) gerekir. Kartınız desteklenmiyorsa Quick Share, Xiaomi Share, OPPO Share, Huawei Share ve LocalSend yerel ağınızda çalışmaya devam eder.

## Documentation

- [User guide](docs/USAGE.md) and [installation](docs/wiki/Installation-en.md)
- [How it works](docs/HOW-IT-WORKS.md), [architecture](docs/ARCHITECTURE.md) and [building from source](docs/HOW-IT-WORKS.md#building-from-source)
- [Plugins](docs/PLUGINS.md), [themes](docs/THEMES.md) and the [MCP server](docs/wiki/MCP-en.md)
- [Changelog](CHANGELOG.md)

Found a bug? [Open an issue](https://github.com/AybarsBarut/Archura-Windrop/issues/new) and attach the diagnostic report from the tray menu.

## License

**GNU General Public License v2.0 only (`GPL-2.0-only`)**. See [LICENSE](LICENSE), [NOTICE.md](NOTICE.md), [credits](docs/CREDITS.md) and the [GPUI 0.3.0 Apache-2.0 linking exception](docs/GPUI.md).

### Disclaimer

- Archura Windrop is **not** affiliated with, sponsored by, or endorsed by Apple, Microsoft, Google, Huawei, Xiaomi, OPPO, vivo, Honor, Intel, MediaTek, Realtek, or Qualcomm.
- AirDrop, iPhone, iPad, Mac, Windows, Quick Share, Huawei Share, Xiaomi Share, OPPO Share, LocalSend, and all other names are trademarks of their respective owners and are used strictly for descriptive compatibility purposes.
- This software is experimental and provided "AS IS" under GPL-2.0-only without warranty of any kind. Users are responsible for complying with applicable local radio-frequency and legal regulations.
