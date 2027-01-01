# 卸载与恢复 Windows Wi-Fi

简体中文 · [English](Uninstall-and-Restore-Wi-Fi-en)

把网卡还给 Windows 有三种程度，从轻到重：

| 想做什么 | 怎么做 | windrop 还在吗 |
|---|---|---|
| 暂时用回 Windows 的 Wi-Fi | 托盘或设置 → **联网方式** → **关闭 AirDrop**（或 **传文件时才开 AirDrop**） | 在，随时切回来 |
| 出问题了，强制把网卡还给 Windows | 开始菜单 → **windrop - restore Windows Wi-Fi** | 在，但服务被关掉了 |
| 彻底删除 windrop | Windows 设置 → 应用 → windrop → 卸载 | 不在了 |

## 关闭 AirDrop（最轻）

托盘或设置 → **联网方式** → **关闭 AirDrop**。网卡交还给原厂驱动（MT7925 已通过 windrop 联网时会保留当前连接），Windows 自己重新连 Wi-Fi，附近设备看不到你。想再用时切回来即可。

## 一键还原：windrop - restore Windows Wi-Fi

适合这些情况：没网了、Wi-Fi 图标一直回不来、windrop 卡住或崩溃、radio 启动失败，或者你只是想马上回到“没装 windrop”的状态。

**怎么运行**：开始菜单 → **windrop - restore Windows Wi-Fi**（会请求管理员权限）。也可以双击 `C:\Program Files\windrop` 里的 `restore.cmd`。

**它会做什么**（不管 windrop 把网卡留在什么状态）：

1. 停掉 windrop，并把后台服务设为不自动启动（否则服务会再次接管网卡）；
2. 让网卡重新绑定回厂商原厂驱动（支持 Intel / MediaTek / Realtek PCIe / CNVi 网卡以及 WinUSB 接管的 Realtek USB 网卡）；
3. 从驱动库里删掉 windrop 的代理驱动包；
4. 把 Windows 丢失的已保存 Wi-Fi 网络从 windrop 备份里恢复回去；
5. 关掉 windrop 虚拟网卡，确保 Windows 的 WLAN 服务正常运行。

**需要知道的**：

- 它是独立脚本，**即使 windrop 的安装目录损坏了也能运行**，在 Windows 安全模式下也能用（[#72](https://github.com/AybarsBarut/Archura-Windrop/issues/72)）。
- 从 `v3.3+` 起，`WinDropService` 通过 Windows Job 对象绑定无线电进程：即使后台服务意外崩溃，系统也会自动结束无线电进程，避免硬件停在半接管状态（[#526](https://github.com/AybarsBarut/Archura-Windrop/pull/526)）。
- 它**不会卸载 windrop**。想再用时，重新运行安装程序即可恢复驱动与服务（也可在 Windows「服务」中把 **WinDropService / windrop AirDrop** 启动类型改回「自动」并启动）。
- 恢复日志在 `C:\ProgramData\windrop\restore.log`。

**还原后 Wi-Fi 还是没有？** 先重启一次电脑。如果仍然没有，可能是电脑上找不到厂商原来的驱动包，请从电脑厂商官网或 Windows 更新重新安装无线网卡驱动（Intel 网卡也可以从 intel.com 下载）。然后带上 `restore.log` 和 [诊断报告](Diagnostics-and-Feedback) 提 issue。

## 卸载

在 **Windows 设置 → 应用 → windrop → 卸载**，或运行安装目录里的 `uninstall.ps1`。

卸载会**先把网卡还给厂商驱动**，然后删除：后台服务、驱动包、本地证书信任、防火墙规则、windrop 虚拟网卡、设置和程序文件。

- **你收到的文件不会被删除**，还在原来保存的位置（默认 `下载\windrop`）。
- 某一步失败不会中断其他步骤，失败的步骤会记在 `%ProgramData%\windrop-uninstall.log`。
- 卸载后 Windows 自带的 Wi-Fi 恢复正常。

## 常见疑问

**还原或卸载后要重新输入 Wi-Fi 密码？** 一般不用。早期版本里 Windows 有时拒收恢复回去的密码，已经修复（[#157](https://github.com/AybarsBarut/Archura-Windrop/issues/157)）。企业 / 校园网（802.1X）的账号密码也会保留（[#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)）。

**还原会不会把网卡弄坏？** 不会。windrop 只是更换网卡使用的驱动；还原就是把驱动换回去。

**从 `v3.2.x` 升级到 `v3.3+` 需要先卸载吗？** 不需要。直接运行新版安装程序即可保留设置、账号、历史记录和插件，安装程序会自动清理旧版 WPF 遗留文件。
