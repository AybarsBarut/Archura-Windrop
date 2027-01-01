# Privacy / 隐私说明

**windrop does not automatically upload diagnostics.** It does not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it. The connections it can make are listed below.

**windrop 不会自动上传诊断数据。** 除非用户（或安装、操作它的人）明确要求，它不会把任何信息发送到其他联网系统。它可能建立的所有连接全部列在下面。

## Bug 反馈 / Bug reports
仅在反馈窗口点击确认提交时，描述、选填联系邮箱、必传的结构化诊断（包括设备和驱动、传输事件、错误分类）和选定的截图才会通过 HTTPS 发送到官网 Cloudflare 服务（github.com/AybarsBarut/Archura-Windrop；弱网备用 github.com/AybarsBarut/Archura-Windrop），供 GitHub 白名单维护者使用。提交前请预览日志并遮挡敏感内容。反馈系统不调用 AI 模型。D1 反馈有效期 90 天，私有 R2 截图 30 天；过期后停止提供访问，按请求清理数据库。请私下保存查询链接，持有人可查状态和公开回复。管理者可导出副本，导出不受服务端过期控制。

Only explicit submission sends your text, optional email, required structured diagnostics (hardware, drivers, transfer events and error categories) and selected images over HTTPS to our Cloudflare service (github.com/AybarsBarut/Archura-Windrop, secondary origin github.com/AybarsBarut/Archura-Windrop) for allowlisted maintainers. Inspect logs and hide sensitive details first. The feedback service does not use AI. Reports expire in 90 days and private images in 30; expired records are inaccessible and database cleanup runs on requests. Keep the receipt private: its holder can see status and public replies. Maintainer exports are outside server retention controls.

## English

| What | When | Where it goes | What is sent |
|---|---|---|---|
| AirDrop | You turn on receiving, or send a file | Apple devices next to you, over Wi-Fi (AWDL) and Bluetooth | What AirDrop needs: your device name, and the files/links you choose to send |
| OPPO Share | Only when you turn it on in Settings | OPPO / OnePlus / realme phones on your own Wi-Fi network | Your device name, and the files you choose to send |
| Xiaomi Share | Only when you turn it on in Settings | Xiaomi / HyperOS devices on your own network (plus Xiaomi account authentication only if you choose QR account login for native Lyra sharing) | Your device name and files; account login communicates with Xiaomi auth endpoints only when you explicitly scan to sign in |
| Google Quick Share | Only when you turn it on in Settings | Android Quick Share devices on your own network (mDNS + LAN / BLE) | Your device name, pairing confirmation, and the files/links you choose to send |
| Huawei Share (experimental) | Only when you turn it on in Settings | Huawei / HarmonyOS devices on your own network (CoAP + LAN) | Your device name and the files you choose to send |
| LocalSend v2 | Only when you turn it on in Settings | Devices running LocalSend on your own network (UDP multicast 224.0.0.167 and HTTPS on port 53317) | Your device name, and the files/links you choose to send |
| On-demand Wi-Fi firmware (`v3.3+`) | During installation, only if the firmware for your detected Wi-Fi card is not already cached locally | Official release / firmware download mirrors verified against SHA-256 checksums | A normal HTTPS download of the firmware file for your card; no personal data |
| Update check | On by default; turn off in *About & Updates → Update settings* | GitHub (`api.github.com`, `github.com`), or configured update mirrors when GitHub is unreachable | A normal HTTPS request for the release list; installers are verified by GitHub SHA-256; no personal data |
| Module store | Only when you open *Settings → Store*, open *Settings → Plugins* with third-party modules installed (to check for updates), install/update a module, or add a source | GitHub (`raw.githubusercontent.com`, `github.com`, `api.github.com` for sources you add), or update mirrors when GitHub does not answer | Requests for the signed module catalog and packages you install; no personal data. **Submit to the store** only opens a GitHub page in your browser |
| Third-party modules | Only modules you install | What the module itself contacts. It runs in a Windows sandbox (AppContainer): no network unless its permissions grant local network or internet, and no files beyond its own folder, the save folder (if it receives files), folders you pick for it, and files you send with it. With permission it can also read clipboard text, use Bluetooth/Wi-Fi, and talk to local programs | Decided by the module; windrop displays its permissions and ports before installing |
| Contacts Only with Apple ID & Apple ID Plus | Only when you sign in with your Apple ID (or enable the optional Apple ID Plus security-key module) | Apple (`gsa.apple.com` and related Apple sign-in services); Apple's iCloud for Windows component is downloaded once from `apple.com` | Your Apple ID credentials go to Apple only, just as in Apple's own apps. Credentials and certificates stay on this PC |
| Link previews | When you receive a web link (`.url` / `.webloc`) by AirDrop | The site in that link (for example YouTube or Bilibili / `b23.tv`) | A size-bounded HTTPS request for the page's title and thumbnail |
| Wi-Fi web sign-in | You click **Open sign-in page** in the Wi-Fi panel | Your browser opens `http://www.msftconnecttest.com/redirect` | An HTTP request from your browser that the network can redirect to its sign-in page |
| DNS check | Concurrent mode, only when DNS servers other than the router's are set on the windrop adapter or were set before | Those DNS servers and the router's | A DNS lookup of `www.msftconnecttest.com`, the name Windows itself uses to test connectivity |
| Wi-Fi | Concurrent mode | The Wi-Fi network you choose | Normal network traffic |

