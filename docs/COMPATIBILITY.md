# Wi-Fi Card Compatibility

[Grades and progress](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md?lang=en) · [Card Lab](CARD-LAB.md)

English · [简体中文](COMPATIBILITY.zh-CN.md) · [Back to README](../README.md) · [Architecture & Driver Roadmap](HARDWARE.md)

windrop drives the Wi-Fi chip directly from user mode so Windows can speak Apple's AWDL protocol natively. As windrop expands beyond Intel into multi-vendor cards, every card family uses a modular backend behind `CardCatalog` and `radio_backend.h`:

- **Built-in native support (no hidden experimental switches)**: once a card family's backend passes CI build and offline self-tests, it ships built-in so users can install and use it out of the box.
- **Auto-detection first, manual selection fallback**: windrop automatically detects supported PCIe Wi-Fi cards; multi-NIC / unmatched-ID manual selection at install time and in Settings is actively being rolled out.
- **Honest verification status**: we distinguish **Author-tested**, **User-reported working**, **Built-in (untested)**, and **In development / Planned**.

## Networking Modes by Capability

| Mode | What it does | Required radio capability |
|---|---|---|
| **Wi-Fi + AirDrop together (Concurrent)** | windrop runs both your Wi-Fi connection and AWDL on one card. | Backend includes a user-mode Wi-Fi station (`supports_station = true`). |
| **On-Demand** | Windows' native driver runs Wi-Fi normally; windrop takes the card only while sending/receiving AirDrop and hands it right back. | Core AWDL listener/injector only (works for cards without a user-mode Wi-Fi station). |

---

## Intel (`VEN_8086`) — `iwx` backend

