---
name: add-wifi-card
description: Assess and add support in windrop for an unlisted Wi-Fi adapter, PCI or USB hardware ID, or board revision, add Concurrent mode to a supported card, or make a supported card faster or more reliable. Use when a user wants to adapt their own card, check if an existing radio backend can drive it, port a new backend, or tune a card's AirDrop throughput.
---

# Adapt a Wi-Fi card for windrop

Work from a source checkout of windrop. Run commands and interpret code paths from the repository root. Use the current checkout, its [architecture guide](../../../docs/ADDING-A-CARD.md), and the [compatibility matrix](../../../docs/COMPATIBILITY.md) to distinguish shipped, experimental, and unlisted hardware.

A card is adapted in stages. Each stage has its own exit check, and a card can ship as experimental after any stage from 3 on, as long as the README and compatibility tables say which stage it reached:

| Stage | Goal | Exit check |
|---|---|---|
| 1 | Identify the hardware | Full hardware ID, board, Windows build, wanted mode |
| 2 | Decide reuse or port | Nearest backend and the evidence for it |
| 3 | Bring-up, On-Demand | Radio reaches `ready on channel N`, two-way AirDrop, Windows Wi-Fi comes back |
| 4 | Throughput | Block Ack / A-MPDU both ways where the chip can do it; see [throughput](references/throughput.md) |
| 5 | Concurrent mode | Wi-Fi and AirDrop at the same time, fallback works |
| 6 | Lifecycle hardening | Sleep, scan, stop and hand-back all leave the card usable |

## Start here / 从这里开始

先用完整硬件 ID 只读评估，不要先装驱动。没有卡也可以给出离线计划；有卡但不会编译也可以提交测试结果。不要把同厂商、同型号或同一个 DEV 当成固件兼容的证据。

* In a checkout run `.\dev.ps1 doctor`, then `.\dev.ps1 card` for local devices or `.\dev.ps1 card 'PCI\VEN_8086&DEV_4D40&SUBSYS_00948086'` for a supplied ID. Never substitute this example for the owner's ID. Keep USB MI, PCI SUBSYS and revision; don't publish instance serials.
* In MCP use diagnose, card_identify for this PC or card_assess for a supplied ID, then card_plan. If not installed, use the checkout; no installation is needed for assessment. Check the checkout revision against the installed version.
* Return: exact ID, listed / LAN only / candidate / unknown, evidence, remaining unknowns, nearest example, next offline check. L1 verified alias, L2 board variant, L3 chip in a known family, L4 new transport or firmware API, L5 independent backend; use research when evidence is missing. A candidate is never a working profile.
* Choose the contribution: report only, test a build, implement, or continue a handoff. See [lab and examples](../../../docs/CARD-LAB.md). Don't require a PR from a tester.

## 1. Identify the hardware

* Start with the full hardware ID from **Device Manager → Network adapters → card properties → Details → Hardware Ids**. For PCI, keep `VEN`, `DEV`, `SUBSYS`, and `REV` when present. For USB, keep `VID`, `PID`, and any revision or interface suffix. Record the Windows build, laptop or board model, adapter driver provider/version, and whether the goal is On-Demand or Concurrent (Wi-Fi alongside AirDrop).
* A windrop diagnostic report works from the source checkout without installing windrop. Run `powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\installer\report.ps1 -NoOpen`. It requests elevation and writes a Markdown summary and text log to the Desktop. For identification alone, Device Manager is enough. Review both files for private information before sharing. [Report and restore instructions](../../../docs/SUPPORT.md)
* If the user only knows the marketed model, narrow the candidates and give the exact steps to collect the missing ID before editing a match table. If the full ID is already supported, use the diagnostic report to investigate profile selection or driver handoff; the [fix-windrop skill](../fix-windrop/SKILL.md) covers report triage. A request to add Concurrent mode goes directly to the station work once the existing On-Demand baseline is confirmed.
* A request often arrives as a GitHub issue from the **new Wi-Fi card** template, which already asks for these fields and a report.

## 2. Decide what needs to change

Compare the exact adapter against a known profile and the matching entry in the upstream driver. Check bus and transport, MAC/RF generation, register layout, firmware API and variant, and any board-specific calibration or regulatory data requirements. Record the nearest backend, the source files or pinned revisions that support the decision, and the remaining unknowns.

