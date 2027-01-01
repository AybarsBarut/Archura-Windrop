# 工作原理

简体中文 · [English](How-It-Works-en)

这一页先用一个比喻讲清楚，再往下讲技术细节。只想会用的话，看完第一节就够了。

## 一句话版本

> 苹果设备之间传 AirDrop，用的是一种叫 **AWDL** 的“无线方言”，再加上**蓝牙**打招呼。Windows 的网卡驱动不会这种方言。windrop 的做法是：**暂时把网卡的“司机”换成自己**，由自己来开这张网卡，让它能说 AWDL；不用的时候，再把网卡还给 Windows 原来的司机。

由此可以直接推出用户最常遇到的几个现象：

| 现象 | 原因 |
|---|---|
| 同时模式下 Windows 的 Wi-Fi 图标没了、热点开不了 | 网卡的“司机”换成了 windrop，Windows 看不到无线网卡了。上网改走 windrop 的虚拟网卡 |
| 按需模式下传文件时断网 | 网卡被临时借走，Windows 暂时没有网卡 |
| 蓝牙关了 iPhone 就看不到电脑 | AirDrop 先靠蓝牙打招呼，才会切到 Wi-Fi 传文件 |
| 只有特定网卡能用 | windrop 要为每种芯片单独写一个“司机”（驱动程序） |
| 有的网卡同时模式只能连 5 GHz | 这些芯片在 windrop 的驱动下 2.4 GHz 发不出需要确认的帧 |
| 路由器和 AirDrop 不在同一信道时变慢 | 一张网卡同一时刻只能在一个信道，要来回切换 |

## 整体结构

自 `v3.3.0` 起（`v3.3.4` 成为稳定版），windrop 桌面客户端采用 **Rust + GPUI** 原生编写（零 .NET、零 WebView2，安装包约 **19 MB**；旧版 `v3.2.0` WPF 仅作回退保留）。AirDrop、OPPO 互传、小米互传、Quick Share、LocalSend 以及后台服务 `WinDropService` 全部共用同一个原生 Rust 程序 `windrop-engine.exe`，按启动角色作为独立进程运行（不再附带 Python 运行时）。

```
 windrop.exe（Rust + GPUI 客户端，在你的用户会话里运行）
   │  · 界面、一体化侧栏、通知、右键「用 windrop 发送」
   │  · 协议引擎（windrop-engine.exe，按角色独立进程运行）
   │      AirDrop · OPPO 互传 · 小米互传 · Quick Share · LocalSend
   │  · 华为分享（windrop-huaweishare.exe，独立进程，GPL-3.0）
   │  · 第三方插件（windrop-plugin-host.exe，Windows AppContainer 沙盒）
   │
   │  JSON 管道
   ▼
 WinDropService（同样由 windrop-engine.exe 运行，SYSTEM 权限）
   · 接管 / 归还网卡、管理 Wi-Fi、看门狗
   · 通过 Windows Job 对象绑定无线电子进程（服务异常退出时自动清理无线电，防止网卡被一直占用）
   │
   ├── Wi-Fi 固件（安装时按本机网卡按需下载，SHA-256 校验通过后才停旧服务）
   │
   ├── 5 个 C / C++ 用户态 radio 驱动（按芯片选一个）
   │     ├ 接口 0：AWDL（AirDrop 用）
   │     └ 接口 1：普通 Wi-Fi，连你的路由器（只在同时模式、且网卡支持时）
   │           │
   │           └──► 桥接到 “windrop” 虚拟网卡（TAP）── Windows 用它上网
   │
   ├── awdld（AWDL 协议）──► awdl0 虚拟网卡（IPv6）── AirDrop 引擎在上面收发文件
   │
   └── 寄存器代理驱动（UMDF，PCIe / CNVi 网卡）或 WinUSB（受支持的 USB 网卡）
```

## 一层一层看

### 1. 寄存器代理驱动 / WinUSB：换掉“司机”

- **PCIe / CNVi 内置网卡**：安装时，windrop 在你的电脑上本地签名了一个非常小的 **UMDF 用户态驱动**（寄存器代理）。接管网卡时，服务让网卡改用这个代理驱动，而不是 Intel / MediaTek / Realtek 的原厂驱动。代理驱动几乎什么都不做，只把网卡的寄存器和中断“递”给上面的用户态 radio 程序。
- **受支持的 USB 无线网卡**（如 Realtek RTL8832CU、RTL8821CU）：不经过 PCIe 寄存器代理，而是通过 **WinUSB** 直接由用户态 radio 驱动；用完后交还厂商原厂驱动。

