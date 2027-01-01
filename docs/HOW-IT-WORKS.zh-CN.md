# 工作原理、进度与构建

[English](HOW-IT-WORKS.md) · 简体中文 · [返回 README](readme/README.zh-CN.md) · [全景架构](ARCHITECTURE.zh-CN.md)

## 工作原理

```
 windrop.exe（Rust + GPUI，用户会话）──JSON 管道──► WinDropService（windrop-engine.exe，SYSTEM）
   │  windrop-engine.exe（统一 Rust 协议引擎）         │ 接管 / 归还网卡（Job 绑定防残留）
   │    AirDrop · OPPO · 小米 · Quick Share · LocalSend  │ Wi-Fi 管理、看门狗
   │  windrop-huaweishare.exe（独立进程，GPL-3.0）      │
   │  windrop-plugin-host.exe（AppContainer 沙箱）      ▼
   └── awdl0（Wintun 8 MiB，IPv6）◄── awdld（AWDL，OWL）◄─SHM/管道─ windrop-radio（用户态驱动）
                                                          ├ MAC 0：AWDL，信道 6/44/149
     “windrop” TAP 网卡 ◄── 以太网桥接 ◄─────────────────┤ MAC 1：站点模式，连你的路由器
     （Windows 上网用）                                   └ UMDF 寄存器代理 / WinUSB → 无线网卡
```

