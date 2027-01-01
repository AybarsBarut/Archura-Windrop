# Apple ID 与仅限联系人（实验性）

简体中文 · [English](Apple-ID-Contacts-Only-en)

## 为什么需要这个

默认情况下，这台电脑在 AirDrop 里是一个“陌生设备”。这意味着：

- iPhone 只有在 AirDrop 设为 **所有人（10 分钟）** 时才能看到这台电脑；
- 开了 **仅限联系人** 的 iPhone 看不到这台电脑，也不接收你发的文件。

苹果设备判断“是不是联系人”，靠的是一张由 Apple 签发的 AirDrop 证书。Mac 登录 Apple ID 后就有这张证书。windrop 可以帮这台电脑也拿到一张，**让它像你的 Mac 一样**：

- 在你自己的 iPhone 上，电脑像你的 Mac 一样出现；
- 对方 iPhone 开了「仅限联系人」时，只要它的通讯录里有你 Apple ID 的邮箱或手机号，也能看到这台电脑。

不用这个功能也完全可以正常用 AirDrop，只是每次要让对方把 AirDrop 设为「所有人（10 分钟）」。

## 打开方式

1. 在左侧栏打开 **设置 → 账号**，开启顶部的 **Apple ID 与仅限联系人**（实验性）开关。
2. 在「谁可以给我发送」里选 **仅限联系人**。
3. 用下面两种方式之一获得「AirDrop 身份」。

之后也可以直接点主面板顶部的收发状态下拉菜单，在 **接收关闭 / 仅限联系人 / 所有人** 之间切换。

## 方式一：用 Apple ID 登录

点 **用 Apple ID 登录…**，输入 Apple ID（邮箱或手机号）和密码，再输入发到你苹果设备或手机上的 6 位验证码。

- windrop 会像 Mac 一样向 Apple 申请 AirDrop 证书，之后自动续期，并读取你的 iCloud 通讯录。
- 登录完成后，也可以再点 **导入通讯录（.vcf）…** 补充或更新联系人列表。
- **第一次登录**会从 Apple 下载 iCloud for Windows 的一个组件（约 160 MB，只下载一次，不会安装 iCloud），需要几分钟。
- **密码只用一次、不保存**；登录会话用 Windows 加密保存在本机。Apple ID 和密码只发给 Apple。
- 登录部分基于 WirDrop（MIT）。

### Apple ID Plus（v3.3.5+，可选，用于硬件安全密钥）

如果你的 Apple ID 开启了**硬件安全密钥（FIDO）**，常规登录会被 Apple 拒绝。从 `v3.3.5` 起，可以选用内置的 **Apple ID Plus** 账户模块（[#541](https://github.com/AybarsBarut/Archura-Windrop/issues/541)，详见 [Apple ID Plus 使用指南](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/APPLE-ID-PLUS.md)）：

1. 在 **设置 → 插件 → 账号** 中选中内置的 **Apple ID Plus** 并应用更改。
2. 回到 **设置 → 账号** 的 Apple ID 设置中，**手动开启 Apple ID Plus** 后再登录。

仅安装插件不会自动改变登录方式。使用标准登录时，可关闭 Plus 开关；若已启用 TPM 保护，请先退出受保护的 Apple ID，再关闭或移除 Plus。

### 登录失败常见原因

| 提示 / 现象 | 原因和办法 |
|---|---|
| 提到 **高级数据保护（ADP）** 或 FIDO / 硬件安全密钥（错误 `-22410`） | Apple 的传统登录协议在这种账号上会直接拒绝。开启硬件安全密钥的账号可在 `v3.3.5+` 尝试可选的 **Apple ID Plus**，或改用「从 Mac 导入」（[#98](https://github.com/AybarsBarut/Archura-Windrop/issues/98)；安全密钥支持见 [#89](https://github.com/AybarsBarut/Archura-Windrop/issues/89)） |
| 「Apple 不接受这个账号用 iCloud for Windows 7.21 的组件登录」 | 这是目前的已知限制。暂时可以用「从 Mac 导入证书」，或者把接收设为「所有人」 |
| 「AOSKit.dll 被换成了新版 iCloud 的 64 位文件」 | 删除 `%LOCALAPPDATA%\WirDrop\icloud` 文件夹后重新登录，会自动重新下载 |
| 没开高级数据保护，也报 `-22410` | 可能是电脑上旧版 iTunes / iCloud 留下的数据造成的。新版会自动把它移到备份并重试，请先升级（[#244](https://github.com/AybarsBarut/Archura-Windrop/issues/244)） |
| HTTP 503、HTTP 401，或填过自定义请求头后报 `-22410` | 看「登录请求头（高级）」：Client Info 和 User-Agent 必须对应同一个 macOS 版本。不确定就把两项都清空，用默认值再试 |
| 选择短信验证码登录时报 `HTTP 405` | 旧版使用了已废弃的短信验证接口，v3.1.1 已切换到 Apple 当前接口；如果短信仍无法发送，会自动回退到苹果设备验证码（[#421](https://github.com/AybarsBarut/Archura-Windrop/issues/421)） |
| 等待证书时网络断了一下 | 会自动每 15 秒重试，最多再试 4 次（[#155](https://github.com/AybarsBarut/Archura-Windrop/issues/155)） |
| 其他失败 | 设置 → 账号 → **导出登录日志…**，日志已脱敏，附到 issue 里（见 [反馈问题](Diagnostics-and-Feedback)） |

## 方式二：从 Mac 导入证书

适合有一台登录了你 Apple ID 的 Mac 的用户，或者 Apple ID 登录走不通的时候。

1. 在 Mac 上用 seemoo-lab 的 [airdrop-keychain-extractor](https://github.com/seemoo-lab/airdrop-keychain-extractor) 导出 `certificate.pem`、`key.pem`、`validation_record.cms`（需要临时部分关闭 SIP）。
2. 在 **设置 → 账号** 中点 **从 Mac 导入证书…**，选中这三个文件所在的文件夹，也可以同时选一个 `.vcf` 通讯录。如果 `key.pem` 已加密（提取器导出时会让你设置密码），界面会自动弹出密码输入框以便解密导入。
3. 以后想补充或更新通讯录，点 **导入通讯录（.vcf）…**。用 Apple ID 登录的也可以导入。
4. 证书过期后需要重新导出。

导入时会检查私钥是否属于这张证书、证书是否过期、记录里有没有邮箱或手机号哈希；任何一项失败都会保留原来的身份。`key.pem` 可以是 OpenSSL 传统加密格式（提取器写出的就是这种）或 PKCS#8。

## 需要知道的限制

- 这是**实验性功能**。Apple 调整登录服务时，登录可能暂时失效。
- 接收端的「仅限联系人」过滤只读对方的确认记录、不校验 Apple 签名，**只是过滤，不是身份证明**。
- 「自动同意接收」里的 **仅限联系人** 档位（自己的设备和通讯录里的人免询问）也需要先有身份。
- 想删除身份：设置 → 账号 → **退出 / 删除身份**，之后只能用「所有人」。
- 关闭顶部的实验性开关时，只用「所有人」，已有的身份保留但不使用。
