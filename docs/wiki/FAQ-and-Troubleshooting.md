# 常见问题与排查

简体中文 · [English](FAQ-and-Troubleshooting-en)

先说最重要的两件事：

- **出了任何严重问题、没网了**：开始菜单 → **windrop - restore Windows Wi-Fi**，网卡立刻还给 Windows（见 [卸载与恢复](Uninstall-and-Restore-Wi-Fi)）。
- **想让开发者帮你看**：点左下角 `ⓘ` 图标进入 **关于与更新 → 生成诊断报告**（或托盘右键 / 开始菜单入口）并提 issue（见 [反馈问题](Diagnostics-and-Feedback)）。`v3.3.6+` 的诊断工具已适配统一引擎中的 AirDrop 进程并会自动区分历史日志与本次启动记录（[#545](https://github.com/AybarsBarut/Archura-Windrop/issues/545)）。

---

## 一、发现设备

### iPhone 搜不到电脑

按顺序试：

1. iPhone 的 AirDrop 设为 **所有人（10 分钟）**（电脑有 Apple ID 身份时也可以用「仅限联系人」）。
2. 在 iPhone 上把 AirDrop 关掉再打开（清掉缓存的旧记录）。
3. iPhone 解锁、亮屏，停在分享面板上，放在电脑附近；关掉专注模式。
4. **确认电脑蓝牙是开着的、能用**。AirDrop 先靠蓝牙打招呼，蓝牙不工作 iPhone 基本看不到电脑。雷达上如果出现「Windows 未能启动蓝牙广播…」，就是蓝牙的问题。
5. 确认 windrop 的状态是「已就绪，可收发」，且顶部收发状态下拉菜单不是「接收关闭」。
6. **按需模式**下，电脑要先接管网卡 iPhone 才能看到它，会慢几秒；也可以在雷达上点「立即开始寻找」。

### 电脑能看到 iPhone，iPhone 却看不到电脑（但 iPhone 发给电脑是正常的）

这通常是 iPhone 那边的 AirDrop 状态卡住了：手机上一直转圈、永远看不到电脑。有用户在 iPhone 14 Pro（iOS 18.7.8）上验证过，唯一有效的办法是**重启 iPhone**。按这个顺序试：

1. 重启那台苹果设备；
2. 关一次蓝牙再开，关一次 Wi-Fi 再开；
3. AirDrop 设为「所有人（10 分钟）」，并停在分享面板；
4. 解锁屏幕，关掉专注模式。

如果所有手机都看不到这台电脑，可能是 Windows 防火墙里有一条拦截 windrop 的“阻止”规则。用最新版安装程序重新安装一次，会自动清掉（[#277](https://github.com/AybarsBarut/Archura-Windrop/issues/277)）。

### iPadOS 26.4 / Apple N1 设备搜不到电脑，或传到一半电脑从分享列表消失

- **MediaTek MT7921（RZ608）连不上 iPadOS 26.4 / Apple N1**：iPadOS 26.4（Apple N1 芯片）会丢弃普通 AWDL 数据帧。请升级到 `v3.3.5+`：MT7921 的 AWDL 数据帧已改为与苹果一致的 QoS Data 格式（单播 TID 0、组播 TID 6；MT7922 / MT7920 组播也同步改为 QoS）。
- **传到一半卡住、随后手机看不到电脑**：iPhone / iPad 传输期间常有 2–9 秒没有被电脑收到的 Action 帧。`v3.3.5+` 将 `awdld` 对端保留时间从 2 秒延长到最后一次 Action 或 Data 帧之后的 **10 秒**，避免提前移除对端并触发地址轮换。
- **iOS 18+ / 26+ 设备仍找不到电脑**：先升级到最新版（已含 Apple N1 单播黑洞自动恢复），再按上面一节重启苹果设备的 AWDL 网络栈。

### 电脑睡眠唤醒后，iPhone 找不到电脑

v2.6.5 修复了这个问题（[#263](https://github.com/AybarsBarut/Archura-Windrop/issues/263)），请升级。仍然出现的话，在托盘的 **联网方式** 里先选「关闭 AirDrop」，再切回原来的模式，然后提交诊断报告。

### 能看到 iPhone，但看不到 Mac

Mac 的 AirDrop 有时停在信道 6，而电脑跟着 iPhone 待在 149。把 **设置 → 网卡与高级 → 实验性功能 →「AirDrop 固定信道」** 设为 6 再试；用完改回「自动」，否则可能影响和 iPhone 互传（[#234](https://github.com/AybarsBarut/Archura-Windrop/issues/234)）。

### 电脑只在 iPhone 发送的那一刻看到它，平时列表里没有

两个常见原因：

1. **iPhone 的 AirDrop 是「仅限联系人」，而电脑没有登录 Apple ID**：iPhone 只对认识的设备报出自己的名字，所以它不出现在列表里；你一打开分享面板发东西，它就会完整广播，于是只在“发送那一刻”看得见。把 iPhone 的 AirDrop 改成「所有人（10 分钟）」，或者让电脑登录同一个 Apple ID（见 [Apple ID 与仅限联系人](Apple-ID-Contacts-Only)）。雷达下方会直接提示这种情况。
2. **手机和电脑分别在两个不同的 AP 上，而这两个 AP 的 5 GHz 信道不同**：AWDL 只在同一信道上互相可见——手机漫游到副路由、电脑还停在主路由的 149 时，两边根本听不到对方。有线回程的 mesh 不需要靠错开信道来减少干扰，把两个 AP 的 5 GHz 都设成同一个信道（例如都是 149/80）即可；或者在手机的 Wi-Fi 设置里“忽略”副路由，让它一直待在主路由上。

### 电脑找 iPhone 很慢

电脑靠蓝牙信标叫醒 iPhone。确认蓝牙开着；发不出信标时，诊断报告里会写原因。v3.0.8–v3.1.0 做了几项改进：约 8 秒没收到回应会自动再唤醒（最多两次）、90 秒内重新打开或切回发送窗口会再次唤醒、iPhone 刚唤醒丢连接时会在 0.15 秒后自动重试（[#473](https://github.com/AybarsBarut/Archura-Windrop/issues/473)）。

### iPhone 上出现两个这台电脑

之前运行留下的缓存记录。在 iPhone 上把 AirDrop 关掉再打开即可。

### windrop 连上 Wi-Fi 后，AirDrop 就不行了

很可能是路由器的 5 GHz 信道和 AirDrop（44 或 149）不一样，网卡来回切换跟不上。可以：

- 打开 **设置 → 网卡与高级 → 实验性功能 →「Wi-Fi 和 AirDrop 不在同一信道时按苹果的方式分时」**（[#35](https://github.com/AybarsBarut/Archura-Windrop/issues/35)）；
- 电脑插着网线的话，在 **Wi-Fi…** 窗口里断开 windrop 的 Wi-Fi；
- 或者把路由器的 5 GHz 信道改成 44 或 149。

### 在某些国家/地区，iPhone 一直看不到电脑

网卡不接受国家码时，5 GHz 的 AirDrop 信道一开始是“被动”的，听到 iPhone 或附近路由器之前电脑一帧都不发。可以试试 **实验性功能 →「更快解锁被动 5 GHz 信道」**。

### 互相能看到，但每次传输都超时

旧版本有一个会导致这种现象的问题，已经修复（[#30](https://github.com/AybarsBarut/Archura-Windrop/issues/30)），请先升级到最新版。升级后仍然超时，请提交 [诊断报告](Diagnostics-and-Feedback)。

---

## 二、速度

### 发给 iPhone 很慢

- windrop 连的 5 GHz Wi-Fi 和 AirDrop 不在同一信道时会变慢。在 windrop 里断开 Wi-Fi（比如插网线时），或者把路由器改到 AirDrop 的信道，会快很多。
- Intel 网卡请升级到 v2.7.10 或更新版本：它改善了不同信道时的发送，一台实测电脑从 5.5 MB/s 提升到 38.3 MB/s（[#333](https://github.com/AybarsBarut/Archura-Windrop/issues/333)）。
- 可以试试 **实验性功能 →「高吞吐模式（Wi-Fi 6 HE80 + MTU 1500）」**（适合 AX200 及以上、MT7922、MT7925；出现断流就关掉）。

### iPhone 发来的大文件很慢

Intel 网卡在 v2.7.10 之前，接收大文件可能掉到几十 KB/s。升级后，一台 AX210 从 20 KB/s 恢复到 26.4 MB/s（[#328](https://github.com/AybarsBarut/Archura-Windrop/issues/328)）。Intel BE200 发送已在 `v3.3.0` 大幅提速（实测可达约 32 MB/s，[#528](https://github.com/AybarsBarut/Archura-Windrop/pull/528)）；BE201 接收大文件仍建议使用按需模式。

### 同时模式下上网比原来慢

正常现象：网卡要在路由器和 AirDrop 之间分时。需要全速上网时可以切到「传文件时才开 AirDrop」。Intel 网卡还有两个默认关闭的实验开关：「实验性 Wi-Fi 6 上网」和「实验性数据面加速」，有问题就关掉。

---

## 三、上网与 Windows Wi-Fi

### Windows 的 Wi-Fi 图标没了 / 设置里的 WLAN 不见了

同时模式下是**正常的**：网卡归 windrop 管，Windows 看不到无线网卡，上网走名叫 windrop 的“有线”网卡。换 Wi-Fi 请用托盘 → **Wi-Fi…**。想要 Windows 自己的 Wi-Fi，切到「传文件时才开 AirDrop」或「关闭 AirDrop」。原理见 [两种模式](Modes-Concurrent-vs-On-Demand)。

### 开机后要等 windrop 启动才能上网

同时模式下从开机起网卡就归 windrop，Windows 没法先连。想开机立刻上网，请用按需模式（[#159](https://github.com/AybarsBarut/Archura-Windrop/issues/159)）。

### 开不了移动热点

windrop 接管网卡时没法开热点，也暂时不会支持热点模式。需要热点时切到按需或关闭 AirDrop（[#156](https://github.com/AybarsBarut/Archura-Windrop/issues/156)）。

### 某些软件或游戏登录不了、不显示二维码

有些软件要求系统里有一块 Windows 无线网卡，而同时模式下没有。用这类软件时请切到按需（[#33](https://github.com/AybarsBarut/Archura-Windrop/issues/33)）。

### 同时模式下没网

打开托盘 → **Wi-Fi…** 看看是否已连接，然后对照：

| 情况 | 办法 |
|---|---|
| 校园网、酒店、机场等需要网页登录 | 在 **Wi-Fi…** 窗口当前连接下点「打开登录页」 |
| 企业网 / 802.1X | 先在 Windows 中连接，检查配置是否指定了受信任的根证书和服务器名。需交互登录时用按需模式。 |
| WEP / TKIP | 使用 Windows 已连接的配置，TKIP 还需 IWX 固件支持。可调整路由器时建议选 WPA2-AES 或 WPA3。 |
| MediaTek 网卡，家里 Wi-Fi 只有 2.4 GHz | 这几张卡同时模式只能连 5 GHz；打开路由器 5 GHz 或用按需（[#162](https://github.com/AybarsBarut/Archura-Windrop/issues/162)） |
| WPA3 个人版 | 输入无线密码而非 WPA2 密钥，确认接入点启用了管理帧保护。 |

### 长时间挂机后打不开网页

旧版本有几个相关问题，已经修复，请升级到最新版。仍然出现的话，在断网时生成一份诊断报告再提 issue。

### 开了 FlClash 或 mihomo 的 TUN 后网页打不开

同时模式下，代理软件自动选网卡时可能跳过 windrop 的虚拟网卡。

**推荐：让 windrop 自动处理。** v2.8.8 起，windrop 检测到 Clash（mihomo 内核）的 TUN 网卡时，会自动打开「Clash TUN 联动」并弹出通知。在 **设置 → 插件** 移除后，不会再自动打开，需要时可以在同一处加装。打开后，代理的出口会自动跟着 windrop 的联网方式切换，支持 FlClash、Clash Verge Rev（服务模式请用 v2.7.3 或更新版本）和 mihomo。FlClash 需要先开启一次本机外部控制器，地址设为 `127.0.0.1`。从 v2.5/v2.6 升级留下的旧版 Clash 开始菜单快捷方式会在升级或卸载 v3.1.5+ 时自动清理（[#481](https://github.com/AybarsBarut/Archura-Windrop/issues/481)）。

**手动设置**：先关掉 TUN，在 PowerShell 里运行：

```powershell
Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' | Format-Table InterfaceAlias, NextHop
```

从 `InterfaceAlias` 一列找到 windrop 网卡的名称（通常是 `windrop`），然后：

- **FlClash（Windows 版）**：网络 → 选项 → 出站网卡 设为「自定义」，网卡名称填上面的名字。
- **mihomo**：在 YAML 配置顶层写 `interface-name: "windrop"`，重新加载配置。

以后改用其他网卡上网时记得改回来。详见仓库的 [常见问题](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/SUPPORT.zh-CN.md#flclash-与-mihomo-tun)。

### 网卡还给 Windows 后，Wi-Fi 密码没了，要重新输入

- **家用 Wi-Fi**：旧版本的问题，已经修复（[#157](https://github.com/AybarsBarut/Archura-Windrop/issues/157)），请升级。
- **企业 / 校园网（802.1X）反复要求输入账号密码**：v2.7.12 起会一起恢复。更新后第一次可能还要输入一次，之后不用再输（[#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)）。

### 按需模式下，传完了网卡也不还给 Windows

空闲时间默认是 90 秒，从 AirDrop 准备好开始算。想快一点，可以在 设置 → 网络与接收 里调短「按需模式空闲超时时长」，或打开「按需模式传完文件后立即归还网卡」。远超这个时间还不归还，请先升级，再提交诊断报告。

### 网卡还给 Windows 后，没有自动连回 Wi-Fi

v2.7.11 修复了这个问题（[#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)）；v3.0.8 起还会准确重连回归还前的那个 Wi-Fi（包括校园网 / 企业网 802.1X，[#473](https://github.com/AybarsBarut/Archura-Windrop/issues/473)），请升级。

---

## 四、安装与启动

### 为什么 `v3.3+` 首次安装需要联网？

从 `v3.3.0` 起，客户端重写为原生 **Rust + GPUI**（零 .NET、零 WebView2），安装包从约 78 MB 缩减到 **19 MB**（[#501](https://github.com/AybarsBarut/Archura-Windrop/pull/501)）：多数传输引擎合并进单一程序，也不再把所有网卡的 Wi-Fi 固件全部塞进安装包。首次安装时会先检查本机缓存，仅按需下载你的网卡对应的那份固件，并在安装前严格校验 **SHA-256**。

### 安装时 Windows SmartScreen 弹出「已保护你的电脑」正常吗？

正常。安装包由 SignPath Foundation 签名，但目前仍在使用**测试证书**，因此 Windows SmartScreen 仍会弹出提示。点 **更多信息 → 仍要运行** 即可。所有发行程序均直接由开源仓库构建。

### 安装程序在“网卡”这一步报错

说明这台电脑没有 windrop 支持 AirDrop 的无线网卡。安装程序会列出它找到的网卡和原因，详见 [支持的网卡](Supported-Cards)。有线网卡无法用于 AirDrop；部分 USB 无线网卡（如 RTL8832CU、实验性 RTL8821CU）现已支持，见下方说明（[#144](https://github.com/AybarsBarut/Archura-Windrop/issues/144)）。

### 只有老款 Intel AC 3165 网卡，还能安装吗？

从 `v3.3.5` 起可以（[#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494)）。仅有 Intel AC 3165 的电脑可以安装 windrop 的**局域网共享功能**（小米互传、OPPO 互传、Quick Share、华为分享、LocalSend），继续使用 Windows 自带 Wi-Fi 驱动，不会接管网卡，也不启用 AirDrop。

### USB 无线网卡（RTL8832CU / RTL8821CU）有什么要注意的？

- **Realtek RTL8832CU（Gold，`v3.3.0+`）**：部分型号重新插拔后会变回虚拟「驱动光盘」模式（USB ID `0BDA:1A2B`）。`v3.3.0+` 会自动把它切回正常无线网卡模式，无需手动操作（[#531](https://github.com/AybarsBarut/Archura-Windrop/pull/531)）。
- **Realtek RTL8821CU（实验性，`v3.3.5+`，`0BDA:C820`）**：使用前**必须先在设备管理器中禁用它内置的 `MI_00` 蓝牙功能**（否则 radio 会卡在 `polling FW boot`）；另外，PC → iPhone 的设备发现与按需唤醒需要**另配一块支持 BLE 外设角色的外部蓝牙适配器**。

### 安装程序说系统版本太低

需要 Windows 10 2004（19041）或更高（[#154](https://github.com/AybarsBarut/Archura-Windrop/issues/154)）。

### 装好后找不到 OPPO 互传、主题、悬浮窗或列表视图

新安装默认只打开 AirDrop 和雷达视图，其他功能在 **设置 → 插件** 里加装。OPPO 互传、LocalSend 等协议加装后，还要到 **设置 → 互传与中继** 打开开关。见 [插件、商店与主题](Plugins-Store-and-Themes)。

### 更新下载很慢

点左下角 `ⓘ` 图标打开 **关于与更新 → 更新设置 → 更新下载源** 改用镜像源，见 [更新与发布通道](Release-Channels)。

### MT7921 / MT7922 突然从电脑里消失，重启也没用

v3.1.1 起，windrop 在把 MT7921 / MT7922 归还给 Windows 前会先重置网卡，修复了休眠唤醒后出现代码 10 的问题（[#474](https://github.com/AybarsBarut/Archura-Windrop/issues/474)），请先升级。如果网卡仍然卡在异常状态，普通重启不会给它断电，请**关机，拔掉电源（台式机关掉电源开关），等一分钟再开机**（[#338](https://github.com/AybarsBarut/Archura-Windrop/issues/338)）。

### 日志里有 `WinError 10013` / `os error 10013`，收不到文件

Windows 把 AirDrop 接收要用的端口保留了，常见于开了 Hyper-V、WSL2 或 Docker 的电脑。windrop 会依次尝试 8771–8779、18771–18779、28771–28779 共 27 个端口，**只有全部被保留时才会真的收不到**。查看被保留的范围：

```powershell
netsh int ipv6 show excludedportrange protocol=tcp
```

如果三段都被盖住，先重启电脑再看一次，这些范围通常每次开机都会变。仍然如此，请带上诊断报告提 issue。

### 显示「未识别网卡」

如果你的网卡在支持列表里，可以在 **设置 → 网卡与高级 → 无线网卡** 手动选择型号。

### 显示「AirDrop 出错」或 radio 起不来

1. 先点左下角 `ⓘ` 图标进入 **关于与更新 → 生成诊断报告**（或需要完整运行日志时另点 **抓取日志**），报告里有最近一次 radio 启动的逐步检查（驱动绑定 → 固件 → 初始化 → 就绪），详见 [反馈问题](Diagnostics-and-Feedback)。
2. 想先恢复上网：开始菜单 → **windrop - restore Windows Wi-Fi**。
3. 带上报告提 issue。

### 需要关闭安全启动或开测试模式吗？

不需要。windrop 的驱动是用户态的，证书在你本机生成后私钥立即删除，见 [工作原理](How-It-Works)。

### 托盘里的小猫不见了

开始菜单 → **windrop** 重新打开。设置 → 常规 里可以打开「登录 Windows 时自动启动」。

---

## 五、界面与拖放

### 升级到 `v3.3.4` 后，旧版 `.windroptheme` 的 XAML 样式失效了？

`v3.3.4` 稳定版将客户端从 C# WPF 切换为原生 **Rust + GPUI**。GPUI 会继续复用现有 `.windroptheme`（v1 / v2 / v3）中的**配色、Fluent 材质与圆角**，但不再执行旧版 WPF 的 `styles.xaml`（详见 [插件、商店与主题](Plugins-Store-and-Themes)）。如果你必须使用依赖 XAML 的旧主题，GitHub Releases 上仍保留 `v3.2.0`（WPF）作为旧版回退。

### 在使用自定义 Windows 系统字体的电脑上，悬停控件或界面闪退？

已在 `v3.3.6+` 修复（[#542](https://github.com/AybarsBarut/Archura-Windrop/issues/542)）。客户端现在会在渲染提示前校验 Windows 字体并在无法识别时通过 DirectWrite 自动回退；同时在 **设置 → 常规** 新增了**界面字体**选择，默认跟随 Windows，也可以手动指定其他字体。

### 从资源管理器把文件拖到 windrop 上没反应（光标是「禁止」）

**windrop 正以管理员权限运行。** Windows 的 UIPI 会静默禁止把文件从资源管理器拖进管理员窗口——拖放事件根本不会送到程序，所以界面上没有任何提示。

用普通权限重新启动即可：开始菜单或桌面快捷方式打开，**不要**右键「以管理员身份运行」。如果 windrop 是安装脚本拉起来的，它可能继承了管理员权限，退出再正常打开一次就好。设置 → 常规 现在也会在顶部提示这一点。

### 访达的隔空投送里出现两个同名设备

其中一个是「正在接收」的临时条目：有设备主动发给你时，macOS 会把它自己也在列表里放一份。传完就消失，不是重复注册，也不是 windrop 的问题。

---

## 六、隐私

### windrop 会上传我的数据吗？

不会。windrop 没有遥测，也没有自己的服务器。它只会在你使用对应功能时连接：附近的设备（AirDrop / 互传）、GitHub（检查更新、打开插件商店；连不上时可能走下载镜像）、Apple（只在你登录 Apple ID 时）、小米（只在你登录小米账号时）、收到链接时的网站（获取预览）。你自己安装的第三方模块可能连接其他地址，安装前会列出它申请的权限。诊断报告只在本机生成，是否发出由你决定。完整列表见 [隐私说明](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/PRIVACY.md)。

---

没找到你的问题？到 [Issues](https://github.com/AybarsBarut/Archura-Windrop/issues) 搜一搜，或者按 [反馈问题](Diagnostics-and-Feedback) 的步骤提一个新的。也可以加 QQ 群 **1137780084**。
