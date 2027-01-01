# 代码来源、贡献者与许可

[English](CREDITS.md) · 简体中文 · [返回 README](readme/README.zh-CN.md)

## 贡献者

感谢提交代码、文档和细致测试报告的各位：

- [@TongWei-TV](https://github.com/TongWei-TV)：提供 [MTA-rs](https://github.com/TongWei-TV/MTA-rs) 协议文档（[文件收齐判据与排障](MTA-rs-TRANSFER.zh-CN.md)，CC BY 4.0）和魅族 17、魅族 21、红米 Note 11T Pro+ 的双向互传实测经验（[#739](../../../issues/739)）。
- [@BaiBaiAi](https://github.com/BaiBaiAi)：Windows → iPhone 发送不再出示客户端证书（[#13](../../../pull/13)）、AWDL 发送流水线化让大文件能传完（[#15](../../../pull/15)），以及第一份 AX210 实测报告（[#14](../../../issues/14)）。
- [@XXD051030](https://github.com/XXD051030)：Intel 网卡的蓝牙均衡共存模式，让电脑几秒内就能找到 iPhone 和 Mac，并附了一份 AX200 上的详细前后对照（[#26](../../../pull/26)）。
- [@GGBond-cer](https://github.com/GGBond-cer)：大量详细的 AX200 实测报告，定位 A-MPDU 和速度问题（[#4](../../../issues/4)）、卸载残留根因（[#22](../../../issues/22)），撰写传输速度测试指南（[#28](../../../pull/28)），修复卸载清理竞态（[#38](../../../pull/38)），实现升级后自动删除安装包（[#44](../../../pull/44)）、多屏不同缩放下窗口不跨屏（[#49](../../../pull/49)）、更新下载实时速率显示（[#64](../../../pull/64)）、更新完成后可选打开主面板或托盘启动（[#71](../../../pull/71)），以及漫画主题（墨色漫画与美漫，[#249](../../../pull/249)）。
- [@DaiJiequn](https://github.com/DaiJiequn)：MediaTek MT7902 支持，从 Linux mt76 移植的用户态驱动，按需模式下双向 AirDrop 可用（[#34](../../../pull/34)）；以及它的「同时连 Wi-Fi」模式，这部分共用的联网代码现在 MT7921/MT7922 也在用（[#47](../../../pull/47)）。
- [@sh17632](https://github.com/sh17632)：提出 AirDrop 风格的雷达界面和「共享」菜单方案，成为 2.0 新界面的基础（[#36](../../../issues/36)）；贡献 AX211 实测反馈（[#35](../../../issues/35)）、macOS IPv6-only mDNS 地址查询应答（[#55](../../../pull/55)）、实验性待机 BLE 广播（`WINDROP_BLE_STANDBY=1`，[#69](../../../pull/69)）、深入的 macOS 15 / iOS 18 AWDL 与 BLE 抓包分析（[#51](../../../issues/51)、[#67](../../../issues/67)），以及稳定 AWDL 地址（[#168](../../../pull/168)）、安装包瘦身（[#214](../../../pull/214)、[#222](../../../pull/222)）、MTA v1 识别（[#223](../../../pull/223)）、固定 AirDrop 信道（[#251](../../../pull/251)）和 Apple ID 登录后导入通讯录（[#253](../../../pull/253)）。
- [@YiHoooong](https://github.com/YiHoooong)：MediaTek MT7922/MT7921 用户态无线电驱动（`mtkradio`，[#40](../../../pull/40)），修复 MT7922 切道超时与 RX 过滤恢复并加入 HE80 2SS LWTBL（[#65](../../../pull/65)），并分享 `owly` 的 HE80 + MTU 1500 高吞吐实测经验。
- [@Yanlyn](https://github.com/Yanlyn)：补充 Windows + AX201 连接 eduroam PEAP 校园网文档（[#58](../../../pull/58)），以及社区 MT7927 驱动适配研究（[#57](../../../issues/57)）。
- [@lincoo2019](https://github.com/lincoo2019)：Intel AX203（Arrow Lake，`8086:7740`）真机适配、双向 AirDrop 与并发传输支持（[#83](../../../pull/83)、[#95](../../../pull/95)）。
- [@Futaoj](https://github.com/Futaoj)：一系列稳定性与性能修复：MediaTek 同时连 Wi-Fi 时并发发送的 Block Ack 与 QoS 单播拆分（[#139](../../../pull/139)）、MT7902 在 4 GiB 以下扫描 DMA 内存（[#138](../../../pull/138)）、服务生命周期竞态（[#114](../../../pull/114)）、radio DMA 关闭顺序（[#113](../../../pull/113)）、静默安装后的启动顺序（[#112](../../../pull/112)）、AWDL A-MSDU 接收边界检查（[#111](../../../pull/111)）、mDNS QU 单播跳数（[#110](../../../pull/110)）、MediaTek ROM 补丁区（[#106](../../../pull/106)）、上传完成提速到 40 ms（[#105](../../../pull/105)）、slicing-by-8 CRC-32（[#104](../../../pull/104)）、MT7925 开关 AirDrop 保持 Wi-Fi 在线（[#163](../../../pull/163)）、可选一键 Clash TUN 出站网卡联动（[#196](../../../pull/196)），以及安卓互传与华为分享的多处修复（[#200](../../../pull/200)、[#201](../../../pull/201)、[#219](../../../pull/219)、[#228](../../../pull/228)）。另外完成了 Rust 重构的主体工作（[#460](../../../pull/460)、[#464](../../../pull/464)、[#465](../../../pull/465)、[#466](../../../pull/466)、[#470](../../../pull/470)、[#471](../../../pull/471)），并把多个引擎合并为一个程序、让固件按需下载（[#501](../../../pull/501)）。
- [@Benson5650](https://github.com/Benson5650)：MediaTek MT7925 支持，纯用户态 5 GHz AirDrop 与同时连 Wi-Fi（[#123](../../../pull/123)、[#149](../../../pull/149)、[#210](../../../pull/210)）；降低空闲 CPU 占用（[#181](../../../pull/181)）；Quick Share 多网卡局域网与 BLE/RFCOMM 支持（[#226](../../../pull/226)），以及 AirDrop / LocalSend / Quick Share 原生网页链接发送（[#254](../../../pull/254)）。
- [@FaithAluten](https://github.com/FaithAluten)：修复托盘溢出菜单在鼠标悬停时意外关闭（[#124](../../../pull/124)）。
- [@CaoLiang114](https://github.com/CaoLiang114)：修复受限 `TEMP` 目录下的 BLE 信标运行（[#140](../../../pull/140)）、AWDL IPv6 接口初始化 1168 错误（[#164](../../../pull/164)），以及 MT7925 RX 丢弃标志与描述符归还（[#211](../../../pull/211)）。
- [@LiGonghao3](https://github.com/LiGonghao3)：防止保存无线配置失败时后台服务崩溃（[#179](../../../pull/179)）、修复恢复 Wi-Fi 后升级因服务禁用失败（[#199](../../../pull/199)）、修复按需模式下连续 BLE 广播拖延 Wi-Fi 归还（[#212](../../../pull/212)），以及升级时等待已安装 TAP 就绪（[#213](../../../pull/213)）。
- [@Zhanyuanium](https://github.com/Zhanyuanium)：Intel Wi-Fi 7 BE201（`8086:A840`）实验性按需与同时联网支持（[#182](../../../pull/182)、[#241](../../../pull/241)）、单次固件启动仅建一次 AWDL 监听端解决重连崩溃（[#243](../../../pull/243)），以及客户端按地址匹配传输请求（[#235](../../../pull/235)）。
- [@fysdm](https://github.com/fysdm)：安装包体积与运行时内存优化——客户端与服务共享 .NET 8 运行时、裁剪嵌入式 Python 冗余模块、共用加密依赖、空闲自动释放主窗口等（[#187](../../../pull/187)、[#188](../../../pull/188)、[#189](../../../pull/189)、[#190](../../../pull/190)、[#191](../../../pull/191)）。
- [@xiaohei2333](https://github.com/xiaohei2333)：提交了 RTL8922AE（Wi-Fi 7）的网卡列表适配（[#204](../../../pull/204)），同样的支持后来随 [#233](../../../pull/233) 合入。
- [@ZyphrZero](https://github.com/ZyphrZero)：Intel AX201 少见 SoF/HR2 变体（`8086:7AF0` + `SUBSYS_00748086`）定向适配与详尽实机测试记录（[#230](../../../pull/230)，[docs/AX201-SOF.md](AX201-SOF.md)）；拖拽发送悬浮窗与默认发送设备（[#260](../../../pull/260)）、漫画主题统一样式（[#261](../../../pull/261)）、安装器 WOW64 修复（[#262](../../../pull/262)）、资源管理器右键菜单去重（[#264](../../../pull/264)）。
- [@dddd-zdf](https://github.com/dddd-zdf)：Realtek RTL8922AE（`10EC:8922`，Wi-Fi 7）用户态无线电驱动（`rtw89radio`，[#233](../../../pull/233)）与 Block Ack 双向提速至 22–33 MB/s（[#256](../../../pull/256)），以及托盘退出时自动归还 Windows Wi-Fi（[#237](../../../pull/237)）。
- [@xiaoyueRX](https://github.com/xiaoyueRX)：Realtek RTL8852BE（`10EC:B852` / `B85B`）实验性按需支持与真机固件/DMA 验证（[#242](../../../pull/242)）。
- [@mitang-tal](https://github.com/mitang-tal)：Realtek RTL8822CE（`10EC:C822`）实验性按需支持与真机测试日志（[#462](../../../pull/462)）。
- [@Kaleidoscope-C](https://github.com/Kaleidoscope-C)：Intel Wi-Fi 7 BE211（`8086:E440`，Panther Lake）支持，并在 MLD 路径上实现 A-MPDU 发送，与 iPhone 16 Pro 实测持续 18 MB/s 以上（[#477](../../../pull/477)）。
- [@Valtarean](https://github.com/Valtarean)：联发科 MT7920（`14C3:7920`）按需接管支持，与 iPhone 16 Pro 双向实测（[#490](../../../pull/490)）。
- [@projecthorizon993](https://github.com/projecthorizon993)：联发科 MT7920 的 5 GHz 同时上网和发送提速（[#505](../../../pull/505)），以及 MT7922 `0B48:7922` 型号的识别（[#532](../../../pull/532)）。
- [@luna-kaze](https://github.com/luna-kaze)：让固件协商 TX Block Ack，加快 AX210 同时上网时的上传（[#510](../../../pull/510)）。
- [@charleszhang309](https://github.com/charleszhang309)：更安全的 HEIC 转换，限制链接预览图的下载大小（[#512](../../../pull/512)、[#514](../../../pull/514)），中继完整转发文本附件（[#513](../../../pull/513)）。
- [@GUOLTAI](https://github.com/GUOLTAI)：Apple ID 登录 -22410 的完整排查，找出旧版 iTunes 残留的陈旧 ADI 才是根因（[#244](../../../issues/244)），并第一时间提醒大家不要执行恶意评论里的命令。
- [@leod86](https://github.com/leod86)：Meteor Lake 平台 Intel AX211（`8086:7E40`，Ma + GF）实验性支持与真机双向验证（[#246](../../../pull/246)）。
- [@jebhi](https://github.com/jebhi)：收到的 AirDrop 纯文本与 Apple 备忘录自动写入剪贴板（[#248](../../../pull/248)）。
- [@imReker](https://github.com/imReker)：Realtek RTL8832CU（USB，`2357:0150`，C8852C die）按需接管支持——WinUSB 取卡/交还、USB 数据发送流水线化与聚合 auto 速率，与 iPhone 真机双向 AirDrop 验证（[#391](../../../pull/391)）；之后的稳定性改进让它升为 Gold（[#531](../../../pull/531)）。
- [@RayrenSX](https://github.com/RayrenSX)：AirDrop 发送与重试始终核对选中的接收端，不会误发给同名设备（[#507](../../../pull/507)）。
- [@konik-yt](https://github.com/konik-yt)：Intel BE200 聚合发送，实测发给 iPhone 从约 4 MB/s 提升到 32 MB/s（[#528](../../../pull/528)）。
- [@mihomoQ](https://github.com/mihomoQ)：Intel 无线电的接收重排与热路径优化、DHCP 与断线重连修复、托盘加固，以及保留文件时间选项（[#328](../../../pull/328)、[#333](../../../pull/333)、[#355](../../../pull/355)、[#378](../../../pull/378)、[#379](../../../pull/379)、[#380](../../../pull/380)、[#381](../../../pull/381)、[#392](../../../pull/392)）。
- [@eitelkeit0708](https://github.com/eitelkeit0708)：AirDrop 与 AWDL 的发现、预览图和原始照片兼容修复，以及 MediaTek 多设备与接收停滞恢复（[#434](../../../pull/434)、[#435](../../../pull/435)、[#436](../../../pull/436)、[#440](../../../pull/440)、[#444](../../../pull/444)、[#445](../../../pull/445)、[#446](../../../pull/446)）。
- [@cute-aaa](https://github.com/cute-aaa)：小米互传支持，以及双向收发的稳定性修复和真机验证（[#297](../../../pull/297)、[#372](../../../pull/372)、[#402](../../../pull/402)）。
- [@TakeruF](https://github.com/TakeruF)：[anDrop](https://github.com/TakeruF/androp) 作者。Windrop 的华为分享基于 anDrop 的实现。他还分享了小米互传「所有人」模式的免登录双向收发代码和真机测试结果。
- [@Anira-Dev](https://github.com/Anira-Dev)：Intel BE200 同时连 Wi-Fi 支持与跨信道提速（[#438](../../../pull/438)、[#439](../../../pull/439)）。
- [@zero1025](https://github.com/zero1025)：Panther Lake 平台 Intel AX211 / BE211（`8086:E440`，GF）支持（[#428](../../../pull/428)）。
- [@Windyskr](https://github.com/Windyskr)：Realtek RTL8852BE 双向 AirDrop（[#350](../../../pull/350)）。
- [@Shigz007](https://github.com/Shigz007)：按文件类型自动归类收到的文件（[#498](../../../pull/498)）。
- [@puppywang](https://github.com/puppywang)：托盘显示接收状态和进度（[#285](../../../pull/285)）。
- [@yiming564](https://github.com/yiming564)：修复「下载」文件夹改过位置时的默认接收目录（[#356](../../../pull/356)）。
- 同时感谢所有提交完整诊断日志、帮助定位 AX211、AX411/AX1690i、BE200、RTL8852CE、MT7922 及 Apple ID 登录问题的热心测试者（[#30](../../../issues/30)、[#37](../../../issues/37)、[#42](../../../issues/42)、[#53](../../../issues/53)、[#54](../../../issues/54)、[#61](../../../issues/61)、[#62](../../../issues/62)、[#66](../../../issues/66) 等）。

### 翻译

- [@a3619453-cell](https://github.com/a3619453-cell)：繁体中文，按 Apple 官方用语修订了 109 条译文（[#259](../../../issues/259)）。
- [@Benson5650](https://github.com/Benson5650)：提议接入 Crowdin，以及「AI 先补齐、社区再校对」的流程（[#259](../../../issues/259)）。

在 [Crowdin](https://crowdin.com/project/windrop) 上提交的译文被采用后，译者会按语言列在这里。

## 代码来源

windrop 是在其他开源项目的基础上做的。这里写清楚哪些是**直接用了源码**（复制、移植或打包），哪些只是**参考**。

### 用到的源码

| 项目 | 许可 | 用了什么 | 在 windrop 里的位置 |
|---|---|---|---|
| [retropineaple/ForbiddenItlwm](https://github.com/retropineaple/ForbiddenItlwm) 0.6.0（itlwm 分支，macOS） | GPL-2.0 | Intel 22000 系列驱动 `hal_iwx`：固件加载、TLV 解析、context info、收发环、固件命令、寄存器头文件 `if_iwxreg.h`。还有它的 AWDL 策略：信道跟随（44/149 的 min 规则、国家码学习）、接收 Block Ack、BA 期间关混杂、速率阶梯、主机侧单播重发、信标提示 | `iwxradio/`，从内核 C 移植成用户态 C++ 驱动 |
| ForbiddenItlwm / linux-firmware 固件 | Intel / MediaTek 再分发许可 | iwlwifi / mt76 Wi-Fi 固件 | `v3.3+` 安装时按检测到的网卡按需下载并做 SHA-256 校验，缓存至本机 `radio\firmware\` |
| [raph559/winawdl](https://github.com/raph559/winawdl) | MIT / GPL-2.0（`radio/`） | 在 Windows 上从用户态接管 PCIe 网卡的方法：UMDF 寄存器代理驱动、用户态 DMA、radio 管道协议，以及 RTL8852CE radio 守护进程（`radio/`） | `driver/regproxy/`（支持 Intel 与 RTL8852CE 的 PCI ID）、`iwxradio/`（管道和 DMA）、`radio\windrop-radio-rtl.exe` |
| [raph559/devourer](https://github.com/raph559/devourer)（`winawdl/pcie-windows`） | GPL-2.0 | Realtek RTL8852CE 用户态 PCIe 驱动（`KESTREL_8852C`，内嵌固件与双向 A-MPDU 栈） | 编译打包为 `radio\windrop-radio-rtl.exe`（`licenses\devourer-GPL-2.0.txt`） |
| [ndpyzwy-0w0/DropBridge](https://github.com/ndpyzwy-0w0/DropBridge) | GPL-2.0（其 devourer 补丁；仓库原创部分 MIT） | RTL8821CU bring-up 修正（devourer）：DLFW 固件启动轮询预算、功率跟踪重调、FastRetune 完成确认 | 经 `scripts/patches/devourer-8821cu.patch` 与 `scripts/patch-radio-8821cu.py` 带入 `radio\windrop-radio-rtl.exe` |
| [idawnlight/AIC8800DC](https://github.com/idawnlight/AIC8800DC)（`76f12f4`） | GPL-2.0 | AIC8800DC USB 寄存器/射频配置表（`aicwf_compat_8800dc.c`）、RWNX USB 线协议定义，以及固定提交的 U02 ROM 补丁与 DPD 校准固件 | `aicradio/`（`windrop-radio-aic.exe`）；固件按需下载并做 SHA-256 校验 |
| winawdl 的 `awdl/`（`awdld`） | GPL-3.0 或更新（基于 OWL） | AWDL 守护进程：OWL 的协议核心加上 Windows I/O 层和 Wintun | 从源码编译，随安装包放在 `awdl\awdld.exe` |
| [zed-industries/gpui](https://github.com/zed-industries/zed)（`gpui` crate） | Apache-2.0 | GPU 加速的原生 Rust 桌面 UI 框架 | `rust/crates/windrop-gpui/`（`v3.3.4+` 正式版桌面客户端） |
| winawdl 的 `airdrop/` | MIT | 早期（`v3.2.x` 及之前）Python AirDrop 引擎与协议实现参考 | `v3.3+` 已以 Rust 原生重写为 `rust/crates/windrop-airdrop/` 并合入 `windrop-engine.exe` |
| [JungyoKim/WirDrop](https://github.com/JungyoKim/WirDrop) | MIT | Apple ID 登录（`appleid`、`appleid-anisette`）：Apple 登录、向 aidc.apple.com 申请 AirDrop 证书、读取 iCloud 通讯录。`installer/windrop_identity.py` 参照了它的身份目录格式和 owly-airdrop（MIT）的确认记录 / 哈希处理 | `appleid\appleid.exe`、`appleid\appleid-anisette.exe`，从源码编译，打了一个补丁（`scripts/patch-appleid.py`：手机号默认 +86） |
| [t4t5/owly](https://github.com/t4t5/owly) `owly-airdrop`（取自 WirDrop 内附的版本） | MIT，Copyright (c) 2026 T4T5 | 核对 AirDrop 发送方确实拥有所示 Apple ID：记录签名、到 Apple Root CA 的证书链 | 改写后用于 `rust/crates/windrop-airdrop/src/proof.rs` |
| [seemoo-lab/owl](https://github.com/seemoo-lab/owl) | GPL-3.0 | `awdld` 里的 AWDL 实现 | 经由 winawdl |
| [TakeruF/androp](https://github.com/TakeruF/androp)（`e16323d`） | GPL-3.0-only | 华为分享（Huawei Share）的局域网协议实现参考与独立进程：CoAP 发现、RSA 身份、AES-GCM、DFile 收发 | 独立编译为 `windrop-huaweishare.exe`（`rust/crates/windrop-huaweishare/`，GPL-3.0）；许可证与声明随安装包放在 `licenses\` |
| [adityatelange/quickshare-cli-py](https://github.com/adityatelange/quickshare-cli-py)（`891c73b`） | MIT | Google Quick Share 的局域网协议实现参考（mDNS、UKEY2 加密握手与收发） | `v3.3+` 已用 Rust 原生重写为 `rust/crates/windrop-quickshare/` 并合入 `windrop-engine.exe`；保留上游许可声明 |
| [HyperClix](https://github.com/ZeroFormStudio/HyperClix) | MIT | 小米 Lyra / MiShare 协议定义与线行为参考：mDNS AppData、KCP、同账号认证、Networking 服务、双向 `FileSendProtocol`、SDK `server_info` 与接收侧就绪时序 | 独立重新实现（早期为 C#，`v3.3+` 迁入 `rust/crates/windrop-xiaomi/`）；上游许可见 `LICENSE.hyperclix.txt` |
| [QRCoder](https://github.com/codebude/QRCoder) 1.9.0 | MIT | 生成小米互传配对二维码 | NuGet 依赖 `QRCoder.dll` |
| [Wintun](https://www.wintun.net/) | Wintun 许可 | 虚拟网卡 `awdl0` | `awdl\wintun.dll`（预编译） |
| [TAP-Windows6](https://github.com/OpenVPN/tap-windows6) | GPL-2.0 / OpenVPN | Windows 上网用的“windrop”虚拟以太网卡 | 安装时装上（OpenVPN 签名的安装程序） |

### 参考过的项目（没有复制代码）

| 项目 | 参考了什么 |
|---|---|
| OpenBSD `iwx(4)`、Linux `iwlwifi` | 固件、UMAC 扫描、站点模式、密钥的工作方式 |
| [seemoo-lab/opendrop](https://github.com/seemoo-lab/opendrop) | AirDrop 协议（`/Discover`、`/Ask`、`/Upload`、mDNS 记录） |
| [microsoft/Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples) | 已搁置的内核驱动（`kdriver/`）的 WiFiCx 结构 |
| [t4t5/owly](https://github.com/t4t5/owly)、[`YiHoooong/owly`](https://github.com/YiHoooong/owly/tree/feat/windows-mtkradio)、[JungyoKim/WirDrop](https://github.com/JungyoKim/WirDrop) | 其他平台上实现 AirDrop 的方案，设计时对比参考（含 HE80 + MTU 1500 高吞吐思路） |
| [victorlpgazolli/open_share_me](https://github.com/victorlpgazolli/open_share_me) | 小米 MiDrop / ShareMe 的二维码配对、旧版 DH/DES 控制消息和 HTTP/1.0 文件清单格式；用 C# 重新实现，没有复制代码 |
| [est/mtapy](https://github.com/est/mtapy) | MTA v1 的 BLE 服务/特征身份，以及双向发现仍缺少的协议部分 |
| [TongWei-TV/MTA-rs](https://github.com/TongWei-TV/MTA-rs/tree/31b2f776632fbe60a75e07a0f3774c06103cd515) | MTA v1 分段广播、直连建组、传输清单及状态回执的互通参考。 |
| [ndpyzwy-0w0/DropBridge](https://github.com/ndpyzwy-0w0/DropBridge) | 交互体验参考：系统通知大图预览 + 一键复制剪贴板（Bitmap + FileDrop 双格式复制与目录边界校验）以及 HEIC / Live Photo 自动伴生 JPG 副本 |
| [Ray-lea/Argus](https://github.com/Ray-lea/Argus) | GPUI 前端的实现方式与功能布局，尤其是导航切换、悬停动效，以及「关于与更新」页中版本信息、项目链接和支持工具的分组方式 |

### windrop 自己写的部分

- `rust/crates/windrop-gpui/`、`windrop-desktop/`、`windrop-win-shell/`、`windrop-win-platform/`：原生 Rust + GPUI 桌面客户端（`v3.3.4+` 正式版）、统一侧边栏窗口、Fluent 材质、雷达/列表/访达视图、系统托盘、通知、触控与 10 种语言界面。
- `rust/crates/windrop-engine/`、`windrop-service/`、`windrop-core/`、`windrop-transfer/`、`windrop-plugin-host/`：统一 Rust 多协议单二进制引擎（AirDrop、OPPO 互传、小米互传、Quick Share、LocalSend）、`WinDropService` 系统服务（网卡接管、radio 与 `awdld` 监管、DPAPI 加密 Wi-Fi 配置）、AppContainer 插件沙箱宿主与跨生态规则中继。
- `iwxradio/`、`mtradio/`、`mtkradio/`、`rtw89radio/`、`radiocommon/`：Intel、MediaTek、Realtek 用户态无线电驱动移植与 Windows 特有适配（双 MAC 并发、无锁 4+4 MiB SHM、WPA2 站点、TAP 桥接、UMAC 扫描）。
- `app/shellext/`：Windows 11 右键菜单（MSIX 稀疏包）。
- `app/service/`、`app/client/`：旧版 C# 服务和 WPF 客户端（保留源码供参考及 `v3.2.0` 回退，翻译与内置主题仍被 Rust 客户端复用）。
- `installer/`：Inno Setup 安装包、按需固件下载与 SHA-256 校验、本机驱动签名、TAP 配置、诊断报告（`report.ps1`）和一键恢复/卸载。

## 许可

windrop 整体以 **GPL-2.0** 发布（见 [LICENSE](../LICENSE)），因为 `iwxradio/` 派生自 itlwm/ForbiddenItlwm。

- `if_iwxreg.h`：BSD/GPL-2.0 双许可。
- `driver/regproxy` 和 AirDrop 引擎：沿用 winawdl 的 MIT 许可。
- `windrop-radio-rtl.exe`（`raph559/winawdl` `radio/` + `raph559/devourer`）：GPL-2.0（`licenses\devourer-GPL-2.0.txt`）。
- `awdld`：GPL-3.0 或更新，来自 winawdl/OWL，是通过管道通信的独立程序。
- Quick Share 工作进程（`quickshare\`）：上游 quickshare-cli-py 为 MIT，是通过 stdin/stdout 通信的独立程序，默认关闭。
- `windrop-huaweishare.exe`：GPL-3.0-only，基于 anDrop 的华为分享独立进程，默认关闭。
- [GPUI 0.3.0](GPUI.md)（Zed Industries）：Apache-2.0，用于 `windrop.exe` 桌面渲染。参见 [Windows 依赖清单](GPUI-dependencies.csv)及 [GPLv2 链接例外](GPUI.md#gplv2-linking-exception)。
- iwlwifi 固件：Intel 再分发许可（`licenses\iwlwifi-firmware.txt`）。
- Wintun 和 TAP-Windows：各按其许可。

安装包放入 `licenses\` 的许可文件见[打包脚本](../scripts/build-installer.ps1)。
