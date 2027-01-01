# Wi-Fi card support by chipset

windrop drives the Wi-Fi chip itself from user mode, so every chip family
needs its own backend. See [Supported cards](CARDS.md#supported-hardware) for
the current card list. This page describes chipset support and what is needed
to add a card.

## Which card do I have?

Run the diagnostic report (Start menu → *windrop - diagnostic report*). On a
PC without windrop, download [`installer/report.ps1`](../installer/report.ps1)
and run `powershell -ExecutionPolicy Bypass -File report.ps1`; it needs no
windrop install. Without a supported card, its *Summary* names the card it
found and its *Wi-Fi card* section lists every wireless card with its PCI ID
(`VEN_xxxx&DEV_xxxx`), chip, driver, Device Manager problem code and why
windrop does not run on it. The cards come from three sources: adapters whose
medium is native 802.11, known Wi-Fi chip IDs (which also finds a card that is
disabled or has no driver), and adapter names. Ethernet chips from the same
vendors (Realtek `10EC:8168`, Intel `8086:15xx`) are never listed.

Please post that report in an [issue](../../../issues) if you want your card
supported: real device IDs from real machines decide what comes next.

`report.ps1 -SelfTest` checks the classification against made-up IDs without
a card or administrator rights.

## Card families

| Cards | PCI IDs | Feasibility | What is missing |
|---|---|---|---|
| Intel QnJ, SnJ, Ma `2729` | `8086:2720` `2726` `2729` | depends on upstream | `iwxradio/src/cards.h` knows them, but ForbiddenItlwm ships no firmware for them (QuQnj API 48, SoSnj and Ma API 63). `8086:7E40` (Ma + GF, "AX211") runs experimentally on linux-firmware `ma-b0-gf-a0-89`: AX210 transport with the MLD command set. |
| Intel Wi-Fi 7: BE200 (discrete), BE201 (CNVi) | `8086:272B` `A840`, and `7740` subsystems `00E0`/`00E4`/`00E8`/`00EC` | **built-in, experimental** | The Bz/MLD radio path shared with the AX203; firmware from linux-firmware (fetch-deps). BE201 runs Concurrent as an experiment (docs/BE200.md lists what is open) and the BE200 stays on demand; AirDrop is verified both ways on one PC (Lunar Lake laptop, `A840`); the `7740` BE201 (FM radio, #347) shares that path and has not been run on `7740` hardware yet. |
| Intel on Panther Lake CNVi: BE211 (Wi-Fi 7), AX211 (subsystem `0094`) | `8086:E440` | **built-in, experimental** | WH or GF radio on the Bz/MLD path; firmware from linux-firmware (fetch-deps). |
| Intel Wi-Fi 7: BE211 on Lunar Lake | `8086:A840` (WH radio) | not supported | Shares `A840` with the BE201 but needs other firmware. |
| **Intel Wi-Fi 6 AX203 on Arrow Lake** (Bz/MLD) | `8086:7740` | **built-in, tested** | Its Bz-hr firmware comes from linux-firmware (fetch-deps); the MLD radio path is shared with the BE200. |
| Another Intel device ID | `8086:*` | maybe easy | If upstream has firmware for it, adding the ID to `cards.h`, `CardCatalog.cs`, the register proxy's INF and `install.ps1` may be all. The report says *an Intel device ID windrop does not know*: please post it. |
| **Realtek RTL8852CE** | `10EC:C852` | **built-in (on-demand)** | Native dual-binary backend (`windrop-radio-rtl.exe`, from winawdl/devourer) is built and offline-tested in CI; awaiting real-hardware confirmation inside windrop. See below. |
| **Realtek RTL8922AE** | `10EC:8922` | **built-in, experimental (on demand)** | The Linux `rtw89` port (`windrop-radio-rtw89.exe`) has passed two-way AirDrop tests with an iPhone. See the [RTL8922AE guide](RTL8922AE.md) for firmware, Block Ack and benchmarks. |
| **Realtek RTL8822CE** | `10EC:C822` | **built-in, experimental (on demand)** | Wi-Fi 5 card on `windrop-radio-rtl.exe` (devourer, 88xx ring plane). Two-way AirDrop with an iPhone tested on one PC ([#462](https://github.com/AybarsBarut/Archura-Windrop/pull/462)). |
| **Realtek RTL8821CE** | `10EC:C821` | **built-in, experimental (on demand)** | Wi-Fi 5 card on `windrop-radio-rtl.exe` (devourer, Jaguar2/8821C 1T1R on the 88xx ring plane). Firmware boot, PHY/RF init, RX and pcap verified on one Lenovo YOGA 530-14ARR / Windows 10 22H2; two-way AirDrop with a Mac confirmed by the contributor (#565). |
| Other Realtek (RTL8852AE, RTL8851BE) | `10EC:*` | low | These chips need a user-mode Windows radio backend. |
| MediaTek MT7921/7922/7925/7902, AMD RZ608/616/717 | `14C3:*` | low (long project) | No user-mode Windows driver exists. Would be a port of Linux `mt76` (registers, DMA, firmware, power) with nobody here owning the hardware. |
| Qualcomm (FastConnect 6800/6900/7800), Atheros | `17CB:*` `168C:*` | low | No user-mode Windows driver path. |
| Broadcom | `14E4:*` | very low | No open driver path on Windows. |
| **Realtek RTL8832CU / RTL8852CU USB** (C8852C die) | `USB\VID_2357&PID_0150` | **built-in, experimental (on demand)** | The RTL USB radio (`windrop-radio-rtl.exe --usb 2357:0150`) drives the C8852C die over libusb/WinUSB, with no PCIe register proxy and no BAR. Needs a WinUSB binding (administrator); the card is offline while AirDrop has it and is handed back to the Realtek/TP-Link driver afterwards. |
| **Realtek RTL8821CU USB** (Jaguar2 C8821C) | `USB\VID_0BDA&PID_C820&MI_02` | **built-in, experimental (on demand)** | The same RTL USB radio (`windrop-radio-rtl.exe --usb 0bda:c820`) reaches devourer's Jaguar2 HAL by the SYS_CFG2 chip-id 0x09. 1T1R, 40 MHz HT MCS7/40 on 5 GHz (20 MHz on 2.4 GHz), one spatial stream in `awdld`; `DEVOURER_JAGUAR2_8821C` and the RTL8821CU bring-up fixes come from `scripts/patch-radio-8821cu.py`. WinUSB on the MI_02 function, no BAR. |
| **Realtek RTL8811CU USB** (Jaguar2 C8821C, single Wi-Fi interface) | `USB\VID_0BDA&PID_C811` | **built-in, experimental (on demand)** | The same RTL USB radio (`windrop-radio-rtl.exe --usb 0bda:c811`) over WinUSB; 1T1R, 40 MHz HT MCS7/40 on 5 GHz, 20 MHz on 2.4 GHz. iPhone→PC AirDrop verified (4 files, ~0.2 MiB/s); PC→iPhone not tested. |
| **Realtek RTL8851BU USB** (AX900 Wi-Fi 6 + Bluetooth combo) | `USB\VID_0BDA&PID_B851&MI_02` | **built-in, Gold (on demand)** | Native RTL8851B firmware, BB/RF, one-path topology and RF calibration over Kestrel USB/WinUSB. Two-way 1 GB AirDrop measured (PC→iPhone 4.6 MiB/s, iPhone→PC 7.5 MiB/s) and built-in Bluetooth keeps working. On the v3.7.2 release, 3/3 idle hand-backs rejoined Wi-Fi in 16.2–22.2 s; not auto-rejoining when Windows was not on Wi-Fi is by design. Host-side tuning has no further gain. The old ~5 min WLAN wait was a test netsh query during hand-back (service finished in ~2 s; probe fixed); normal use is unaffected. `MI_00` remains with Windows Bluetooth (official B851 driver + reboot). On-demand only: concurrent Wi-Fi is not supported, but ethernet + AirDrop works. See [RTL8851BU.md](RTL8851BU.md). |
| **UGREEN AIC8800DC USB** (2.4 GHz Wi-Fi 6, `chip_id=0x07`, `sub_id=1`) | `USB\VID_A69C&PID_88DE` | **built-in, experimental (on demand, Stage 3)** | Standalone user-mode WinUSB backend (`aicradio/`, `windrop-radio-aic.exe`, no libusb) on 2.4 GHz channel 6 / 20 MHz, 1SS. Loads pinned U02 ROM patch and DPD calibration blobs, enables NXMAC hardware auto-ACK via `DBG_MEM_MASK_WRITE_REQ`, declines incoming ADDBA, and performs AWDL window-aware retries. Two-way AirDrop with an iPhone and automatic `aicusbwifi` hand-back verified on one PC; Stage 4–6 pending. |
| Other USB adapters | `USB\VID_*` | not planned | The register proxy and the DMA code are PCIe only; other USB chips need their own transport. |

### Realtek RTL8852CE

[winawdl](https://github.com/raph559/winawdl), which windrop is built on (its
radio pipe, awdld and AirDrop engine, and the register proxy in
`driver/regproxy`), runs AirDrop on the RTL8852CE in user mode through
[devourer](https://github.com/raph559/devourer)'s `winawdl/pcie-windows`
branch. Its register proxy's INF matches only `PCI\VEN_10EC&DEV_C852`, and its
radio build turns on only devourer's `KESTREL_8852C`. RTL8852CE owners can use
winawdl today: AirDrop only, with no Wi-Fi connection while it has the card.

windrop now ships RTL8852CE support **built-in** (not hidden behind an
off-by-default experimental switch) using a modular dual-binary dispatch:
Intel cards keep `radio\windrop-radio.exe` with 100% unchanged flags and
behavior, while RTL8852CE runs `radio\windrop-radio-rtl.exe` (winawdl's
`winawdl_radio.exe` backed by `raph559/devourer`, speaking the exact same
`\\.\pipe\winawdl-radio` v3 protocol and `regproxy_ioctl.h` v2 interface):

1. **Register window.** `driver/regproxy/regproxy.c` picks the largest
   memory BAR of at least 8 KiB (`MIN_BAR_LEN 0x2000`), covering both Intel's
   8 KiB BAR0 and the 8852CE's 1 MiB BAR2, and `winawdl_regproxy.inf` lists
   the generic `PCI\VEN_10EC&DEV_C852` ID (no `SUBSYS`, so it never takes over
   the card on install).
2. **Build.** `scripts/fetch-deps.ps1` pins `raph559/devourer` under
   `third_party\winawdl\upstream\devourer`; `scripts/build-radio-rtl.ps1`
   locates vcpkg across local and CI layouts, builds `winawdl_radio.exe`
   statically (`/MT`, `x64-windows-static`) and runs its four offline unit
   tests (`block_ack_test`, `reorder_buffer_test`, `outgoing_session_test`,
   `dma_address_test`); `scripts/build-installer.ps1` stages it as
   `radio\windrop-radio-rtl.exe` alongside `licenses\devourer-GPL-2.0.txt`.
3. **Wi-Fi beside AirDrop.** devourer only monitors and injects; it has no
   station. `CardCatalog.EffectiveMode` automatically downgrades
   `NetMode.Concurrent` to `NetMode.OnDemand` from the card's profile, while
   preserving the user's saved mode setting.
4. **Taking, launching and giving back the card.** `CardCatalog.cs` marks
   `10EC:C852` active (`ChipKind.Rtl8852`, Realtek backend) and provides
   `BuildRadioLaunch`, which strips Intel-only CLI flags when spawning
   `windrop-radio-rtl.exe`. `installer/install.ps1` and `installer/report.ps1`
   classify `10EC:C852` as `supported-rtl`, and `install.ps1`, `restore.ps1`,
   `uninstall.ps1` and `report.ps1` all include `windrop-radio-rtl`. All
   three scripts' `-SelfTest` suites run offline under Windows PowerShell 5.1
   in `scripts/build-installer.ps1`.

### Realtek RTL8832CU (USB)

The RTL8832CU (USB `2357:0150`, C8852C die, the same silicon as the PCIe
RTL8852CE) runs on the same `windrop-radio-rtl.exe` daemon with `--usb vid:pid`.
`scripts/patch-radio-usb.py` adds the Kestrel USB transport to winawdl's radio
before `scripts/build-radio-rtl.ps1` builds it: libusb (WinUSB on Windows) ->
`claim_interface_reset_reopen` -> `WiFiDriver::CreateRadio`, the same `IRadio`
the PCIe path serves. The pipe protocol, block-ack session and rate ladder are
transport-agnostic; only the PCIe doorbell batching has no USB counterpart and
is skipped. USB has no BAR, so the register proxy is not involved.

The card binds to the system WinUSB function driver through `windrop_winusb.inf`
(provider `winairdrop project`); binding and takeover need administrator rights.
It is on-demand only: the card is offline while AirDrop has it, then is handed
back to the vendor driver (provider matches `Realtek` / `TP-Link`).
`install.ps1` / `report.ps1` classify `2357:0150` as `supported-rtl-usb`.

### The service's card catalog

`app/service/CardCatalog.cs` is the service's one list of cards. Each
`AdapterProfile` holds the PCI vendor and device ID, the vendor's name, the
radio that drives it (`Iwx` for Intel, `Devourer` for Realtek RTL8852CE), its
`AdapterCapabilities` (Wi-Fi beside AirDrop, faster sending, A-MPDU sending,
windrop-wlan.sys, the smallest register BAR), the register proxy's INF,
service and provider, and the provider names of the vendor's own driver.
`Card.cs` takes only *active* profiles; `Supervisor.cs` runs the mode the
card can run (`CardCatalog.EffectiveMode`: *together* becomes *on demand*
without a station) and uses `CardCatalog.BuildRadioLaunch` to select
`windrop-radio.exe` or `windrop-radio-rtl.exe` with only the options that
backend accepts. The 15 Intel profiles have every capability, so nothing
changes for them.

All 16 profiles (15 Intel + Realtek RTL8852CE `10EC:C852`) are active.
`WinDropService.exe --selftest` (run by `scripts/build-installer.ps1`, so on
every CI build) checks the multi-vendor parsing, the forced *on demand* mode,
provider matching and `BuildRadioLaunch` across both `Iwx` and `Devourer`
without a card or administrator rights. `WinDropService.exe --status` prints
the profile of the card it finds.

### The radio's backend contract

The radio daemon (`iwxradio/src/radio_main.cpp`) runs one AWDL engine over a
*backend*: `IwxDevice` (the user-mode Intel driver) or `KernelDevice`
(windrop-wlan.sys, `--kernel`). `iwxradio/src/radio_backend.h` is the
contract between them: the shared frame, rate and option types, and a
`RadioCapabilities` set that each backend declares as `kCapabilities`.
`radio_main.cpp` branches on those bits (`if constexpr`) instead of asking
whether the backend is `IwxDevice`, so a call a backend does not declare is
never compiled for it, and `radio::check_backend_contract<Dev>()` turns a
declared capability without its calls into a compile error.

| Capability | `iwx` | `kernel` | a Realtek backend (devourer) |
|---|---|---|---|
| Wi-Fi station beside AWDL | yes | Windows keeps it | no |
| Firmware scan for the Wi-Fi list | yes | no (beacons on the channel) | no |
| Receive Block Ack, promiscuous on/off | yes | yes | no |
| A-MPDU sending (experimental) | yes | no | no |
| Batched doorbell for faster sending | yes | no (the driver rings itself) | no |
| Firmware country notice | yes | no (the driver answers it) | no |
| Set country, passive-channel rule | yes | yes | no |
| Largest `--tx-window` | 64 | 64 | 8 |

At start the radio logs one line with its backend's set, for example
`radio: backend iwx: station yes, firmware-scan yes, rx-ba yes, …, tx-window up to 64`
(worded so the diagnostic report's and the service's patterns ignore it).
`iwx_selftest` (run by `scripts/build-radio.ps1`, so on every CI build)
checks the matrix, refuses inconsistent sets, checks each per-capability
policy against what the radio did before (TX window, passive channels,
discovery scan, scan end, station message), and compiles a stand-in for a
Realtek backend that has only the core listener calls, with no stubs. The
Intel and kernel paths behave exactly as before; nothing Realtek runs.

A new backend then means: a class with the core calls (`open`,
`start_monitor`, `set_channel`, `set_address`, `transmit`, `transmit_slot`,
the RX and TX-status handlers, `poll`, `check_health`, `healthy`,
`tx_stats`, `channel`, `width_mhz`, `hw_address`, `stop`), a
`kCapabilities` naming what else it has, and one more branch where
`radio_main.cpp` picks the backend. `WifiStation` is still written for
`IwxDevice`, so only it can declare a station.

## The steps

1. **Detection (done).** The diagnostic report names every wireless card, its
   chip and driver and why windrop does not run on it. Diagnostics and docs
   only: no driver, installer, service or radio change.
2. **Service card catalog (done).** `CardCatalog.cs` above: profiles and
   capabilities instead of Intel assumptions in `Card.cs` and
   `Supervisor.cs`, with an offline self-test. No change for Intel cards.
3. **Radio backend contract (done).** `radio_backend.h` above: capabilities
   instead of `IwxDevice` checks in `radio_main.cpp`, no Intel-only stubs in
   `KernelDevice`, with offline checks in `iwx_selftest`. No change for Intel
   cards or the kernel driver.
4. **Installer message (done).** `install.ps1` refuses unsupported cards with
   the same classification as `report.ps1`: every detected wireless card, its
   PCI/USB ID, why windrop does not run on it, an upstream `winawdl` pointer
   for an RTL8852CE (`10EC:C852`), and `installer/report.ps1` guidance, in pure
   ASCII for Inno Setup's error box, checked offline by `install.ps1 -SelfTest`.
5. **Built-in RTL8852CE (done, awaiting real-hardware confirmation inside windrop).**
   `regproxy.c` selects the largest memory BAR (`>= 8 KiB`), `winawdl_regproxy.inf`
   adds generic `PCI\VEN_10EC&DEV_C852`, `build-radio-rtl.ps1` builds and tests
   winawdl/devourer's `windrop-radio-rtl.exe`, `CardCatalog.cs` activates
   `10EC:C852` as a native built-in backend (not behind an off-by-default
   experimental switch) automatically downgraded to *on demand*, and
   `install.ps1`, `report.ps1`, `restore.ps1`, and `uninstall.ps1` all support
   it. Intel cards keep `windrop-radio.exe` and their exact existing behavior.

When adding IDs, keep `AllProfiles` in `app/service/CardCatalog.cs`,
the card tables in `installer/report.ps1`, `installer/install.ps1` and
`installer/restore.ps1`, the installer's `$SupportedCardPattern`, `kDeviceIds` in
`iwxradio/src/cards.h`, and the register proxy's INF in step. The service
self-test expects 16 active profiles (15 Intel + Realtek `10EC:C852`), and the
installer self-tests keep the Intel ID table and multi-vendor classification
tables in sync across scripts.
