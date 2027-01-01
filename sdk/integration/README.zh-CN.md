# 与其他应用联动 · Windows SDK v1

[English](README.md) · [预览版安装包](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.9.3) · [可运行的 Rust 示例](../../rust/crates/windrop-sdk/examples/share.rs) · [C 头文件](windrop_sdk.h)

例如，在下载完成的文件旁边加一个「发送到设备」按钮。你可以自己画设备列表，也可以直接打开 windrop 的选择界面。发现设备、处理协议和实际传输都由本机安装的 windrop 完成，无需 AI 助手、MCP、浏览器服务或安装插件。

## 选一种交互

- **使用 windrop 的选择界面**：用户点击时调用 `Client::discover()?.open_picker(&[path])?`。它将每个绝对路径作为独立参数传给 `windrop.exe`，不用 shell，不带 `--send`。不需要开启联动。启动成功不代表文件已送达。
- **在自己的界面里选设备**：两端应用均在同一 Windows 登录会话中以普通权限运行。打开 windrop v3.9.3 或更新版本的「设置 → 常规 → 与其他应用联动」。用户在你的应用里点击连接时调用 `status`，回到 windrop 核对待开启的应用路径，打开对应开关。返回你的应用后再查一次 `status`。之后发送端不再逐次弹出授权请求，接收设备仍可能需要确认。

只检测是否安装时用 `discover`（DLL 用 `installation`），不会登记连接请求，也不代表当前版本支持联动。不要在后台反复请求连接。用户选择使用原生界面时再打开它，不要自动改发给其他设备。

## 在 Windows x64 上试跑

安装 Rust stable 和 MSVC 构建工具。用 PowerShell 执行，第一次运行 `share.exe` 后先在设置中开启该示例的联动。最后一行换成实际已下载完成的文件。输入设备编号发送，直接回车退出。

```powershell
git clone --branch v3.9.3 --depth 1 https://github.com/AybarsBarut/Archura-Windrop.git
cd windrop\rust
cargo build --locked --release -p windrop-sdk --lib --example share
.\target\release\examples\share.exe
.\target\release\examples\share.exe "C:\Downloads\demo.mp4"
```

使用 Tokio 的 Rust 后端（启用 I/O 和时间驱动）可以直接接入：

```toml
[dependencies]
windrop-sdk = { git = "https://github.com/AybarsBarut/Archura-Windrop.git", tag = "v3.9.3" }
```

```rust
use windrop_sdk::Client;

async fn connect() -> Result<bool, String> {
    let client = Client::discover()?;
    let status = client.status().await?;
    Ok(status["api"] == 1 && status["linked"] == true)
}
```

[客户端源码](../../rust/crates/windrop-sdk/src/lib.rs) · [请求类型](../../rust/crates/windrop-api/src/lib.rs)。可信的自定义安装目录可用 `Client::from_dir`。不要让远程内容指定可执行文件。WebView 只暴露具体功能，由本地后端根据已完成的下载记录解析文件路径。

## C 接口和其他语言

上面的命令生成 `target\release\windrop_sdk.dll` 和 `windrop_sdk.dll.lib`。链接导入库，把同架构 DLL 放在应用程序旁边。在工作线程调用阻塞式 `nd_call`（cdecl，传入以 NUL 结尾的 UTF-8 JSON）。复制返回内容后用 `nd_free` 释放一次。返回空指针表示本地调用失败。Rust 异步方法直接返回 `data` 内容或错误字符串。

```c
#include "windrop_sdk.h"
#include <stdio.h>

int main(void) {
    char *r = nd_call("{\"op\":\"installation\"}");
    if (!r) return 1;
    puts(r);
    nd_free(r);
    return 0;
}
```

## 操作与状态

