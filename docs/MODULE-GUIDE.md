# 模块制作指南 / Module guide

[中文](#中文) · [English](#english) · 完整规范 / full reference: [PLUGINS.md](PLUGINS.md)

---

## 中文

windrop 的核心是 AirDrop。其余功能都是**模块**：windrop 自带的（Quick Share、华为互传、LocalSend…）和别人写的，用的是**同一个 `plugin.json` 格式**。这份指南带你从示例开始，写一个第三方模块，在本机调试，然后上架到商店。

### 1. 模块是什么

- 一个文件夹，根目录有 `plugin.json`（清单）和一个入口程序（`.exe`）。
- 打包后是一个 `.windropplugin` 文件（其实就是 zip）。
- windrop 启动它，用**一行一个 JSON** 的方式和它说话（stdin 发命令、stdout 收事件）。
- 它能做什么，由清单里的 `permissions` 决定，windrop 会强制执行：没声明的事件会被丢掉，没声明的调用会被拒绝。

### 2. 从示例开始

在仓库根目录编译 Rust 示例（不提供脚本解释器）：

```powershell
cargo build --locked --manifest-path rust/Cargo.toml -p windrop-transfer --example folder-drop
Copy-Item rust/target/debug/examples/folder-drop.exe docs/plugins/folder-drop/ -Force
```

复制 [`docs/plugins/folder-drop`](plugins/folder-drop) 到一个新文件夹。这个示例不需要网络：

- 发送：把文件复制到「发件箱」文件夹；
- 接收：放进「收件箱」的文件会作为接收请求出现；
- 演示了 settings 段（一个开关、一个文件夹选择）和 `notify` 调用。

改 `plugin.json` 里的 `id`（例如 `com.yourname.myshare`，`org.windrop.` 开头的留给官方）、`name`、`description`、`publisher`。

### 3. 写清单

```json
{
  "api": 2,
  "id": "com.yourname.myshare",
  "name": { "en": "My Share", "zh": "我的互传" },
  "description": { "en": "…", "zh": "…" },
  "version": "1.0.0",
  "kind": "transport",
  "category": "protocol",
  "minWindrop": "2.7.4",
  "entry": { "type": "exe", "program": "folder-drop.exe" },
  "permissions": ["lan", "send-files", "receive-files", "notify"],
  "firewall": ["tcp:49152-49160"],
  "settings": [
    { "key": "port", "type": "number", "label": { "en": "Port", "zh": "端口" }, "default": 49152, "min": 1024, "max": 65535 }
  ],
  "publisher": "Your name",
  "homepage": "https://github.com/yourname/myshare"
}
```

- `"api": 2` 或 `"api": 3` 必须写，商店只收 api 2 / 3（`api 3` 需 `"minWindrop": "3.0.0"` 及以上，额外支持 `"kind": "integration"`、`capabilities` 与 `service-state` / `send-urls` / `network-events`）。
- `category` 是 `protocol` 的模块会出现在「设置 → 互传与中继」里，和 Quick Share、LocalSend 放在一起，带开关和它自己的设置；其他分类的设置显示在「设置 → 插件」里它的条目下面。
- 只申请你真正需要的权限，用户安装前会看到每一项：

| 权限 | 作用 |
|---|---|
| `lan` | 为 `firewall` 里的端口开本地网络的入站规则 |
| `send-files` | 显示设备、接收用户发出的文件 |
| `receive-files` | 请求把文件存到电脑上 |
| `notify` | 显示通知（最多每 3 秒一条） |
| `open-url` | 打开 http/https 链接（每次都会问用户） |
| `clipboard` | 往剪贴板写文字（windrop 会告诉用户） |
| `internet` | 访问互联网（不申请就只有本地网络，甚至没有网络） |
| `bluetooth` | 使用蓝牙：扫描和发送低功耗广播、GATT 连接读写、做 GATT 服务端、RFCOMM（经典蓝牙）收发 |
| `wifi` | 用 Windows 的 Wi-Fi 接口（`Windows.Devices.WiFi`）查看和切换网络 |
| `local-apps` | 通过 `127.0.0.1` 连接这台电脑上的其他程序 |
| `clipboard-read` | 读取剪贴板里的文字（`read_clipboard`） |
| `dialog` | 弹出窗口：显示文字、最多三个按钮、一个输入框（`show_dialog`） |
| `ui-bar` | 在主面板顶部显示状态与快捷操作条（`set_bar`，需 `api: 3`） |
| `ui-menu` | 在托盘菜单（最多 3 项）和自身设备右键菜单（最多 4 项）中添加入口（`set_menu`，需 `api: 3`） |

点击操作条按钮或菜单项时，windrop 会往 stdin 发 `{"do": "ui_action", "source": "bar"|"tray"|"peer", "id": "…"}`（设备菜单还带 `"peer"`），模块随即执行动作或弹 `show_dialog`。详见 [PLUGINS.md](PLUGINS.md#interactive-bar-and-menus)。

`bluetooth`、`wifi`、`local-apps`、`clipboard-read` 需要 windrop 2.8.0，`dialog` 需要 2.8.6，清单里的 `minWindrop` 要写到对应版本。除了收发文件、`lan` 和 `local-apps`，其余权限用户装完后都可以在「设置 → 插件」里逐项关掉，所以调用被拒绝时（`permission: …`）模块要能继续工作。

**弹窗**：窗口由 windrop 绘制，顶部固定显示模块名。例如请用户输入配对码：

```json
{"call": "show_dialog", "seq": 7, "title": "和 Pixel 9 配对？", "text": "输入手机上显示的配对码。", "buttons": ["取消", "配对"], "input": {"label": "配对码", "maxLength": 6}}
```

用户点了按钮才会收到回复：`{"do": "reply", "seq": 7, "ok": true, "button": 1, "text": "482913"}`，`button` 从 0 数起。用户直接关掉窗口时是 `"ok": false, "error": "closed"`，之后 30 秒内不能再弹。同一时间只能开一个。全部规则见 [PLUGINS.md](PLUGINS.md#dialogs)。

**蓝牙**：沙盒里不能直接用蓝牙，由 windrop 代为执行，模块不用装任何蓝牙库。例如扫描、连接一台设备、读一个特征值（每行一个 JSON，写到 stdout）：

```json
{"call": "ble_scan", "seq": 1, "on": true}
{"call": "gatt_connect", "seq": 2, "address": "0A:1B:2C:3D:4E:5F", "addressType": "random", "service": "fff0"}
{"call": "gatt_read", "seq": 3, "conn": 1, "handle": 12}
```

扫描到的设备从 stdin 送来：`{"do": "ble", "address": "…", "addressType": "random", "rssi": -50, …}`。连接成功的回复里有 `conn` 和各个特征的 `handle`，读到的内容在回复的 `data` 里（十六进制）。全部调用和消息见 [PLUGINS.md](PLUGINS.md#bluetooth)。

**沙盒**：第三方模块都跑在 Windows 的 AppContainer 沙盒里。它只能写自己的 `--data` 文件夹、保存目录（申请了 `receive-files` 时）和用户在它的「文件夹」设置里选的文件夹；网络按权限给：收发文件或 `lan` 给本地网络，`internet` 给互联网。所以别在代码里假设能读写用户目录，数据都放 `--data`。详见 [PLUGINS.md](PLUGINS.md#the-sandbox)。

### 4. settings：让模块出现在设置里

在清单里声明选项，windrop 负责画界面、保存值，模块不用自己做界面。支持 `switch`（开关）、`text`（文本）、`number`（数字）、`choice`（下拉）、`folder`（文件夹）、`secret`（密码 / 令牌）。

模块启动后收到的**第一行**就是设置：

```json
{"do": "config", "values": {"port": 49152}}
```

用户改了设置，windrop 会重启模块，所以只需要在启动时读一次。设置按模块分文件保存在 `%LocalAppData%\windrop\module-settings\` 下；`secret` 类型显示为密码框，用 Windows 当前用户加密（DPAPI）保存，模块在 `config` 里拿到的是明文。

获得 `ui-bar` 或 `ui-menu` 权限的 API 3 模块还会在 `config` 顶层收到 `locale`（如 `en`、`zh`、`zh-Hant`）。自动模式会解析为实际界面语言。用户切换语言时，模块会收到 `{"do":"locale","locale":"en"}`，此时请刷新界面。旧版宿主可能不提供此字段。

### 5. 和 windrop 通信

启动参数：`--address`（本机局域网 IPv4）`--name`（设备名）`--folder`（保存位置）`--prefix`（子网前缀）`--data`（模块自己的数据文件夹）。

windrop 发给模块（stdin）：`config`、`look`、`send`、`answer`、`cancel`、`reply`、`quit`。
模块发给 windrop（stdout）：

- 事件：`peer` / `peer_gone` / `send`（要 `send-files`），`asked` / `incoming` / `stored` / `lost`（要 `receive-files`）；
- 调用：`{"call": "notify", "seq": 1, "title": "…", "text": "…"}`，windrop 回 `{"do": "reply", "seq": 1, "ok": true}`。

两个容易弄错的地方：

- **后台也要能被发现**：模块一直在后台运行，关掉所有窗口也一样。`look` 只表示要不要搜索**别的设备**（关掉面板约 90 秒后变成 `false`）。让**这台电脑**被发现的部分（mDNS、UDP 广播、`ble_advertise`、监听端口）在模块启动时就打开，不要跟着 `look` 开关，否则只有开着主界面才能被搜到。
- **接收文件的弹窗**：发 `asked` 事件，windrop 就会弹出带「接受 / 拒绝」的通知，结果从 `answer` 传回。`notify` 和 `show_dialog` 弹的不是它。第三方模块没有「总是接受」，因为发送方的名字可以冒充。

日志写到 stderr，会进 windrop 的日志（engine.log），前面带模块 id。每个字段的含义见 [PLUGINS.md](PLUGINS.md#the-bridge-protocol)。

### 6. 在本机调试

1. 打包：

   ```powershell
   powershell -File scripts\pack-plugin.ps1 你的模块文件夹 -Out build\plugins
   ```

2. 安装：双击生成的 `.windropplugin`，或「设置 → 商店 → 从文件安装…」。本地安装**不需要审核**，格式正确就能装，会标「未审核」。
3. 看日志：`%LocalAppData%\windrop\engine.log`，搜你的模块 id。被拒绝的调用会在 `reply` 里带原因（例如 `permission: notify`）。通知弹不出来时搜 `notification:`，后面写着原因；`notify` 的 `reply` 也会带 `not shown: …`。
4. 改了代码就重新打包、再装一次（会覆盖旧版本）。

### 7. 上架到商店

官方商店是 [`windrop-store`](https://github.com/AybarsBarut/Archura-Windrop) 仓库，**维护者审核通过才会上架**，上架的模块显示「已审核」。三种提交方式：

1. **直接提交源码**：在 `windrop-store` 里新建 `plugins/<id>/` 放模块文件夹，提 PR。
2. **映射你自己的仓库**：模块放在你自己的仓库（根目录 `plugin.json`，Release 里放 `.windropplugin`），在 `windrop-store` 里加 `mappings/<id>.json`：

   ```json
   { "repo": "yourname/myshare", "tag": "v1.0.0", "asset": "com.yourname.myshare-1.0.0.windropplugin", "sha256": "…" }
   ```

   每个新版本再提一次 PR，所以每个版本都经过审核。
3. **从 App 上传**：「设置 → 商店 → 上传到商店…」，选模块的 `plugin.json` 或 `.windropplugin`。App 会检查、打包，打开商店的提交页面并填好 id、版本和 SHA-256，你把文件拖进去提交。商店的 CI 会把它变成 PR。

**主题**也上架到同一个商店：在 `windrop-store` 里新建 `themes/<id>/`，放 `<id>.windroptheme` 和一张 `preview.png`（不超过 2 MB），提 PR；提交前先用 `windrop.exe --validate-theme` 检查。详见 [THEMES.md](THEMES.md#sharing-a-theme-in-the-store)。

### 8. 不上架也能分享

你的模块仓库本身就能用：别人在「设置 → 商店 → 模块来源」里填 `yourname/myshare` 就能看到并安装（显示「来源：yourname/myshare · 未审核」）。仓库根目录放 `index.json` 的话，一个仓库可以提供多个模块，格式见 [PLUGINS.md](PLUGINS.md#indexjson)。

### 9. 给 windrop 新增自带模块（维护者）

1. 在 [`app/client/modules`](../app/client/modules) 新建 `<名字>/plugin.json`，写 `"builtin": true`、`"module"`、`"files"`（它独有的安装目录顶层文件）；名称和说明可以用 `"@store.item.xxx"` 引用界面文案。
2. 在 `Modules.cs` 加常量并放进 `Modules.All`，在 `installer/install.ps1` 的 `$NekoModules` 加同名条目。
3. `windrop.exe --plugin-selftest` 会检查每个模块都有清单、文件列表一致。

---

## English

windrop's core is AirDrop. Everything else is a **module**: windrop's own (Quick Share, Huawei Share, LocalSend…) and other people's use **the same `plugin.json` format**. This guide takes you from the sample to a module of your own, debugged on your PC and listed in the store.

### 1. What a module is

- A folder with `plugin.json` (the manifest) and an entry program (an `.exe`) at its root.
- Packed, it is a `.windropplugin` file (a zip).
- windrop starts it and talks to it in **JSON lines** (commands on stdin, events on stdout).
- What it may do is set by `permissions` in the manifest, and windrop enforces them: undeclared events are dropped, undeclared calls refused.

### 2. Start from the sample

Build the Rust example from the repository root:

```powershell
cargo build --locked --manifest-path rust/Cargo.toml -p windrop-transfer --example folder-drop
Copy-Item rust/target/debug/examples/folder-drop.exe docs/plugins/folder-drop/ -Force
```

Copy [`docs/plugins/folder-drop`](plugins/folder-drop). It needs no network: sending copies files into an outbox folder, files put into an inbox folder arrive as requests, and it shows a settings section (a switch and a folder) and the `notify` call. Change `id` (for example `com.yourname.myshare`; `org.windrop.` is reserved), `name`, `description` and `publisher`.

### 3. The manifest

See the example in the Chinese section above or in [PLUGINS.md](PLUGINS.md#pluginjson). `"api": 2` or `"api": 3` is required for the store (`api 3` needs `"minWindrop": "3.0.0"` or later and adds `"kind": "integration"`, `capabilities`, and `service-state` / `send-urls` / `network-events`). A `protocol` module shows in **Settings → Sharing & relay** beside Quick Share and LocalSend, with its switch and settings; other categories show their settings under their entry in **Settings → Plugins**. Ask only for the permissions you need; users see each one before installing: `lan` (firewall rules for your ports), `send-files`, `receive-files`, `notify`, `open-url` (the user agrees each time), `clipboard` (windrop tells the user), `internet` (without it, the local network at most).

**More permissions (windrop 2.8.0):** `bluetooth` (BLE scans and advertisements, GATT client and server, RFCOMM, all through windrop, so a module needs no Bluetooth library; [calls](PLUGINS.md#bluetooth)), `wifi`, `local-apps` (programs on this PC over `127.0.0.1`) and `clipboard-read`. Set `"minWindrop": "2.8.0"`. From 2.8.6, `dialog` shows a window with your text, up to three buttons and a text box ([`show_dialog`](PLUGINS.md#dialogs)). Users can turn most permissions off later, so handle a refused call. Details: [PLUGINS.md](PLUGINS.md#permissions).

**Sandbox:** every third-party module runs in a Windows AppContainer. It may write only its `--data` folder, the save folder (with `receive-files`) and folders the user picked in its `folder` settings; the network follows its permissions (file transfer or `lan`: local network; `internet`: the internet). Keep your files in `--data`. Details: [PLUGINS.md](PLUGINS.md#the-sandbox).

### 4. Settings

Declare options and windrop draws them and keeps the values: `switch`, `text`, `number`, `choice`, `folder`, `secret`. The **first line** your module reads is `{"do": "config", "values": {…}}`. A change restarts the module, so read it once at start. Values are kept in one file per module under `%LocalAppData%\windrop\module-settings\`; a `secret` shows as a password box and is stored encrypted for the Windows user (DPAPI), and the module gets it in plain text in `config`.

API 3 modules with `ui-bar` or `ui-menu` permission also receive a top-level `locale` in `config` (e.g. `en`, `zh`, `zh-Hant`). Automatic mode resolves to the actual UI language. Refresh your UI on `{"do":"locale","locale":"en"}` when the user changes language. Older hosts may omit the field.

### 5. Talking to windrop

Arguments: `--address`, `--name`, `--folder`, `--prefix`, `--data`. Commands: `config`, `look`, `send`, `answer`, `cancel`, `reply`, `quit`. Events: `peer`, `peer_gone`, `send` (need `send-files`); `asked`, `incoming`, `stored`, `lost` (need `receive-files`). Calls: `{"call": "notify", "seq": 1, "title": "…", "text": "…"}`, answered with `{"do": "reply", "seq": 1, "ok": true}`. Logs on stderr go to windrop's engine.log. Details: [PLUGINS.md](PLUGINS.md#the-bridge-protocol).

Two things that are easy to get wrong:

- **Stay discoverable in the background**: the module keeps running with every window closed. `look` is only about finding *other* devices. Start your mDNS, broadcasts, `ble_advertise` and listening port when the module starts, and do not switch them with `look`.
- **The receive notification**: emit `asked` and windrop shows Accept / Decline; the choice comes back as `answer`. `notify` and `show_dialog` are something else. Modules get no "Always accept", because a sender's name can be faked.

### 6. Debugging on your PC

Pack with `powershell -File scripts\pack-plugin.ps1 <folder> -Out build\plugins`, then double-click the `.windropplugin` or use **Settings → Store → Install from file…**. Local installs need **no review**: any valid module installs, marked "not reviewed". Read `%LocalAppData%\windrop\engine.log`; a refused call's `reply` says why (for example `permission: notify`). Reinstalling replaces the old version.

### 7. Getting into the store

The official store is the [`windrop-store`](https://github.com/AybarsBarut/Archura-Windrop) repository; **nothing is listed until the maintainer reviews it**, and listed modules show "reviewed". Three ways in:

1. **Source**: a pull request adding `plugins/<id>/` with your module folder.
2. **Mapping**: keep the module in your own repository (`plugin.json` at its root, the `.windropplugin` in a release) and send a pull request adding `mappings/<id>.json` with `repo`, `tag`, `asset` and `sha256`. Every new version is another pull request, so every version is reviewed.
3. **From the app**: **Settings → Store → Submit to the store…** checks and packs your module, opens the store's submission form with id, version and SHA-256 filled in, and shows you the file to drop into it. The store's CI turns it into a pull request.

**Themes** go into the same store: a pull request adding `themes/<id>/` with `<id>.windroptheme` and a `preview.png` (at most 2 MB); check it with `windrop.exe --validate-theme` first. See [THEMES.md](THEMES.md#sharing-a-theme-in-the-store).

### 8. Sharing without the store

Your module's repository works on its own: anyone can add `yourname/myshare` under **Settings → Store → Module sources** (shown as "from yourname/myshare · not reviewed"). With an `index.json` at its root, one repository can offer several modules ([format](PLUGINS.md#indexjson)).

### 9. A new built-in module (maintainers)

Add `app/client/modules/<name>/plugin.json` with `"builtin": true`, `"module"` and `"files"` (`"@store.item.xxx"` texts may name UI strings), add the name to `Modules.All` in `Modules.cs` and to `$NekoModules` in `installer/install.ps1`. `windrop.exe --plugin-selftest` checks that every module has a manifest and that the file lists agree.
