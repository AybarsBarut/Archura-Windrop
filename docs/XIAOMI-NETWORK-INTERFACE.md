# Xiaomi Share network selection

With this update, Xiaomi Share automatically prefers usable Wi-Fi. No
XiaomiInterface setting is needed. Both the QR receiver and Lyra worker:

1. Prefer Windrop's usable station TAP named `windrop`.
2. Otherwise prefer a usable native Windows Wi-Fi interface.
3. If no Wi-Fi is usable, use the normal ranked LAN, including Ethernet.
   Reselect Wi-Fi when it returns.

Native Wi-Fi is identified by Windows IF_TYPE_IEEE80211, not localized names
or descriptions. Existing private IPv4, VPN and host-only exclusions apply.
DHCP address and prefix changes are followed. Active transfers retain the
existing deferral of network changes. Windows routes, metrics and other
sharing protocols are unchanged.

This requires the follow-Wi-Fi update. Official v3.6.8 only supports manual pins.

## Optional advanced override

Exit Windrop before editing the existing
`%LOCALAPPDATA%\windrop\settings.json` object. Preserve other fields.

| XiaomiInterface | Behavior |
|---|---|
| Absent or `""` | Automatically prefer Wi-Fi, then normal LAN fallback |
| `"@wifi"` | Follow Wi-Fi across takeover/hand-back; wait if Wi-Fi is unavailable |
| An exact name such as `"WLAN"`, `"Wi-Fi"`, `"windrop"` or `"Ethernet"` | Strictly bind that interface; wait if unavailable |

Names and @wifi are case-insensitive and surrounding whitespace is ignored.
With multiple native Wi-Fi adapters the first usable ranked one is selected;
use an exact name if another one is required. An exact pin does not follow a
different name after driver takeover or hand-back.

If a previous version was manually pinned, remove XiaomiInterface or set it
to an empty string once, after upgrading to a build with this update. Do not
use @wifi in v3.6.8: that version treats it as a literal interface name.

## Same-account discovery on Windows

When signed in, the Lyra account worker scans for nearby FCC0 advertisements
alongside mDNS. Keep Bluetooth enabled on both devices and connect the phone
to the selected private LAN. The worker requires a single repeated nearby
candidate. On first discovery the second nearby match starts a two-second
conflict check instead of waiting for a full 30-second scan. A different
matching address cancels the attempt. The scan budget is 90 seconds.
The account hint alone never creates a peer.

The worker checks the notification descriptor (CCCD) before subscribing,
after enabling notifications and after restoring the disabled state. An
initial ATT 0x02 triggers up to two read-only retries with fresh descriptor
discovery, after 150 ms and then 350 ms. If the descriptor remains unreadable
or is already enabled, the worker skips the attempt. After the BLE exchange,
the worker disables notifications and verifies the readback before starting
LAN authentication. A quit request cancels pending device and service
discovery, descriptor reads or the BLE exchange, but still allows cleanup.
If cleanup cannot be confirmed, the worker discards the result. BLE and the
selected LAN must authenticate the same device certificate before the worker
publishes a BLE peer. BLE and mDNS share one entry per IP and port. If mDNS
started the receiver first, the worker checks its authenticated certificate
against the BLE result before enabling maintenance on the existing connection.
The desktop's Everyone mode does not use this BLE path.

Signing out or signing in again restarts the same-account worker. This ends
its transfers and clears its peers and pending offers. Everyone mode and
the separate QR receiver are unaffected by this restart.

An idle, verified receiver checks for the phone's Mi Share service every
5 seconds. A service withdrawal hides the phone without closing the session.
File reception pauses polling. BLE waits up to 15 seconds for LAN takeover
before resuming discovery, and pauses again if LAN takes over during a scan.

For a one-round hardware check, exit the desktop client, set your own phone
to same-account visibility and run this from `rust/` in PowerShell. It starts
the real worker, checks for a BLE peer event and quits without sending or
accepting files.

