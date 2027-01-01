# alpha: architecture slimming plan / 架构精简计划

> **Historical note / 历史文档说明**：这是 2026-12 早期（C# WPF 时代）的架构精简记录。自 `v3.3.0` / `v3.3.4` 稳定版起，客户端、服务与六大协议引擎已全面重构为 Rust + GPUI + `windrop-engine.exe`，当前最新架构请见 [ARCHITECTURE.zh-CN.md](ARCHITECTURE.zh-CN.md) / [ARCHITECTURE.md](ARCHITECTURE.md)。

Branch `alpha` only. Nothing here ships in stable or preview releases until it
has been tested on hardware and merged deliberately.

## Where the weight is (2026-12-04)

| Area | Lines | Problem |
|---|---|---|
| `app/client/App.cs` | 2377 | One class owns startup, tray, the self-test switch, every protocol's wiring and every send/answer/cancel path. Each path repeats `if Mta… else if LocalSend… else if bridge…` by ID prefix. |
| Protocol engines | MTA 2334, LocalSend 1235, Quick Share 682+1088, Huawei | All five are created at start, whether enabled or not. |
| `app/service/Supervisor.cs` | 3043 | Mode state machine, radio launch, Wi-Fi joining, scans and give-back in one class. |
| Service radio backends | 5 backends (2 MediaTek, 2 Realtek), card checks (`IsMt7925`, `Backend == MtkRadio`…) spread through `Supervisor` | Same brand, different backends; card quirks mixed into the state machine. |
| Radios (C++) | iwx 26k, mt 10k, mtk 6.5k, rtw89 | Hardware-specific; merged per vendor only in staged, hardware-tested steps (below). |

## Goals

1. **Modular protocols.** One `IShareProtocol` contract (owns its peer and
   request IDs, apply/look/answer/cancel/send, events) and a `ProtocolHost`
   that routes by ID. App code asks the host instead of naming each engine.
   Adding a protocol means one adapter class, not edits in a dozen places.
2. **Load on demand.** A protocol object is created the first time it is
   enabled and disposed when it is turned off, so a disabled protocol costs
   no BLE scan, socket, Python worker or memory.
3. **Detect automatically.** Each protocol states its requirements (BLE
   peripheral role, bundled Python runtime, an IPv4 LAN). The host checks them
   before creating it, logs one capability line at start, and skips what the
   machine cannot run instead of failing later.
4. **Slimmer App.** Self-test dispatch becomes a table; protocol plumbing moves
   into the host. Behaviour of every existing path stays the same.

## Steps

| # | Change | Check |
|---|---|---|
| 1 | Self-test switch in `Main` → `SelfTests` table | all client self-tests |
| 2 | `IShareProtocol`, adapters for MTA / LocalSend / Quick Share / Huawei, `ProtocolHost`; App routes answer/cancel/send/look/apply through it | build, all self-tests |
| 3 | Lazy creation + dispose on disable in the host | build, self-tests, manual toggle test |
| 4 | Requirements + capability probe, one log line, skip unavailable | build, self-tests |
| 5 | Service: vendor backends + chip adapters (below) | launch dump identical, service self-test |
| 6 | Service: split `Supervisor` (later, separate step) | service self-test |
| 7 | Radios: one daemon per vendor (staged, below) | radio self-tests + hardware |

AirDrop (the out-of-process engine with its own start/stop and retiring
process) stays the default route for IDs no other protocol owns; it moves
behind the same contract only after steps 2–4 have been tested.

## Service backend: one per vendor, chip adapters in front / 服务端后端：按品牌统一，前置芯片适配层

```
Supervisor ──> IChipModule (adapter, one per chip family, one shape)
                  Adapt()   per-chip tuning of the start: MT7925 social channel + 80 MHz,
                            AX201 SoF/HR2 channel 149 at 20 MHz
                  Traits    behaviour the Supervisor follows: stop style, slow scans,
                            panel hints, driver restore, firmware MAC, live mode switch
                  ChipArgs  chip-only flags (--mt7925, --family, Realtek --country)
                     │
                     v
               IVendorBackend (Intel / MediaTek / Realtek): the vendor's command-line grammar
                     │
                     v
               radio\*.exe  (radio pipe to awdld; stdin: quit, scan, scan-bg, rejoin, panel-open/closed)
```

| Vendor | Chip modules | Daemon today |
|---|---|---|
| Intel | `Iwx` | windrop-radio.exe |
| MediaTek | `Mt7902`, `Mt7925`, `Mt792x` | windrop-radio-mt.exe (7902/7925), windrop-radio-mtk.exe (7921/7922) |
| Realtek | `Rtl8852`, `Rtw89` | windrop-radio-rtl.exe, windrop-radio-rtw89.exe |

- **One backend per vendor.** `RadioBackendKind` (5 values) is gone; a card
  has a `ChipKind`, and its vendor's backend builds every command line of that
  brand. **按需加载**：`RadioBackends` creates a vendor backend the first time a
  card of that vendor is detected or picked by hand (`--selftest` checks a
  MediaTek card loads only MediaTek). Only that vendor's daemon is ever started.
- **Adapter layer.** Every card-specific branch in `Supervisor` and
  `CardCatalog.BuildRadioLaunch` (12 sites) now asks the chip module. Adding a
  chip quirk means a trait or an `Adapt` rule in one chip module.
- **Same behaviour, proven.** `WinDropService --dump-radio-launches` prints
  every card's command line over channels, countries, modes and settings
  (67,628 lines). The dump before and after the refactor is byte-identical, and
  `--selftest` pins each chip's traits.

### Next: radio daemons per vendor (staged, needs hardware) / 下一步：radio 守护进程按品牌合并（分阶段，需真机）

The service side no longer cares how many daemons a vendor ships. Merging them
is C++ work on code that resets firmware and DMA, so each step ships only after
a hardware test on every chip it touches:

1. **One contract for every daemon** (no behaviour change): the same CLI
   grammar per vendor, the same stdin commands and stdout lines
   (`ready on channel`, `bring-up failed:`, `firmware/DMA error:`, `rx:`),
   written down as a header shared by all radios, with an offline check.
2. **MediaTek**: `mtradio` and `mtkradio` are both Connac2-family ports (mt76 /
   mt7921). Share the DMA, MCU and firmware-loading code behind a chip table,
   then one `windrop-radio-mediatek.exe` with the chip chosen by PCI ID.
   Needs MT7902, MT7925, MT7922 and MT7921 testers.
3. **Realtek**: devourer (RTL8852) is an external project; rtw89radio already
   follows the rtw89 layout, which covers RTL8852 too. Fold RTL8852 into
   rtw89radio only once it runs there on hardware; until then the Realtek
   backend starts two daemons.

## Not verified

Steps are checked with builds, self-tests and CI. Real-device testing of each
protocol is still needed before anything here is merged to `main`.
