# Adding a Wi-Fi card / 适配新网卡

**Start here / 先从这里开始：** [Card Lab · 网卡预检、单后端构建和实测接力](CARD-LAB.md) · [Radio SDK](../sdk/radio/README.md) · [Examples / 四个练习](../examples/wifi-adapter/README.md)

Run `./dev.ps1 doctor` and `./dev.ps1 card` first. Identification does not need a driver change. The PCIe path below uses a register proxy; a USB radio uses its own WinUSB interface, not a BAR.
先做只读评估。PCIe 使用寄存器代理；USB 按接口匹配 WinUSB，不使用 PCI BAR。

```
WinDropService (Rust)                     user-mode radio daemon (C++)          kernel
┌──────────────────────────┐   spawn    ┌──────────────────────────┐  IOCTL  ┌────────────────────┐
│ CardCatalog  (which card)│ ─────────▶ │ radio daemon             │ ──────▶ │ driver/regproxy    │
│ radio_backends.rs        │            │  speaks winawdl's radio  │         │ (UMDF register     │
│  backend (how start)     │            │  pipe to awdld           │         │  proxy, largest BAR)│
└──────────────────────────┘            └──────────────────────────┘         └────────────────────┘
```

Everything above the daemon (awdld, the AirDrop engine, the client) is the
same for every card: the daemon speaks winawdl's radio pipe
(`\\.\pipe\winawdl-radio`, `radio_link.h`) and nothing else.

radio 守护进程之上的部分（awdld、AirDrop 引擎、客户端）对所有网卡都一样：守护进程只需要实现 winawdl 的 radio 管道协议。

