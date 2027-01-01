# 更新与发布通道

简体中文 · [English](Release-Channels-en)

## 两个通道

| 通道 | 是什么 | 适合谁 |
|---|---|---|
| **稳定版**（GitHub 标为 Latest） | 经过充分验证、锁定发布的版本。当前稳定版为 **`v3.9.4`**（见 [最新稳定版](https://github.com/AybarsBarut/Archura-Windrop/releases/latest)） | 只想稳定使用、不想折腾的人 |
| **预览版**（GitHub 标为 Pre-release） | 修复和新特性合入后即构建发布（如 `v3.3.6`），包含最新修复与网卡适配，也可能引入未暴露的问题 | 等待某个 bug 修复、新网卡支持或愿意帮忙测试的人 |

很多新修复与新网卡适配会先出现在预览版里。如果 issue 里写着“某个版本修好了”，而该版本还处于预览状态，开启「包括预览版」即可第一时间更新。

每个版本的详细改动见 [更新日志](https://github.com/AybarsBarut/Archura-Windrop/blob/main/CHANGELOG.md)，标题中均标明了 Stable / 稳定版 或 Preview / 预览版。

GitHub Releases 页面保留最新的 5 个非稳定版（预览版 / 测试版），稳定版从 `v2.8.0` 起全部保留（已撤回版本除外）；更早版本仍可在 Git 标签中找到。

> **需要旧版 C# WPF 客户端？** `v3.3.4` 起正式版切换为原生 Rust + GPUI 客户端（约 19 MB），如果你需要旧版 WPF 界面或依赖旧版 XAML 主题，可以从 Releases 下载 [`v3.2.0`](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.2.0)。

## 在「关于与更新」里设置

点主窗口左侧栏底部的 **`ⓘ` 关于与更新**，展开 **更新设置**：

- **自动检查更新**：默认开启，关闭后不再后台检查。
- **包括预览版**：默认开启；取消勾选后只接收稳定版。
- **下载来源**：**自动**（先试 GitHub，失败自动切镜像）、**官方源（GitHub）** 或 **镜像源**。GitHub 下载慢时可直接选镜像；镜像只负责分发文件，校验用的 **SHA-256 始终来自 GitHub**。
- **安装后删除安装包**：默认开启，只在安装成功时清理安装包；安装失败或取消时会保留方便重试。

页面顶部还提供 **检查更新** 按钮与当前版本的 **更新内容**，以及官网、GitHub 仓库、Wiki、问题反馈、QQ 群（`1137780084`）、Telegram 频道、许可证与第三方致谢入口。

## 自动更新是怎么工作的

- 启动约一分钟后检查一次新版本，之后每 6 小时检查一次。自动读取 Windows 系统代理；`api.github.com` 不可达或限流时自动回退至网页通道。
- 发现新版本会弹出通知；点 **更新** 后开始下载安装包（`v3.3.6+` 左侧栏与关于页小猫图标会随下载进度动态填充）→ 核对 GitHub 公布的 SHA-256 → 启动安装程序（Windows 请求管理员权限）。
- **不会在你不知情时静默安装。** 点「以后」即可跳过。
- 更新为直接覆盖安装，保留设置、账号、历史记录和插件，无需先卸载旧版；`v3.3+` 覆盖升级旧版时会自动清理遗留的 WPF 文件。

## 自动更新失败怎么办

- **下载慢或中断**：在「更新设置 → 下载来源」里切换到镜像源后重试。
- **提示 API 限流或检查失败**：常见于共享出口 IP 或代理触发 GitHub 限流，稍后再试或直接前往 [Releases](https://github.com/AybarsBarut/Archura-Windrop/releases) 手动下载覆盖安装。
- **首次从旧版升到 `v3.3+` 提示固件下载失败**：`v3.3+` 安装包按本机网卡按需拉取 Wi-Fi 固件，请确保安装时网络畅通。

## 安装包签名

发布版安装程序由 [SignPath Foundation](https://signpath.org) 提供免费代码签名，目前使用 SignPath 测试证书，正式证书签发后自动切换。在此之前 Windows SmartScreen 仍可能提示，点「更多信息 → 仍要运行」即可。所有二进制均由开源仓库自动构建，详见 [代码签名政策](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/CODE-SIGNING.md)。