| Evidence | Adaptation path |
|---|---|
| Same transport and firmware contract as an existing profile | Reuse that backend and add the verified ID. Keep its existing capabilities and launch arguments unless the evidence calls for a narrower set. |
| Same backend with a known family or board difference | Add a narrowly matched profile and the smallest backend change that handles the difference. Include subsystem and revision in the match when the evidence is board-specific. |
| Same MAC family, different RF module or firmware variant | Reuse the transport and command path of the nearest family, and pick the firmware by MAC + RF pair (AX211 on Meteor Lake, `8086:7E40`, is a Ma MAC with a GF radio: AX210 transport, Bz MLD command path, `iwlwifi-ma-b0-gf-a0-89`). |
| Different bus, transport, register layout, or firmware API | Assess a backend port. PCI BAR mapping applies to PCI devices. A USB adapter needs a supported USB transport and its own binding, packaging, and restore path. |
| An existing open-source project already speaks the radio pipe | Integrate it as a daemon with pinned source and build-time patches (RTL8852CE/BE through winawdl/devourer), instead of rewriting it. |
| Firmware, usable driver source, or exact board evidence is missing | Report which dependency or evidence is missing and what would establish feasibility. Keep any draft scoped to the evidence. |

Useful starting points are `iwxradio/src/cards.h` and upstream `iwlwifi`/OpenBSD `iwx` for Intel, `mtradio` and `mtkradio` plus upstream `mt76` for MediaTek, `scripts/build-radio-rtl.ps1` plus winawdl/devourer for RTL8852C/B, and `rtw89radio/` plus Linux `rtw89` for RTL8922AE. Other vendors follow the same evidence checks. [BE200](../../../docs/BE200.md) shows a new firmware API within an existing backend; [RTL8922AE](../../../docs/RTL8922AE.md) shows a new backend ported stage by stage with a contributor who owns the card.

## 3. Implement and wire up the selected path

* **Radio and firmware.** Update the family matcher when needed. A new radio can reuse the existing radio pipe contract in `radiocommon/include/radio_link.h` and the shared backend and platform code where applicable. Scope shared changes to the proven family or capability and cover an existing profile in regression checks. Start a new backend in On-Demand mode and enable only the capabilities it implements. For daemon contracts, firmware and deeper bring-up, read [radio bring-up](references/radio-bringup.md).
* **Production service (Rust first).** In rust/crates/windrop-service/src/ start at card_catalog.rs (builtin_profiles, classify_instance_id, manual_models), card.rs (binding), radio_backends.rs and supervisor_launch.rs. Cover matching and a near miss on the same bus. Check the firmware plan in windrop-core/src/firmware.rs, the backend radio.json, scripts/driver-settings.ps1 and the GPUI MCP hardware inventory. For an independent radio use radiocommon/include/ and the NPP-Radio v1 manifest contract, not the user plugin SDK. See [the lab](../../../docs/CARD-LAB.md).
* **Parity.** Update the equivalent entries in app/service/CardCatalog.cs and app/service/Radio/ where applicable. This is the C# reference, not the production service. CI compares both launch dumps; preserve unrelated cards. Keep board restrictions equally narrow across all layers.
* **Chip behaviour (`ChipTraits`).** The Supervisor never tests chip kinds; it reads traits. Set only the ones the card needs, each backed by a log or an issue: `Stop` (kill, or ask the radio to quit cleanly), `EarlyFirmwareFault`, `SlowScan` (a full scan takes the radio off AWDL for seconds), `FinishScanBeforeStop` (stopping mid-scan wedges the card), `PanelHints`, `RestoreDriverOnFailedStart`, `PassiveChannelFallback`, `ReportsFirmwareMac`, `LiveStationModeSwitch`. A behaviour no trait covers gets a new trait with a self-test, not a chip check in the Supervisor.
* **Check the launch plan.** Diff `WinDropService --dump-radio-launches` before and after: every existing card's launch must stay byte-for-byte the same unless the change is meant for it. Extend `CardCatalog.SelfTest()` to cover the match, traits and launch plan. For a board-limited port, test another board and revision with the same `VEN`/`DEV`.
* **Binding, installer and recovery.** For PCI adapters using the common register proxy, add the verified ID to `driver/regproxy/winawdl_regproxy.inf`. A dedicated driver uses its own equally narrow match. Keep `installer/install.ps1`, `installer/report.ps1`, and `installer/restore.ps1` aligned with the service catalog and applicable INF. Preserve Windows PowerShell 5.1 compatibility and the four-hex-digit device ID boundary. When adding a daemon, check packaging, required firmware and licenses, and the stop lists in install, uninstall, restore and diagnostics.
* **CI.** A new daemon gets built and self-tested in `.github/workflows/build.yml` for every pull request, as `rtw89radio` is.