Follow the [add-wifi-card skill](../.agents/skills/add-wifi-card/SKILL.md) for
hardware identification, deciding whether to reuse or port a backend, and testing
the result. [Open it in your coding assistant](../README.md#adapt-your-wi-fi-card)
or follow the guide manually. The [wifi-card-adapter agent](../.claude/agents/wifi-card-adapter.md)
runs the same skill end to end in Claude Code.

通过 [add-wifi-card 技能](../.agents/skills/add-wifi-card/SKILL.md)识别硬件、判断是复用还是移植后端，并验证适配结果。可以[在编程助手中使用](readme/README.zh-CN.md#自助适配网卡)，也可以直接按文档操作。[wifi-card-adapter agent](../.claude/agents/wifi-card-adapter.md) 会在 Claude Code 里按同一个技能从头做到尾。

## Today / 现状

The Rust service selects a profile and constructs the daemon launch in [radio_backends.rs](../rust/crates/windrop-service/src/radio_backends.rs). The C# service remains a parity reference. Capability flags, firmware and bus-specific binding must agree; never force a card by marketed name.

当前服务以 Rust 为准，C# 用于一致性验证。每个后端只声明实际支持的能力。下表是路径索引；型号、硬件 ID 和实测等级见[网卡目录](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md)。

| Vendor backend | Chip (`ChipKind`) | Daemon | Cards | Station |
|---|---|---|---|---|
| Intel | `Iwx` | `windrop-radio.exe` (`iwxradio/`) | Intel 22000 / AX210 / Bz families | yes |
| MediaTek | `Mt7902` | `windrop-radio-mt.exe` (`mtradio/`) | MT7902 | 5 GHz |
| MediaTek | `Mt7925` | `windrop-radio-mt.exe --mt7925` | MT7925, RZ717 | 5 GHz |
| MediaTek | `Mt792x` | `windrop-radio-mtk.exe` (`mtkradio/`) | MT7922 / MT7921 / MT7920 | 5 GHz (MT7921 only on `7961` / `SUBSYS_46801A3B&REV_00`) |
| Realtek | `Rtl8852` | `windrop-radio-rtl.exe` (winawdl / devourer) | RTL8852CE, RTL8852BE | no: on demand |
| Realtek | `Rtl8821` | `windrop-radio-rtl.exe` (winawdl / devourer) | RTL8821CE | no: on demand, 1T1R |
| Realtek | `Rtw89` | `windrop-radio-rtw89.exe` (`rtw89radio/`) | RTL8922AE / VS | no: on demand |
| MediaTek | MT7927 | mtradio | MT7927 / RZ738 | on demand |
| Realtek | USB / PCIe | devourer | RTL8832CU / 8821CU / 8811CU / 8822CE | on demand |

## Checklist / 步骤

### 1. A radio daemon / radio 守护进程

Either an existing project that already speaks the radio pipe (winawdl's
radio did, so RTL8852CE needed no C++ in this repo), or a new backend inside
`iwxradio/`:

- implement the device calls and declare what it can do in
  `static constexpr RadioCapabilities kCapabilities` (`radiocommon/include/radio_backend.h`);
  every `supports_*` bit defaults to "cannot";
- `radio::check_backend_contract<Dev>()` (a `static_assert` in `radio_main.cpp`)
  fails the build if a declared capability lacks its calls;
- offline tests go in `iwxradio/tests/` (run by `iwx_selftest` in CI).

Unknown options make winawdl's daemon exit with status 2: the service passes a
daemon only what its vendor backend's `BuildArgs` returns.

要么复用已经实现 radio 管道协议的现成项目（RTL8852CE 就是直接用 winawdl 的 radio，本仓库没写一行 C++），要么在 `iwxradio/` 里实现一个新后端：实现设备调用，在 `kCapabilities` 里声明能力；`check_backend_contract` 会在编译期检查声明的能力有没有对应的实现。

### 2. The service / 服务

1. [Rust catalog](../rust/crates/windrop-service/src/card_catalog.rs): check classify_instance_id, manual_models and near-miss tests. Include subsystem, revision or USB interface restrictions. Inspect card.rs for hand-back and supervisor_launch.rs for startup.
2. [C# parity](../app/service/CardCatalog.cs): mirror applicable changes in the reference and compare both --dump-radio-launches outputs. Verify unrelated profiles are unchanged. CI runs verify-manifests and parity separately.
3. Check the [firmware plan](../rust/crates/windrop-core/src/firmware.rs), the daemon manifest and scripts/driver-settings.ps1. A dynamic plugin is not a built-in card.
4. 修改顺序：Rust 服务目录与板型限制 → C# 对照 → 后端、固件与签名驱动声明 → 安装、诊断、恢复 → 离线测试与真机。不要为适配一块板开放整个设备系列。

### 3. The register proxy / 寄存器代理驱动

- `driver/regproxy/winawdl_regproxy.inf`: add `PCI\VEN_xxxx&DEV_yyyy`. Generic
  IDs rank below the vendor's driver, so this takes over nothing by itself.
  Windows binds a driver only to an ID its INF lists, so a card picked by hand
  also needs its ID here.
- `regproxy.c` maps the largest memory BAR of at least 8 KiB; raise
  `AdapterCapabilities.MinBarBytes` if the card needs more.

在 INF 里加上硬件 ID（通用 ID 的优先级低于厂商驱动，加上去不会抢任何网卡）。Windows 只会把驱动绑到 INF 里列出的 ID 上，所以手动选择的网卡也必须在这里。

### 4. Installer and diagnostics / 安装器和诊断报告

- `installer/install.ps1`: `$SupportedCardPattern` and `$WifiChips`
  (its `-SelfTest` runs in the build);
- `installer/report.ps1` and `installer/restore.ps1`: the same tables
  (their self-tests fail when they drift apart);
- `installer/install.ps1`, `uninstall.ps1`, `restore.ps1`: the daemon's process
  name in the lists of processes they stop;
- `scripts/build-installer.ps1`: build the daemon into `build\stage\radio\`,
  and copy its licence to `licenses\`.

### 5. Checks and evidence / 自检和证据

Run `./dev.ps1 sync` and review the generated diff. Then run `./dev.ps1 test` and the relevant backend build. A clean offline run is not an AirDrop field test. Follow the [test plan](../.agents/skills/add-wifi-card/references/field-testing.md). When the evidence changes, update [cards.json](cards.json), regenerate with `python scripts/card_docs.py --write`, and check the [compatibility matrix](COMPATIBILITY.md).

仅有实机也可[登记为测试者](https://github.com/AybarsBarut/Archura-Windrop/issues/new?template=new_card.yml)。主线、社区分支、未适配设备分开记录。不把未合并 PR 的能力算成已发布功能。