| JSON 的 `op` | 参数 | 返回值 / 用法 |
| --- | --- | --- |
| `installation` | 无 | DLL 本地操作：`installed` 布尔值，不启动程序。 |
| `open_picker` | `paths` | DLL 本地操作：`state: launched`。 |
| `status` | 无 | `api`、`version`、`linked`。新应用会出现在待开启列表。 |
| `devices` | 无 | `devices[]` 包含 `name`、`kind`、`available` 和 `target`。仅在选择界面打开时每 2～3 秒刷新一次，首次为空很正常。 |
| `send_files` | `target`、`paths` | 返回初始任务。1～16 个已存在且文件名互不相同的普通文件，每条带盘符的绝对路径最多 512 字符，不接受目录或 UNC 路径。 |
| `send_link` | `target`、`url` | 返回初始任务。单个 http:// 或 https:// 链接，最多 4096 字符，不含空白。 |
| `transfer` | `id` | 读取本应用的任务快照。 |
| `watch` | `id`、`after` | 传入上次的 `seq`。状态变化或约 4 秒心跳时返回快照。每个任务同时挂一个请求即可。 |
| `cancel` | `id` | `cancel_requested` 只代表已请求取消，继续观察最终状态。 |

只让用户选择 `available` 为真且 `target` 非空的设备。将本次选中的 **整个 target 原样传回**，不要按名称拼装或长期缓存。下面的 ID 只演示数据格式，实际要使用实时返回值。

```json
{"op":"devices"}
```
```json
{"ok":true,"data":{"devices":[{"name":"My phone","kind":"phone","available":true,"target":{"id":"demo","protocol":"localsend","generation":"g1","revision":7}}]}}
```
```json
{"op":"send_files","target":{"id":"demo","protocol":"localsend","generation":"g1","revision":7},"paths":["C:\\Downloads\\demo.mp4"]}
```
```json
{"ok":true,"data":{"id":"job-1","state":"asking","progress":0,"bytes":0,"seq":0,"terminal":false}}
```
```json
{"op":"watch","id":"job-1","after":0}
```
```json
{"ok":true,"data":{"id":"job-1","state":"sent","progress":1,"bytes":131073,"seq":2,"terminal":true}}
```

`progress` 为 0 到 1 的比例。持续观察直至 `terminal` 为真，只有 `sent` 表示完整送达。请分别处理部分送达（`partial`）、失败和中断。每个应用只能查看自己的任务。所有应用合计最多保留 128 条内存记录；重启或用户关闭联动后记录失效。关闭联动不会撤回已经提交的传输。

## 出错时怎么处理

- `{"ok":false,"error":"not_linked"}`：引导用户检查一次对应的开关即可。未启动或总开关关闭时可能返回 `unavailable`。`identity`、`access_denied`：检查安装路径、登录会话和运行权限，不要提权。`not_installed` 表示未找到可识别的安装。
- `stale_device`、`busy`：刷新并让用户重新选择。`invalid_files`、`invalid_url`、`invalid_arguments`：核对参数。`unknown_job`：没有可访问的对应任务。取消失败不代表已经送达。
- `timeout`、`transport`、`unknown_outcome`：不要自动重发。请检查 windrop 的传输界面，请求可能已成功提交，只是回复丢失。

## 独立实现 v1 协议

本地 Windows 字节管道名为 `\\.\pipe\windrop-app-v1-{hi:x}-{lo:x}`，hi 和 lo 分别是进程令牌 AuthenticationId 的高、低 32 位，使用不补零的小写十六进制。每条连接一次请求和响应，双方都先写 UTF-8 JSON 的字节长度（小端 u32，最多 65,536 字节），再写正文。读满后关闭连接。格式错误可能直接断开。只有 `status` 到 `cancel` 这七个操作走管道。

客户端使用仅允许标识的安全服务质量级别，在写入数据前校验服务端 PID、令牌和已安装的程序路径，见 [Windows 身份检查](../../rust/crates/windrop-api/src/identity.rs)。授权按可执行文件路径识别，不按自报名称、签名或哈希识别；同路径替换程序后会保留授权。请使用独立的应用程序，不要授权公用解释器，也不要转发网页提供的任意请求。Rust 源码和 C 头文件遵循仓库的 [GPL-2.0-only 许可证](../../LICENSE)。