## 4. Make it fast

At a few MB/s, check whether frames go one at a time. Most of the speed comes from Block Ack aggregation, and it is usually a port of the upstream driver's code rather than new design. See [throughput](references/throughput.md) for reading the radio's `aggregate:` and `tx:` lines, distinguishing air, supply and scheduling limits, ring depths, rate ladders, A-MSDU and the measurements to record.

## 5. Concurrent mode

Reuse `WifiStation` and `StaDevice` for the Wi-Fi station when the backend can implement the contract. Carry through the supported bands, channel sharing and fallback. Turn on `SupportsConcurrentWifi` only for the applicable profiles and verify both station operation and AirDrop under concurrent use. Known patterns, applied only when the logs show the same problem:

* Create the AWDL listener after the station associates when the firmware allows one interface to come up first (Intel Bz/MLD, BE201).
* While an AirDrop transfer runs, pause the station and decline the access point's ADDBA if the firmware cannot serve both at full rate (AX203).
* A single-channel radio time-shares the station and AWDL and limits the station to the AWDL band (MT7902 in `mtradio/`).
* A board whose RF misbehaves at 80 MHz on one channel gets a narrow automatic fix for that board and channel (AX201 SoF/HR2: 20 MHz on 149), matched by subsystem.

## 6. Build and verify

Run the smallest relevant checks first. In the checkout:

```powershell
.\dev.ps1 check
.\dev.ps1 test
.\dev.ps1 build intel  # only if the selected backend is iwxradio
```

Use doctor to check prerequisites first. Build only the selected backend; a build may need downloads and is not a hardware test. No driver binding is needed. Use GitHub Actions for Rust verification on the maintainer PC, not local cargo builds. For authorized branch verification:

```powershell
gh workflow run verify.yml --ref <branch> -f crates="windrop-service windrop-mcp"
```

For a full PR check see [build.yml](../../../.github/workflows/build.yml): verify-manifests, service self-tests and Rust vs C# --dump-radio-launches parity. Report skipped jobs. PRs do NOT produce an installer; coordinate a maintainer-built test package or an existing preview. Do not initiate signing or a release for testing.

## 7. Validate on the target card

Keep the vendor Wi-Fi driver and the [restore procedure](../../../docs/SUPPORT.md) available locally before changing the test PC's driver. Run live installation and device tests on the user's test machine with their approval. When the person with the card is not the person writing the code, follow [field testing](references/field-testing.md): one change per test build, a fixed test script, and a diagnostic report back after every run.

* Confirm the exact profile matches and the radio reaches ready. Check AWDL discovery and transfer a file in both directions with an Apple device. Record Windows build, hardware ID including board/revision, mode, transfer results and speeds.
* With multiple Apple devices, run A -> B -> A without restarting, ideally mixing an HE80 iPhone and a VHT80 Mac. Check TLC contention, retry cooldown and RX Block Ack after each switch. For Concurrent tests record AP and AWDL channels (same or cross-channel) and whether Windows background traffic was idle.
* Stop AirDrop and verify that Windows Wi-Fi comes back in On-Demand mode. Test the restore entry point. Put the PC to sleep and wake it with windrop running. If claiming Concurrent support, test Wi-Fi connectivity during a transfer and verify the supported bands and fallback.
* Collect the diagnostic report after the test. Mark build-only or partly tested support as experimental and name the modes and directions still pending. Update the applicable localized READMEs and [compatibility tables](../../../docs/COMPATIBILITY.md) when the supported scope changes. Include the exact match, upstream provenance, offline checks, hardware results and any gaps in the local handoff or an authorized PR. [Test methodology](../../../docs/TESTING.md)
