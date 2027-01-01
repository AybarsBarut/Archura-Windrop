# RTL8851BU（`0BDA:B851`）— 黄金级适配

状态：**内置、黄金级、仅按需接管（On-Demand，只用 AirDrop）**。
已在 Windows 10 Pro 22H2（19045）+ iPhone（iOS 27.2.1）上实测：

- iPhone → PC 与 PC → iPhone 的 **1 GB 双向 AirDrop 均完整成功**（`confirmed:true` / 已存储）；
- 多次 peer 发现、断开后重连；
- 内置蓝牙（`MI_00`）可以正常配对使用；
- **只能按需接管**：这张卡不能同时做 Wi‑Fi 上网 + AirDrop（见「并发能力」）。

Windrop 只把 WLAN 的 `MI_02` 绑定到 WinUSB，`MI_00` 蓝牙保留给 Windows（必须保留；不要禁用/替换它）。
`windrop-radio-rtl.exe --usb 0bda:b851 --retries 62` 启动无线电后端。需要外置 BLE 适配器的时代在这张卡上结束。

## 分级与验证

当前分级：**黄金级（仅按需）**。2026-12-27 在 **v3.7.2 正式版**上复测（[#779](https://github.com/AybarsBarut/Archura-Windrop/pull/779) 已合并：删掉 WPA3→WPA2 fallback，只在 Windows 原本连着 Wi-Fi 时重连）。以下来自一台 PC、一台 iPhone、一个路由器。

### 交还 Wi-Fi（2026-12-27，v3.7.2 正式版）

| 项目 | 结果 |
|---|---|
| Windows 原本已连 8-201，按需 wake→idle，3 次 | radio off→Windows connected **20.29 / 22.20 / 16.22 s**；3/3 自动连回 |
| Windows 原本未连 Wi-Fi，3 次 | 交还后保持 disconnected；`wired && windows_ssid 为空` 时 reconnect=false 是设计 |
| 旧记录「WLAN 查询卡住约 5 分钟」 | **更正**：旧测试脚本在 handback 窗口内调 `netsh wlan show interfaces` 才等约 301s；service handback 实测约 2 秒完成，完成后 netsh 206ms。测试器改成 state-only→`radio=off` 后等 3 秒→限时 netsh 后，未连场景 3/3 不再卡（885/189、470/173、1563/249 ms）。正常使用不受影响。 |

- 2026-12-26 旧一轮的 18.4 / 51.3 / 41.4 s（第 2 次连上后短暂掉线又自动连回）作为历史保留。
- 旧一轮曾用「WPA3 连不上时把配置临时改为 WPA2」；正式版没有采用。如果归还后连不上而路由器只支持 WPA2，请在 Windows 里删除这个网络后重连一次。

### 速率

| 项目 | 结果 |
|---|---|
| 591 MB 视频，默认设置（2026-12-26） | iPhone→PC 平均 7.05 MiB/s，PC→iPhone 平均 3.97 MiB/s |
| 591 MB 视频，打开 `highThroughput`（2026-12-26） | iPhone→PC 平均 8.03 MiB/s，PC→iPhone 平均 3.55 MiB/s，有一次传输中断，发现也变慢 |

- `highThroughput` 只有 RX 方向收益，TX 无稳定增益（12-26 还出现过一次中断）；默认保持关闭。2026-12-27 的完整对照见下文「参数调优」。


## 硬件与冷启动

| 项目 | 观察 |
|---|---|
| 系统 | Windows 10 Pro 22H2, build 19045 |
| 冷启动/光盘模式 | `USB\VID_0BDA&PID_1A2B`（Realtek driver-disk 模式） |
| eject 后 | `USB\VID_0BDA&PID_B851` 复合设备 |
| Wi‑Fi 功能 | `USB\VID_0BDA&PID_B851&MI_02`，Wi‑Fi 6 AX 1SS，80 MHz |
| 蓝牙功能 | `USB\VID_0BDA&PID_B851&MI_00`，Windows `BTHUSB` + 官方 `RtkBtFilter` |

冷启动若停留在 `1A2B`，需要先做 Realtek 的 SCSI START STOP UNIT eject（`card::switch_realtek_cd_mode()` / 安装器的同一逻辑）。
`MI_02` 归 Windrop 时设备会离线，停用后交还 Windows。只把 `MI_02` 绑定到 `windrop_winusb.inf`；`MI_00` 必须留在 Windows。

## 关键前件：官方 B851 蓝牙驱动（并重启）

只用 Windows 自带的 `bth.inf` / Generic Bluetooth Adapter 时：iPhone 可以 `/Discover` 到 PC，但 PC 收不到可用的
`_airdrop` mDNS 记录，雷达一直是空的。**这不是 Wi‑Fi/蓝牙共用天线的必然结果**：管理员冻结
`windrop-radio-rtl.exe` 25 s 并在此期间重新发起全新 BLE 广播（10:04:23.193–10:04:48.196），WLAN 全静默仍没有 peer；
换成官方蓝牙 filter 并重启后立刻出现 peer。

使用 TP-Link Archer TX10UB Nano(US) V1 的 2025-10-21 官方驱动包中的 Bluetooth 部分：

```
https://static.tp-link.com/upload/driver/2025/202510/20251021/Archer_TX10UB_Nano(US)_V1_5001.19.113.1_Win10_Win11.zip
```

- `Rtkfilter.inf` DriverVer `06/21/2024, 1.1071.2406.1700`，WHQL，支持 `USB\VID_0BDA&PID_B851&MI_00`；安装为 `oem143.inf`。
- 相关文件：`RtkBtfilter.sys`、`RtkBtManServ.exe`、`rtl8851b_bt_fw_rom_patch.dat`（65352 B）。
- 用管理员 `pnputil /add-driver Rtkfilter.inf /install` 安装，然后**必须重启 Windows 再判断**（未重启时可能反而双方都看不见）。
- 重启后：FriendlyName `Realtek Bluetooth Adapter`，驱动 1.1071.2406.1700，`LowerFilters={RtkBtFilter}`，
  `RtkBtFilter` 与 `RtkBtManServ` 运行中，ProblemCode 0。WinRT：Bluetooth Radio `On`，`Classic=True LE=True`，
  `Central=True Peripheral=True`。已在 Windows 蓝牙设置中**配对成功**。

## 并发能力（上网 + AirDrop）

- **不支持同卡并发 Wi‑Fi + AirDrop**：`AdapterCapabilities::RTL8851_USB.supports_concurrent_wifi = false`。
  `select_quick_mode()` 会把 Concurrent 降为 OnDemand，所以设置里的「上网和 AirDrop 同时用」在这张卡上不可用。
- **以太网（或另一张网卡）上网 + AirDrop 可以同时用**：实测 `Find-NetRoute 1.1.1.1` 走以太网 2（默认路由），
  HTTP/HTTPS 均 200；`awdl0` 没有默认路由，不会抢上网流量。
- 如果希望不用网线同时 Office 上网 + AirDrop，需要另备一个网卡（USB Wi‑Fi / 第二块 Wi‑Fi / 手机 USB 共享）。

## 速率与最终数据速率选择

原实现对所有 USB 1SS 固定 6M。本次按速率扫描（均为 22 s 的 1 GB 竞速文件传输，丢包即 `/Discover` timeout）选了最高稳档：

| 档位 | 实测 | 结果 |
|---|---:|---|
| 6M（原默认） | 2.45 Mbps | 可用，慢 |
| legacy 36M | 9.10 Mbps | 可用；48M 起 timeout |
| VHT1SS MCS0/80/SGI | 5.95 Mbps | peer 成功 |
| **VHT1SS MCS4/80/SGI** | **39.2 Mbps** | peer 成功，选为默认 |
| VHT1SS MCS5/80/SGI | 1.52 Mbps | peer 成功但吞吐骤降，不可用 |
| 54M、VHT1SS MCS6、MCS9、HE1SS MCS11/80 | — | `/Discover` timeout |

最终代码（`winawdl_radio.cpp: data_rates()`）：USB + `chains == 1` + 80 MHz → `VHT1SS_MCS4/80/SGI`；
窄于 80 MHz 时保守保留 `6M`（尚未实测其它宽度）。
iPhone 接受最多 64 帧的 A-MPDU，驱动也会在 ADDBA 成功后进入 AmpduMode；实测吞吐约为对应 PHY 的 20%（MCS0 也一样），
主要受 AWDL 空口/MAC 效率限制。更高速率不会带来明显增益。

### 完整 1 GB 实测（用户手动 UI，2026-12-26）

| 方向 | 字节 | 耗时 | 速率 | 结果 |
|---|---:|---:|---:|---|
| PC → iPhone | 1,000,000,000 | upload 207.868 s | 4.6 MiB/s ≈ 38.5 Mbps | `confirmed:true` 10:57:13.956，历史 `done` |
| iPhone → PC | 1,000,000,000 | 127.881 s | 7.5 MiB/s ≈ 62.9 Mbps | 11:02:24 已存储 |

同一天的 iPhone → PC 99,154,902 B 传输也成功（16.335 s，5.8 MiB/s）。
以上分别出现在 `%LOCALAPPDATA%\windrop\airdrop-speed.log`（`AirDrop TX ... upload_ms=207868 ... upload_MiB_s=4.6`，
`AirDrop RX ... receive_ms=127881 ... receive_MiB_s=7.5`）和 `history.json`。

## 2026-12-27 参数调优：当前可测范围内已无优化空间

在同一台 8851BU（ch149，按需，3.7.2 源码的**诊断 capture radio**）上，用 591,507,456 B 视频做 RX 对照，并抓了一轮双向 pcap 看 TX 的 A-MPDU。诊断 build 只用于抓包/参数 A-B；上面的交还 3+3 与 1 GB 基础数据来自正式版。均为单机、单 iPhone、单路由器；吞吐有单次波动，不能把无结构证据的小差异当成因果。

### RX 对照

| 配置 | RX MiB/s | RX retry |
|---|---:|---:|
| 默认，ht=false | 6.7 | 49.2% |
| **highThroughput=true** | **9.1** | **45.0%**（186,546/414,229） |
| width40，ht=false | 5.5 | 52.5%（235,120/448,012） |
| width20，ht=false | 2.5 | 50.7%（227,831/449,687） |
| 蓝牙关闭对照 | 7.1 | 46.0%（228,563/496,590） |

- `highThroughput=true` 是唯一正收益：RX 6.7→9.1 MiB/s（+36%），retry 49.2→45.0%；但 TX 3.7 MiB/s，无稳定增益（12-26 的 HT 轮还出现过一次中断）。默认仍保持关闭。
- 40/20 MHz 反而更慢；RX retry 仍在 45–52.6% 之间；蓝牙关闭只从 49.2 降到 46.0%，不是主因。

### TX：A-MPDU 深度 / max_time

TX QoS 数据全部 VHT1SS MCS4 / 80 MHz / SGI / BCC；ADDBA 成功（window=64）；但 BlockAck 位图平均只确认 **3.71–3.76 个 MPDU/BA**（连续前缀，max≤12），不是协商失败。

| Kestrel `MAX_TIME` | TX MiB/s | avg bits/BA | ack_ms | stalls |
|---|---:|---:|---:|---:|
| 0x3e（默认） | 4.4 | 3.7085 | 947 | 237 |
| 0x70 | 2.8 | 3.7044 | 1540 | 384 |
| 0x20 | 4.0 | 3.7647 | 963 | 265 |

- `MAX_TIME` 不是聚合深度的杠杆；0x70/0x20 都没有把 avg bits/BA 实质提高。0x20 轮还叠加了 iPhone 的 DELBA 重协商和 30 s 空窗，不能把变慢全归因于 timer。
- 同为默认 0x3e、未改参数的另一次 one-shot：TX 3.0 MiB/s，avg 3.7194，RX 6.7 / retry 52.6%；TX 单次 3.0–4.4 MiB/s 波动。不能把 timer 次间的差异当强因果。
- 已排除（有数据）：PHY rate/带宽/GI、BA 窗口协商、A-MSDU（TX/RX QoS 均为 0）、TID/ACK 策略（TID0 / normal ACK）、主机喂帧（提交中位 60µs）、TCP 重传（0.01–0.15%）。
- ch44 在本机/iPhone 上互相发现不到（回 149 才 link up→peer），不是可用对照信道。

**结论：当前可测的 host 参数范围已无优化空间。** 唯一正收益是 `highThroughput=true` 的 RX +36%，但它不改善 TX（不稳定），不改变默认。RX retry 45–52.6% 仍未解释；还缺的 **TX 硬件重试/airtime 计数** 在现有工具里拿不到（TX pcap 的 FC Retry 全为 0；USB TxStats 无 retry 字段；USR_TX_RPT 在 8851BU 上 0 条；本机没有第二块 Wi‑Fi、Npcap/Wireshark 或 SDR）。在没有这些计数前，继续盲试 timer/窗口没有依据；下一步需要驱动/固件计数或外部 monitor，而不是现有参数。

## 补丁与构建

- 固件：`scripts/fetch-rtl8851b-fw.ps1` 从 `miftahfaridhh/rtl8851bu` 的固定提交 `de6d926fecd74a49a772eac90bb737e87af8e917`
  取 `hal8851b_fw.c`（cut 0 的 `u1` 320,136 字节镜像），由 `scripts/extract_rtl8851b_fw.py` 生成 C 数组。
- `scripts/build-radio-rtl.ps1` 在 `fetch-rtl8851b-fw.ps1` 之后依次调用：`patch-radio-8851bu.py`（Kestrel C8851B 变体、BB/RF 表与校准、1SS）、
  `-coex.py`（共享天线 PTA，RTK_MODE+INNER）、`-cctl.py`（完整 CCTL defaults）、`-txdesc.py`、`-tx-scheduler.py`、
  `-runtime.py`（USB2 DLE/HFC、BTCCA gate、DONE_ACK、`VHT1SS_MCS4/80/SGI` 等运行时修正）。
- 配套改动：Rust/C# catalog（`Rtl8851Usb`、`supports_concurrent_wifi=false`）、`card.rs` 的 0BDA:1A2B→B851 流程、
  supervisor slow-start（8851BU 启动需约 30 s，3.6.10 曾因 15 s 超时 `awdld exited`）、installer/report/restore、`windrop_winusb.inf`（仅 `MI_02`）。
- 直接构建无线电：`scripts/build-radio-rtl.ps1`。安装器由仓库既有 `scripts/build-installer.ps1` 构建。

## 已知限制 / 排错

- 仅按需接管，不支持并发 Wi‑Fi；`awdl0` 激活时 Windows 不能拿它连 Wi‑Fi。
- 装蓝牙 filter 后**必须重启**；未重启会误以为更糟。
- 冷启动若枚举为 `1A2B`，先 eject/切换模式到 `B851`。
- 3.6.10 的 8851BU slow-start 必须包含 `ChipKind::Rtl8851Usb`（否则 `awdld exited`）。
- `windrop-gpui.exe --background` 可能不会进入 looking（要正常开窗口）；本机 3.6.10 是这样。
- iPhone 自动锁屏会中断长时间传输（1 GB 约 3.5 分钟）：临时把自动锁定设为「永不」或期间轻触屏幕。
- 速率选择只在 80 MHz 生效（MCS4）；20/40 MHz 仍为 6M。

## 证据位置

- `%LOCALAPPDATA%\windrop\airdrop-speed.log`：TX/RX 速率；`history.json`：发送 `done`；`engine.log`：`event:send` 的逐字节进度与 `confirmed:true`。
- `C:\ProgramData\windrop\service.log`：`awdld` 统计、radio 日志（如 `a station takes aggregates of up to 64 frames` 与 `radio: ...`）。
- `docs/RTL8851BU.md` 的旧实验细节已合并/清理；旧版本可在 git 历史中查看。
