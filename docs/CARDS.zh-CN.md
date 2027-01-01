# 支持的网卡与适配新网卡

[网卡等级与适配进展](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md) · [网卡适配工作台](CARD-LAB.md)

[English](CARDS.md) · 简体中文 · [返回 README](readme/README.zh-CN.md)

## 支持的网卡

windrop 通过模块化底层驱动后端（`CardCatalog` + `radio_backend.h`）直接驱动无线网卡芯片，每个网卡家族一个用户态 radio：

- **Intel** 22000 / AX210 族，以及实验性的 **BE200**（`windrop-radio.exe`，移植自 [ForbiddenItlwm](https://github.com/retropineaple/ForbiddenItlwm) 的 `hal_iwx`）：同时连 Wi-Fi 或按需接管（BE200 同时模式为实验性）。
- **Realtek RTL8852CE**（`windrop-radio-rtl.exe`，基于 [winawdl](https://github.com/raph559/winawdl)/[devourer](https://github.com/raph559/devourer)）：按需接管。
- **Realtek RTL8922AE**（[`windrop-radio-rtw89.exe`](RTL8922AE.md)）：实验性，仅按需接管。
- **Realtek RTL8832CU**（USB，`windrop-radio-rtl.exe --usb 2357:0150`，经 WinUSB 绑定）：实验性，仅按需接管。
- **Realtek RTL8821CU**（USB，`0BDA:C820`，无线功能 `MI_02`，`windrop-radio-rtl.exe --usb 0bda:c820`，经 WinUSB 绑定，5 GHz 40 MHz HT MCS7/40 / 2.4 GHz 20 MHz，单空间流）：实验性，仅按需接管。**必须禁用内置 `MI_00` 蓝牙并搭配支持 LE 外设角色的外置 BLE 适配器。**
- **MediaTek MT7902 / MT7925 / MT7927**（`windrop-radio-mt.exe`）和 **MT7921 / MT7922**（`windrop-radio-mtk.exe`），从 Linux mt76 移植到用户态：同时连 Wi-Fi（仅 5 GHz）或按需接管（大多数 MT7921 板型及所有 MT7927 只能按需）。

哪些在真机上测过，见下表。表外的网卡见[适配新网卡](#适配新网卡)。

**完整跨品牌网卡兼容性文档（Intel / Realtek / MediaTek / 高通）：[docs/COMPATIBILITY.zh-CN.md](COMPATIBILITY.zh-CN.md)** · **更新日志：[CHANGELOG.md](../CHANGELOG.md)** · **底层多网卡架构：[docs/HARDWARE.md](HARDWARE.md)**

**LAN-share-only 例外：** Intel Dual Band Wireless-AC 3165（`8086:3165`）不支持 AirDrop/AWDL，但可以保留 Windows 原生 Wi-Fi 驱动，通过局域网使用小米澎湃 OS 互传。详见 [AC 3165 的小米互传说明](XIAOMI-SHARE-3165.md)。

当前已内置启用的网卡速览：

| 网卡 | PCI ID | 固件 / 后端 | 状态 |
|---|---|---|---|
| **Intel Wi-Fi 6 AX201** 160 MHz（CNVi） | `8086:` `02F0` `06F0` `34F0` `3DF0` `4DF0` `43F0` `A0F0` | `Qu/QuZ-hr-b0-68`（`iwx`，同时连 Wi-Fi / 按需） | ✅ **已实测**（`43F0` 上的 QuZ） |
| Qu/QuZ 上的 Intel Wireless-AC 9560 / 9462 / 9461（CNVi） | 与 AX201 相同 | `Qu/QuZ-jf-b0-68`（`iwx`，同时连 Wi-Fi / 按需） | ✅ 用户实测可用（9560，[#45](../../../issues/45)） |
| Intel Wi-Fi 6 AX200（独立网卡） | `8086:2723` | `cc-a0-68`（`iwx`，同时连 Wi-Fi / 按需） | ✅ 用户反馈双向 AirDrop 可用（[#1](../../../issues/1)、[#4](../../../issues/4)）；打开 A-MPDU 后发给 iPhone 9–25 MiB/s（[#4](../../../issues/4)） |
| Intel Wi-Fi 6E AX210（独立网卡） | `8086:2725` | `ty-a0-gf-a0-68` + PNVM（`iwx`，同时连 Wi-Fi / 按需） | ✅ 用户反馈双向 AirDrop 可用（[#14](../../../issues/14)、[#18](../../../issues/18)、[#11](../../../issues/11)） |
| Intel Wi-Fi 6E AX211（CNVi，第 12 代及以后） | `8086:` `7AF0` `7A70` `51F0` `51F1` `54F0` `7F70` | `so-a0-gf-a0-68` + PNVM（`iwx`，同时连 Wi-Fi / 按需） | ✅ 用户反馈双向 AirDrop 可用（[#9](../../../issues/9)、[#29](../../../issues/29)）；0.1.31 起 iPhone 能看到电脑（[#24](../../../issues/24)） |
| Intel Wi-Fi 6E AX411 / Killer AX1690（CNVi） | 与 AX211 相同 | `so-a0-gf4-a0-68` + PNVM（`iwx`，同时连 Wi-Fi / 按需） | ✅ 用户实测可用（[#37](../../../issues/37)） |
| So 平台上的 Intel Wi-Fi 6 AX203 / 9560 | 与 AX211 相同 | `so-a0-hr/jf-b0-68`（`iwx`，同时连 Wi-Fi / 按需） | ⚠️ 未测试 |
| Intel Wi-Fi 6 AX201（SoF/HR2） | `8086:7AF0` / `7A70`，`SUBSYS_00748086` | `so-a0-hr-b0-68`（`iwx`） | 🧪 社区实测双向可用（少见变体，与常见 AX201 不同）；44 和 149 信道自动使用 [20 MHz](AX201-SOF.md#channel-149-20-mhz) |
| **Realtek RTL8852CE** | `10EC:C852` | 内嵌固件（`devourer`，仅按需接管） | 黄金 · 按需双向实测。 |
| **Realtek RTL8852BE** | `10EC:B852` `B85B` | 内嵌固件（`devourer`，仅按需接管） | 🧪 实验性，已内置；一台 `10EC:B852` 电脑与 iPhone 双向隔空投送已实测：收约 32 MB/s，发 36–40 MB/s |
| **Realtek RTL8822CE** | `10EC:C822` | 内嵌固件（`devourer`，仅按需接管） | 🧪 实验性，已内置；一台电脑与 iPhone 双向隔空投送已实测，还没有帧聚合（[#462](../../../pull/462)） |
| **Realtek RTL8821CE** | `10EC:C821` | 内置（`devourer`，仅按需） | 白银 · Mac 双向已验证，3.5.0 正式版复测通过。 [#565](../../../issues/565) |
| **Realtek RTL8922AE** | `10EC:8922` | linux-firmware（`rtw89radio`，仅按需接管） | 🧪 实验性，已与 iPhone 真机双向验证。见 [硬件与测速记录](RTL8922AE.md)。 |
| **Realtek RTL8832CU**（USB） | `2357:0150`（USB ID） | 内嵌固件（`devourer`，`windrop-radio-rtl.exe --usb 2357:0150`，WinUSB 接管，仅按需） | 黄金 · TP-Link，200 MB 双向实测。 [#531](../../../issues/531) |
| **MediaTek MT7902** | `14C3:7902` | linux-firmware `WIFI_RAM_CODE_MT7902_1`（移植自 `mt76`，同时连 Wi-Fi（仅 5 GHz）与按需接管） | ✅ 已内置；双向 AirDrop（接收约 15 MB/s，发送约 5 MB/s）与同时连 Wi-Fi 均已真机实测（[#34](../../../pull/34)、[#47](../../../pull/47)） |
| **MediaTek MT7925** | `14C3:7925` | linux-firmware `WIFI_RAM_CODE_MT7925_1_1`（`mtradio --mt7925`，同时连 Wi-Fi（仅 5 GHz）与按需接管） | ✅ 已内置；双向 AirDrop（开启高吞吐模式发送均速约 37.5 MB/s / 峰值 52.5 MB/s，接收约 27.5 MB/s）与 5 GHz 同时连 Wi-Fi 均已真机实测（`SUBSYS_60001A3B`，[docs/MT7925.md](MT7925.md)） |
| **MediaTek MT7927 / AMD RZ738**（Wi-Fi 7） | `14C3:7927` `14C3:6639` `14C3:0738` | linux-firmware `mediatek/mt7927/WIFI_*_MT6639*`（`mtradio --mt7927`，仅按需接管） | 🧪 实验性，已内置；一张卡与 iPhone 双向 AirDrop 可用，接收约 9 MB/s |
| **MediaTek MT7922 / AMD RZ616** | \`14C3:0616\` \`14C3:7922\` | linux-firmware \`WIFI_RAM_CODE_MT7922_1\`（\`mtkradio\`，5 GHz 同时连 Wi-Fi / 按需） | **Diamond（钻石）**；5 GHz 并发和双向 AirDrop 已实测（[#387](../../../pull/387)，[MT7922.md](MT7922.md)） |
| **MediaTek MT7921 / AMD RZ608** | `14C3:7961` `14C3:0608` | linux-firmware `WIFI_RAM_CODE_MT7961_1`（`mtkradio`） | 白银 · 仅 `7961` 的 `SUBSYS_46801A3B&REV_00` 支持 5 GHz 同时模式。其他板型和 RZ608 仅按需。7961 按需实测发 41 / 收 49 MB/s。 [#643](../../../pull/643) · [#644](../../../pull/644) |
| **MediaTek MT7920** | `14C3:7920` | linux-firmware `WIFI_RAM_CODE_MT7961_1a`（`mtkradio`，5 GHz 同时连 Wi-Fi / 按需） | 铂金 · 🧪 实验性，已内置；两台 Acer Nitro 双向传输成功，其中一台验证了 5 GHz 同时上网（[#490](https://github.com/AybarsBarut/Archura-Windrop/pull/490)、[#505](https://github.com/AybarsBarut/Archura-Windrop/pull/505)） |
| **Intel Wi-Fi 6 AX203**（Arrow Lake，CNVi） | `8086:7740` | linux-firmware `bz-b0-hr-b0-100` + PNVM（`iwx` 的 Bz/MLD 路径，同时连 Wi-Fi / 按需） | ✅ 已在真机实测：Mac ↔ PC 双向 AirDrop，Mac 能看到本机 |
| Meteor Lake 上的 Intel Wi-Fi 6E AX211（Ma，CNVi） | `8086:7E40` | linux-firmware `ma-b0-gf-a0-89` + PNVM（`iwx` 的 AX210 传输 + MLD 路径，同时连 Wi-Fi / 按需） | 🧪 实验性，已内置；在一台真机上双向 AirDrop 可用 |
| Intel SnJ `2726`、QnJ `2720`、Ma `2729` | `8086:` | 上游没有固件 | ❌ |
| **Intel Wi-Fi 7 BE200**（独立网卡） | `8086:272B` | gl-c0-fm-c0-100 · 同时联网（实验性）/ 按需 | 白银 · 已合入并发与启动修复，需复测不同信道。 [#438](../../../pull/438) [#439](../../../pull/439) [#617](../../../issues/617) |
| Intel Wi-Fi 6E AX211（Lunar Lake，CNVi） | `8086:A840`，子系统 `0090` `0094` `0098` `009C` | linux-firmware `bz-b0-gf-a0-100` + PNVM（`iwx` 的 Bz/MLD 路径，同时连 Wi-Fi / 按需） | 🧪 实验性，v2.8.7 起支持（[#383](../../../issues/383)） |
| **Intel Wi-Fi 7 BE201**（CNVi） | `8086:A840`；`8086:7740`，子系统 `00E0` `00E4` `00E8` `00EC` | linux-firmware `bz-b0-fm-c0-c107`（`iwx` 的 Bz/MLD 路径，同时联网（实验性）与按需） | 🧪 实验性，已内置；`A840` 已在一台真机上双向 AirDrop 可用；`7740` 上的 BE201 于 [#347](../../../issues/347) 加入，走同一条路径，尚未在 `7740` 真机验证。在一台 `A840/00E48086` 上，c107 默认启用 TX A-MPDU。按需发送至 iPhone Duo（HE80）达 31.5 MiB/s，至 2014 款 iMac（自动降级至 VHT80）达 15.9 MiB/s。跨信道同时联网（路由器 36，AWDL 149）发送 12–15.2 MiB/s，接收 10.2–19.1 MiB/s。Wi-Fi 重连需要重启固件，会中断约 13–25 秒（[docs/BE200.md](BE200.md)） |
| Panther Lake 上的 **Intel Wi-Fi 7 BE211**（CNVi） | `8086:E440` | linux-firmware `sc-a0-wh-b0-c102`（`iwx` 的 Bz/MLD 路径，同时联网（实验性）与按需） | 🧪 实验性，已内置；发送峰值 24.6 MB/s，接收 23.8 MB/s（[#477](../../../pull/477)） |
| Panther Lake 上的 Intel Wi-Fi 6E AX211（CNVi） | `8086:E440`，子系统 `0094` | linux-firmware `sc-a0-gf-a0-100`（`iwx` 的 Bz/MLD 路径，同时联网与按需） | 🧪 实验性，已内置 |
| Lunar Lake 上的 Intel BE211（Wi-Fi 7，CNVi，WH 射频） | `8086:A840` | 固件不同，未移植 | ❌ |
| 其他 Realtek、MediaTek、高通、博通 | | | ❌ |

怎么看自己的网卡：打开 *设备管理器 → 网络适配器*。没有受支持的无线网卡时，安装程序会拒绝安装，并列出本机检测到的无线网卡、PCI/USB ID 和不支持原因，以及运行 `installer/report.ps1` 的指引。在未实测的网卡上（包括新内置的 Realtek RTL8852CE 后端），windrop 可能启动不了 radio；这时网卡不会坏，运行**[一键回退](SUPPORT.zh-CN.md)**即可，也欢迎在 [Issues](../../../issues) 附上日志反馈。

网卡按 PCI ID 自动识别。没识别出来时，可以在 *设置 → 网卡* 里手动选择网卡和型号（只对驱动包里列出的硬件 ID 有效）。想给 windrop 适配新的网卡家族，见 [docs/ADDING-A-CARD.md](ADDING-A-CARD.md)。

不确定自己是什么网卡，或者希望支持别的网卡？[诊断报告](SUPPORT.zh-CN.md#反馈问题诊断报告)不装 windrop 也能用：下载 [`installer/report.ps1`](../installer/report.ps1)，运行 `powershell -ExecutionPolicy Bypass -File report.ps1`。它会列出每块无线网卡的 PCI ID、芯片、驱动，以及 windrop 为什么能或不能在上面运行；欢迎贴到 [Issues](../../../issues)。已安装 windrop 时，运行 `WinDropService.exe --status` 可查看匹配到的网卡档案、能力与当前驱动提供者，`WinDropService.exe --selftest` 可在无网卡、无管理员权限下校验全部 34 个活跃网卡档案以及多后端启动参数规划。Intel 的 radio 启动时会记一行 `backend …` 日志并在每次构建时运行 `iwx_selftest`；Realtek 的 radio 构建会同步运行四项离线单测（`block_ack_test`、`reorder_buffer_test`、`outgoing_session_test`、`dma_address_test`）；`install.ps1 -SelfTest`, `restore.ps1 -SelfTest` 和 `report.ps1 -SelfTest` 也会在每次构建时于 Windows PowerShell 5.1 下运行离线自检。支持其他网卡需要做什么，见 [docs/HARDWARE.md](HARDWARE.md)（英文）。

## 适配新网卡

欢迎只登记硬件或参加实测，不必先写代码。请先查重，再用[网卡申请模板](https://github.com/AybarsBarut/Archura-Windrop/issues/new?template=new_card.yml)提交。没有适配计划时可能归档，欢迎补充实测后重开。

如果你手上有这张卡，想自己适配，欢迎提 PR：

- 用 [add-wifi-card 技能](../.agents/skills/add-wifi-card/SKILL.md)走完适配和验证流程。[在 Codex、Claude Code 或其他助手中开始](readme/README.zh-CN.md#自助适配网卡)。
- **架构说明：** [docs/ADDING-A-CARD.md](ADDING-A-CARD.md)。
- **PR 需要附上真机运行的诊断报告：** 双向 AirDrop，并写明速度。只编译通过的代码会作为实验性支持发布。
