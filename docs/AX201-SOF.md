# AX201 SoF/HR2 · `8086:7AF0 / SUBSYS_00748086`

这台机器的 `hw_rev=0x430` 对应 SoF MAC，`rf_id=0x0010a100` 对应 HR2 射频。它与部分 AX211 共用 PCI ID，但不用 AX211 的 GF 固件和 PNVM，也不是演示视频中的 QuZ AX201。现有安装器、寄存器代理和 `iwlwifi-so-a0-hr-b0-68.ucode` 已能启动它，不必手动选择网卡型号。

**适配及双向传输测试版本：v2.5.3 本地构建。** v2.5.2 是适配前的官方对照版本，也是隔离测试中共用的 AWDL 守护进程和固件的来源。

**固件来源：** 沿用 [ForbiddenItlwm 的锁定版本](https://github.com/retropineaple/ForbiddenItlwm/blob/96ff71e0211789239f6fbf6b64ac8e7fd22b41aa/itlwm/firmware/iwlwifi-so-a0-hr-b0-68.ucode)，提交 `96ff71e0211789239f6fbf6b64ac8e7fd22b41aa`。`iwlwifi-so-a0-hr-b0-68.ucode` 的 SHA-256 为 `1550c08c54ae779ae3d3a6d5e99a4239af2ef99c8404463a0869cd242a806ba0`，与本机安装版和构建目录一致。该 HR 固件不需要单独加载 PNVM；通用诊断报告中的 PNVM `?` 不是启动失败，也不能算作该项实测通过。

**已验证的范围：** [信道 149 使用 20 MHz](#channel-149-20-mhz) 时，无 Wi-Fi 站点、有线联网时，与 iPhone 双向各传成一次大文件。[联网模式对照](#mode-tests)中，路由器在信道 13 时，电脑两次在 Wi-Fi 公网连通的同时向 iPhone 发完大文件；另有一次较早的上传停滞，原因未定。按需模式下电脑能发送并在空闲后归还网卡，桌面客户端的传完快速归还可复现失败。

## 适配前的实机基线（Windows）

| 条件 | 观察 |
|---|---|
| 信道 6 / 20 MHz | 看到两个 AWDL 对端，收到 408 个 action frame；一次采样 571 帧提交、571 帧完成。未确认对端身份。 |
| 自动切到信道 149 / 80 MHz | 重启后短暂收到 1 个 action frame，随后发现设备数为 0；连续多次采样均为 133 帧提交、7 帧完成。当地固件标记信道为 active。 |
| 旧版在信道 149 / 20 MHz 的尝试 | 测试进程缺少 `SeLockMemoryPrivilege`，没有进入监听。不能算作成功或失败的无线测试。 |

## 隔离实机对照（2026-12-01）

使用以 `LocalSystem` 运行的独立 radio 和 v2.5.2 的 AWDL 守护进程，各轮约 35 秒；国家码 `CN`、信道 149、A-MPDU 和蓝牙共存参数相同，未连接无线网络。官方安装包的 SHA-256 与发布页一致，提取出的固件及 AWDL 二进制与本机 v2.5.2 一致。每轮都重新启动 radio，以下计数不跨轮累加。

| radio 版本与带宽 | 最后一次采样的发送计数 | AWDL 观察 |
|---|---|---|
| v2.5.2 / 80 MHz | 136 提交，10 完成，随后停住 | 0 个对端 |
| v2.5.3 本地构建（LTR 修正）/ 80 MHz | 137 提交，11 完成，随后停住 | 0 个对端；TX 环占用 126/128，回收 11 |
| v2.5.2 / 20 MHz | 879 提交，879 完成 | 收到 63 个 action frame，发现 1 个对端 |
| v2.5.3 本地构建（LTR 修正）/ 20 MHz，两轮 | 880/880、867/867 | 分别收到 62、65 个 action frame，各发现 1 个对端 |

新版日志确认 `SOC_CONFIGURATION v2, LTR flags 0x00000004` 已生效，但在 80 MHz 依然停发；旧版和新版均可在 20 MHz 持续发送。因此这组测试表明故障与带宽条件有关，**不能将其归因于 LTR 字段，也不能仅凭对端数量确认发现的是 iPhone**。对照结束时恢复了原服务；此后在安装版上显式启用 20 MHz，并进行了下面的双向大文件测试。长期稳定性尚未验证。

## 大文件发送（2026-12-01）

在一台 Windows 11 电脑上，使用 v2.5.3 本地构建、Concurrent 模式、信道 149 / 20 MHz、A-MPDU 开启、HE80 关闭；电脑通过有线网连接，windrop 未连接 Wi-Fi。向 iPhone 发送一个 288,557,936 字节（275.19 MiB）的普通文件。一次测试中：

| 阶段 | 时间 |
|---|---|
| 发起请求 | 23:17:56.919 |
| 接收方接受、开始发送 | 23:17:59.477 |
| 收到上传成功响应、发送端标记 `sent` | 23:18:33.735 |

从开始发送到接收方响应约 34.26 秒，按原文件大小计算约 **8.03 MiB/s（8.42 MB/s）**，不含等待接受的时间。AirDrop 接收方对 `/Upload` 返回 HTTP 200；未在 iPhone 上独立核对保存位置或文件哈希。无线日志有少量失败帧，不能据此宣称零重试或零丢包。仅做了一次电脑到 iPhone 的大文件发送，未测连续发送或长期稳定性。

## 大文件接收（2026-12-01）

使用相同的本地构建、信道 149 / 20 MHz、A-MPDU 开启、HE80 关闭；电脑使用有线网络，windrop 未连接 Wi-Fi。iPhone 向电脑发送 VS Code 1.148.0 的 Windows x64 用户安装程序，电脑在 23:30:48.858 开始接收，23:31:28.895 保存完成。收到的文件为 288,557,936 字节（275.19 MiB），与发起时声明的大小一致；耗时约 **40.04 秒**，平均约 **6.87 MiB/s（7.21 MB/s）**。

接收文件的 Microsoft 数字签名有效，SHA-256 与该版本[微软官方元数据](https://update.code.visualstudio.com/api/versions/1.148.0/win32-x64-user/stable)一致。没有直接对比发送前的原文件哈希。此方向仅有一次成功的大文件记录，不代表连续传输或长期稳定性已验证。

## 其他 AWDL 信道（2026-12-01）

以相同的本地构建和固件单独运行 radio 与 AWDL 守护进程，每轮约 30 秒；国家码 `CN`，开启 A-MPDU，未连接 Wi-Fi，也没有发送文件。每轮重新启动 radio，计数不跨轮累加。

| 条件 | 最后一次采样的发送计数 | AWDL 观察 |
|---|---|---|
| 6 / 20 MHz | 1,084 提交，1,074 完成，10 失败 | 收到 292 个 action frame；2 个 AWDL 对端，未确认身份 |
| 44 / 20 MHz | 303 提交，303 完成，0 失败 | 0 个 AWDL 对端、0 个 action frame |
| 44 / 80 MHz | 129 提交，3 完成，之后停住 | 0 个 AWDL 对端；TX 环占用 126/128 |

两轮信道 44 一开始均为被动状态，约 19 秒后听到同一 80 MHz 频段内信道 36 的信标，radio 才允许发射。放行后，44 / 20 MHz 的发送完成计数持续增长，44 / 80 MHz 则再次填满发送队列；因此 80 MHz 停发不只出现在信道 149。这些是 AWDL 帧收发对照，**不是文件速度测试**；没有在信道 44 上发现 iPhone，也不能据此断言它不支持该信道。信道 6 的对端广播了首选信道 149；测试后原服务已恢复到 149 / 20 MHz，客户端再次发现了名称含 iPhone 的设备。

<a id="mode-tests"></a>

## 连 Wi-Fi 与按需接管（2026-12-02）

使用当时已安装的 v2.5.3 本地适配版，没有替换为后续收紧子系统匹配的构建。两轮均从 Windows 客户端向同一台 iPhone 发送同一个 288,557,936 字节的文件；AWDL 均为 149 / 20 MHz，HE80 关闭，有线网保留。时间为北京时间。

| 模式及实际状态 | 电脑 → iPhone | 不能由此得出的结论 |
|---|---|---|
| 同时连 Wi-Fi：传输期间站点在信道 13，AWDL 在 149 | 00:27:32.583 手机接受；引擎最后一次上传进度为 78 字节，约 30 秒后报 `stalled`，客户端记为失败 | 此前站点曾关联信道 161，但这次传输不是在 161 上测的。不能断言所有路由器、信道或反方向均失败。 |
| 按需接管：先看到原生 Intel 驱动，再由用户态代理接管；传输期间无 Wi-Fi 站点 | 00:31:00.118 开始发送，00:31:33.744 标记 `sent`。按原文件大小计 **33.63 秒，8.18 MiB/s**，不含等待接受的时间 | 一次发送成功不等于自动归还成功，也没有在手机上独立核对哈希。 |

并发上传期间，绑定 Wi-Fi 接口的 IPv6 网关探测连续 5 次收到应答；绑定该接口的公网 TCP 443 探测未成功，因此只确认了路由器可达，并未证实通过 Wi-Fi 上网成功。radio 的 TX 完成数从 2,269 增至 3,065；现有证据不像 80 MHz 对照中的发送环停止回收，无法由这次测试确定上传停滞的原因。

按需模式下，系统曾呈现 `radio=off`、`Netwtw14`（Intel 原生驱动），随后自动唤醒并以 `WUDFRd`（用户态代理）进入监听。虽然测试时开启了「传完快速归还」，预期的 5 秒快速归还没有发生。00:35:27 服务记录 `stopping: idle`，距发送完成约 **3 分 53 秒**；00:35:28 驱动绑定返回，随后查到 `radio=off`、`Netwtw14`、PnP `OK`。因此实测通过的是**空闲归还**，不是快速归还；原生 Wi-Fi 当时显示未连接，不能算作自动重连路由器成功。以上两轮尚无 iPhone → PC 的对应结果。

### 失败项目复测

- **并发联网：** 原设置与临时开启「按苹果方式分时」时，5 GHz 信道 161 都出现了站点已关联、但无可用 IPv4 DHCP 网关的状态，未在 161 上完成文件传输。随后回落到信道 13。00:45:41.798，上传到约 42.5 MiB 时，电脑记录 `broken`；机主反馈当时 iPhone 的隔空投送已到时自动关闭。该轮记为接收端中断，不作为网卡不稳定的证据。这与 00:28:02.605 在 78 字节时报 `stalled` 是两次不同的传输，后者原因仍未确定。
- **并发发送成功的两轮：** 00:46:12.103 至 00:47:09.457，275.19 MiB 用时 **57.35 秒（4.80 MiB/s）**。此时 radio 明确记录分时策略未生效。关闭分时开关后，同一信道组合再次传完（00:48:02.163 至 00:49:34.204，**92.04 秒，2.99 MiB/s**）。两次上传期间，绑定站点接口的 13 次、27 次公网 TCP/443 探测均成功；有线网未拔。结果证明能同时使用 Wi-Fi 和 AirDrop，但不能把速度差异归因于分时，长期稳定性也未验证。
- **快速归还：** 00:40:49.481 至 00:41:27.058，原桌面客户端在按需模式再次成功发完同一文件（**37.58 秒，7.32 MiB/s**）。开启了快速归还，但传完 15 秒后 radio 仍在运行。无传输时单独补发 `transfer-done`，服务约 6 秒后记录 `stopping: transfer done (quick release)`，约 7 秒后确认 Intel 原生驱动接回。再按客户端顺序连续发 `transfer-done`、`touch`，等待 11 秒仍未归还；随后只发 `transfer-done`，约 7 秒内恢复 `radio=off`、Intel 原生驱动、PnP `OK`。这与客户端发送完成后先发 `TransferDone()`、再发 `Touch()` 的代码顺序一致；后者会清除刚设的快速归还计时。本轮没有修改客户端，也没有测到这两种模式的反向传输。

## 改动与验证方法

- Linux 的 [`iwl_so_trans_cfg`](https://github.com/torvalds/linux/blob/v6.6/drivers/net/wireless/intel/iwlwifi/cfg/ax210.c) 为此传输层指定 200 µs LTR 延迟。[`iwl_set_soc_latency`](https://github.com/torvalds/linux/blob/v6.6/drivers/net/wireless/intel/iwlwifi/fw/init.c) 把枚举值 `1` 编入掩码 `0x0c`，因此命令字段应为 `0x04`，而不是 `1 & 0x0c` 得到的零。本次只为上述设备、子系统和射频组合的 v2 命令更正该值。已对照固件命令表；这不等于已证明它就是停发的原因。
- 使用本次构建的服务和 radio，先保留默认带宽。`WinDropService.exe --status` 应显示 `AX201 (SoF/HR2)`；服务日志应出现 `SoF/HR2: SOC_CONFIGURATION v2, LTR flags 0x00000004`。如 AWDL 发送队列填满，radio 首次遇到时记录实际信道、带宽、队列占用和回收数；单次队满不等于持续停发。

### Channel 149: 20 MHz

从 v2.6.6 起，识别到这个变体后**自动启用**，不用改任何设置。它**不改变信道**，仅在该变体的用户态 radio 已选中信道 149 时把带宽降至 20 MHz，并让 radio 与 AWDL 都不启用 HE80。如需恢复 80 MHz 做对照：停止服务，在 `%ProgramData%
ekodrop\service.json` 设置 `"Ax201SofChannel149Test20MHz": false`，再启动服务；删除该项并重启即恢复自动启用。

Since v2.6.6 this is **on automatically** when this variant is recognized; nothing needs to be set. It selects 20 MHz **only when the radio is already on channel 149**. To compare with 80 MHz, stop the service, set `"Ax201SofChannel149Test20MHz": false` in `%ProgramData%
ekodrop\service.json`, and restart the service; remove the setting and restart to go back to automatic.

之后的版本在信道 44 上同样自动使用 20 MHz：上面的对照里，44 / 80 MHz 也会停发（#478）。同一射频的 `8086:7A70`（`SUBSYS_00748086`）在不同机型上表现不一致：从 v3.1.4 起，未显式设置时 `8086:7A70` 先以 80 MHz 启动（保留部分机型的 80 MHz 兼容性与速率），仅当实际检测到 5 GHz 发送停滞时自动切换并保存为 20 MHz（仍可用 `Ax201SofChannel149Test20MHz` 强制覆盖）。

Later versions use 20 MHz on channel 44 too, where the comparison above also stalled at 80 MHz (#478). Behavior on `8086:7A70` (`SUBSYS_00748086`) varies across laptops: starting with v3.1.4, when unset, `8086:7A70` starts at 80 MHz to preserve compatibility on machines that require it, and automatically switches to (and remembers) 20 MHz only if a 5 GHz TX stall occurs (`Ax201SofChannel149Test20MHz` still overrides both).

做带宽对照时，先关闭高吞吐模式，并保持国家码、信道和联网模式不变。在日志中核对 `listening on channel 149 at 20 MHz` 或默认的 `80 MHz`；每轮至少观察 30 秒，只比较同一轮内 `rx:`、`tx:` 和 `peers` 的变化。不要给普通账户授予锁页权限。
