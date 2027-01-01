# 两种模式：同时 vs 按需

简体中文 · [English](Modes-Concurrent-vs-On-Demand-en)

这是最容易让人困惑的地方，也是“为什么我的 Wi-Fi 图标没了”“为什么传文件时断网”的答案。

## 先理解一个事实

**一张无线网卡，同一时间只能由一个驱动控制。** 要么是 Windows 原厂驱动（Intel / MediaTek / Realtek 的驱动），要么是 windrop。windrop 要跑 AirDrop，就必须把网卡从原厂驱动手里“借”过来。

区别只在于：**借多久、借的时候还能不能上网**。

## 三个选项

在托盘菜单 → **联网方式**，或在主窗口左侧栏 → **设置 → 网络与接收 → 网络与 AirDrop 模式** 里切换：

| 选项（界面上的名字） | 通常叫法 | 平时谁管网卡 | 上网 | AirDrop |
|---|---|---|---|---|
| **上网和 AirDrop 同时用** | 同时模式 / Concurrent | windrop，一直接管 | 走 windrop 自己连的 Wi-Fi，经过名叫 **windrop** 的虚拟网卡 | 一直可用 |
| **传文件时才开 AirDrop** | 按需模式 / On demand | Windows 原厂驱动 | 平时正常；**接管期间断网** | 用的时候才开 |
| **关闭 AirDrop** | 关闭 | Windows 原厂驱动 | 正常 | 关闭，不被附近设备发现 |

## 同时模式（推荐）

windrop 自己驱动网卡，在同一张卡上开两个“虚拟接口”：一个跑 AirDrop（AWDL），一个像普通电脑一样连你的路由器。Windows 通过一块名叫 **windrop** 的虚拟“有线网卡”上网。

**优点**：AirDrop 随时可用，iPhone 随时能看到你，上网不断。

**你会看到的现象（都是正常的）**：

