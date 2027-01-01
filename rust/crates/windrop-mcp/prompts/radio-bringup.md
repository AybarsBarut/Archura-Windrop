# Radio bring-up

Read this when the adapter needs radio code, additional firmware, or a new backend. Follow the requirements of the selected device and transport in the pinned upstream source.

## Backend and packaging

* Reuse a daemon that already speaks `\\.\pipe\winawdl-radio` when its hardware path matches, as in `scripts/build-radio-rtl.ps1`. Keep any build-time patches tied to the pinned source and make them fail if the expected source no longer matches. For a new daemon, the CMake/Ninja builds in `mtradio/` and `mtkradio/` show how to reuse the proxy and Windows platform code. Where `radio_backend.h` applies, declare `kCapabilities` and satisfy `check_backend_contract` for each advertised capability.
* Use the UMDF register-proxy route for compatible PCI devices. Its largest memory BAR must be at least 8 KiB, and the device profile may require a larger minimum. Keep UMDF 2.31 for the common proxy's Windows 10 support. `kdriver/` is experimental and outside the ordinary port path. Shared sources built by `scripts/build-kdriver.ps1` still need to compile under MSVC `/std:c++17 /W4 /WX`.
* Fetch redistributable firmware from a pinned source with per-file SHA-256 in `scripts/fetch-deps.ps1`. Stage it in `scripts/build-installer.ps1` with its license and record source attribution for ported code. Keep firmware blobs out of Git. A new firmware capability gate needs a test or evidence that it leaves already supported firmware on its existing path.

## Readiness and diagnostics

Rust service logs (rust/crates/windrop-service/src/supervisor*.rs and control_parser.rs) and `installer/report.ps1` are the source of truth for parsed messages. Follow the matching daemon's `radio: ` output contract when implementing equivalent events.

| Message after `radio: ` | Use |
|---|---|
| `ready on channel N, waiting for a client` | Marks the radio ready. |
| `bring-up failed: <why>` | Surfaces initialization failure. |
| `event: peer-channel N`, `event: peer-country XX`, `event: country XX` | Communicates the peer channel and regulatory country. |
| `event: channel N passive` or `active`, `transmitting allowed here` | Tracks channel state under the firmware and regulatory rules. |
| `rx: … N addressed to us` | Allows the service to defer channel changes during a transfer. |
| `event: wifi connected`, `event: bss …`, `event: scan-done N` | Reports station and scan events for Concurrent mode. |

Instrument the first failing stage. Put numbered checkpoints on the bring-up path (bus, DMAC, baseband, RF tables) and make every poll that times out log what it waited for and the register it last read, labelled by hardware path; the RTL8922AE port found each blocker this way in one round per stage. Distinguish driver handoff, BAR mapping, firmware/board data loading, radio readiness, AWDL frame exchange and application-layer transfer. If two explanations fit the log, collect the observation that distinguishes them before changing the hardware path.

## Lessons to apply when they match the device

* For failures before ready such as `reading the NVM failed`, verify the hardware ID, firmware pairing, NVM access and required board PNVM. Compare API versions, TLVs and command layouts with upstream driver source and the shipped firmware before assigning fields. Keep firmware binaries out of Git.
* Check firmware notification groups and command versions against upstream. AX210-family `INIT_COMPLETE` arrives under a group that iwxradio normalizes. When gating Intel code by `IWL_UCODE_TLV_ENABLED_CAPABILITIES`, read the parser in `iwxradio/src/fw.cpp` and inspect the firmware files actually shipped for old profiles.
* Reserve DMA buffers before trimming the pool, and arm the proxy shutdown operations before the device can DMA. iwxradio's AX210-family ring sizing and PNVM allocation account for real machines with fragmented locked memory. Follow the device's documented lifecycle for shutdown and handback.
* Keep per-device initialization and transport quirks scoped. AX210-family initialization omits `nic_config`. AX211 API 68 omits `LOW_LATENCY_CMD`. Verify frame formatting too. Some AX210-family firmware appends an FCS that the backend strips before handing the frame to awdld.
* Preserve passive channel handling and the firmware's country/source semantics. Report peer channel changes so the service can coordinate 2.4 GHz discovery and 5 GHz transfers.
* Single-channel Concurrent backends need coordination between station Wi-Fi and AWDL. `mtradio/` implements channel time sharing for MT7902 and limits station Wi-Fi to the applicable band. [MT7902 backend notes](../../../../mtradio/README.md)

## Virtual stations and Block Ack

Some MLD firmware refuses TX A-MPDU on a pure `LISTENER` or monitor MAC. If confirmed, test a virtual `BSS_STA` with a placeholder peer and `assoc=1`. Verify all three conditions before accepting the change.

1. Explicitly configure the virtual MAC power table for continuously awake mode (CAM) with non-zero `keep_alive`. Device power saving can otherwise put that link into Doze and break cross-channel RX.
2. Isolate the real AP and virtual listener in `MCAST_FILTER` and port routing. Check multicast delivery on both interfaces.
3. Check actual firmware support for low latency and cross-channel quota commands such as `LOW_LATENCY_CMD` per API version. A family-wide skip can starve AWDL slots.

Check the LMAC's TX rate-control (TLC) slot budget. It may fit only the AP and one active AWDL TX peer. Where switching peers or clearing stalled TLC requires `STA_REMOVE`, removal also destroys hardware RX Block Ack sessions. Snapshot each active TID's reorder state (current SSN, window and token) before removal. Immediately recreate an RX-only station and restore hardware RX BA. Send recipient DELBA only for sessions that could not be restored. Some iOS peers act on it late, leaving `stalled` or `no_answer` symptoms for roughly a minute.

## Bus, power and lifecycle

* Keep `MSISupported` in the binding INF. Windows assigns the card an interrupt even though the proxy uses none; without MSI it asks for INTx, which some boards do not route to the Wi-Fi slot (an AX200 failed with code 12 until a restart).
* If bring-up hangs on bus accesses, disable PCIe ASPM, L1 substates and CLKREQ for the device while the radio owns it, as the rtw89 port does.
* Allocate DMA memory below 4 GiB in adaptive batches with retries and back-off, and fall back to smaller rings when locked low memory is short, instead of failing the start. Log how many pages were found.
* Stop cleanly: let the daemon finish DMA shutdown before the service restarts the device (devourer), let a running scan end before stopping when stopping mid-scan wedges the card (MT792x, `FinishScanBeforeStop`), and recover the ownership handshake when sleep left the Wi-Fi subsystem in reset (MT7922).
* Bring up a listener or interface once per firmware boot; creating it twice confuses some firmware (BE201).
* Pin firmware to an exact linux-firmware commit and per-file SHA-256 in `scripts/fetch-deps.ps1`, including PNVM and board files.
