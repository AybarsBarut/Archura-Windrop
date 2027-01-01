# 无线网卡兼容性列表

[网卡等级与适配进展](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md) · [网卡适配工作台](CARD-LAB.md)

[English](COMPATIBILITY.md) · 简体中文 · [返回 README](readme/README.zh-CN.md) · [底层架构与多网卡路线（英文）](HARDWARE.md)

windrop 在用户态直接驱动无线网卡芯片，使 Windows 原生运行苹果 AWDL 协议。随着项目从 Intel 扩展至跨品牌多网卡支持，所有网卡族均通过模块化 `CardCatalog` 与 `radio_backend.h` 契约接入：

- **底层原生自带（不做默认关闭的实验开关）**：任一品牌网卡的真实后端一旦通过 CI 编译与离线自检，即内置原生启用，用户装上即可使用。
- **自动识别优先，不行再手动选择**：默认自动识别本机 PCIe 无线网卡；针对多无线网卡或未收录同族 PCI ID 的安装期弹窗手选与设置页切换正在逐步落地。
- **诚实标注验证状态**：严格区分 **作者实机已测**、**用户实机反馈可用**、**已内置待实测** 与 **开发中 / 规划中**。

## 能力与联网模式对照

| 联网模式 | 说明 | 所需底层能力 |
|---|---|---|
| **同时连 Wi-Fi（Concurrent）** | windrop 用同一块网卡同时跑 Wi-Fi 上网和 AWDL 隔空投送。 | 后端自带用户态 Wi-Fi 站点（`supports_station = true`）。 |
| **按需接管（On-Demand）** | 平时由 Windows 原厂驱动满速上网；仅在收发 AirDrop 时临时接管网卡，传完自动交还。 | 仅需基础 AWDL 监听/发包能力（无用户态 Wi-Fi 站点的网卡自动使用该模式）。 |

---

## Intel（`VEN_8086`）— `iwx` 后端

