# 反馈问题与诊断报告

简体中文 · [English](Diagnostics-and-Feedback-en)

windrop 要支持很多开发者手上没有的网卡，**日志是修问题的唯一依据**。提 issue 时请务必附上诊断报告，没有报告的问题通常很难定位。

## 第一步：生成诊断报告

任选一个入口：

- 主窗口左下角 **`ⓘ` 图标（关于与更新）** → **生成诊断报告…**（与托盘菜单共用同一套流程；需要单独收齐完整运行日志时，可点旁边的 **抓取日志**）
- 托盘图标右键 → **生成诊断报告…**
- 开始菜单 → **windrop - diagnostic report**

会弹出管理员权限提示，请点“是”（日志和驱动状态只有管理员能读）。

完成后**桌面上会出现两个文件**，报告会用记事本打开：

| 文件 | 内容 | 怎么用 |
|---|---|---|
| `windrop-report-<时间>.md` | 摘要：windrop 和 Windows 版本、网卡与驱动、最近一次 radio 启动的逐步检查、统一引擎 `windrop-engine.exe` 中 AirDrop 进程的运行状态、网络与蓝牙信息、发现设备的时间线、关键日志行（`v3.3.6+` 会自动区分历史旧日志与本次启动记录，[#545](https://github.com/AybarsBarut/Archura-Windrop/issues/545)） | **已经复制到剪贴板，直接粘贴到 issue 里** |
| `windrop-logs-<时间>.txt` | 完整日志 | **拖进 issue 作为附件** |

### 报告里的隐私

Wi-Fi 名称（SSID）、MAC 地址、内网 IP、用户名和电脑名都会在本地被替换成 `<SSID-1>`、`<MAC-2>` 这样的占位符。报告只在你的电脑上生成，windrop **绝不会自动上传任何数据**。**发出前请自己再看一眼。**

### 没装 windrop，或者装的版本很老

下载 [`installer/report.ps1`](https://github.com/AybarsBarut/Archura-Windrop/blob/main/installer/report.ps1)，在命令提示符里运行：

```
powershell -ExecutionPolicy Bypass -File report.ps1
```

不装 windrop 也能用它查看自己的网卡型号和能否支持。

## 第二步：提 issue

1. 打开 <https://github.com/AybarsBarut/Archura-Windrop/issues>，先**搜一下**有没有人报过同样的问题。有的话在原 issue 下补充你的报告即可。
2. 没有的话点 **New issue → 问题反馈 / Bug report**，按模板填写：
   - **windrop 版本**：主窗口左下角 `ⓘ` → **关于与更新** 里能看到（该页也直接提供问题反馈、GitHub Wiki 与 QQ 群入口）；
   - **网卡**：从下拉列表选，没有就选“其他”；
   - **发生了什么**：你做了什么、看到了什么提示、期望是什么。越具体越好，比如“同时模式、路由器 5 GHz、iPhone 15 iOS 18，iPhone 发给电脑正常，电脑发给 iPhone 卡在 30%”；
   - **诊断报告**：粘贴剪贴板里的报告，再把 `windrop-logs-*.txt` 拖进来。
3. 最好在问题刚发生后马上生成报告，这样日志里正好有出问题的那一段。

## 其他可能有用的日志

| 场景 | 怎么拿 |
|---|---|
| 传输速度异常慢（排查耗时瓶颈） | `%LOCALAPPDATA%\windrop\airdrop-speed.log`（记录发送上传/对端确认耗时，以及 `v3.3.1+` 接收端 RX 接收、收尾、应答分段耗时与吞吐；不写入文件名、链接或设备名） |
| Apple ID 登录失败 | 设置 → 账号 → **导出登录日志…**（已脱敏） |
| OPPO / 一加 / 真我手机找不到（OPPO 互传） | 设置 → 互传与中继 → **扫描并导出互传诊断…**（已脱敏） |
| 一键还原失败 | `C:\ProgramData\windrop\restore.log` |
| 安装失败 | `C:\ProgramData\windrop\install.log` |

一般情况下诊断报告已经自动收录了服务、radio、统一传输引擎（`windrop-engine.exe`，含蓝牙广播/暂停/恢复与第三方插件宿主日志）、安装和还原的日志，不需要手动去找。从 v3.1.7 起，端口冲突等报错也会标明具体是哪个互传协议出错，不再笼统归到 AirDrop 名下（[#481](https://github.com/AybarsBarut/Archura-Windrop/issues/481)、[#489](https://github.com/AybarsBarut/Archura-Windrop/issues/489)）；从 v3.3.6 起，诊断报告能识别统一引擎中的 AirDrop 进程并标出过时的历史日志（[#545](https://github.com/AybarsBarut/Archura-Windrop/issues/545)）。

## 报告里的这两行是什么意思

服务日志里有两行是专门为了排查加的，报告里看到它们可以直接对照：

| 日志行 | 意思 |
|---|---|
| `ports: Windows IPv6 TCP exclusions cover N of 27 AirDrop receiver ports, including …` | Windows（Hyper-V / WinNAT / Docker 等）把 AirDrop 接收端要用的端口段保留了，引擎绑定时会报 `WinError 10013`。报告里有这一行、同时接收失败，就按 [常见问题与排查](FAQ-and-Troubleshooting) 里「日志里有 `WinError 10013`」一节处理。27 个端口没有全被占住时，引擎会自动换一个，不用处理。 |
| `station: TX Block Ack on TID 0 timed out; sending unaggregated (the access point sent N request(s) and M answer(s); we sent K action frame(s))` | 和路由器协商发送聚合（A-MPDU）失败时的计数，用来分清责任：**N** 是路由器发给我们的请求数，**M** 是它对我们的请求的应答数，**K** 是我们实际发出去的 action 帧数。M 一直是 0 说明路由器没应答；K 明显小于请求数说明帧没发出去（[#88](https://github.com/AybarsBarut/Archura-Windrop/issues/88)）。 |

报告里没有这两行，说明这两件事都没出问题。

## 关于“请支持我的网卡”

每种芯片都要单独移植驱动，开发者只能适配手上有的网卡。请用 [新网卡模板](https://github.com/AybarsBarut/Archura-Windrop/issues/new?template=new_card.yml) 提交，开发者会说明可行的路线；没有人接手时 issue 会先关闭。非常欢迎有卡的人动手提交 PR，做法见 [支持的网卡](Supported-Cards)。

## 其他交流渠道

- 用户 QQ 群：**1137780084**（交流和反馈真机测试结果）
