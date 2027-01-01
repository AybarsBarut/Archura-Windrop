# windrop 使用百科

简体中文 · [English](Home-en)

windrop 是一个开源的 Windows 软件：**用笔记本（或台式机）自带的无线网卡，在 Windows 上直接和 iPhone、iPad、Mac 互传 AirDrop**。对方手机不用装任何 App，电脑也不用插 USB 网卡（同时也支持特定 USB 网卡）、不用关安全启动、不用装虚拟机。

另外它还能和安卓手机互传（**OPPO 互传**、**小米互传**、**Google Quick Share**、**华为分享**），以及和装了 **LocalSend** 的全平台设备互传，并支持按规则在不同生态间自动中继。

> `v3.3.4` 起正式版全面切换到**原生 Rust + GPUI 客户端**与**统一 Rust 协议引擎**（零 .NET、零 WebView2，安装包精简至约 **19 MB**）。旧版 C# WPF 客户端仍可在 Releases 下载 `v3.2.0`。

这个百科用尽量白话的方式解释：windrop 能做什么、怎么装、为什么会出现「Windows 的 Wi-Fi 图标没了」之类的现象，以及出问题时怎么办。

![windrop 主面板：雷达上显示附近的设备](https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/docs/screenshots/gpui-home.png)

## 先看这里

| 我想… | 去看 |
|---|---|
| 知道我的网卡能不能用 | [支持的网卡](Supported-Cards) |
| 安装 windrop | [安装](Installation) |
| 收发第一个文件 | [收发文件](Sending-and-Receiving) |
| 搞懂「上网和 AirDrop 同时用」和「传文件时才开 AirDrop」有什么区别 | [两种模式：同时 vs 按需](Modes-Concurrent-vs-On-Demand) |
| 了解它到底是怎么工作的 | [工作原理](How-It-Works) |
| 让开了「仅限联系人」的 iPhone 也能看到电脑 | [Apple ID 与仅限联系人](Apple-ID-Contacts-Only) |
| 和安卓手机或 LocalSend 互传 | [安卓互传与 LocalSend](Android-and-LocalSend) |
| 加装 OPPO 互传、悬浮窗、主题等可选功能 | [插件、商店与主题](Plugins-Store-and-Themes) |
| 遇到问题 | [常见问题与排查](FAQ-and-Troubleshooting) |
| 给开发者提 issue | [反馈问题与诊断报告](Diagnostics-and-Feedback) |
| 把网卡还给 Windows / 卸载 | [卸载与恢复 Windows Wi-Fi](Uninstall-and-Restore-Wi-Fi) |
| 选择稳定版还是预览版 | [更新与发布通道](Release-Channels) |

## 三十秒看懂 windrop

- **AirDrop 需要网卡说苹果的“方言”**。苹果设备之间用一种叫 AWDL 的无线直连协议传文件，Windows 自带的网卡驱动不会这个协议。
- **所以 windrop 会临时“接管”你的无线网卡**：把厂商驱动换成一个很小的代理驱动（受支持的 USB 网卡走 WinUSB），再由 windrop 自己的用户态程序直接驱动网卡，让它既能说 AWDL，又能（在支持的网卡上）继续连你的路由器上网。
- **接管期间，Windows 自己看不到无线网卡了**。这就是为什么任务栏的 Wi-Fi 图标会消失、热点开不了。这是正常现象，直接在 windrop 左侧栏底部的 **Wi-Fi** 面板管理网络即可，详见 [两种模式](Modes-Concurrent-vs-On-Demand)。
- **蓝牙必须能用**。iPhone 靠蓝牙信号知道附近有设备在用 AirDrop，电脑也靠蓝牙“叫醒”iPhone。
- **新安装只带核心功能**：AirDrop 和雷达视图。OPPO 互传、小米互传、Quick Share、LocalSend、拖拽悬浮窗、Apple ID Plus 等在 **设置 → 插件** 里按需开启，关掉即释放内存，见 [插件、商店与主题](Plugins-Store-and-Themes)。
- **随时可以一键还原**：开始菜单 → **windrop - restore Windows Wi-Fi**，网卡立刻交还给 Windows 原厂驱动。

## 最低要求

- Windows 10 2004（版本号 19041）及以上，或 Windows 11，64 位。
- 一张 [受支持的无线网卡](Supported-Cards)（Intel、部分 MediaTek / AMD、部分 Realtek PCIe / USB；如只有 Intel AC 3165 等不支持 AWDL 的网卡，也可仅安装局域网互传协议）。
- 蓝牙打开并能正常工作（使用 AirDrop 与 OPPO 互传时必需）。
- 首次安装需联网（`v3.3+` 按检测到的网卡按需下载对应 Wi-Fi 固件并校验 SHA-256）。

## 相关链接

- 官方主页与下载：<https://github.com/AybarsBarut/Archura-Windrop>
- 代码仓库与下载：<https://github.com/AybarsBarut/Archura-Windrop>
- 最新版下载：<https://github.com/AybarsBarut/Archura-Windrop/releases/latest>
- 更新日志：<https://github.com/AybarsBarut/Archura-Windrop/blob/main/CHANGELOG.md>
- 帮忙翻译界面：<https://crowdin.com/project/windrop>
- 用户 QQ 群：**1137780084**

> windrop 是独立开源项目（GPL-2.0），与 Apple、Google、华为、小米、Intel、MediaTek、Realtek 无关。它会临时接管你的无线网卡，属于实验性软件，按原样提供，不提供任何担保。