| Card / Family | PCI Device IDs | Firmware | Modes | Status |
|---|---|---|---|---|
| **Intel Wi-Fi 6 AX201** 160 MHz (CNVi) | `02F0` `06F0` `34F0` `3DF0` `4DF0` `43F0` `A0F0` | `Qu/QuZ-hr-b0-68` | Concurrent & On-Demand | ✅ **Author-tested** (`43F0` QuZ) |
| **Intel Wi-Fi 6 AX200** (discrete) | `2723` | `cc-a0-68` | Concurrent & On-Demand | ✅ **User-reported working** ([#1](../../../issues/1), [#4](../../../issues/4)) |
| **Intel Wi-Fi 6E AX210** (discrete) | `2725` | `ty-a0-gf-a0-68` + PNVM | Concurrent & On-Demand | ✅ **User-reported working** ([#14](../../../issues/14), [#18](../../../issues/18), [#11](../../../issues/11)) |
| **Intel Wi-Fi 6E AX211** (CNVi, 12th gen+) | `7AF0` `7A70` `51F0` `51F1` `54F0` `7F70` | `so-a0-gf-a0-68` + PNVM | Concurrent & On-Demand | ✅ **User-reported working** ([#9](../../../issues/9)); discovery tuning ([#16](../../../issues/16)) |
| Intel Wireless-AC 9560 / 9462 / 9461 (Qu/QuZ CNVi) | same as AX201 | `Qu/QuZ-jf-b0-68` | Concurrent & On-Demand | ⚠️ Built-in, untested |
| Intel Wi-Fi 6E AX411 / Killer AX1690 (CNVi) | same as AX211 | `so-a0-gf4-a0-68` + PNVM | Concurrent & On-Demand | ⚠️ Built-in, untested ([#7](../../../issues/7)) |
| Intel Wi-Fi 6 AX203 / 9560 (So CNVi) | same as AX211 | `so-a0-hr/jf-b0-68` | Concurrent & On-Demand | ⚠️ Built-in, untested |
| Intel Wi-Fi 6 AX201 (SoF/HR2) | `7AF0` / `7A70`, `SUBSYS_00748086` | `so-a0-hr-b0-68` | Concurrent & On-Demand | 🧪 Community-tested both ways (rare variant, not the common AX201); uses 20 MHz on channels 44 and 149 automatically, see [AX201-SOF.md](AX201-SOF.md) |
| **Intel Wi-Fi 6 AX203** (Bz, Arrow Lake CNVi) | `7740` | linux-firmware `bz-b0-hr-b0-100` + PNVM, MLD | Concurrent & On-Demand | ✅ **Tested on hardware**: two-way AirDrop with a Mac |
| **Intel Wi-Fi 6E AX211** (Ma, Meteor Lake CNVi) | `7E40` | linux-firmware `ma-b0-gf-a0-89` + PNVM, MLD | Concurrent & On-Demand | 🧪 **Built-in, experimental; AirDrop works both ways with an iPhone on one tested PC.** PC → iPhone is about 0.3 MB/s while the iPhone is on a home Wi-Fi channel other than 149 (it keeps 2 of 16 AWDL slots there), about 4.3 MB/s with the iPhone's Wi-Fi off |
| Intel `Ma` (other) / `SnJ` | `2729` `2726` | — | — | 🚧 Planned |
| **Intel Wi-Fi 7 BE200** (`bz`/`gl`) | `272B` | API 100, MLD | Concurrent (experimental) / On demand | Silver · Concurrent support and startup fixes merged; retest cross-channel operation. [#438](../../../pull/438) [#439](../../../pull/439) [#617](../../../issues/617) |
| Intel Wi-Fi 6E AX211 (Bz, Lunar Lake CNVi) | `A840` (subsystem `009x`) | linux-firmware `bz-b0-gf-a0-100` + PNVM, MLD | Concurrent & On-Demand | 🧪 Experimental, since v2.8.7 ([#383](../../../issues/383)) |
| **Intel Wi-Fi 7 BE201** (`bz`, CNVi) | `A840`; `7740` (subsystems `00E0` `00E4` `00E8` `00EC`) | linux-firmware `bz-b0-fm-c0-c107` (PNVM embedded), MLD | Concurrent (experimental) & On-Demand | 🧪 **Built-in, experimental; AirDrop works both ways with an iPhone and a Mac on one tested `A840` PC** (On one `A840/00E48086` PC with c107 TX A-MPDU enabled by default, On-Demand TX reached 31.5 MiB/s to an iPhone Duo (HE80) and 15.9 MiB/s to a 2014 iMac (automatic VHT80 fallback). Cross-channel Concurrent (AP 36, AWDL 149) measured 12–15.2 MiB/s TX and 10.2–19.1 MiB/s RX. Mixed WPA2/WPA3 kept Internet access during transfer (Windows GCMP-256, windrop CCMP-128 with the shared password). A reconnect restarts the firmware with about 13 to 25 s without Wi-Fi or AirDrop; [BE200.md](BE200.md)). The `7740` FM subsystems (#347) use the same firmware with Phase 1 launch arguments (no `--aggregate`) pending hardware tests. A BE211 on either ID (WH radio) needs other firmware and is refused |
| **Intel Wi-Fi 7 BE211** (`sc`, Panther Lake CNVi) | `E440` | linux-firmware `sc-a0-wh-b0-c102` (PNVM embedded), MLD | Concurrent (experimental) & On-Demand | 🧪 **Built-in, experimental** ([#477](../../../pull/477)). Measured with an iPhone 16 Pro: sending peaks at 24.6 MB/s and holds 18 MB/s or more (A-MPDU on the MLD path, VHT80, one stream), receiving 23.8 MB/s |
| Intel Wi-Fi 6E AX211 (Panther Lake CNVi) | `E440` (subsystem `0094`) | linux-firmware `sc-a0-gf-a0-100`, MLD | Concurrent & On-Demand | 🧪 Experimental |
| Intel AC 9560 (`A370`) | `A370` | `iwmradio` | Concurrent (experimental) & On-Demand | Platinum · A370 only. On v3.7.3 at router channel 149, concurrent mode moved the same 1.28 GB file both ways (iPad→PC 34.8 MiB/s, PC→iPad 21.8 MiB/s) with Wi‑Fi connected throughout (12–13 ms ping); switching back restored Wi‑Fi in ~21 s with working Internet (90 s idle on-demand hand-back rejoined in ~15 s). v3.8.1 Preview adds cross-channel operation, tested both ways with a 628 MB file on Wi-Fi channel 40 and AirDrop channel 44. [#809](../../../pull/809) [#815](../../../pull/815) |
| Intel AC 9260 (`2526`) | `2526` | `iwmradio` | On demand | 🧪 Experimental |
| Intel AC 8265 (`24FD`) | `24FD` | `iwmradio` (8000 family, API 36) | On demand only | 🧪 Backend and firmware are wired, but no 8265 hardware bring-up, two-way AirDrop, or Wi-Fi hand-back has been verified; keep experimental until Stage 3 testing. |
| 8th–9th gen Intel 9560 (`9DF0`) | `9DF0` | `iwm` legacy FH DMA | — | ❌ Not supported |

---

## LAN-share-only adapters (not AirDrop radios)

| Adapter | PCI ID | LAN sharing | AirDrop / AWDL |
|---|---|---|---|
| Intel Dual Band Wireless-AC 3165 | `8086:3165` (tested board: `SUBSYS_44108086`, `REV_79`) | Xiaomi HyperOS Share over the existing Windows Wi-Fi connection | **Not supported.** No AirDrop radio backend or firmware is added; Windows keeps the Intel driver. |

## Realtek (`VEN_10EC`) — `devourer` & `rtw89radio` backends

| Card / Family | PCI Device IDs | Modes | Status |
|---|---|---|---|
| **Realtek RTL8852CE** | `C852` | On-Demand (native Wi-Fi kept by Windows) | Gold · Two-way on-demand tests. |
| **Realtek RTL8922AE** | `8922` | On-Demand only | 🧪 **Experimental**, two-way AirDrop tested with an iPhone. With Block Ack, Windows → iPhone measured **22.0–26.8 MB/s**, and iPhone → Windows measured **33.1 MB/s**. See the [RTL8922AE hardware and test notes](RTL8922AE.md) for the tested builds and setup. |
| **Realtek RTL8852BE** | `B852` `B85B` | On-Demand (native Wi-Fi kept by Windows) | 🧪 **Experimental** (`windrop-radio-rtl.exe` / `devourer` 8852B PCIe non-V1 AX DMA + 32-bit `< 4 GiB` DMA). Hardware bring-up, firmware boot (`u2_nicce`), ch 149 / 80 MHz RXQ/RPQ DMA loop, and clean vendor-driver hand-back verified on `10EC:B852`; two-way AirDrop with an iPhone tested on that PC: about 32 MB/s from and 36–40 MB/s to the iPhone (372 MB video, ch 149 / 80 MHz). The card's own Bluetooth pauses while a transfer runs |
| **Realtek RTL8822CE** | `C822` | On-Demand (native Wi-Fi kept by Windows) | 🧪 **Experimental** (`windrop-radio-rtl.exe` / `devourer` 8822C on the 88xx ring plane). Firmware boot, two-way AirDrop with an iPhone and hand-back to the Windows driver tested on one PC ([#462](https://github.com/AybarsBarut/Archura-Windrop/pull/462)). No frame aggregation yet, so transfers are slower than on the RTL8852 cards |
| **Realtek RTL8821CE** | `C821` | On-Demand (native Wi-Fi kept by Windows) | Silver · Two-way Mac transfer confirmed on 3.5.0 Stable. [#565](../../../issues/565) |
| Realtek RTL8851BE (PCIe) | `B851` | On-Demand | 🚧 Planned (PCIe variant untested; USB `0BDA:B851` is supported, see below) |
| Realtek RTL8852AE | `8852` | On-Demand | 🗓️ Planned |

### Realtek USB (`devourer` backend, WinUSB takeover)

The USB path does not use the PCIe register proxy: `windrop-radio-rtl.exe --usb <vid>:<pid>` drives the adapter over libusb (WinUSB on Windows), with no BAR and no kernel driver. `--usb 2357:0150` drives the C8852C die (the same silicon as the PCIe RTL8852CE); `--usb 0bda:c820` drives the RTL8821CU through devourer's Jaguar2 HAL (chip-id 0x09 from SYS_CFG2), 1T1R (40 MHz HT MCS7/40 on 5 GHz, 20 MHz on 2.4 GHz). Binding WinUSB and taking the card need administrator rights; the card is offline while AirDrop has it and is handed back to the Realtek / TP-Link driver afterwards.

> **RTL8821CU: disable the card's built-in `MI_00` Bluetooth and use an external BLE adapter with the LE peripheral role.** With the Realtek Bluetooth driver enabled the radio stalls at `polling FW boot`, and the card's built-in Bluetooth does not support the LE peripheral role, so the adapter may install while discovery stays empty. On-Demand only; 5 GHz 40 MHz HT MCS7/40 / 2.4 GHz 20 MHz; measured about 1.5–2.9 MB/s.

| Card / Family | USB ID | Modes | Status |
|---|---|---|---|
| **Realtek RTL8832CU / RTL8852CU** (C8852C die) | `2357:0150` (TP-Link RTL8832CU, `USB\VID_2357&PID_0150`) | On-Demand only (WinUSB, administrator, offline while active) | Gold · TP-Link, 200 MB both ways. [#531](../../../issues/531) |
| **MSI GUAXE54** (RTL8852CU, C8852C) | `0DB0:991D` | On-Demand only (WinUSB) | Silver · Experimental. Pin channel 6 for two-way AirDrop. Discovery on 149 varied. See the [opt-in trial and field results](GUAXE54.md). [#840](../../../issues/840) |
| **Realtek RTL8821CU** (Jaguar2 C8821C, 1T1R) | `0BDA:C820` (WLAN interface: `USB\VID_0BDA&PID_C820&MI_02`) | On-Demand only (WinUSB, 40 MHz HT MCS7/40 on 5 GHz / 20 MHz on 2.4 GHz, one spatial stream) | Silver · MI_02 only. External BLE required; beware MI_00 Bluetooth conflict. [#525](../../../issues/525) [#599](../../../issues/599) |
| **Realtek RTL8811CU** (Jaguar2 C8821C, 1T1R, single Wi-Fi interface) | `0BDA:C811` (`USB\VID_0BDA&PID_C811`) | On-Demand only (WinUSB, 40 MHz HT MCS7/40 on 5 GHz / 20 MHz on 2.4 GHz, one spatial stream) | Silver · Wi-Fi only. Photos tested both ways; retest large files. [#614](../../../issues/614) |
| **Realtek RTL8851BU** (C8851B, 1T1R) | `0BDA:B851` (WLAN interface: `USB\VID_0BDA&PID_B851&MI_02`) | On-Demand only (WinUSB, 80 MHz 1SS MCS4; no concurrent Wi-Fi) | Gold · Two-way 1 GB AirDrop measured (PC→iPhone 4.6 MiB/s, iPhone→PC 7.5 MiB/s) and built-in Bluetooth keeps working. On the v3.7.2 release, 3/3 idle hand-backs rejoined Wi-Fi in 16.2–22.2 s; not auto-rejoining when Windows was not on Wi-Fi is by design. Host-side tuning has no further gain. The old ~5 min WLAN wait was a test netsh query during hand-back (service finished in ~2 s; probe fixed); normal use is unaffected. [#775](../../../issues/775) [#779](../../../issues/779) |

> **RTL8851BU (`0BDA:B851`) is built-in, On-Demand only, and rated Gold.** `MI_02` is driven over WinUSB while `MI_00` stays on Windows Bluetooth (install the official B851 Bluetooth driver, then reboot). Concurrent Wi-Fi is not supported; internet over another NIC works while AirDrop is on. See [RTL8851BU.md](RTL8851BU.md).

---

## AICSemi / UGREEN USB (`VID_A69C`) — `aicradio` (`windrop-radio-aic.exe`)

| Card / Family | USB ID | Modes | Status |
|---|---|---|---|
| **UGREEN AIC8800DC** (Wi-Fi 6 2.4 GHz only, `chip_id=0x07`, `sub_id=1`) | `A69C:88DE` (`USB\VID_A69C&PID_88DE`) | On-Demand only (WinUSB, 2.4 GHz channel 6 / 20 MHz, single spatial stream) | 🧪 **Experimental (Stage 3)** — Two-way AirDrop with an iPhone verified on one PC (channel 6 / 20 MHz; receive ~0.1 MiB/s across 1–5/16 ch6 slots; send ~0.2 MB/s; automatic hand-back to `aicusbwifi`). Uses user-mode WinUSB ROM patch + DPD/RF bring-up, NXMAC `MAC_CNTRL_1 (0x4032004C)` hardware auto-ACK enablement, ADDBA decline, and AWDL window-aware retries. Large-file throughput tuning (Stage 4), Concurrent Wi-Fi (Stage 5), and sleep/wake hardening (Stage 6) are not implemented yet. |

---

## MediaTek (`VEN_14C3`) — `mt76` (`windrop-radio-mt.exe`) & `mtkradio` (`windrop-radio-mtk.exe`)

| Card / Family | PCI Device IDs | Modes | Status |
|---|---|---|---|
| **MediaTek MT7902** | `7902` | Concurrent (5 GHz Wi-Fi only) & On-Demand | ⚠️ user-mode mt76/mt7921 port (`mtradio/`). Concurrent: the firmware has one channel, so the radio time-shares it between the router and AWDL (about 3/4 of the time on the router, less while AirDrop moves data; ~3.5 MB/s download and ~1.3 MB/s upload measured with firmware rate control and the router's A-MPDUs, host-side CCMP). AirDrop both ways verified on one card (ASUS desktop, `SUBSYS_60401A3B`, iPhone on 5 GHz ch 44): A-MPDU both ways, ~15 MB/s receive, ~5 MB/s send. On 2.4 GHz frames needing an ACK never complete, so it sends without ACK there. Needs linux-firmware's `WIFI_*_MT7902*` (the Windows driver's copy ignores UNI commands) |
| **MediaTek MT7922 / RZ616** | \`7922\` \`0616\` | 5 GHz Concurrent / On-Demand | **Diamond** (\`mtkradio\`, \`windrop-radio-mtk.exe\`). 5 GHz Wi-Fi alongside AirDrop was verified on an RZ616, with AirDrop benchmarks of 47.8 MB/s sending and 41.5 MB/s sustained receiving ([#387](../../../pull/387), [MT7922.md](MT7922.md)). Needs linux-firmware \`WIFI_*_MT7922*\`. |
| **MediaTek MT7920** | `7920` | 5 GHz Concurrent / On-Demand | Platinum · Two-way AirDrop tested on two Acer Nitro laptops, ANV15-52 ([#490](../../../pull/490)) and ANV15-41 ([#505](../../../pull/505)), both SUBSYS_64721A3B. The ANV15-41 also ran 5 GHz Wi-Fi alongside AirDrop: up to about 29 MB/s receiving and 7–15 MB/s sending. |
| **MediaTek MT7921** | `7961` · `SUBSYS_46801A3B&REV_00` | Concurrent (5 GHz Wi-Fi only) & On-Demand | Silver · Two-way iPhone transfer on AWDL 149 with Wi-Fi on 161. Resume and sustained load need testing. [#644](../../../pull/644) |
| **MediaTek MT7921 / RZ608** | Other `7961` boards and `0608` | On-Demand | Silver · 7961 measured 41 TX / 49 RX MB/s in [#643](../../../pull/643). |
| **MediaTek MT7925 / AMD RZ717** | `7925` `0717` | Concurrent (5 GHz Wi-Fi only) & On-Demand | ✅ **Built-in, tested on hardware** (`SUBSYS_60001A3B`, `mtradio/`, `windrop-radio-mt.exe --mt7925`). Connac3 WFDMA + sniffer/cut-through TX, VHT80 2SS TX A-MPDU, Wi-Fi 6 HE80 RX A-MSDU + MTU 1500, dual-channel 5 GHz AWDL slot-following, and 5 GHz Concurrent Wi-Fi verified with an iPad (~37.5 MB/s stream / 52.5 MB/s peak on same-channel 5 GHz, ~20.8 MB/s across `149 ↔ 48` dual-channel hops, ~27.5 MB/s receive). Needs linux-firmware's `WIFI_*_MT7925*` |
| **MediaTek MT7927 / AMD RZ738** (Wi-Fi 7) | `7927` `6639` `0738` | On-Demand | 🧪 **Built-in, experimental** (`mtradio/`, `windrop-radio-mt.exe --mt7927`): the MT7925 path with the MT7927's CBInfra WFSYS reset, RX rings 4/6/7, prefetch and GLO_CFG setup, DBDC and band index 1 for 5 GHz (Linux mt76 `mt7925`, `8d3ae59288f1`). Two-way AirDrop with an iPhone verified on one card (`14C3:7927`, `SUBSYS_E0FE105B`, Windows 11 build 29716, channel 149/80 MHz; ~9 MB/s receive on an 11 MB photo), with clean hand-back to the MediaTek driver. Concurrent Wi-Fi is not enabled yet. Needs linux-firmware's `mediatek/mt7927/WIFI_*_MT6639*` |

---

## Qualcomm (`VEN_17CB`) & Broadcom (`VEN_14E4`)

| Vendor / Family | Status | Notes |
|---|---|---|
| Qualcomm WCN6855 / QCNFA765 / WCN7850 (`ath11k`/`ath12k`) | ❌ Not currently feasible in user mode | Requires MHI + QMI + large contiguous MSA memory + 36-bit DMA limits. |
| Broadcom BCM43xx | ❌ Not supported | Apple's Broadcom AWDL runs inside proprietary closed-source firmware. |

---

## How to Check Your Card

Run the standalone diagnostic script without installing windrop:

```powershell
powershell -ExecutionPolicy Bypass -File installer\report.ps1
```

It reports every wireless card's PCI ID, chip family, bound driver, and compatibility status. Please attach the redacted report in an [Issue](../../../issues) if your card is not yet supported.
