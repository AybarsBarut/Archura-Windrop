# windrop 文件类型、链接与剪贴板支持清单

[English](FILE-TYPES.md) · 简体中文 · [返回 README](readme/README.zh-CN.md)

本清单说明发送端与接收端对文件系统对象、网页链接和剪贴板的处理规则（基于 Rust 传输层 `windrop-transfer` / `windrop-airdrop` 与 GPUI 客户端）。判断依据是选中的**文件系统对象**，而非扩展名黑名单。

## 结论

引擎接受所有**普通文件**，没有扩展名黑名单。UTI 映射表只用于告诉苹果接收端这个文件对应哪种 Apple UTI；未知扩展名统一回退到 `public.data`，仍然可以正常发送。

会被拒绝的文件系统对象只有以下几类，外加一条发送层的同名冲突规则：

| 被拒绝的对象 | 典型例子 | 结果 | 客户端提示 |
|---|---|---|---|
| 文件夹、包或 bundle | 任意目录、`.app`、`.pvt`、`.photoslibrary`、`.rtfd`、`.bundle`、`.framework`、`.plugin`、`.kext`、`.xcodeproj`、`.xcworkspace`、`.playground`、`.dSYM`、`.xcassets`、`.lproj`、目录形态的 `.pkg` | `not_a_file` | 不能直接发送文件夹 |
| 通过 junction 或目录符号链接到达的目录 | `dir-junction` | `not_a_file` | 同上 |
| 已删除、已移动或不存在的路径 | 被删掉的下载文件、改名后的文件、不可用的网络路径 | `not_a_file` | 不能发送该文件 |
| 非普通文件系统对象 | `\\.\NUL`、`CON`、`NUL`、`COM1`、`LPT1`、`\\.\pipe\…`、备用数据流 `file.txt:stream`、含 NUL 字符的非法路径 | `not_a_file` | 不能发送该文件 |
| 两个待发送文件基名相同（不区分大小写） | `a\same.txt` + `b\same.txt` | `same_name` | 不能一起发送同名文件 |

最后一条是名字冲突，不是文件类型限制。目录形态的包在 Windows 上表现为目录，不能作为单个项目直接发送；**平铺的** `.pkg`、`.zip`、`.dmg`、`.iso` 是普通文件，可以正常发送。

## 可以发送的对象

以下对象均可正常发送：

- 已知扩展名、未知扩展名、无扩展名的普通文件；
- 空文件、只读文件、隐藏文件、系统文件；
- Windows 快捷方式 `.lnk`（作为普通文件发送）；
- 长路径文件（实测 337+ 字符）；
- ZIP 及其他压缩包、常规文档、图片、音频、视频、安装包和磁盘镜像；
- 指向普通文件的符号链接（按目标文件内容发送，不保留链接本身）；
- **网页链接与快捷方式**：支持直接发送 HTTP / HTTPS 网址，也支持拖入 `.url` / `.webloc` 网页快捷方式并通过 AirDrop、LocalSend、Quick Share 以原生网页链接发送（接收端可直接打开，通知卡片支持抓取哔哩哔哩 / YouTube 标题与封面）；
- **剪贴板内容（`Ctrl+V` 或点「粘贴」）**：支持粘贴文件列表、截图 / 位图图像、网页链接和纯文本；
- **浏览器拖入的缓存虚拟图片**：直接从浏览器页面拖拽图片到主面板时，会自动解析并转为可发送的临时文件。

常见扩展名对应的 Apple UTI 提示表：

| 扩展名 | UTI |
|---|---|
| `.jpg`、`.jpeg` | `public.jpeg` |
| `.png` | `public.png` |
| `.heic` | `public.heic` |
| `.gif` | `com.compuserve.gif` |
| `.mov` | `com.apple.quicktime-movie` |
| `.mp4` | `public.mpeg-4` |
| `.m4v` | `com.apple.m4v-video` |
| `.mp3` | `public.mp3` |
| `.pdf` | `com.adobe.pdf` |
| `.txt` | `public.plain-text` |
| `.zip` | `public.zip-archive` |
| 其他扩展名 | `public.data` |

`public.data` 仍然可以传过去。iOS 可能只提供保存而不直接预览，或需要交由对应 App 打开；这是接收端体验差异，并非发送端限制。

## 接收端整理与剪贴板行为

- **按文件类型自动归类**：在 **设置 → 常规** 开启「按文件类型分类」后，收到的文件会按图片、视频、音频、文档、压缩包等自动分到对应子目录。
- **媒体格式与原图**：可在设置中选择兼容格式（JPEG / H.264）或原始格式（HEIC / HEVC），并可开启 HEIC / Live Photo 自动伴生 JPG 副本。
- **纯文本与备忘录**：通过 AirDrop 收到的纯文本与 Apple 备忘录会自动写入 Windows 剪贴板，方便直接粘贴。
- **保留文件修改时间**：可在设置中勾选保留原文件的修改时间戳。

## 权限和占用

类型检查阶段不会提前打开文件。因权限不足或被其他程序独占锁定的文件会在发送时以 `unreadable` 失败，客户端会给出统一的权限或占用提示，不会悄悄跳过。