1. **寄存器代理 / WinUSB**：PCIe / CNVi 网卡由极小的 UMDF 驱动（`driver/regproxy`）代替厂商驱动绑定，只负责把寄存器和中断映射给单个用户态进程，我们自己的代码不在内核里运行；受支持的 USB 网卡走 WinUSB。
2. **用户态驱动**：Intel 网卡用的 `windrop-radio`（`iwxradio/`）是 OpenBSD/itlwm `iwx` 驱动的用户态移植，通过用户态 DMA（8 KiB 接收缓冲 + 与 `awdld` 的 4+4 MiB 无锁共享内存环）按需加载固件，并同时运行 AWDL 监听与 Wi-Fi 站点两个 MAC（WPA2 四次握手、密钥交给固件、速率控制）。MediaTek（`mtradio/`、`mtkradio/`）和 Realtek（`devourer`、`rtw89radio/`）无线电后端为各自芯片做同样的事，Wi-Fi 站点代码共用。
3. **AWDL**：`awdld`（OWL，Open Wireless Link）通过共享内存 / radio 管道实现苹果 AWDL 协议，把链路暴露为 IPv6 网卡 `awdl0`（8 MiB Wintun 环、`ev_win.c` 公平轮询、TCP GRO，支持高吞吐 HE80 + MTU 1500）。
4. **Rust 协议引擎**：`windrop-engine.exe` 按启动参数以独立进程运行各协议。AirDrop 引擎（`windrop-airdrop`）在 `awdl0` 上完成 mDNS 发现（含 macOS IPv6 应答）、`8771` 端口 HTTPS（备用段 `8772-8779`、`18771-18779`、`28771-28779`）、流式 DVZip→CPIO 解包与异步落盘、目标证书绑定防误发（[#507](../../../pull/507)）以及 BLE 唤醒；其余局域网协议（OPPO 互传、小米互传、Quick Share、LocalSend）同样按需启动、关闭即释放；华为分享因 GPL-3.0 独立编译为 `windrop-huaweishare.exe`。
5. **上网**：并发模式下，站点 MAC 收发的以太网帧桥接到“windrop” TAP 网卡，Windows 把它当成有线网卡并通过 DHCP 获取地址。

更多设计细节：[全景架构](ARCHITECTURE.zh-CN.md) · [客户端与服务](CLIENT.md) · [底层驱动设计笔记](DESIGN.md) · [传输速度测试方法（英文）](TESTING.md)。

## 进度（截至 `v3.4.0` 稳定版）

| 部分 | 状态 |
|---|---|
| Rust + GPUI 原生客户端（零 .NET / 零 WebView2） | ✅ `v3.3.4` 成为正式版（安装包约 **19 MB**，支持触控手势、Fluent 材质、实时圆角与字体校验） |
| 统一 Rust 协议引擎与按需下载固件 | ✅ `v3.3.0+`：六种内置协议全部 Rust 化，首次安装仅按本机网卡下载对应固件并校验 SHA-256 |
| AirDrop 双向传输（iPhone / iPad / Mac ⇄ Windows） | ✅ 稳定可用；Rust v3 引擎实测峰值可达 **74.6 MB/s**（AX201 / MT7922 / MT7925 均已实测 40+ MB/s） |
| 六大协议 + 跨生态规则中继 | ✅ AirDrop、OPPO 互传、小米互传、Quick Share、华为分享（实验性）、LocalSend v2 + 规则中继 |
| 仅限联系人（Apple ID 登录 / Apple ID Plus / Mac 证书） | ✅ 支持标准 Apple ID 登录、Mac 加密私钥导入，以及面向安全密钥账户的可选 Apple ID Plus 模块（`v3.3.5+`） |
| 并发连 Wi-Fi、已保存网络、隐藏网络、网页登录页 | ✅ 支持 WPA/WPA2/混合模式与 Captive Portal；内置 Clash TUN 联动插件 |
| Intel Wi-Fi 6 / 6E（AX200、AX201、AX203、AX210、AX211、AX411、9560） | ✅ 广泛真机验证，支持并发与按需（含 Arrow Lake / Meteor Lake / Lunar Lake / Panther Lake CNVi） |
| Intel Wi-Fi 7（BE200、BE201、BE211） | 🧪 实验性：BE200 按需 A-MPDU 发送约 **32 MB/s**；BE201 FM（`7740` 未实测）在一台 `A840/00E48086` 上，c107 默认启用 TX A-MPDU。按需发送至 iPhone Duo（HE80）达 31.5 MiB/s，至 2014 款 iMac（自动降级至 VHT80）达 15.9 MiB/s。跨信道同时联网（路由器 36，AWDL 149）发送 12–15.2 MiB/s，接收 10.2–19.1 MiB/s；BE211（Panther Lake，24.6 MB/s 发 / 23.8 MB/s 收）已内置 |
| MediaTek（MT7902、MT7920、MT7921、MT7922/RZ616、MT7925/RZ717、MT7927） | ✅ MT7922 升为 **Diamond**（47.8 MB/s 并发）、MT7925 实测 52.5 MB/s 峰值；MT7920 5 GHz 并发；MT7921 仅 `7961` 的 `SUBSYS_46801A3B&REV_00` 支持 5 GHz 同时模式。其他 MT7921 板型和 MT7927 仅按需 |
| Realtek PCIe & USB（RTL8852CE/BE、RTL8822CE、RTL8922AE、USB RTL8832CU/8821CU） | ✅ RTL8922AE 实测 22–33 MB/s、RTL8852BE 实测 32–40 MB/s、USB RTL8832CU 升为 **Gold**；RTL8822CE 与 USB RTL8821CU 实验性按需 |
| 仅局域网互传网卡（如 Intel AC 3165） | ✅ `v3.3.5+`：保留原厂驱动，直接使用小米互传、LocalSend 等局域网协议 |
| 纯 WPA3（SAE）、OWE | 🧪 实验性，未全量实机验证 |
| 802.1X 企业网 | ⏳ 暂不支持并发，自动回退按需（eduroam PEAP 参考 [#58](../../../pull/58)） |
| 内核 WiFiCx 驱动（`kdriver/`） | 🧊 已搁置：安装包**不会安装**它，见 [docs/KERNEL.md](KERNEL.md) |

完整网卡列表与实测说明见 [网卡兼容性](COMPATIBILITY.zh-CN.md) 与 [硬件实测卡片](CARDS.zh-CN.md)。

## 从源码构建

需要 **Rust 工具链**（`rustup` / `cargo`）、**Visual Studio 2022 Build Tools**（C++、Windows SDK、CMake、vcpkg）和 **Git**。Inno Setup 6 可选，没装就输出 zip。不需要安装 WDK，构建脚本会自动拉取 WDK NuGet 包。（仅当使用 `-ClientBackend wpf` 构建旧版 WPF 回退包时才需要 .NET 8 SDK。）

```powershell
git clone https://github.com/AybarsBarut/Archura-Windrop.git
cd windrop
.\scripts\fetch-deps.ps1        # 下载 winawdl、devourer、固件清单、MinGW、WDK NuGet 到 third_party\
.\scripts\build-installer.ps1   # 全部构建（默认 Rust + GPUI）→ build\windrop-<version>-setup.exe
.\scripts\build-radio.ps1       # 只构建 Intel 用户态驱动并跑离线自检
.\scripts\build-radio-rtl.ps1   # 只构建 Realtek radio（devourer）并跑离线单测
```

仅编译 Rust 客户端与引擎工作区：

```powershell
cargo build --manifest-path rust/Cargo.toml --workspace --bins --locked
```

AWDL 守护进程与 Apple ID 登录辅助程序从上游源码编译，编译前会自动打上 windrop 的补丁（`scripts/patch-awdl.py`、`scripts/patch-appleid.py`）。如果不经过 `patch-awdl.py` 直接编 winawdl，`awdld` 缺少 `-H`/`-M`，服务会关闭高吞吐模式并在日志里记 `awdld does not take -H/-M`（[#142](../../../issues/142)）。

`awdld` 接受 `-a <mac>`：服务用本机的 MachineGuid、系统卷序列号和开机时间派生出一个地址传给它。同一次 Windows 开机内地址不变，避免对端邻居表和 mDNS 缓存失效；重启后会更换，避免空口长期跟踪（[#168](../../../pull/168)）。

| 目录 | 内容 |
|---|---|
| `rust/crates/windrop-gpui/` | 桌面客户端（Rust + GPUI，`v3.3.4+` 正式版）：主面板、设置、托盘、通知、主题 |
| `rust/crates/windrop-engine/` | 统一多协议 + 服务单二进制入口（调度 AirDrop、OPPO、小米、Quick Share、LocalSend 与系统服务） |
| `rust/crates/windrop-service/` | `WinDropService`（Rust）：网卡目录、并发/按需接管、Wi-Fi 管理、看门狗 |
| `rust/crates/windrop-airdrop/` | Rust 原生 AirDrop 协议引擎（mDNS、HTTPS、流式解包、目标绑定、BLE） |
| `rust/crates/windrop-mta/`、`windrop-xiaomi/`、`windrop-quickshare/`、`windrop-localsend/`、`windrop-huaweishare/` | 五大跨生态协议的 Rust 引擎实现 |
| `rust/crates/windrop-plugin-host/`、`windrop-core/`、`windrop-transfer/` | AppContainer 沙箱插件宿主、核心路由与共享传输/落盘层 |
| `iwxradio/`、`mtradio/`、`mtkradio/`、`rtw89radio/`、`radiocommon/` | Intel、MediaTek、Realtek 用户态无线电驱动（C / C++） |
| `driver/regproxy/`、`driver/winusb/` | UMDF 寄存器代理驱动与 USB 网卡 WinUSB 配置 |
| `app/shellext/` | Windows 11 右键菜单（MSIX 稀疏包 `IExplorerCommand`） |
| `app/service/`、`app/client/` | 旧版 C# 服务和 WPF 客户端，仅作保留，不再随新版安装包发布；翻译和内置主题仍由 Rust 客户端复用 |
| `installer/` | Inno Setup 脚本、安装/卸载脚本、按需固件下载、TAP 配置与诊断报告（`report.ps1`） |
| `kdriver/` | 已搁置的内核 WiFiCx 驱动（实验性，不随安装包发布） |