```powershell
$env:WINDROP_TEST_LYRA_DISCOVERY = '1'
try {
    cargo test --locked -p windrop-xiaomi --test lyra_discovery account_peer -- --ignored --exact --nocapture
} finally { Remove-Item Env:WINDROP_TEST_LYRA_DISCOVERY }
```

To test shutdown instead, replace the environment variable in both places
with `WINDROP_TEST_LYRA_QUIT` and the test name with `quit_during_ble`.
This sends quit during BLE authentication and checks for confirmed restoration
and a clean exit within the host's two-second grace period.

To check LAN maintenance, use `WINDROP_TEST_LYRA_MAINTENANCE` in both
places and run `lan_maintenance` instead of `account_peer`. Wait for the
prompts to turn Mi Share off, then back on with same-account visibility.
The same LAN receiver must hide and restore the same peer.

## 中文

包含本次优化的版本无需手动配置：小米互传自动优先使用 Windrop 接管后的
`windrop` 接口，其次选择 Windows 原生无线接口；没有可用 Wi-Fi 时才使用
有线等局域网。Wi-Fi 恢复、接管或交还后会重新选择，不依赖接口名是否为
`WLAN` 或 `Wi-Fi`，也不写死 IP。正在传输时保留原有延迟切换逻辑。

高级用户仍可设置 XiaomiInterface：`@wifi` 只跟随 Wi-Fi，断开时等待而不退回
有线；填写真实接口名则保持严格绑定。有多张无线网卡时可用接口名指定其中
一张。系统默认路由、跃点和其他互传协议保持原有行为。

之前手动填写过该项的用户，安装含本次优化的版本后，退出程序并删除该项或
设为 `""`，即可进入新的自动模式。官方 v3.6.8 尚不具备本次自动 Wi-Fi 优先
逻辑，也不认识 `@wifi`，不要提前在该版本上清除原有绑定或填写 @wifi。

Windows 同账号模式下，登录小米账号后，Lyra 会同时使用 mDNS 和 BLE 发现设备。
电脑和手机都要打开蓝牙，手机需接入所选网卡所在的局域网。仅当近距离重复匹配的
候选设备唯一时，才会尝试连接。首次发现收到第二次近距离匹配后再观察 2 秒，
如果出现其他匹配地址则放弃本轮，扫描上限为 90 秒。
订阅前读取 CCCD 遇到 ATT 0x02 时，依次等待 150 和 350 毫秒，
每次重新枚举并只读重试。仍不可读或已被订阅时跳过本轮；开启和取消
通知后都要回读确认。BLE 交换结束后先恢复并回读 CCCD，再开始 LAN 认证。
退出时可取消设备连接、服务枚举、订阅前的描述符读取或握手。已开始订阅时仍会尝试清理；
若无法确认恢复，本轮结果作废。
BLE 和 LAN 的设备证书一致且清理成功后，才会发布 BLE 设备。
相同 IP 和端口共用一个条目。如果 mDNS 先启动了接收任务，程序会核对该连接已认证的
设备证书与 BLE 验证结果，匹配后直接在原连接上维护状态。电脑端“所有人”模式不启用此 BLE 流程。

退出小米账号或重新登录会重启同账号模式的 Lyra 进程，结束该进程的传输并清除旧设备和待处理请求。
这一重启不影响“所有人”模式或独立的扫码接收功能。

已验证的接收端空闲时每 5 秒查询一次小米互传服务。手机撤销服务时隐藏设备但保留连接，
接收文件期间暂停查询。BLE 等待 LAN 接管最多 15 秒，超时后恢复发现；如果 LAN 在扫描
期间接管，BLE 会再次暂停。

真机验证请先退出桌面客户端，把自己的手机设为“仅同账号可见”。使用上方 PowerShell
示例验证发现；如需验证互传开关，将两处环境变量名改为 `WINDROP_TEST_LYRA_MAINTENANCE`，
测试名改为 `lan_maintenance`。等终端提示后关闭互传，再等下一条提示重新开启“仅同账号可见”。
测试会检查同一个 LAN 接收任务是否让同一台设备消失并重新出现，不收发文件。
