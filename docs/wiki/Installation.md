# 安装

简体中文 · [English](Installation-en)

## 装之前确认四件事

1. **系统**：Windows 10 2004（19041）及以上，或 Windows 11，64 位。更老的 Windows 10（如 1903）装不了，因为代理驱动需要 2004 才有的 UMDF 2.31；建议升级到 Windows 10 22H2（[#154](https://github.com/AybarsBarut/Archura-Windrop/issues/154)）。
2. **网卡**：在 [支持的网卡](Supported-Cards) 列表里。不在列表里的话，安装程序会在“网卡”这一步停下并告诉你原因。（如果是 Intel AC 3165 等仅支持局域网互传的旧网卡，`v3.3.5+` 允许保留原厂 Wi-Fi 驱动直接安装，用于小米互传、LocalSend 等局域网协议。）
3. **蓝牙**：打开，并且能正常使用。没有蓝牙，iPhone 基本看不到电脑。
4. **联网**：`v3.3+` 安装包已精简到约 **19 MB**，不再打包全部厂商的 Wi-Fi 固件；**首次安装时需联网**按检测到的网卡精准下载对应固件并做 SHA-256 校验（已缓存时跳过下载）。

建议安装前先建一个 Windows 系统还原点：开始菜单搜索“创建还原点”。

## 安装步骤

1. 打开 [Releases 下载页](https://github.com/AybarsBarut/Archura-Windrop/releases/latest) 或官方主页 [github.com/AybarsBarut/Archura-Windrop](https://github.com/AybarsBarut/Archura-Windrop)（**仅这两处为官方下载渠道**，切勿从 `neko-drop.com` 等仿冒站下载），下载 `windrop-<版本>-setup.exe`。
2. 双击运行。如果 Windows SmartScreen 弹出“已保护你的电脑”，点 **更多信息 → 仍要运行**。
   - 安装包通过 SignPath 签名，但目前用的还是 SignPath 测试证书，正式证书到位前仍会有这个提示。所有程序都由开源仓库自动构建。
3. 一路下一步。安装程序需要管理员权限。
4. 装完后托盘里会出现小猫图标。点它打开主面板，确认顶部状态显示 **已就绪** 且接收范围已打开。

## 安装程序做了什么

知道这些，后面遇到现象会更好理解：

- 把程序复制到 `C:\Program Files\windrop`（统一 Rust 协议引擎 `windrop-engine.exe` + 原生 Rust/GPUI 客户端 `windrop.exe`，不再安装 .NET 运行时或嵌入 Python；覆盖升级时会自动清理 `v3.2.x` 遗留的旧版 WPF 文件）。
- **按网卡按需下载 Wi-Fi 固件**：先查本机缓存，缺少时只下载本机网卡所需固件并校验 SHA-256，校验通过才停止旧服务。
- **在你这台电脑上**生成一个代码签名证书，用它签名并信任轻量级的“寄存器代理”UMDF 驱动，然后**立刻删除私钥**。这个证书以后再也签不了任何别的东西，也不需要关安全启动或开 Windows 测试模式。（受支持的 USB 网卡走 WinUSB，不装寄存器代理。）
- 创建一块名叫 **windrop** 的虚拟网卡（TAP-Windows，OpenVPN 签名）。并发模式下 Windows 就是通过它上网的，系统会把它当成一块“有线网卡”。
- 添加入站防火墙规则：AirDrop 只允许链路本地地址（TCP 8771-8779、18771-18779、28771-28779 和 mDNS 的 UDP 5353）；OPPO 互传、小米互传、LocalSend、Quick Share、华为分享只允许本地子网。安装程序还会清除拦截 windrop 的旧“阻止”规则（[#277](https://github.com/AybarsBarut/Archura-Windrop/issues/277)）。
- 安装并启动后台服务 **WinDropService**（同样由 `windrop-engine.exe` 承载），开机自动运行。
- 在开始菜单 **windrop** 文件夹下创建三个快捷方式：**windrop**、**windrop - restore Windows Wi-Fi**（一键还原 Windows Wi-Fi）、**windrop - diagnostic report**（生成诊断报告）。

## 第一次启动会发生什么

默认模式是 **上网和 AirDrop 同时用**。在支持并发模式的网卡上：

- windrop 会从厂商驱动手里接管网卡，然后**自动连回 Windows 原来连着的 Wi-Fi**（从 Windows 读取已保存的 SSID 与密码，无需重新输入）。
- 之后 **Windows 任务栏的 Wi-Fi 图标会消失**，这是正常的。以后换 Wi-Fi，请点 windrop 左侧栏底部或托盘菜单里的 **Wi-Fi** 面板。
- 切换过程会断网几秒钟。

如果你的网卡 [只支持按需](Supported-Cards)（BE200、大多数 MT7921 板型、MT7927 和所有 Realtek PCIe / USB 网卡），或者当前 [Wi-Fi 配置](Modes-Concurrent-vs-On-Demand) 需要交互式 802.1X 登录，windrop 会自动改用 **传文件时才开 AirDrop**，Windows 自带 Wi-Fi 照常工作。

不确定选哪个模式？看 [两种模式](Modes-Concurrent-vs-On-Demand)。

## 为什么有些功能没看到

**新安装只默认打开 AirDrop 和雷达视图**，其他功能都是可选模块：OPPO 互传、小米互传、LocalSend、Quick Share、华为分享、跨生态中继、拖拽悬浮窗、列表 / 网格 / 访达视图、Apple ID Plus 等。在 **设置 → 插件** 点开即可，无需额外下载，关闭时立即释放内存。从旧版覆盖升级会保留原有设置、账号、历史记录和已启用模块。详见 [插件、商店与主题](Plugins-Store-and-Themes)。

## 界面语言

支持简体中文、English、繁體中文、日本語、한국어、Français、Español、Русский、Українська、ไทย 共 10 种语言，在 **设置 → 常规 → 语言 / Language** 里即时切换。欢迎在 [Crowdin](https://crowdin.com/project/windrop) 协助校对翻译。

## 装好了，然后呢

- 收发文件：见 [收发文件](Sending-and-Receiving)。
- iPhone 看不到电脑：先把 iPhone 的 AirDrop 设为 **所有人（10 分钟）**，再看 [常见问题](FAQ-and-Troubleshooting)。
- 想撤回：开始菜单 → **windrop - restore Windows Wi-Fi**，见 [卸载与恢复](Uninstall-and-Restore-Wi-Fi)。

## 升级与旧版回退

windrop 会自动检查更新并提醒你，点「更新」即可覆盖安装，不用先卸载旧版。如果因习惯或旧版 XAML 主题需要回退到旧版 C# WPF 客户端，可在 Releases 下载 `v3.2.0`。详见 [更新与发布通道](Release-Channels)。
