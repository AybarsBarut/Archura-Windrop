# `qcaradio` — Qualcomm WCN7850 (`17CB:1107`) User-Mode AWDL Radio

User-mode AWDL radio daemon (`windrop-radio-qca.exe`) for the Qualcomm WCN7850 / FastConnect 7800 Wi-Fi 7 PCIe adapter over `driver/regproxy` (`winawdl_regproxy.inf`), with zero kernel drivers and Secure Boot ON.

## Verified Board & Exact BDF

Automatic driver takeover is restricted to the OEM subsystems listed here:

- **Verified Hardware ID**: `PCI\VEN_17CB&DEV_1107&SUBSYS_E0F7105B` (`REV_01`, MSI MS-7E59 / NCM865)
- **Exact BDF entry** in `linux-firmware` (`ath12k/WCN7850/hw2.0/board-2.bin`):
  ```text
  bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0f7,qmi-chip-id=2,qmi-board-id=255
  ```
- **Experimental Hardware ID** (takeover enabled, no AirDrop or hand-back result yet): `PCI\VEN_17CB&DEV_1107&SUBSYS_80001EAC` (`REV_01`, ASUS TUF GAMING B650M-E), with its own exact entry:
  ```text
  bus=pci,vendor=17cb,device=1107,subsystem-vendor=1eac,subsystem-device=8000,qmi-chip-id=2,qmi-board-id=255
  ```
- **Experimental Hardware ID**: `PCI\VEN_17CB&DEV_1107&SUBSYS_E0E617AA` (`REV_01`, Lenovo ThinkPad T14s Gen 6 / NCM825), with its own exact entry:
  ```text
  bus=pci,vendor=17cb,device=1107,subsystem-vendor=17aa,subsystem-device=e0e6,qmi-chip-id=2,qmi-board-id=255
  ```
- **Firmware**: `ath12k/WCN7850/hw2.0/ncm865/{amss.bin,m3.bin}` and `ath12k/WCN7850/hw2.0/board-2.bin` (pinned in `scripts/fetch-deps.ps1`).

Unverified `17CB:1107` OEM subsystems are **not** taken over automatically: `winawdl_regproxy.inf`, `qcaradio/radio.json`, `CardCatalog`, and `installer/install.ps1` keep the native `qcwlan` driver in place and report the unsupported board. `qca::select_bdf()` also refuses generic reference-board or `board_id=255` fallbacks.

## End-to-End Device Instance Binding

`windrop-radio-qca.exe` accepts `--instance <pnp_instance_id>` (passed automatically by `WinDropService` when launching the daemon) and opens the matching `RegProxy` interface strictly by PnP device instance ID:

- **Multiple matching adapters without `--instance`**: fails closed on ambiguity rather than silently opening the first enumerated interface.
- **Missing or unplugged target instance**: fails closed with no fallback to any sibling adapter.
- **Single-instance driver bind/restore**: `WinDropService` installs and restores drivers per device instance (`DiInstallDevice` on the claimed devnode), leaving any other adapter on its native driver including on startup failure.