The **diagnostic report** (*About & Updates → Generate diagnostic report* or Start menu → *windrop - diagnostic report*) is generated locally on your PC and never uploaded by windrop. It replaces SSIDs, MAC and IP addresses, and user/computer names with placeholders; you decide whether to share it.

Logs stay on your PC (`C:\ProgramData\windrop`, `%LocalAppData%\windrop`). Uninstalling removes windrop and restores Windows' own Wi-Fi driver.

## 中文

| 内容 | 什么时候 | 发往哪里 | 发送什么 |
|---|---|---|---|
| AirDrop | 你打开接收或发送文件时 | 身边的苹果设备（Wi-Fi AWDL 和蓝牙） | AirDrop 必需的信息：设备名，以及你选择发送的文件或链接 |
| OPPO 互传 | 只在你在设置里打开后 | 同一 Wi-Fi 下的 OPPO / 一加 / 真我手机 | 设备名，以及你选择发送的文件 |
| 小米互传 | 只在你在设置里打开后 | 同一局域网内的小米 / 澎湃 OS 设备（仅当你主动扫码登录小米账号启用原生 Lyra 互传时访问小米认证接口） | 设备名与文件；账号登录仅在你主动扫码授权时与小米认证服务端通信 |
| Google Quick Share | 只在你在设置里打开后 | 同一局域网内支持 Quick Share 的安卓设备（mDNS + 局域网 / BLE） | 设备名、配对确认信息及你选择发送的文件或链接 |
| 华为分享（实验性） | 只在你在设置里打开后 | 同一局域网内的华为 / 鸿蒙设备（CoAP + 局域网） | 设备名与你选择发送的文件 |
| LocalSend v2 | 只在你在设置里打开后 | 同一网络里运行 LocalSend 的设备（UDP 组播 224.0.0.167、HTTPS 53317 端口） | 设备名，以及你选择发送的文件或链接 |
| 按需下载 Wi-Fi 固件（`v3.3+`） | 仅在安装阶段且本机未缓存当前网卡固件时 | 官方发布源 / 镜像（下载后做 SHA-256 校验） | 普通 HTTPS 固件下载请求，不含个人信息 |
| 检查更新 | 默认开启，可在 *关于与更新 → 更新设置* 关闭 | GitHub（`api.github.com`、`github.com`），不可达时回退镜像 | 普通 HTTPS 版本列表请求，安装包校验 GitHub SHA-256，不含个人信息 |
| 模块商店 | 只在你打开 *设置 → 商店*、装有第三方模块时打开 *设置 → 插件*（检查更新）、安装或更新模块、添加来源时 | GitHub（`raw.githubusercontent.com`、`github.com`，自定义来源还会访问 `api.github.com`），不可达时走更新镜像 | 读取签名模块目录和下载你安装的模块，不含个人信息。「上传到商店」只是在浏览器打开 GitHub 页面 |
| 第三方模块 | 只有你安装的模块 | 模块自己连接的地址。运行在 Windows 沙盒（AppContainer）中：未授权就不能联网，只能访问自身目录、保存目录（收文件时）、你选择的文件夹和待发送文件。经你允许可读取剪贴板文字、使用蓝牙 / Wi-Fi 或连接本机程序 | 由模块决定；安装前 windrop 会清晰列出其权限与端口 |
| 仅限联系人 / Apple ID 与 Apple ID Plus | 只在你登录 Apple ID 或显式启用可选的 Apple ID Plus 安全密钥模块时 | Apple（`gsa.apple.com` 等 Apple 登录服务）；首次标准登录会从 `apple.com` 下载一次 Apple 官方 iCloud for Windows 组件 | 账号凭据只发给 Apple，与 Apple 自家应用一致；凭据与证书仅保存在本机 |
| 链接预览 | 通过 AirDrop 收到网页链接（`.url` / `.webloc`）时 | 该链接所在网站（例如 YouTube、哔哩哔哩 / `b23.tv`） | 受大小上限约束的 HTTPS 请求，仅获取页面标题和封面缩略图 |
| Wi-Fi 网页登录 | 你在 Wi-Fi 面板点击 **打开登录页** 时 | 浏览器打开 `http://www.msftconnecttest.com/redirect` | 浏览器发出 HTTP 请求，所在网络可将其重定向至认证登录页 |
| DNS 检查 | 并发模式下，只在 windrop 网卡设置了（或之前设置过）路由器以外的 DNS 时 | 这些 DNS 服务器和路由器给的 DNS | 查询 `www.msftconnecttest.com`（Windows 自身用于联网检测的域名） |
| Wi-Fi | 并发模式 | 你选择连接的 Wi-Fi 网络 | 正常的上网流量 |

**诊断报告**（*关于与更新 → 生成诊断报告* 或 开始菜单 → *windrop - diagnostic report*）在本机生成，windrop 不会自动上传。SSID、MAC、IP 地址和用户名、计算机名都会替换成占位符，是否分享完全由你决定。

日志只保存在本机（`C:\ProgramData\windrop`、`%LocalAppData%\windrop`）。卸载会移除 windrop 并恢复 Windows 自带的 Wi-Fi 驱动。
