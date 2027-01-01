# MTA v1 互通参考：如何确认文件已收齐

以下是 [TongWei-TV](https://github.com/TongWei-TV) 在 [#739](https://github.com/AybarsBarut/Archura-Windrop/issues/739) 提供的 [MTA-rs《通信方法与数据构造规则》](https://github.com/TongWei-TV/MTA-rs/blob/4eab91bb27b2defb139728d338b74e8b9cf4d773/docs/通信方法与数据构造规则.md) 第 6.5 节，按 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) 转载。仅摘录该节，正文未改动。文中的路径、日志、回执时机及超时值指 Linux 端 MTA-rs。

对照 Windows 端日志时，请看 Windrop 的 [`verify_batch`](../rust/crates/windrop-mtav1/src/transfer.rs)。它在解压前核对 ZIP 中的非目录条目数和未压缩大小之和；若 `totalSize` 为 0，仍核对文件数。遇到 `MTA batch mismatch` 时，按「文件数/字节数」比较 `expected` 和 `got`，不要拿 ZIP 下载大小作比较。

## MTA-rs 原文

### 6.5 如何判断文件传输是否成功

**核心原则：传输层读完 ≠ 文件收齐 ≠ 双方都认定成功。** 判定分三层，以业务层的 `fileCount + totalSize` 校验与 WSS `status` 为准。

#### 6.5.1 接收端收齐校验（权威判定）

下载/解压结束后，在 `mta-rs/crates/mta-rs-io/src/wss.rs:894-933` 用 `sendRequest` 的两个字段做双重校验（`dl_error` 必须为空）：

| 校验项 | 来源 | 判定方式 |
|---|---|---|
| 文件个数 | `sendRequest.fileCount`（权威分母，不解析 `file[]`） | `saved_files.len() == fileCount` |
| 字节总数 | `sendRequest.totalSize`（解压后各文件字节和） | 遍历落盘文件 `metadata().len()` 求和，`received_bytes == totalSize`；`totalSize == 0` 时跳过字节校验 |
| 下载/解压异常 | `http_get` / `save_and_unzip` 返回的 `dl_error` | 必须为空（HTTP 非 200、body 超时、取消、unzip 没解出文件等都会置错） |

- **全部通过**：日志 `[CAP][CHECK] 收齐校验: 文件 N/N（fileCount），字节 S/S（totalSize）` + `[OK] 已保存 N 个文件（S 字节）` → emit `SessionEvent::Saved` → 回 WSS `action:<帧序号>:status?{"taskId":…,"id":…,"type":1}`（**无 `reason` 键**，见 §5.4.1）→ 等 1.5s 关会话；
- **任一不通过**：emit `SessionEvent::Incomplete`（带已收/应有个数；字节不符时日志给出「数据未收齐: 解压 X 字节 / 应为 Y 字节」）→ 回 `status type=2`（**无 `reason` 键**）→ 等 1.5s 关会话。

> 为什么必须加 `totalSize`：真机 APK 的 `type=1/2` 只比「已收文件个数 == `fileCount`」，单个大文件传一半中断时该文件未计入，计数停在 0/1 仍判 `type=2`，但反过来若写短/截断恰好没影响文件个数，光数个数发现不了；`totalSize` 覆盖字节级完整性。注意 `totalSize` 是**解压后原始文件字节和**，不是 chunked 解码后的 ZIP 字节数（后者含 ZIP 容器开销），两者不可直接比对。

#### 6.5.2 发送端如何认定成功

`mta-rs/crates/mta-rs-core/src/sender.rs:132-149` 解析接收端 `status`，最终 `SenderEvent` 与 UI 终态对应：

| 发送端收到 / 发生 | 结论事件 | UI 终态（GTK / CLI） |
|---|---|---|
| `status type=1` | `Completed` | 发送成功 / `[OK] 接收端已保存` |
| `status type=2` | `Incomplete` | 文件传输缺失（对方未收齐）/ `[WARN] 对方报告未收齐` |
| `status type=3`（`user refuse` / `no response` / `user interrupt`） | `Rejected{reason}` | 对方已拒绝 / 对方无响应 / 对方已取消，按 reason 显示 |
| 下载完成信号到达但 500ms 内无 `status` | `Completed`（宽限兜底） | 发送成功 |
| 等 `sendRequest` ACK 60s 或等 `status` 180s 超时 | `Failed`（并主动发 `type=3 reason="no response"`） | 发送失败 / 对方无响应 |
| 本机取消发送 | `Cancelled`（先发 `type=3 reason="user refuse"` 并确认写出，再拆组清理） | 取消发送 |

> 真机差异：真机发送端没有 `type==2` 分支，收到后静默结束；本项目按增强行为显示「对方未收齐文件」，并把接收端 `type=3` 当作终止原因处理（§5.4.4）。
> 反向也要防误报：真机接收端不解析 `type=3` 的 reason，会把 `no response` 一律当「接收完成」；本项目接收端做增强显示，遇到 `type=3` 报「对方无响应 / 对方已取消接收 / 对方拒绝传输」，**不报接收完成**（§5.4.3、§5.4.4）。

#### 6.5.3 排障：日志判据速查

按时间顺序核对下面几行日志，即可定位卡在哪一层：

| 想确认什么 | 接收端日志（`mta-rs-io/src/wss.rs`） | 发送端日志（`mta-rs-io/src/sender_transport.rs`） |
|---|---|---|
| 是否开始下载 | `[HTTP] GET /download?taskId=…` | `[CAP][SEND-HTTP-RECV] 接收端发来请求头` + `[SEND] HTTP GET …` |
| 传输层字节是否读完 | `[CAP][HTTP-BODY] chunked 传输结束（解到终止块）` 或 `下载 body 共 N 字节`；`[CAP][HTTP-BODY] chunked 解码后 N 字节` | `[SEND] ZIP 下载进度 …`（每 5s）、`[SEND] ZIP 下载完成，chunked 已发送 N 字节` |
| 是否收齐 | `[CAP][CHECK] 收齐校验: 文件 N/M（fileCount），字节 S/T（totalSize）`；`[OK] 已保存 N 个文件（S 字节）` | —（接收端不回明细，只回 status） |
| 最终结果 | `[WSS] >> action:<n>:status?{…,"type":1}`（成功）/ `type:2`（未收齐） | `[SEND] << action:<n>:status?{…,"type":1}` → `Completed`；`[SEND] 下载完成，等待接收端 status（最多 500ms）` 是宽限兜底 |
| 失败原因 | `[ERR] 下载失败: …` / `[ERR] 解压失败: …` / `[ERR] 数据未收齐: …` | `[SEND] 下载失败: …` / `sendRequest 等待超时` / `等待 status 超时` / 5s 进度停滞 |

> 典型误判：只看到 `[SEND] ZIP 下载完成，chunked 已发送 N 字节` 就认为传输成功——这只说明本地写完了字节流；必须再看接收端 `[CAP][CHECK]` 与回传的 `status type=1`（或发送端 500ms 宽限后的 `Completed`）。同理，`[CAP][HTTP-BODY] chunked 传输结束` 只说明传输层读完终止块，业务收齐与否仍由 `fileCount + totalSize` 决定。
