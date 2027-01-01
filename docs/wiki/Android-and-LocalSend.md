# 安卓互传与 LocalSend（实验性）

简体中文 · [English](Android-and-LocalSend-en)

除了 AirDrop，windrop 还能和安卓手机、以及装了 LocalSend 的设备互传。这些功能**都是实验性的，默认关闭**。

## 怎么打开（两步）

1. **加装模块**：设置 → **插件**，在需要的协议上点「安装」，再点「应用更改」。Windows 会请求管理员权限，windrop 随后自动重启。
2. **打开开关**：设置 → **互传与中继**，打开对应协议的开关。

没有加装模块时，「互传与中继」里看不到它的开关。从旧版升级的用户，原来打开的功能会保留。模块的更多说明见 [插件、商店与主题](Plugins-Store-and-Themes)。

## 和 AirDrop 最大的区别：要在同一个局域网

AirDrop 是电脑和 iPhone 之间直接无线连接，不需要路由器。下面这几种安卓 / LocalSend 互传**都走你的局域网**：电脑和手机要连在**同一个 Wi-Fi（或同一个局域网）**里。只有 Quick Share 在局域网不通时可以改走蓝牙（RFCOMM），但很慢。它们不需要接管网卡，只需要电脑本身能上这个局域网——从 `v3.3.5` 起，仅有 Intel AC 3165 等不支持 AirDrop 的老网卡的电脑也可以安装局域网互传功能，继续使用系统自带 Wi-Fi 驱动而不启用 AirDrop（[#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494)）。

所有 5 种局域网协议都已重写为**原生 Rust 引擎**：OPPO 互传、小米互传、Quick Share 与 LocalSend 运行在统一引擎 `windrop-engine.exe` 中，华为分享运行在独立的 GPL-3.0 进程 `windrop-huaweishare.exe` 中。各协议均按需加载，关闭开关后会立即释放，平时不占额外资源。

## 一览

| 功能 | 引擎进程 | 设置里的开关 | 对端 | 对端要装 App 吗 | 状态 |
|---|---|---|---|---|---|
| OPPO 互传 | `windrop-engine.exe`（Rust） | 启用 OPPO 互传（同局域网） | OPPO、一加、真我 | 不用 | 实验性 |
| 小米互传 | `windrop-engine.exe`（Rust） | 启用小米澎湃 OS 互传 | 小米、Redmi、澎湃 OS / MIUI | 手机不用；电脑可选同账号登录或所有人免登录 | 实验性；12S Ultra / 17 Pro Max 双向均已验证 |
| Google Quick Share | `windrop-engine.exe`（Rust） | 启用 Quick Share 互传（同局域网） | Pixel、三星等系统自带快速分享的安卓 | 不用 | 实验性 |
| 华为分享 | `windrop-huaweishare.exe`（Rust，GPL-3.0） | 启用华为分享（同局域网） | 华为、鸿蒙手机和平板 | 不用 | 实验性，**尚未在 Windows 上用华为设备实机验证** |
| LocalSend | `windrop-engine.exe`（Rust） | 启用 LocalSend 互传（同局域网） | 安卓、iPhone、Mac、Windows、Linux | 要装 [LocalSend](https://localsend.org/) | 实验性 |

## OPPO 互传

v3.1.8 以前，这个模块叫「互传联盟」。更新后只是改了名字，原来的开关、默认设备和中继规则都会保留。

- **接收**：打开开关，并保持电脑蓝牙开启。一加 / OPPO / 真我手机在系统分享页里就能直接看到这台电脑（显示 Windows 电脑名）。**电脑名至少要 8 个字符**，否则手机搜不到；OPPO 互传会把前 7 个字符当作标识，从第 8 个字符起才是显示的名字（[#389](https://github.com/AybarsBarut/Archura-Windrop/issues/389)）。
- **发送**：在手机上打开「互传 / O+互联」，然后在 windrop 的雷达或列表里点这台手机。从 v3.1.11 起，发送失败会自动重试一次，并在仍失败时明确提示是蓝牙连不上手机，还是手机端互传尚未就绪（不再只报 `0x8000000B`）（[#491](https://github.com/AybarsBarut/Archura-Windrop/issues/491)）。
- 设备发现用的是**蓝牙**，传文件走局域网。
- **速度提醒**：同时模式下安卓 → 电脑很快；电脑 → 安卓在某些路由器上只有约 2 MB/s。要发大文件，可以切到按需模式，或用网线 / 第二张网卡上网。
- **找不到手机？** 设置 → 互传与中继 里有 **扫描并导出互传诊断…**：在手机上打开互传后扫描约 8 秒，导出的报告会自动去掉设备名和蓝牙 MAC 地址，附到新的 [issue](https://github.com/AybarsBarut/Archura-Windrop/issues) 里帮助排查。
- 它和其他品牌使用的「互传联盟」（v1 协议）不是同一套协议，windrop 目前不支持后者。
- 使用 TCP 38771–38779 和 UDP 38772–38780。

## Google Quick Share

- 手机端的快速分享**接收范围要设为「所有人」**。
- 收文件时，先在两台设备上**核对验证码**，再手动接受。这里没有「总是接受」。
- 支持原生网页链接分享与文本收发：收到的文字和链接可保存为 `Quick Share text.txt` / `Quick Share link.txt`，链接不会自动打开。
- 电脑有多块网卡时会同时在所有网卡上走局域网发现与传输，并配合 BLE 蓝牙辅助发现；局域网连不通时自动回退到蓝牙（RFCOMM）传输，速度较慢，适合小文件。
- 暂不支持账号联系人和 Wi-Fi Direct，也不能加进中继规则。
- 使用 TCP 53318 和 mDNS（UDP 5353）。
- 遇到问题请提 [issue](https://github.com/AybarsBarut/Archura-Windrop/issues)，写明机型、Android 版本和传输方向。

## 小米互传（澎湃 OS / MIUI）

- 在 **设置 → 互传与中继** 打开 **启用小米澎湃 OS 互传**。使用同账号模式时，点 **小米账号…** 扫码登录一次。这个二维码是账号登录，不是每次传文件都要扫描的设备配对码；也可以从 **设置 → 账号** 进入。
- **互传模式**可选「同账号」或「所有人（免登录）」。同账号使用小米账号证书；所有人模式不要求登录，同一局域网内即可双向收发，并在手机上显示为未经验证的设备。是否自动接收仍由 **自动接收（关闭 / 仅限联系人 / 全部）** 设置决定：仅「全部」会自动接收所有人模式的来件；仅限联系人缺少可验证身份，仍会弹窗确认。电脑向手机发送时，手机端的小米互传也需开启「所有人可见」；手机仅同账号可见时，所有人模式不会列出该手机。开启所有人后，手机发送界面显示电脑配置的名称；同账号模式仍按 HyperOS 类别显示「我的笔记本」，电脑端无法通过协议字段覆盖该标签。
- 从插件页安装小米互传后，模块会自动开启；同账号模式下若尚未登录小米账号，会打开一次登录向导。取消后不会在以后每次启动时重复弹出。
- 手机和电脑要在同一个 Wi-Fi / 局域网，并保持手机自带的小米互传开启。之后 Windrop 会通过原生 Lyra / mDNS 发现手机，在雷达或 **发送到小米手机…** 中选择文件即可。找不到手机时，先确认是 v2.7.4 或更新版本（[#310](https://github.com/AybarsBarut/Archura-Windrop/issues/310)）。在仅有 Intel AC 3165 等仅支持局域网的网卡的电脑上（`v3.3.5+`，[#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494)），也可以不启用 AirDrop 直接使用小米互传。
- **电脑 → 手机**：直接发送，内容加密，不需要小米电脑管家，也不需要 ADB。已在 Xiaomi 12S Ultra 与 17 Pro Max 上验证。
- **手机 → 电脑**：正常保持同一局域网后，在文件管理中长按文件 → **发送** → 选择对应的电脑条目。同账号模式下，首次账号登录会同时登记电脑发送身份和局域网接收身份，日常无需二维码；同账号手机发来的文件会按「自动同意接收」设置直接保存（[#511](https://github.com/AybarsBarut/Archura-Windrop/issues/511)）。已在 Xiaomi 12S Ultra 与 17 Pro Max 上真机验证；文件完整收完并核对无误后，才会出现在保存目录里（在 Rust 引擎上完整支持视频和 16 MiB 分片大文件传输，[#487](https://github.com/AybarsBarut/Archura-Windrop/issues/487)）。旧协议或接收身份不可用时，仍可点 **手机 → 电脑扫码接收…** 作为兼容回退。同账号模式下，澎湃 OS 的分享面板通常按设备类别显示“我的笔记本”，不会直接显示电脑自定义名；所有人模式显示配置的电脑名。
- windrop 不会读取电脑上保存的 Wi-Fi 密码。想让二维码带上网络信息，可以在窗口里手动填写，密码不会保存。
- 原生 Lyra 收发使用 mDNS 和动态 UDP/TCP 端口；旧版扫码接收使用 TCP 38181–38200。安装程序会维护仅本地子网可访问的防火墙规则。
- **性能验收基线**：同一文件、同一网络下，Windrop 的稳定数据吞吐不应低于官方互联。本机以 Xiaomi 17 Pro Max、1 Gbps 以太网和 256 MiB 文件实测：官方约 60.41 MB/s；Windrop 数据阶段约 95.5–110.2 MB/s，手机与电脑 SHA-256 一致。

## 华为分享

- 首次传输请在手机的华为分享里选 **「所有人可见」**，之后「仅分享过的设备可见」也可以。
- 协议部分使用基于 [anDrop](https://github.com/TakeruF/androp)（GPL-3.0）的原生 Rust 独立进程 `windrop-huaweishare.exe`。anDrop 作者在华为 Pura 70 / 鸿蒙 7 上实测过，但**还没在 Windows 上用华为设备实机验证**，有设备的朋友欢迎反馈。
- 在**同时模式**下，即使电脑同时插着网线和连着 Wi-Fi，华为分享也会优先使用 windrop 连接的 Wi-Fi（station TAP 网卡），避免手机搜不到电脑（[#527](https://github.com/AybarsBarut/Archura-Windrop/issues/527)）。
- 没有「总是接受」，不能加进中继规则。
- 只走 IPv4 局域网，使用 UDP 5684（发现）和 TCP 38790–38819（接收）。

## LocalSend

- 和装了 LocalSend 的设备互传，安卓、iPhone、Mac、Windows、Linux 都行。设备会出现在雷达上，右键「用 windrop 发送」也能选它。
- 支持原生网页链接分享；接收来件时**默认需要手动确认**，并加强了接收端请求与身份校验（[#415](https://github.com/AybarsBarut/Archura-Windrop/pull/415)）。
- 使用 TCP / UDP 53317 端口，所以**电脑上不能同时运行官方 LocalSend**。
- 对方要求输入 PIN 码时暂不支持。
- 对方的 LocalSend 要保持在前台（锁屏或切到后台可能会停止接收）。

## 中继：把文件自动转给另一台设备

先在 **设置 → 插件** 加装「协议间转发」，再到 **设置 → 互传与中继 → 中继：按规则转发** 打开中继并添加规则，每条规则写明「谁发来的文件，转给谁」。例如：一加手机发给电脑的照片，自动转给你的 iPhone。

- iPhone、OPPO 互传、LocalSend 设备可以任意组合，也可以「添加双向规则」。
- 每个来源只能有一个去向；只有规则里的来源会被自动接收并转发，其他设备发来的照常接收。
- 去向不在附近时，文件保存在电脑上。「中继时同时保存在电脑本地」决定转发成功后电脑上还留不留一份。
- 文本附件（`.txt`）会被完整中继转发，分享文本里的链接操作、独立网址末尾的括号以及 `.webloc` 里的 `URL` 键都会保留（[#513](https://github.com/AybarsBarut/Archura-Windrop/issues/513)）。
- AirDrop 和 OPPO 互传设备按设备名识别（手机改名后要重新添加），LocalSend 设备按证书指纹识别。
- Quick Share、小米互传和华为分享的设备暂时不能加进规则。

## 防火墙与端口

安装程序已经添加了需要的防火墙规则（仅本地子网）。如果你装了第三方防火墙，并且互传一直超时，请检查上面列出的端口是否被拦截。如果 Windows 防火墙里有拦截 windrop 的“阻止”规则，重新运行一次安装程序就会清掉（[#277](https://github.com/AybarsBarut/Archura-Windrop/issues/277)）。