- **任务栏的 Wi-Fi 图标消失**，Windows 设置里的 WLAN 也不见了，网络图标变成“有线”。换 Wi-Fi、打开网页登录页或管理已保存网络，点主窗口**左侧栏底部的 Wi-Fi 图标**即可在当前窗口内打开，也可以用托盘 → **Wi-Fi…**（[#157](https://github.com/AybarsBarut/Archura-Windrop/issues/157)）。
- **开机后要等 windrop 启动完才能上网**。因为从开机起网卡就归 windrop，Windows 自己没有网卡可用（[#159](https://github.com/AybarsBarut/Archura-Windrop/issues/159)）。
- **移动热点开不了**。windrop 不支持把网卡当热点（AP 模式），需要热点请切到按需或暂停（[#156](https://github.com/AybarsBarut/Archura-Windrop/issues/156)）。
- **有些软件或游戏登录不了、二维码不显示**。少数软件要求系统里有一块“Windows 无线网卡”，而同时模式下只有 windrop 的有线类型网卡。用这类软件时请切到按需（[#33](https://github.com/AybarsBarut/Archura-Windrop/issues/33)）。
- **代理软件（如 FlClash / mihomo TUN 模式）需要指定出口网卡**。可在 **设置 → 插件** 里开启自带的「**Clash TUN 联动**」插件，在同时模式与 Windows 原生 Wi-Fi 之间切换时自动切换出口网卡，休眠唤醒后也会自动重连（见 [常见问题与排查](FAQ-and-Troubleshooting)）。
- **网速比原厂驱动慢一些**。网卡要在路由器和 AirDrop 之间来回分时，日常上网够用，但测速不会跑满。

**路由器看到的还是你电脑原来的 MAC 地址**：设置 → 网络与接收 → 「同时连 Wi-Fi 时沿用电脑原来的 MAC 地址」默认开启，DHCP 固定 IP、MAC 过滤等照常生效。你在 Windows 里给 Wi-Fi 设的静态 IPv4 地址也会沿用。

![windrop 一体化主窗口：左侧栏底部可直接进入 Wi-Fi 与关于页](https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/docs/screenshots/gpui-home.png)

### 同时模式能连哪些 Wi-Fi

| 网络类型 | 同时模式 |
|---|---|
| 开放网络、WPA2 个人版（AES）、隐藏网络 | 在 **Wi-Fi** 页面连接 |
| WPA2/WPA3 混合 | 有无线密码且接入点支持管理帧保护时优先用 SAE。仅有 WPA2 密钥时不能用于 SAE。 |
| WPA2-PSK-SHA256、WPA3-SAE（含 H2E 组 19）、增强型开放网络（OWE） | 3.8.3 预览版可用 |
| WPA2/WPA3 企业网（802.1X） | 先在 Windows 连接，配置需指定受信任的根证书和服务器名。通过 Windows EAPHost 使用 EAP-TLS、PEAP-MSCHAPv2 或 TTLS，无需另填密码。用户口令认证须在配置中启用 Windows 登录凭据；192 位套件仅用 EAP-TLS。 |
| GCMP-128 / GCMP-256 | 支持同时模式的 Intel IWM、IWX 和 MediaTek 后端 |
| WAPI | 在 Wi-Fi 页面连接 WAPI-PSK。WAPI-CERT 需要管理员为每个接入点预置[机器证书配置](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/WAPI.zh-CN.md)。 |
| WPA2-PSK 混合组密钥（单播 CCMP、组播 TKIP） | 仅本次手动选择时启用兼容策略，需网卡支持。普通保存网络自动重连不新增此策略。 |
| 静态 WEP（40/104 位）、WPA 或 WPA2 的单播 TKIP | 仅沿用 Windows 已连接的配置，TKIP 需要 Intel IWX 固件支持。新配置路由器时建议使用 WPA2-AES 或 WPA3。 |
| 需网页登录的校园网、酒店或机场网络 | 在 **Wi-Fi** 页面点「打开登录页」 |

### 为什么有的网卡只能连 5 GHz

MediaTek 的 **MT7902**、**MT7925 / RZ717**、**MT7922 / RZ616**（钻石级，同时模式实测发送 47.8 MB/s、接收 41.5 MB/s）、**MT7921**（仅限 `14C3:7961` 的 `SUBSYS_46801A3B&REV_00`）以及 **MT7920**（[#505](https://github.com/AybarsBarut/Archura-Windrop/pull/505) 起支持 5 GHz 同时上网）在同时模式下**只能连路由器的 5 GHz**（详见 [支持的网卡](Supported-Cards)）。如果你家 Wi-Fi 只有 2.4 GHz，同时模式就连不上，windrop 会自动改用按需并提示原因（[#162](https://github.com/AybarsBarut/Archura-Windrop/issues/162)）。打开路由器的 5 GHz 或直接用按需就行。Intel 网卡没有这个限制。

MT7921 `14C3:7961` 的 `SUBSYS_46801A3B&REV_00` 板型在全新安装或首次升级到支持版本后，先保持按需模式。通过现有的模式选择入口明确选择「同时」后才会启用；这个选择会在重启后保留，选择「按需」或「关闭」则会禁用。其他网卡的默认行为不变。

### 哪些网卡没有同时模式

- **其他 MT7921 板型、RZ608、MT7927 / RZ738** 仅按需运行。
- **所有 Realtek PCIe 网卡**（RTL8852CE、RTL8852BE、RTL8822CE、RTL8821CE、RTL8922AE、RTL8922AE-VS）：仅按需运行。
- **受支持的 Realtek USB 网卡**（**RTL8832CU** Gold、**RTL8821CU** / **RTL8811CU** Silver）：通过 WinUSB 按需接管，传完交还厂商驱动。

在这些卡上选了同时模式，windrop 也会自动按需运行并显示「当前按需运行」，这不是故障。

[Intel BE200](https://github.com/AybarsBarut/Archura-Windrop/pull/439)、**BE201**（`A840` / `7740` FM）和 Panther Lake 的 **BE211**（`8086:E440`）支持实验性同时模式；BE201 在同时模式下收 iPhone 发来的大文件可能停住，收大文件时建议切到按需。

> **仅局域网互传网卡（如 Intel AC 3165，`v3.3.5+`）**：这类网卡不支持 AirDrop，windrop 不会接管或替换你的无线网卡驱动，Windows 原厂 Wi-Fi 保持不动，可直接使用小米互传、LocalSend 等局域网互传协议。

## 按需模式

平时网卡在 Windows 原厂驱动手里，上网和不装 windrop 时一模一样。只有在这些时候，windrop 才把网卡借过来：

- 你在电脑上发送文件（或在雷达上点「立即开始寻找」）；
- 你打开 windrop 主窗口，或展开拖拽悬浮窗；
- 附近有 iPhone 打开了 AirDrop 分享面板——电脑通过**蓝牙**听到它的广播，就去接管网卡，让 iPhone 能看到你。

借用期间 **Windows 会断网**，任务栏 Wi-Fi 图标也会暂时消失。传完之后空闲一段时间，网卡自动还给 Windows，Windows 会连回接管前正在使用的那个 Wi-Fi（[#473](https://github.com/AybarsBarut/Archura-Windrop/issues/473)）。静态 IPv4 设置会保留；企业 / 校园网（802.1X）的账号密码从 v2.7.12 起也会保留，更新后第一次可能还要输入一次（[#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)）。从托盘退出 windrop 时，网卡同样会还给 Windows。

**可以调的两个设置**（设置 → 网络与接收）：

- **按需模式空闲超时时长**：15 / 30 / 60 / 90 秒，默认 90 秒。AirDrop 准备好之后没有传输，等多久把网卡还回去。
- **按需模式传完文件后立即归还网卡**：开启后，传完约 5 秒就还网卡（并在 15 秒内忽略旁边设备的被动蓝牙唤醒）。

**缺点**：每次用都要断一下网；iPhone 要等电脑接管网卡后才能看到它，会慢几秒。

## 我该选哪个

| 你的情况 | 建议 |
|---|---|
| 网卡支持同时模式，主要用 Wi-Fi 上网，经常 AirDrop | **上网和 AirDrop 同时用** |
| 需要开热点、802.1X 要求交互登录，或软件要求无线网卡 | **传文件时才开 AirDrop** |
| 很少用 AirDrop，想要原厂驱动的全速 Wi-Fi | **传文件时才开 AirDrop** |
| 网卡是上文所列型号以外的 MT7921、RZ608、MT7927 或 Realtek（含 USB） | 只能按需，选哪个都一样 |
| 电脑插着网线 | 同时模式也行；网线上网不受影响，也可以在左侧栏 **Wi-Fi** 页面里断开 windrop 的 Wi-Fi，AirDrop 会更快 |
| 暂时不想被附近设备看到 | **关闭 AirDrop** |

切换模式时 AirDrop 会重启几秒，网络也会短暂中断。重新点当前已选中的模式不会重启。