| 网卡 / 系列 | PCI Device ID | 固件 | 支持模式 | 状态 |
|---|---|---|---|---|
| **Intel Wi-Fi 6 AX201** 160 MHz（CNVi） | `02F0` `06F0` `34F0` `3DF0` `4DF0` `43F0` `A0F0` | `Qu/QuZ-hr-b0-68` | 同时连 Wi-Fi / 按需 | ✅ **作者实机已测**（`43F0` QuZ） |
| **Intel Wi-Fi 6 AX200**（独立网卡） | `2723` | `cc-a0-68` | 同时连 Wi-Fi / 按需 | ✅ **用户反馈双向可用**（[#1](../../../issues/1)、[#4](../../../issues/4)） |
| **Intel Wi-Fi 6E AX210**（独立网卡） | `2725` | `ty-a0-gf-a0-68` + PNVM | 同时连 Wi-Fi / 按需 | ✅ **用户反馈双向可用**（[#14](../../../issues/14)、[#18](../../../issues/18)、[#11](../../../issues/11)） |
| **Intel Wi-Fi 6E AX211**（CNVi，12 代+） | `7AF0` `7A70` `51F0` `51F1` `54F0` `7F70` | `so-a0-gf-a0-68` + PNVM | 同时连 Wi-Fi / 按需 | ✅ **用户反馈双向可用**（[#9](../../../issues/9)）；部分机型发现调优中（[#16](../../../issues/16)） |
| Intel Wireless-AC 9560 / 9462 / 9461（Qu/QuZ CNVi） | 同 AX201 | `Qu/QuZ-jf-b0-68` | 同时连 Wi-Fi / 按需 | ⚠️ 已内置，待实测 |
| Intel Wi-Fi 6E AX411 / Killer AX1690（CNVi） | 同 AX211 | `so-a0-gf4-a0-68` + PNVM | 同时连 Wi-Fi / 按需 | ⚠️ 已内置，待实测（[#7](../../../issues/7)） |
| Intel Wi-Fi 6 AX203 / 9560（So CNVi） | 同 AX211 | `so-a0-hr/jf-b0-68` | 同时连 Wi-Fi / 按需 | ⚠️ 已内置，待实测 |
| Intel Wi-Fi 6 AX201（SoF/HR2） | `7AF0` / `7A70`，`SUBSYS_00748086` | `so-a0-hr-b0-68` | 同时连 Wi-Fi / 按需 | 🧪 社区实测双向可用（少见变体，与常见 AX201 不同）；44 和 149 信道自动使用 20 MHz，详见 [AX201-SOF.md](AX201-SOF.md) |
| **Intel Wi-Fi 6E AX211**（Ma，Meteor Lake CNVi） | `7E40` | linux-firmware `ma-b0-gf-a0-89` + PNVM，MLD | 同时连 Wi-Fi / 按需 | 🧪 **已内置，实验性；在一台真机上与 iPhone 双向 AirDrop 可用**。iPhone 连着非 149 信道的家庭 Wi-Fi 时电脑 → iPhone 约 0.3 MB/s（它在 149 只留 2/16 的 AWDL 时隙），断开 iPhone 的 Wi-Fi 约 4.3 MB/s |
| Intel `Ma`（其他）/ `SnJ` | `2729` `2726` | — | — | 🚧 规划中 |
| **Intel Wi-Fi 7 BE200**（`bz`/`gl` 族） | `272B` | API 100，MLD | 同时联网（实验性）/ 按需 | 白银 · 已合入并发与启动修复，需复测不同信道。 [#438](../../../pull/438) [#439](../../../pull/439) [#617](../../../issues/617) |
| Intel Wi-Fi 6E AX211（Bz，Lunar Lake CNVi） | `A840`（子系统 `009x`） | linux-firmware `bz-b0-gf-a0-100` + PNVM，MLD | 同时联网与按需 | 🧪 实验性，v2.8.7 起支持（[#383](../../../issues/383)） |
| **Intel Wi-Fi 7 BE201**（`bz`，CNVi） | `A840`；`7740`（子系统 `00E0` `00E4` `00E8` `00EC`） | linux-firmware `bz-b0-fm-c0-c107`（内嵌 PNVM），MLD | 同时联网（实验性）与按需 | 🧪 **已内置，实验性；在一台 `A840` 真机上与 iPhone、Mac 双向 AirDrop 可用**（在一台 `A840/00E48086` 上，c107 默认启用 TX A-MPDU。按需发送至 iPhone Duo（HE80）达 31.5 MiB/s，至 2014 款 iMac（自动降级至 VHT80）达 15.9 MiB/s。跨信道同时联网（路由器 36，AWDL 149）发送 12–15.2 MiB/s，接收 10.2–19.1 MiB/s。WPA2/WPA3 混合模式下，Windows 选择 GCMP-256，windrop 使用共享密码以 CCMP-128 接入，传输期间联网正常。重连需要重启固件，Wi-Fi 和 AirDrop 中断约 13–25 秒；[BE200.md](BE200.md)）。`7740` 的 FM 子系统（[#347](../../../issues/347)）共用同一固件和启动参数，尚未在 `7740` 真机验证。任一 ID 上的 BE211（WH 射频）需要另外的固件，会被拒绝 |
| **Intel Wi-Fi 7 BE211**（`sc`，Panther Lake CNVi） | `E440` | linux-firmware `sc-a0-wh-b0-c102`（内嵌 PNVM），MLD | 同时联网（实验性）与按需 | 🧪 **已内置，实验性**（[#477](../../../pull/477)）。与 iPhone 16 Pro 实测：发送峰值 24.6 MB/s、持续 18 MB/s 以上（MLD 路径上的 A-MPDU，VHT80，单流），接收 23.8 MB/s |
| Intel Wi-Fi 6E AX211（Panther Lake CNVi） | `E440`（子系统 `0094`） | linux-firmware `sc-a0-gf-a0-100`，MLD | 同时联网与按需 | 🧪 实验性 |
| Intel AC 9560（`A370`） | `A370` | `iwmradio` | 同时联网（实验性）与按需 | Platinum · 仅 A370。v3.7.3 在路由器 149 信道并发模式下，同一 1.28 GB 文件双向实测通过（iPad→PC 34.8 MiB/s，PC→iPad 21.8 MiB/s），期间 Wi‑Fi 保持连接（ping 12–13 ms）；切回 Windows 后约 21 秒恢复 Wi‑Fi 并联网（按需模式空闲 90 秒交还约 15 秒重连）。v3.8.1 预览版新增跨信道并发，实测路由器 40、AirDrop 44，628 MB 文件双向传输通过。 [#809](../../../pull/809) [#815](../../../pull/815) |
| Intel AC 9260（`2526`） | `2526` | `iwmradio` | 按需 | 🧪 实验性 |
| Intel AC 8265（`24FD`） | `24FD` | `iwmradio`（8000 系列，API 36） | 仅按需 | 🧪 已接入后端和固件，但尚未在 8265 实机验证启动、双向 AirDrop 或 Wi‑Fi 归还；完成 Stage 3 测试前保持实验性。 |
| 8–9 代 Intel 9560（`9DF0`） | `9DF0` | `iwm` 旧式 FH DMA | — | ❌ 暂不支持 |

---

## 仅局域网互传的网卡（不支持 AirDrop）

| 网卡 | PCI ID | 局域网互传 | AirDrop / AWDL |
|---|---|---|---|
| Intel Dual Band Wireless-AC 3165 | `8086:3165`（实测设备：`SUBSYS_44108086`，`REV_79`） | 通过 Windows 原生 Wi-Fi 使用小米澎湃 OS 互传 | **不支持。** 本次不增加 AirDrop 无线电后端或固件，保留 Intel 原厂驱动。 |

## Realtek（`VEN_10EC`）— `devourer` 与 `rtw89radio` 后端

| 网卡 / 系列 | PCI Device ID | 支持模式 | 状态 |
|---|---|---|---|
| **Realtek RTL8852CE** | `C852` | 按需接管（原厂驱动照常连 Wi-Fi） | 黄金 · 按需双向实测。 |
| **Realtek RTL8922AE** | `8922` | 仅按需接管 | 🧪 **实验性**，已与 iPhone 真机双向验证。启用块确认（Block Ack）后，Windows → iPhone 实测 **22.0–26.8 MB/s**，iPhone → Windows 实测 **33.1 MB/s**。测试版本和配置见 [RTL8922AE 真机测试记录](RTL8922AE.md)。 |
| **Realtek RTL8852BE** | `B852` `B85B` | 按需接管（原厂驱动照常连 Wi-Fi） | 🧪 **实验性**（`windrop-radio-rtl.exe` / `devourer` 8852B PCIe non-V1 AX DMA 与 32-bit `< 4 GiB` DMA）。已在 `10EC:B852` 真机验证拉起、`u2_nicce` 固件启动、信道 149 / 80 MHz 下 RXQ/RPQ DMA 收发闭环与安全交还原厂驱动；同一台电脑与 iPhone 双向 AirDrop 已实测：收约 32 MB/s、发 36–40 MB/s（372 MB 视频，信道 149 / 80 MHz）。传输进行时，这张卡自带的蓝牙会暂停 |
| **Realtek RTL8822CE** | `C822` | 按需接管（原厂驱动照常连 Wi-Fi） | 🧪 **实验性**（`windrop-radio-rtl.exe` / `devourer` 8822C，88xx 环形队列）。已在一台电脑上实测固件启动、与 iPhone 双向 AirDrop、交还 Windows 驱动（[#462](https://github.com/AybarsBarut/Archura-Windrop/pull/462)）。还没有帧聚合，速度会低于 RTL8852 系列 |
| **Realtek RTL8821CE** | `C821` | 仅按需（Windows 保留原生 Wi-Fi） | 白银 · Mac 双向已验证，3.5.0 正式版复测通过。 [#565](../../../issues/565) |
| Realtek RTL8851BE（PCIe） | `B851` | 按需接管 | 🚧 规划中（PCIe 变体尚未测试；USB `0BDA:B851` 已支持，见下方） |
| Realtek RTL8852AE | `8852` | 按需接管 | 🗓️ 规划中 |

### Realtek USB（`devourer` 后端，WinUSB 接管）

USB 路径不经 PCIe 寄存器代理：`windrop-radio-rtl.exe --usb <vid>:<pid>` 通过 libusb（Windows 上为 WinUSB）直接驱动网卡，无 BAR、无内核驱动。`--usb 2357:0150` 驱动 C8852C die（与 PCIe RTL8852CE 同一硅片）；`--usb 0bda:c820` 经 devourer 的 Jaguar2 HAL（由 SYS_CFG2 读出 chip-id 0x09）驱动 RTL8821CU，1T1R（5 GHz 40 MHz HT MCS7/40、2.4 GHz 20 MHz）。绑定 WinUSB 与接管网卡需管理员权限；AirDrop 期间该卡不上网，传完交还 Realtek / TP-Link 原厂驱动。

> **RTL8821CU 注意：必须禁用内置 `MI_00` 蓝牙，并搭配支持 LE 外设角色的外置 BLE 适配器。** 启用 Realtek 蓝牙驱动后 radio 会停在 `polling FW boot`，且内置蓝牙不支持 LE 外设角色，可能装得上但扫不到设备。仅按需接管；5 GHz 40 MHz HT MCS7/40、2.4 GHz 20 MHz；实测约 1.5–2.9 MB/s。

| 网卡 / 系列 | USB ID | 支持模式 | 状态 |
|---|---|---|---|
| **Realtek RTL8832CU / RTL8852CU**（C8852C die） | `2357:0150`（TP-Link RTL8832CU，`USB\VID_2357&PID_0150`） | 仅按需接管（WinUSB，需管理员，期间不上网） | 黄金 · TP-Link，200 MB 双向实测。 [#531](../../../issues/531) |
| **MSI GUAXE54** (RTL8852CU, C8852C) | `0DB0:991D` | 仅按需接管（WinUSB） | 白银 · 实验性。固定信道 6 可双向传输。信道 149 发现不稳定，见[可选测试与实测结果](GUAXE54.md)。 [#840](../../../issues/840) |
| **Realtek RTL8821CU**（Jaguar2 C8821C，1T1R） | `0BDA:C820`（无线功能接口：`USB\VID_0BDA&PID_C820&MI_02`） | 仅按需接管（WinUSB，5 GHz 40 MHz HT MCS7/40 / 2.4 GHz 20 MHz，单空间流） | 白银 · 仅 MI_02；需要外置 BLE，注意 MI_00 蓝牙冲突。 [#525](../../../issues/525) [#599](../../../issues/599) |
| **Realtek RTL8811CU**（Jaguar2 C8821C，1T1R，单 Wi-Fi 接口） | `0BDA:C811`（`USB\VID_0BDA&PID_C811`） | 仅按需接管（WinUSB，5 GHz 40 MHz HT MCS7/40 / 2.4 GHz 20 MHz，单空间流） | 白银 · 单 Wi-Fi 接口，已有照片双向实测；大文件待测。 [#614](../../../issues/614) |
| **Realtek RTL8851BU**（C8851B，1T1R） | `0BDA:B851`（无线功能接口：`USB\VID_0BDA&PID_B851&MI_02`） | 仅按需接管（WinUSB，80 MHz 1SS MCS4，不支持同卡并发 Wi-Fi） | 黄金 · 双向 1 GB AirDrop 实测（PC→iPhone 4.6 MiB/s，iPhone→PC 7.5 MiB/s），内置蓝牙照常可用；2026-12-27 在 v3.7.2 正式版上 3 次空闲归还均自动连回（16.2–22.2s），未连 Wi‑Fi 时不自动重连为设计。参数调优已无可测收益；旧记的约 5 分钟等待来自测试在 handback 窗口内调 netsh，service 约 2s 完成，测试已修且不影响正常使用。 [#775](../../../issues/775) [#779](../../../issues/779) |

> **RTL8851BU（`0BDA:B851`）内置、仅按需接管，黄金级。** `MI_02` 由 WinUSB 接管，`MI_00` 保留给 Windows 蓝牙（先装官方 B851 蓝牙驱动再重启）。不支持同卡并发 Wi-Fi，其他网卡可以照常上网。详见 [RTL8851BU.md](RTL8851BU.md)。

---

## 爱科微 AICSemi / 绿联 UGREEN USB（`VID_A69C`）— `aicradio`（`windrop-radio-aic.exe`）

| 网卡 / 系列 | USB ID | 支持模式 | 状态 |
|---|---|---|---|
| **UGREEN AIC8800DC**（Wi-Fi 6，仅 2.4 GHz，`chip_id=0x07`，`sub_id=1`） | `A69C:88DE`（`USB\VID_A69C&PID_88DE`） | 仅按需接管（WinUSB，2.4 GHz 信道 6 / 20 MHz，单空间流） | 🧪 **实验性（Stage 3）** — 已在一台电脑上实测与 iPhone 双向 AirDrop（信道 6 / 20 MHz；接收约 0.1 MiB/s，受 iPhone 仅在 6 信道分配 1–5/16 时隙限制；发送约 0.2 MB/s；空闲后自动归还 `aicusbwifi`）。用户态 WinUSB 完成 ROM 补丁与 DPD/RF 初始化、NXMAC `MAC_CNTRL_1 (0x4032004C)` 硬件自动回 ACK 启用、ADDBA 拒绝与 AWDL 窗口感知重传。大文件吞吐调优（Stage 4）、并发 Wi-Fi（Stage 5）与休眠唤醒加固（Stage 6）尚未实现。 |

---

## MediaTek（`VEN_14C3`）— `mt76`（`windrop-radio-mt.exe`）与 `mtkradio`（`windrop-radio-mtk.exe`）

| 网卡 / 系列 | PCI Device ID | 支持模式 | 状态 |
|---|---|---|---|
| **MediaTek MT7902** | `7902` | 同时连 Wi-Fi（仅 5 GHz）与按需接管 | ⚠️ 用户态 mt76/mt7921 移植（`mtradio/`）。一张卡上双向 AirDrop 实测可用（华硕台式机，`SUBSYS_60401A3B`）：双向 A-MPDU，接收约 15 MB/s，发送约 5 MB/s。同时连 Wi-Fi：固件同一时间只有一个信道，radio 在路由器和 AWDL 之间分时切换（约 3/4 时间在路由器上，AirDrop 传数据时减少；固件选速率并接收路由器的 A-MPDU，实测下载约 3.5 MB/s、上传约 1.3 MB/s，CCMP 在主机侧完成）。2.4 GHz 上需要 ACK 的帧发不出去，因此 Wi-Fi 只连 5 GHz。需要 linux-firmware 的 `WIFI_*_MT7902*`（Windows 驱动自带的那份不认 UNI 命令） |
| **MediaTek MT7922 / RZ616** | \`7922\` \`0616\` | 5 GHz 同时连 Wi-Fi / 按需 | **Diamond（钻石）**（\`mtkradio\`，\`windrop-radio-mtk.exe\`）。RZ616 已实测 5 GHz 并发，AirDrop 发给 iPhone 47.8 MB/s、从 iPhone 接收稳定 41.5 MB/s（[#387](../../../pull/387)，[MT7922.md](MT7922.md)）。需要 linux-firmware 的 \`WIFI_*_MT7922*\`。 |
| **MediaTek MT7920** | `7920` | 5 GHz 同时连 Wi-Fi / 按需 | 铂金 · 两台 Acer Nitro（ANV15-52，[#490](../../../pull/490)；ANV15-41，[#505](../../../pull/505)；均为 SUBSYS_64721A3B）完成双向传输。ANV15-41 还实测了 5 GHz 同时上网：接收最高约 29 MB/s，发送 7–15 MB/s |
| **MediaTek MT7921** | `7961` · `SUBSYS_46801A3B&REV_00` | 同时连 Wi-Fi（仅 5 GHz）与按需接管 | 白银 · 路由器 161、AirDrop 149 实测与 iPhone 双向收发。睡眠恢复和长时间负载待验证。[#644](../../../pull/644) |
| **MediaTek MT7921 / RZ608** | 其他 `7961` 板型及 `0608` | 按需接管 | 白银 · 7961 实测发 41 / 收 49 MB/s。[#643](../../../pull/643) |
| **MediaTek MT7925 / AMD RZ717** | `7925` `0717` | 同时连 Wi-Fi（仅 5 GHz）与按需接管 | ✅ **已内置，真机实测可用**（`SUBSYS_60001A3B`，`mtradio/`，`windrop-radio-mt.exe --mt7925`）。已在 iPad 上实测双向 AirDrop 与 5 GHz 同时连 Wi-Fi：支持 VHT80 2SS 发送聚合、高吞吐模式（Wi-Fi 6 HE80 接收 + RX A-MSDU + MTU 1500）及跨 5 GHz 双信道时槽跟随（同信道 500 MiB 实测均速约 **37.5 MB/s**、峰值 **52.5 MB/s**，异频 `149 ↔ 48` 约 **20.8 MB/s**，接收约 **27.5 MB/s**）。需要 linux-firmware 的 `WIFI_*_MT7925*` |
| **MediaTek MT7927 / AMD RZ738**（Wi-Fi 7） | `7927` `6639` `0738` | 按需接管 | 🧪 **已内置，实验性**（`mtradio/`，`windrop-radio-mt.exe --mt7927`）：沿用 MT7925 路径，加上 MT7927 的 CBInfra WFSYS 复位、RX 4/6/7 环、预取与 GLO_CFG 设置、DBDC 及 5 GHz 使用 band 1（来自 Linux mt76 `mt7925`，`8d3ae59288f1`）。已在一张卡上（`14C3:7927`，`SUBSYS_E0FE105B`，Windows 11 build 29716，信道 149/80 MHz）实测与 iPhone 双向 AirDrop（接收 11 MB 照片约 9 MB/s），并能干净地还给 MediaTek 驱动。暂不支持同时连 Wi-Fi。需要 linux-firmware 的 `mediatek/mt7927/WIFI_*_MT6639*` |

---

## 高通 Qualcomm（`VEN_17CB`）与博通 Broadcom（`VEN_14E4`）

| 厂商 / 系列 | 状态 | 说明 |
|---|---|---|
| Qualcomm WCN6855 / QCNFA765 / WCN7850（`ath11k`/`ath12k`） | ❌ 当前用户态暂不可行 | 需完整 MHI + QMI + 数十 MB 物理连续 MSA 内存与 36-bit DMA 约束。 |
| Broadcom BCM43xx | ❌ 不支持 | 苹果博通卡的 AWDL 位于闭源专有固件内，无开源实现路径。 |

---

## 如何查看自己的网卡型号

不用安装 windrop，直接下载并运行诊断脚本即可查看完整 PCI ID、芯片与兼容结论：

```powershell
powershell -ExecutionPolicy Bypass -File installer\report.ps1
```

如果你的网卡尚未支持，欢迎把脱敏后的报告贴到 [Issues](../../../issues) 帮助排期。