**windrop 自己的代码不在 Windows 内核里运行**，所以不需要关闭安全启动，也不需要开 Windows 测试模式。此外，`WinDropService` 会把 radio 子进程绑定到 Windows **Job 对象**，即使服务意外崩溃，Windows 也会同步结束 radio 进程，不再出现“网卡一直被锁、只能重启电脑”的情况（[#526](https://github.com/AybarsBarut/Archura-Windrop/issues/526)）。出了问题，用 [一键还原](Uninstall-and-Restore-Wi-Fi) 就能把原厂驱动换回来。

> 这也意味着：**一张卡同一时间只能有一个驱动**。代理驱动或 WinUSB 接管时，Windows 的原厂 Wi-Fi 驱动就没在运行，Windows 的 Wi-Fi 列表自然就消失了。

### 2. 用户态 radio 与按需固件：windrop 自己的网卡驱动

安装包不再把所有网卡的固件全部打包进去。安装程序会先检查本机缓存，缺少时只按检测到的网卡**按需下载**对应固件，并通过 **SHA-256 校验**后才停止旧服务（[#501](https://github.com/AybarsBarut/Archura-Windrop/pull/501)）。

真正驱动网卡的是 5 个 C / C++ 编写的用户态程序（radio），服务按本机芯片选择其中一个运行：

| radio | 程序名 | 负责的网卡 | 来源 |
|---|---|---|---|
| `iwxradio` | `windrop-radio.exe` | Intel AX200 / AX201 / AX210 / AX211 / AX411 / AX203 / 9560、BE200 / BE201（`A840` / `7740` FM）/ BE211（Panther Lake，实验性） | 移植自 OpenBSD / itlwm 的 `iwx` 驱动（ForbiddenItlwm） |
| `mtradio` | `windrop-radio-mt.exe` | MediaTek MT7902、MT7925 / AMD RZ717、MT7927 / AMD RZ738 | 从 Linux `mt76` 移植到用户态 |
| `mtkradio` | `windrop-radio-mtk.exe` | MediaTek MT7922 / AMD RZ616、MT7921 / AMD RZ608、MT7920 | 从 Linux `mt76` 移植到用户态 |
| `devourer` | `windrop-radio-rtl.exe` | Realtek PCIe（RTL8852CE、RTL8852BE、RTL8822CE、RTL8821CE）与 USB（RTL8832CU / RTL8852CU、RTL8821CU） | 基于 winawdl / devourer |
| `rtw89radio` | `windrop-radio-rtw89.exe` | Realtek RTL8922AE、RTL8922AE-VS（`10EC:892B`，实验性） | 从 Linux `rtw89` 移植到用户态 |

radio 会加载网卡固件，通过用户态 DMA（PCIe / CNVi）或 WinUSB（USB）与网卡交换数据，并在支持的网卡上开两个“接口”：

- **接口 0：AWDL**。监听和发送苹果的 AWDL 帧。AirDrop 一般在信道 6、44 或 149 上。
- **接口 1：普通 Wi-Fi 客户端**。像普通电脑一样连你的路由器，使用[当前网络的认证方式](Modes-Concurrent-vs-On-Demand)。**只有部分 radio 有这个能力**：Intel（BE200 / BE201 / BE211 为实验性）和 MediaTek 的 MT7902 / MT7925 / MT7922 / MT7920 有。MT7921 仅[指定板型和修订号](Supported-Cards)支持 5 GHz 同时模式。其他 MT7921 板型、Realtek（含 USB）和 MT7927 仅按需运行。

服务会读取每张卡的能力清单（`CardCatalog`）：卡不支持同时联网，就自动按需运行；卡的 Wi-Fi 客户端不支持 2.4 GHz（MediaTek 这几张），同时模式就只连路由器的 5 GHz；仅支持局域网互传的网卡（如 Intel AC 3165）则保留 Windows 原厂驱动，不接管网卡也不启用 AirDrop。

### 3. awdld：说 AWDL

`awdld`（基于开源的 OWL，Open Wireless Link）实现了苹果的 AWDL 协议：和附近的苹果设备同步“什么时候在哪个信道见面”，并把这条无线直连做成一块 IPv6 虚拟网卡 **awdl0**。

### 4. 统一 Rust 协议引擎：传文件

AirDrop、OPPO 互传、小米互传、Quick Share、LocalSend 和后台服务 `WinDropService` 共用同一个原生 Rust 二进制 `windrop-engine.exe`，按启动参数分别作为独立进程运行（不依赖 Python）。其中：

- **AirDrop 引擎**在 `awdl0` 上用 mDNS 发现设备，用 HTTPS（默认 8771 端口）走 `/Discover`、`/Ask`、`/Upload` 流程，支持 8 GB 及以上超大文件流式边收边解包写盘，并在发送与重试时核对目标设备身份防止误发同名设备（[#507](https://github.com/AybarsBarut/Archura-Windrop/pull/507)）。
- **局域网互传协议**（OPPO 互传 / 小米互传 / Quick Share / LocalSend）同样按需启动，关闭即释放，直接走局域网（Windows 原生 Wi-Fi / 有线，或同时模式下的 `windrop` 虚拟网卡）。
- **华为分享**因许可证不同（GPL-3.0）单独编译为 `windrop-huaweishare.exe`。

### 5. 蓝牙：打招呼

AirDrop 在 Wi-Fi 传输之前先用**低功耗蓝牙（BLE）**：

- iPhone 打开分享面板时会发蓝牙广播，告诉附近“我想 AirDrop”。按需模式下，windrop 托盘程序就是靠被动监听这个广播，才知道该去接管网卡的。
- 电脑也会发蓝牙信标“叫醒”附近的 iPhone，让它进入 AirDrop 监听状态、列出这台电脑。如果 8 秒内没找到 Apple 设备会自动补发（每次打开窗口最多补两次），切回久开窗口或发完文件后也会按需再发一次，但不会在后台反复发送打扰手机。

所以**蓝牙必须开着并能正常工作**。如果 Windows 没能发出蓝牙广播，雷达上会显示「Windows 未能启动蓝牙广播。检查蓝牙是否开启，或在对方打开 AirDrop 分享面板。」

### 6. 上网：windrop 虚拟网卡

同时模式下，接口 1 收发的数据被桥接到名叫 **windrop** 的 TAP 虚拟网卡。Windows 把它当成一块有线网卡，自己用 DHCP 拿地址。所以：

- 网络图标显示“有线”；
- 代理软件（如 FlClash / mihomo 的 TUN）可能需要把出口网卡设为 `windrop`，可以用「Clash TUN 联动」模块自动处理，见 [常见问题](FAQ-and-Troubleshooting)；
- 默认沿用电脑原来的无线网卡 MAC 地址，路由器看到的还是原来的设备。

## 为什么会慢、为什么要分时

一张网卡同一时刻只能待在一个信道上。如果你的路由器在 5 GHz 的信道 36，而 AirDrop 在 149，网卡就得在两个信道之间来回跳：一部分时间陪路由器，一部分时间陪 iPhone。这就是：

- 同时模式下 AirDrop 和上网都比“独占”时慢；
- 路由器和 AirDrop 在同一信道时最快（AX201、MT7922、MT7925 等网卡在开启高吞吐模式时均可实测到 40–50+ MB/s）；
- **设置 → 网卡与高级 → 实验性功能** 里有一个「Wi-Fi 和 AirDrop 不在同一信道时按苹果的方式分时」，照 macOS 的做法告诉 iPhone 电脑什么时候不在，某些机器上能解决“连上 Wi-Fi 后 AirDrop 就不行了”（[#35](https://github.com/AybarsBarut/Archura-Windrop/issues/35)）。

## 可选模块和沙盒

OPPO 互传、小米互传、主题、悬浮窗等功能都做成了可以加装、卸掉的模块。windrop 自带的模块随安装包一起提供；别人写的第三方插件由 `windrop-plugin-host.exe` 在 Windows 沙盒（AppContainer）里单独运行，只能使用安装时列出的权限。详见 [插件、商店与主题](Plugins-Store-and-Themes)。

## 归还网卡

关闭 AirDrop、切到按需空闲、退出、卸载或运行一键还原时，服务会停掉 radio，让网卡重新绑定厂商原来的驱动，并把 Windows 保存的 Wi-Fi 网络恢复回去。Windows 随后自己重新连接 Wi-Fi。

## 想看更多

- 仓库里的 [全景架构](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/ARCHITECTURE.zh-CN.md)、[工作原理与构建](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/HOW-IT-WORKS.zh-CN.md)
- 驱动、DMA 与风险：[DESIGN.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/DESIGN.md)
- 多网卡架构：[HARDWARE.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/HARDWARE.md)
- 上游代码来源与许可证：[致谢](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/CREDITS.zh-CN.md)
