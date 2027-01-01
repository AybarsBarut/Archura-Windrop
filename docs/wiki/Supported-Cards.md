# 支持的网卡

简体中文 · [English](Supported-Cards-en)

windrop 不是普通的 App，它要直接驱动网卡芯片，所以**只有专门适配过的网卡才能用**。不是“加个设备 ID 就行”，每个芯片家族都要单独移植一套驱动。

## 怎么看自己是什么网卡

- 打开 **设备管理器 → 网络适配器**，找名字里带 Wi-Fi / Wireless 的那一项。
- 安装程序会自动检查：如果没有受支持的无线网卡，它会拒绝安装，并列出它找到的网卡和原因。
- 不想先装 windrop，也可以下载 [`installer/report.ps1`](https://github.com/AybarsBarut/Archura-Windrop/blob/main/installer/report.ps1)，运行 `powershell -ExecutionPolicy Bypass -File report.ps1`，它会列出每块无线网卡的 PCI / USB ID 以及 windrop 能不能在上面运行。

## 支持列表

“同时”和“按需”是什么意思，见 [两种模式](Modes-Concurrent-vs-On-Demand)。简单说：

- **同时**：一张网卡同时上网 + AirDrop，Windows 的 Wi-Fi 图标会消失，上网改走 windrop。
- **按需**：平时 Windows 照常上网，只在收发 AirDrop 时临时借用网卡，借用期间会断网。

<!-- cards:begin -->
[网卡等级与实测依据](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md?lang=zh-CN) · 2026-12-26 · [Race](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md)

已适配指主线内置。钻石：并发稳定且双向实测均达 20 MB/s；铂金：稳定并发和归还；黄金：稳定按需和归还；白银：已跑通双向但样本或能力有限；青铜：已内置待双向验证。适配中不代表当前版本可用。

TX / RX：竞速榜同时模式 AirDrop 累计均速各方向最高值，非峰值。仅列出部分未适配型号。RTL8821CU 仅用 MI_02，需禁用内置 MI_00 蓝牙并搭配支持 BLE 外设角色的外置蓝牙。

| 型号 | 硬件 ID | 模式 | 等级 / 进度 | 实测与待测 |
|---|---|---|---|---|
| Intel AX201 · Qu/QuZ | 8086:02F0 8086:06F0 8086:34F0 8086:3DF0 8086:4DF0 8086:43F0 8086:A0F0 | 同时 / 按需 | Diamond | 常见 CNVi 版本，勿与 SoF/HR2 混用。  |
| Intel AX200 | 8086:2723 | 同时 / 按需 | Diamond | 竞速榜同时模式双向均速均超过 20 MB/s。 TX / RX: 37.82 / 38.99 MB/s. [#1](https://github.com/AybarsBarut/Archura-Windrop/issues/1) [#4](https://github.com/AybarsBarut/Archura-Windrop/issues/4) |
| Intel AX210 | 8086:2725 | 同时 / 按需 | Platinum | 竞速榜合并 AX210 / AX211 / AX411，未单独归分。 [#14](https://github.com/AybarsBarut/Archura-Windrop/issues/14) [#18](https://github.com/AybarsBarut/Archura-Windrop/issues/18) |
| Intel AX211 · So | 8086:7AF0 8086:7A70 8086:51F0 8086:51F1 8086:54F0 8086:7F70 | 同时 / 按需 | Diamond | 普通 GF 射频；需核对子系统和射频。 [#9](https://github.com/AybarsBarut/Archura-Windrop/issues/9) [#133](https://github.com/AybarsBarut/Archura-Windrop/issues/133) |
| Intel AX411 / Killer AX1690 · So | 8086:7AF0 8086:7A70 8086:51F0 8086:51F1 8086:54F0 8086:7F70 | 同时 / 按需 | Platinum | GF4 射频，勿按系列合并成绩升级。 [#7](https://github.com/AybarsBarut/Archura-Windrop/issues/7) |
| Intel AX203 / AX211 · Arrow Lake | 8086:7740 | 同时 / 按需 | Platinum | HR / GF；FM 子系统见 BE201。 [#30](https://github.com/AybarsBarut/Archura-Windrop/issues/30) |
| Intel AC 9560 / 9462 · Qu/QuZ | 8086:02F0 8086:06F0 8086:34F0 8086:3DF0 8086:4DF0 8086:43F0 8086:A0F0 | 同时 / 按需 | Platinum | 仅对应受支持的 CNVi 平台，不含 A370 和 9DF0。  |
| Intel AX201 · SoF/HR2 | 8086:7AF0 8086:7A70 · 00748086 | 同时 / 按需 | Silver | 仅 00748086。44 / 149 信道限宽；竞速榜缺接收。 TX / RX: 54.86 / — MB/s.  |
| Intel AX211 · Ma | 8086:7E40 | 同时 / 按需 | Silver | 异信道速度需复测；#551、#552 尚未合入。 [#246](https://github.com/AybarsBarut/Archura-Windrop/issues/246) [#549](https://github.com/AybarsBarut/Archura-Windrop/issues/549) [#551](https://github.com/AybarsBarut/Archura-Windrop/issues/551) [#552](https://github.com/AybarsBarut/Archura-Windrop/issues/552) |
| Intel AX211 · Bz / GF | 8086:A840 · 00908086 00948086 00988086 009C8086 | 同时 / 按需 | Bronze | 已内置，需补充该变体双向实机记录。 [#383](https://github.com/AybarsBarut/Archura-Windrop/issues/383) |
| Intel AX211 · Panther Lake GF | 8086:E440 · 00948086 | 同时 / 按需 | Silver | 仅 GF 子系统；已有单机双向实测。 [#428](https://github.com/AybarsBarut/Archura-Windrop/issues/428) |
| Intel BE200 | 8086:272B | 同时 / 按需 🧪 | Silver | 并发已启用，需复测跨信道与启动恢复。 [#438](https://github.com/AybarsBarut/Archura-Windrop/issues/438) [#439](https://github.com/AybarsBarut/Archura-Windrop/issues/439) [#528](https://github.com/AybarsBarut/Archura-Windrop/issues/528) [#617](https://github.com/AybarsBarut/Archura-Windrop/issues/617) |
| Intel BE201 · FM | 8086:A840 8086:7740 | 同时 / 按需 🧪 | Silver | A840 排除 AX211；7740 仅 00E0 / 00E4 / 00E8 / 00EC（8086）。 [#540](https://github.com/AybarsBarut/Archura-Windrop/issues/540) [#656](https://github.com/AybarsBarut/Archura-Windrop/issues/656) |
| Intel BE211 · Panther Lake WH | 8086:E440 | 同时 / 按需 🧪 | Silver | 不含 00948086。并发已合入，长时间稳定性待复测。 TX / RX: 14.85 / 6.02 MB/s. [#477](https://github.com/AybarsBarut/Archura-Windrop/issues/477) [#558](https://github.com/AybarsBarut/Archura-Windrop/issues/558) [#572](https://github.com/AybarsBarut/Archura-Windrop/issues/572) |
| MediaTek MT7922 / AMD RZ616 | 14C3:7922 14C3:0616 0B48:7922 | 同时 / 按需 (5 GHz) | Diamond | 部分系统报告归还异常，测试前备好原厂驱动。 [#387](https://github.com/AybarsBarut/Archura-Windrop/issues/387) [#529](https://github.com/AybarsBarut/Archura-Windrop/issues/529) [#620](https://github.com/AybarsBarut/Archura-Windrop/issues/620) |
| MediaTek MT7925 / AMD RZ717 | 14C3:7925 14C3:0717 | 同时 / 按需 (5 GHz) | Diamond | 本次竞速来自 MT7925；钻石沿用历史实测，#547 尚未合入。 TX / RX: 40.25 / 14.85 MB/s. [#547](https://github.com/AybarsBarut/Archura-Windrop/issues/547) |
| MediaTek MT7902 | 14C3:7902 | 同时 / 按需 (5 GHz) | Platinum | 并发仅限 5 GHz。 [#34](https://github.com/AybarsBarut/Archura-Windrop/issues/34) [#47](https://github.com/AybarsBarut/Archura-Windrop/issues/47) |
| MediaTek MT7920 | 14C3:7920 | 同时 / 按需 (5 GHz) | Platinum | 两台 Acer Nitro 双向实测，另有 5 GHz 并发与驱动归还记录。 [#490](https://github.com/AybarsBarut/Archura-Windrop/issues/490) [#505](https://github.com/AybarsBarut/Archura-Windrop/issues/505) |
| MediaTek MT7921 | 14C3:7961 · SUBSYS_46801A3B&REV_00 | 同时 / 按需 (5 GHz) | Silver | 仅此板型和修订号。路由器 161、AirDrop 149 实测双向收发。睡眠恢复和长时间负载待验证。 [#537](https://github.com/AybarsBarut/Archura-Windrop/issues/537) [#644](https://github.com/AybarsBarut/Archura-Windrop/issues/644) |
| MediaTek MT7921 / AMD RZ608 | 14C3:7961 14C3:0608 | 按需 | Silver | 其他 MT7921 板型及 RZ608。7961 实测发 41 / 收 49 MB/s。 [#623](https://github.com/AybarsBarut/Archura-Windrop/issues/623) [#643](https://github.com/AybarsBarut/Archura-Windrop/issues/643) [#644](https://github.com/AybarsBarut/Archura-Windrop/issues/644) |
| MediaTek MT7927 / AMD RZ738 | 14C3:7927 14C3:6639 14C3:0738 | 按需 | Silver | 实验性，单机双向。  |
| Realtek RTL8852CE | 10EC:C852 | 按需 | Gold | 按需双向实测。  |
| Realtek RTL8922AE | 10EC:8922 | 按需 | Gold | 双向 22–33 MB/s；不含 892B。 [#256](https://github.com/AybarsBarut/Archura-Windrop/issues/256) |
| Realtek RTL8922AE-VS | 10EC:892B | 按需 | Bronze | 独立硬件 ID，待补双向与还卡实测。 [#533](https://github.com/AybarsBarut/Archura-Windrop/issues/533) [#534](https://github.com/AybarsBarut/Archura-Windrop/issues/534) |
| Realtek RTL8852BE | 10EC:B852 | 按需 | Silver | B852 单机双向 32–40 MB/s；B85B 待复核。  |
| Realtek RTL8852BE · B85B | 10EC:B85B | 按需 | Bronze | 已内置，需独立验证 B85B。  |
| Realtek RTL8822CE | 10EC:C822 | 按需 | Silver | 单机双向，仍需更多样本。  |
| Realtek RTL8821CE | 10EC:C821 | 按需 | Silver | Mac 双向已验证，3.5.0 正式版复测通过。 [#565](https://github.com/AybarsBarut/Archura-Windrop/issues/565) |
| Realtek RTL8832CU / RTL8852CU · USB | 2357:0150 | 按需 · USB | Gold | TP-Link，200 MB 双向实测。 [#531](https://github.com/AybarsBarut/Archura-Windrop/issues/531) |
| Realtek MSI GUAXE54 · RTL8852CU · USB | 0DB0:991D | 按需 · USB | Silver | 实验性，仅按需。修改版 3.8.2 在信道 6 双向实测。信道 149 发现不稳定，另一次测试成功接收并自动归还网卡。 [#840](https://github.com/AybarsBarut/Archura-Windrop/issues/840) |
| Realtek RTL8821CU · USB | 0BDA:C820 · MI_02 | 按需 · USB | Silver | 仅 MI_02；须禁用内置 MI_00 蓝牙，并搭配支持 BLE 外设角色的外置蓝牙。 [#525](https://github.com/AybarsBarut/Archura-Windrop/issues/525) [#599](https://github.com/AybarsBarut/Archura-Windrop/issues/599) |
| Realtek RTL8851BU · USB | 0BDA:B851 · MI_02 | 按需 · USB | Gold | 仅按需。双向 1 GB AirDrop 实测（PC→iPhone 4.6 MiB/s，iPhone→PC 7.5 MiB/s），内置蓝牙照常可用；2026-12-27 在 v3.7.2 正式版上 3 次空闲归还均自动连回原来的 Wi-Fi（16.2–22.2s），未连 Wi‑Fi 时不自动重连为设计。参数调优已无可测收益；旧记的约 5 分钟等待来自测试在 handback 窗口内调 netsh，service 约 2s 完成，测试已修且不影响正常使用。详见 RTL8851BU.md。 [#775](https://github.com/AybarsBarut/Archura-Windrop/issues/775) [#779](https://github.com/AybarsBarut/Archura-Windrop/issues/779) |
| Realtek RTL8811CU · USB | 0BDA:C811 | 按需 · USB | Silver | 单 Wi-Fi 接口，已有照片双向实测；大文件待测。 [#614](https://github.com/AybarsBarut/Archura-Windrop/issues/614) |
| UGREEN AIC8800DC · USB | A69C:88DE | 按需 · USB | Silver | 实验性（Stage 3），仅 2.4 GHz 信道 6 / 20 MHz 单流；单机实测 iPhone 双向 AirDrop（约 0.1–0.2 MB/s）与自动归还 aicusbwifi。大文件调优与休眠恢复待测。  |
| Intel AC 9560 · Jefferson Peak | 8086:A370 | 同时 / 按需 🧪 | Platinum | 仅 A370。v3.7.3 在路由器 149 信道并发模式下，同一 1.28 GB 文件双向实测通过（iPad→PC 34.8 MiB/s，PC→iPad 21.8 MiB/s），期间 Wi‑Fi 保持连接（ping 12–13 ms）；切回 Windows 后约 21 秒恢复 Wi‑Fi 并联网（按需模式空闲 90 秒交还约 15 秒重连）。v3.8.1 预览版新增跨信道并发，实测路由器 40、AirDrop 44，628 MB 文件双向传输通过。 [#653](https://github.com/AybarsBarut/Archura-Windrop/issues/653) [#659](https://github.com/AybarsBarut/Archura-Windrop/issues/659) [#799](https://github.com/AybarsBarut/Archura-Windrop/issues/799) [#809](https://github.com/AybarsBarut/Archura-Windrop/issues/809) [#815](https://github.com/AybarsBarut/Archura-Windrop/issues/815) |
| Intel AC 9260 · Thunder Peak | 8086:2526 | 按需 | Bronze | 实验性按需，与 9560（A370）共用后端，使用官方 9260 固件。 [#777](https://github.com/AybarsBarut/Archura-Windrop/issues/777) |
| Intel AC 8265 · 8000 family | 8086:24FD | 按需 🧪 | Bronze | 已接入 8000 系列 API 36 后端和固件；尚未在 8265 实机验证启动、双向传输或还卡。  |
| Qualcomm WCN7850 · FastConnect 7800 | 17CB:1107 · E0F7105B | 按需 | Silver | 仅自动接管已验证的 E0F7105B（BDF：bus=pci,vendor=17cb,device=1107,subsystem-vendor=105b,subsystem-device=e0f7,qmi-chip-id=2,qmi-board-id=255）；单机双向实测（收 23.1 / 发 30.8 MiB/s）及 qcwlan 归还。 [#670](https://github.com/AybarsBarut/Archura-Windrop/issues/670) |
| Qualcomm WCN7850 · FastConnect 7800 | 17CB:1107 · 80001EAC | 按需 | Silver | 单机实测：iPhone 双向小文件（信道 44）及 qcwlan 归还；大文件与长时间运行待测。 [#743](https://github.com/AybarsBarut/Archura-Windrop/issues/743) |
| Qualcomm WCN7850 · FastConnect 7800 | 17CB:1107 · E0E617AA | 同时 / 按需 🧪 | Silver | 单机实测（Lenovo ThinkPad T14s Gen 6 / NCM825）：按需模式 iPhone 双向传文件（信道 149，收 7.13 MB ~5.5 MiB/s、发 5.0 MiB 11.0 MiB/s）；并发模式实测 5 GHz 信道 36（80 MHz WPA2）与 AWDL 信道 149 同芯片跨信道并发（支持 VHT80 MCS9 与实验性 Wi-Fi 6 HE80 MCS11 LDPC、100% TX ACK、硬件 CCMP 加解密 0 错误、外网实测 13–16.9 Mbps，同时 iPhone 隔空投送 5.0 MiB 期间并发 Wi-Fi 0% 丢包）及 qcwlan 归还；大文件、信道 44 与休眠恢复待测。  |
| Qualcomm WCN7850 · other boards | 17CB:1107 | 按需 | 适配中 | 未验证的 OEM 子系统不会自动接管（保持原厂 qcwlan，拒绝通用 BDF 回退）；需补充精确 BDF 与归还实测。 [#670](https://github.com/AybarsBarut/Archura-Windrop/issues/670) |
| Intel BE213 | 8086:E340 · 03148086 | 同时 / 按需 🧪 | 适配中 | 仅 03148086 社区分支验证；尚未合入。 [#654](https://github.com/AybarsBarut/Archura-Windrop/issues/654) |
| Realtek ASUS USB-AC58 / RTL8812BU | 0B05:19AA | 按需 · USB | 适配中 | 草稿，待编译及实机验证。 [#574](https://github.com/AybarsBarut/Archura-Windrop/issues/574) |
| AIC AIC8800D80 · USB | A69C:8D81 · MI_02 | 按需 · USB | 适配中 | 已观测收帧，待对端确认空口发送。 [#630](https://github.com/AybarsBarut/Archura-Windrop/issues/630) |
| Intel AX211 · 4D40 | 8086:4D40 | — | 暂未适配 | 00948086 是候选板型，不等于 A840。欢迎实机测试者。 [#655](https://github.com/AybarsBarut/Archura-Windrop/issues/655) |
| Intel AC 3165 · LAN | 8086:3165 | LAN | 暂未适配 | 仅局域网互传，不支持 AWDL。 [#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494) |
| Intel AC 9560 · 8th/9th gen | 8086:9DF0 | — | 暂未适配 | 老平台，不能套用 Qu/QuZ。  |
| Intel BE211 · Lunar Lake WH | 8086:A840 | — | 暂未适配 | 该 WH 组合未移植，不是 Panther Lake E440。  |
| Realtek RTL8851BE / RTL8852AE | 10EC:B851 10EC:8852 10EC:A85A | — | 暂未适配 | 与已适配的 8852BE / CE 不同。 [#624](https://github.com/AybarsBarut/Archura-Windrop/issues/624) |
| MediaTek MT7663 / MT7615 | 14C3:7663 14C3:7615 | — | 暂未适配 | 尚无对应后端。  |
| Qualcomm QCA6390 / WCN6855 | 17CB:1101 17CB:1103 | — | 暂未适配 | 尚无对应后端；WCN7850 见上方。  |
| Broadcom BCM43xx | 14E4:* | — | 暂未适配 | 目前没有兼容的用户态实现。  |
<!-- cards:end -->

## 表格里的几个关键词

**“只有按需”是什么意思？** 这张卡的驱动程序只会 AirDrop，不会同时连路由器。你在设置里选“上网和 AirDrop 同时用”，windrop 也会自动按“传文件时才开 AirDrop”的方式运行。这不是故障。

**“只能连 5 GHz”是什么意思？** MediaTek 这几张卡在 windrop 的驱动下，2.4 GHz 上需要对方确认的帧发不出去，而连路由器的每一帧都需要确认，所以同时模式只能连路由器的 5 GHz。

- 如果你的路由器是双频同名（2.4G 和 5G 用同一个名字），windrop 会自动连 5 GHz 那个。
- 如果你家 Wi-Fi **只有 2.4 GHz**，同时模式就连不上。windrop 会提示「已改用按需：当前 Wi-Fi 只有 2.4 GHz，这张网卡同时连 Wi-Fi 时只能连 5 GHz」，并把网卡还给 Windows，改按需运行（[#162](https://github.com/AybarsBarut/Archura-Windrop/issues/162)）。解决办法：打开路由器的 5 GHz，或者直接用按需模式。
- 按需模式不受影响：平时上网用的是 Windows 原厂驱动，2.4 GHz 照常可用。

## 想让 windrop 支持新网卡

可以只提供实机或测试结果，无需先提交代码。见[网卡适配工作台](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/CARD-LAB.md)。

每种芯片都要在真机上反复调试，开发者只能适配手上有的卡，所以新网卡主要靠有卡的人一起完成：

1. 用 [新网卡模板](https://github.com/AybarsBarut/Archura-Windrop/issues/new?template=new_card.yml) 提交网卡信息，开发者会说明可行的移植路线。没有人接手时 issue 会先关闭，以后有人做随时可以重开。
2. 愿意动手的话，照着 [适配新网卡指南](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/ADDING-A-CARD.md) 做，完成后提交 PR（附真机双向 AirDrop 的诊断报告）。仓库里带有给 AI 编程助手用的 `add-wifi-card` 技能，不熟悉驱动也可以试。

## 识别不出来怎么办

网卡按 PCI ID 自动识别。如果你的卡属于上面的家族、但没被识别，可以在 **设置 → 网卡与高级 → 无线网卡** 里手动选择网卡和型号，点「使用这个型号」。选错型号可能让 AirDrop 起不来，点「自动识别」就能恢复。

更完整的 PCI ID 和固件清单见仓库里的 [网卡兼容性](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.zh-CN.md) 和 [网卡状态](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/CARDS.zh-CN.md)。
