# 常见问题、一键回退与诊断报告

[English](SUPPORT.md) · 简体中文 · [返回 README](readme/README.zh-CN.md)

## 常见问题

| 现象 | 试试 |
|---|---|
| iPhone 搜不到电脑 | 把 iPhone 的 AirDrop 设为「所有人（10 分钟）」（本机配置了 Apple ID 身份时可用「仅限联系人」），关掉再打开清缓存，手机解锁并放在附近；iOS 18+ 偶发 AWDL 卡死时直接**重启手机** |
| 电脑找 iPhone 很慢 | 确认电脑蓝牙已开启：电脑靠 BLE 信标唤醒 iPhone。发不出信标时，诊断报告的引擎日志里会有 `beacon: false` 和原因 |
| 发给 iPhone 很慢 | windrop 连的 5 GHz Wi-Fi 和 AirDrop（44 或 149）不在同一信道时会变慢；在 windrop 里断开 Wi-Fi，或把路由器改到同一信道，或在高级设置开启异频分时 |
| windrop 连上 Wi-Fi 后 AirDrop 就不行了 | 路由器的 5 GHz 信道和 AirDrop（44 或 149）不同：打开 *设置 → 网卡与高级 →「Wi-Fi 和 AirDrop 不在同一信道时按苹果的方式分时」*；台式机插着网线的话可以直接在 windrop 里断开 Wi-Fi（[#35](../../../issues/35)） |
| iPhone 上出现两个电脑 | 之前运行留下的缓存记录，在 iPhone 上开关一次 AirDrop |
| `v3.3+` 首次安装提示无法下载固件 | `v3.3+` 安装包精简至约 19 MB，不再打包所有厂商固件，首次安装需联网按本机网卡按需下载并校验 SHA-256；请检查网络或代理后重试 |
| 改过 Windows 自定义系统字体导致悬停或界面异常 | 升级至 `v3.3.6+`（自动校验系统字体并回退，同时可在 **设置 → 常规 → 界面字体** 手动切换字体） |
| 升级 `v3.3.4+` 后旧版 `.windroptheme` 里的 XAML 样式不生效 | `v3.3.4+` 正式版采用原生 Rust + GPUI 客户端，会继续复用 `.windroptheme` 的颜色、材质和圆角，但不再执行旧版 WPF 的 `styles.xaml`；如必须使用 XAML 主题或旧界面，可回退到 Releases 的 `v3.2.0` |
| 没网 | 左侧栏底部或托盘 → **Wi-Fi**，确认已连接。网络可能需要网页登录，或者是纯 WPA3 / 802.1X 企业网（见[使用指南](USAGE.zh-CN.md)） |
| 打开 FlClash 或 mihomo 的 TUN 后网页连不上 | 启用内置 **Clash TUN 联动** 插件，或手动[将出站网卡设为 windrop](#flclash-与-mihomo-tun) |
| Windows 的 Wi-Fi 图标没了 | 并发模式下是正常的：网卡由 windrop 管理。用 windrop 里的 **Wi-Fi** 面板，或切到「按需接管」 |
| 并发模式下某些软件或游戏登录不了、不显示二维码 | 部分软件要求系统里存在 Windows 无线网卡，而并发模式下 windrop 暴露的是虚拟有线网卡。用这类软件时请切到「按需」（[#33](../../../issues/33)） |
| USB 网卡 RTL8832CU 重插后识别成驱动光盘 | `v3.3.5+` 在取卡时会自动从 `0BDA:1A2B` 光盘模式切回网卡模式 |
| USB 网卡 RTL8821CU 停在 `polling FW boot` 或扫不到设备 | 必须在设备管理器禁用该卡自带的 `MI_00` 蓝牙，并搭配支持 LE 外设角色的外置 BLE 适配器（详见[网卡兼容性](COMPATIBILITY.zh-CN.md)） |
| 只有 Intel AC 3165 等不支持 AWDL 的旧网卡 | `v3.3.5+` 支持保留原厂 Wi-Fi 驱动直接安装，使用小米互传、LocalSend、Quick Share 等局域网协议 |
| 其他问题 | 提 [Issue](../../../issues)，并附上[诊断报告](#反馈问题诊断报告) |

### FlClash 与 mihomo TUN

如果 FlClash 或 mihomo 已成功启动 TUN，但原本能打开的网站连不上了，请检查出站网卡。在「同时联网和 AirDrop」模式下，如果只通过 windrop 上网，客户端自动选择网卡时可能跳过它的 TAP 接口。先关闭 TUN，在 PowerShell 中运行以下命令，从 `InterfaceAlias` 一列找到 windrop 网卡的名称。

```powershell
Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' | Format-Table InterfaceAlias, NextHop
```

如果默认路由列表里没有这块网卡，先在 windrop 的 **Wi-Fi** 面板检查连接。

- 使用 **Windows 版 FlClash（v0.9.5）** 时，在 **网络 → 选项** 中将 **出站网卡** 设为 **自定义**，在 **网卡名称** 中填入上面查到的名称（通常是 `windrop`）。
- 使用 **mihomo** 时，将 `interface-name: "windrop"` 写在当前 YAML 配置的顶层，网卡名称以上一步的结果为准，然后重新加载配置。[mihomo 出站接口设置](https://wiki.metacubex.one/config/general/#outbound-interface)

手动指定的出站网卡优先于 `tun.auto-detect-interface`。打开 TUN，再次访问刚才的网站。以后改用其他网卡上网时，恢复原来的出站网卡设置（如果是新加的 YAML 配置行，删除该行），然后重新加载客户端配置。

#### 自动跟随 windrop 的联网方式

windrop 检测到 Clash（mihomo 内核）的 TUN 网卡时，会自动打开 **Clash TUN 联动** 插件（v2.8.8 起）。也可以在 **设置 → 插件** 里自己加装或移除；移除后不会再自动打开。联动程序随 Windows 登录启动，并自动查找支持的代理内核。

联动根据服务报告的 TAP 标识、有效 IPv4 地址和默认网关选择出站网卡，各型号使用同一套判断。

| windrop 模式 | 代理出站网卡 |
|---|---|
| 同时上网和传文件 | 有已连接的 station TAP 时，绑定该 TAP。 |
| 传文件时才开 AirDrop | Wi-Fi 交还给 Windows 后，恢复先前的设置。 |
| 关闭 AirDrop | TAP 保持在线时沿用该出口。TAP 下线后恢复先前的设置。 |

不提供 station TAP 的网卡会沿用代理原来的设置。出站调整作用于新连接。涉及驱动交接时，Windows 原生 Wi-Fi 仍需重新联网。

| 客户端 | 可自动发现的控制接口 |
|---|---|
| Windows 版 FlClash | 从现有偏好读取带密钥的本机控制器。如果尚未开启，可在 FlClash 里开启一次，并将地址设为 `127.0.0.1`。 |
| Clash Verge Rev | 使用客户端已有的 mihomo 本机命名管道，可保持外部 HTTP 控制器关闭。 |
| 使用兼容内核的 Clash 客户端或独立 mihomo | 读取内核配置里已有的本机命名管道或带密钥的本机控制器，支持绝对路径的 `-f`、`-d`、程序目录及常见配置目录。 |

内核需能通过 `/configs` 读取和更新 `interface-name`。原版 Dreamacro Clash v1.18.0 缺少这一能力。各客户端的联动状态保存在 `%LOCALAPPDATA%\windrop\flclash-link`。

## 出问题了？一键回退

开始菜单 → **windrop - restore Windows Wi-Fi**（或双击 `C:\Program Files\windrop` 里的 `restore.cmd`）。它是独立脚本（即使安装目录损坏也能运行），会停掉 windrop，按网卡厂商把无线网卡交还原厂驱动（支持 PCIe、CNVi 与 USB 网卡），删除 windrop 的驱动包并恢复 Windows 自带的 Wi-Fi，不管 windrop 把网卡留在什么状态。windrop 本身不会被卸载。想再用时，重新运行安装程序即可恢复服务。日志见 `C:\ProgramData\windrop\restore.log`。

> 注：`v3.3+` 的 `WinDropService` 通过 Windows Job 绑定无线电进程，即使服务意外崩溃也会由系统自动终止无线电进程，避免硬件卡死。

## 反馈问题：诊断报告

日志是我们修问题的依据，尤其是我们手上没有的网卡。提 [Issue](../../../issues) 时请务必附上。

1. 打开 **关于与更新** 页面（左侧栏底部 `ⓘ` 图标），点击 **生成诊断报告…**（也可以从开始菜单 → **windrop - diagnostic report** 或托盘菜单触发）；需要完整原始日志时可点旁边的 **抓取日志**。弹出管理员权限提示时请允许，因为服务日志和驱动状态需要管理员读取。
2. 桌面上会生成两个文件，报告会自动打开：
   - `windrop-report-<时间>.md`：摘要、最近一次 radio 启动的逐步检查（驱动绑定 → 固件 → PNVM → 初始化 → 就绪）、系统 / 网卡 / 驱动 / 网络 / 蓝牙状态、统一引擎（`windrop-engine.exe`）AirDrop 工作进程状态、发现设备时间线与速率指标，以及关键日志行（已自动标记陈旧日志避免误导）。同时会复制到剪贴板，**直接粘贴到 Issue 正文**即可。
   - `windrop-logs-<时间>.txt`：完整脱敏日志，**拖进 Issue 作为附件**。
3. SSID、MAC 地址、内网 IP、用户名和电脑名都会替换成 `<SSID-1>`、`<MAC-2>` 这样的占位符，不会自动上传任何数据。发出前请先看一眼内容。

**旧版本或未安装 windrop 时**，可下载 [`installer/report.ps1`](../installer/report.ps1)，在 PowerShell 中运行：`powershell -ExecutionPolicy Bypass -File report.ps1`。也可以手动查看本机日志：

| 文件 | 内容 |
|---|---|
| `C:\ProgramData\windrop\service.log`（以及 `service.log.1`） | 服务、radio（固件、AWDL、Wi-Fi）和 `awdld` 日志（需管理员权限读取） |
| `%LocalAppData%\windrop\engine.log`（以及 `engine.log.old`） | AirDrop 及局域网协议引擎：发现设备、蓝牙信标、收发记录 |
| `%LocalAppData%\windrop\airdrop-speed.log` | AirDrop 接收阶段细分耗时与速率采样日志 |
| `%LocalAppData%\windrop\appleid\appleid.log` | Apple ID 登录与 Anisette 辅助日志（诊断报告自动脱敏收录，也可在 设置 → 账号 导出） |
| `C:\ProgramData\windrop\install.log` | 安装过程：固件按需下载、驱动、TAP 网卡、防火墙、服务 |
| `C:\ProgramData\windrop\restore.log` | 一键回退恢复记录 |
