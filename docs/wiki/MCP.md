# AI 助手 · MCP

[v3.8.0 Preview](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.8.0)

简体中文 · [English](MCP-en)

用一句话开始：“我的 iPhone 搜不到电脑。先检查运行状态，对照 Wiki 告诉我下一步怎么试。”

![windrop AI 助手 · MCP 闭环架构：默认只读感知诊断、授权受控 A/B 调优实验与自动回滚工单闭环](mcp-architecture.zh-CN.svg)

## 连接

1. 新安装默认勾选 **AI 助手 (MCP)**。打开 windrop，选左侧闪电图标，查看 **启用 MCP 服务** 开关。
2. 选 **配置提示词 → 复制**，粘贴给 Codex、Claude Code 等支持本地 MCP 的客户端。手动配置时用 **MCP 配置 → 复制**，将 windrop 这一项合并到已有服务器列表。
3. 让客户端调用 `overview`，核对版本、服务状态和可见设备数量。若客户端尚未刷新服务器列表，重启该客户端。

Codex 的 TOML 示例（以页面生成的实际路径为准）：

```toml
[mcp_servers.windrop]
command = 'C:\Program Files\windrop\windrop-mcp.exe'
args = ["--stdio"]
```

首次启动默认开启只读服务，手动关闭后下次启动仍保持关闭。打开 **允许写入**，可选 30 分钟、1 小时、本次运行或永久。永久授权随下次启动生效，关掉写入或服务可撤销。**允许性能调优**每次单独开启。页面显示本次调用与修改次数。重新运行安装程序并取消勾选 AI 助手可以移除组件。

## 键盘、读屏和语音操作

不开启 MCP 也可以用键盘。按 Tab / Shift+Tab 前后移动，侧栏用方向键移动，Enter 或空格激活。Esc 收起菜单或返回主页。收到请求先听发送者和文件信息，焦点默认落到「拒绝」；移到「接受」再确认。

可以让助手“列出附近的手机，告诉我每台用的协议”“把剪贴板发给刚才那台手机”“查昨天收到的照片并打开所在文件夹”。第一次连接先调用 `overview`。

- `devices_list` 返回设备、分组、进度和接收请求；`send_files`、`send_text`、`send_link`、`send_clipboard` 选择具体设备发送，`receive_answer` 只处理本次请求。发送文件夹时，请先打包成 ZIP 文件。用 `transfer_cancel` 取消发送，`transfer_retry` 重新选择设备。
- `group_create` 将同一台设备的不同协议入口归组；发送仍需指定具体入口。`stage_files` 只在主页添加文件。使用 `wifi_list`、`wifi_saved` 查看和连接已保存网络。
- 安装竞速插件后，`race_status` 查看可用协议，`race_protocol` 选择协议，`race_action` 生成文件或选择方向。`race_result` 按本轮 ID 提交成绩，配置分享在插件里单独选择。
- `history_query` 用于匿名排查。需要名称和路径时改用 `history_list`，然后用 `history_item` 定位、复制或移除一条记录。移除记录不会删除文件。
- `preferences_get` 列出可调项目、当前值和默认值，`preference_set`、`preference_reset` 逐项修改。网卡选项先用 `adapter_options` 查询，修改另需开启性能调优。
- `store_list` 和 `plugins_list` 查看商店和本机插件。使用 `plugin_page` 读取当前页版本，再用 `plugin_control` 执行该页操作。刷新后重新读取。
- `account_login` 打开本机登录流程。密码和验证码只在 windrop 界面填写。使用 `update_status` 核对更新版本。

从 3.8.2 起，MCP 按开关直接执行，不再逐次弹窗。只读时可用 `overview` 查看设备数量。打开「允许写入」后，本机 AI 客户端可读取设备名称、剪贴板和历史路径，收发文件并修改设置。授权到期或关闭后恢复只读。性能调优仍需单独开启。返回 `requested` 代表已提交操作，发送后请查询设备进度和历史记录确认结果。

## 排查与修复

- `diagnose` 汇总协议、服务、无线电和匿名传输阶段。用 `wiki_search` 查找中英文小节，通过 `windrop://wiki/页面名` 阅读对应的随版本发布的离线文档。
- `repair_discovery` 让系统服务重试唤醒无线电；再看 `overview`，检查发现和收发。用 `set_speed_display` 开关传输速度显示，`undo` 恢复上一次显示设置。
- `workflow` 或 MCP Prompts 提供 `fix-windrop`、`add-wifi-card`、`wifi-card-adapter`、`throughput`、`field-testing` 和 `report-regression`。在源码目录中，支持委派的客户端可把网卡适配交给同名 Agent。

## 做主题

直接说“帮我做一个像素风主题”。打开 **允许写入** 后，AI 会应用给你看，不满意可以继续改或换回原来的。

`theme_list` 和 `theme_get` 读取主题，`theme_check` 检查但不保存，`theme_apply` 保存并切换，`theme_select` 切换或换回。AI 只能改在这里做的主题，不会覆盖你安装的主题。写法见 [主题制作指南](Theme-Guide)，AI 通过 `workflow` 的 `create-theme` 读取。

## 查询日志与收发历史

- “上周五最后一次发送失败是什么时候？”用 `history_query` 查询本机历史，可按日期（YYYY-MM-DD）、方向（sent / received）和结果（done / failed / cancelled / declined）筛选。返回时间、方向、字节数、类型和错误分类。
- “刚才是证书问题还是超时？”用 `log_query` 查询本次启用 MCP 后的服务和协议诊断，按 source、category 和时间范围（含 since_ms、until_ms 两端）筛选。保留最近 60 分钟，最多 8192 条，关闭 MCP 清空。报告速览统计近 10 分钟采到的分类事件，01 显示实际覆盖秒数、容量截断和未展示组数。10 按来源、事件、分类、代码和信号归并，展示最近 32 组；用 log_query 分页查单条记录。同组首末时间不代表故障持续时间。
- 每次默认返回 20 条，limit 最大 50，按 next_offset 继续。用 `overview` 的 trace 核对传输阶段，`audit` 查看 AI 修改记录。

## 传输测试

在对话中告诉 AI 用两台电脑还是手机测试，由它在同一客户端连接内用 `test_begin` 标记起点，完成一轮后调用 `test_results`。每轮只测一对设备。

| 测试 | 操作 | 核对 |
| --- | --- | --- |
| 双端对测 · peer | 两台电脑分别开始测量，用同一文件来回各发一次 | 对照两端协议、方向、字节数和完成事件，用 Get-FileHash 比较 SHA-256 |
| 手机或其他终端 · phone | 用手机发到电脑，再发回手机 | 电脑读取本机事件，用户在对端确认文件能打开、内容一致 |

### 自动测试 AirDrop 接收

通过本机 MCP 调用只读工具 `test_events`。发送前用空游标标记当前位置，确认 `busy` 为 false 后再发送。

```json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"test_events","arguments":{"cursor":""}}}
```

检查 `isError` 后把 `result.content[0].text` 解析为 JSON。下一次调用原样传回返回值里的 `cursor`。`more` 为 true 时立即翻页，否则可每秒查询一次。每个读取方独立保存游标，不受 `test_results` 的 32 条记录窗口限制。

- 第 1 版每页最多 64 条事件，按 `seq` 递增排列。每条包含 `unix_ms`、接收进程分配的请求编号 `request` 和事件名 `event`。用相同编号关联 `asked`（文件数、链接数、预估总字节数）、`accepted` 和 `incoming`（进度采样，`done`、`total` 单位为字节）。
- 每个请求只保留最新一条 `incoming` 进度，每次更新分配新序号。`seq` 可以跳号，是否缺失记录以 `gap` 为准。
- `stored` 表示本地已保存。文件上传还会返回 `bytes`、`receive_ms` 和 `ack_sent`（本机是否成功写出响应）。内联内容或旧接收进程可能返回空值。耗时大于零时，MB/s = bytes / (1000 × receive_ms)。另行核对文件哈希和发送端结果，即使写出响应失败也不要直接重发。
- `declined`、`expired`、`left`、`cancelled`、`timeout`、`lost` 表示本笔未成功。空页或电脑空闲均不能单独证明传输完成。
- 首次调用后，桌面端在内存中保留最近 512 条事件。读取落后导致记录被覆盖、接收进程或桌面重启、MCP 关闭后重开、桌面丢失事件时，旧游标查询返回 `gap: true` 和空游标。此轮结果待核实，下一笔发送前再标记起点。接口不返回文件名、路径、对端标识或原始错误信息。

## 网卡调优

1. 用 `profile_export` 保存网卡、模式和当前参数。保持对端、方向、文件大小、距离不变，先做至少三轮基线测试。
2. 查看 `overview` 里的 supportedOptions、lost_windows 和当前值。空闲时用 `trial_start` 提交一个参数及其基线值。可选项依网卡而定：highThroughput、coexPlan、dataPlaneAccel、stationWifi6、fastUnlock。固定信道用 `channel_trial`，可选 0（自动）、6、44、149。
3. 等 radioTrial 显示目标值且无线电恢复工作，再做相同测试。AirDrop 样本按方向记录 MiB/s；`compare_runs` 比较两组样本的中位数。事件不完整则重新采样。
4. `trial_stop` 可提前结束。服务在 120 秒后自动恢复，下一轮间隔 120 秒。试验期间可在 **AI 助手 → 调优配置** 保存本次调优。

### 缓冲区与配置文件

先用 `buffer_status` 读取活动协议的当前值、保存值、默认值和范围。缓冲区以 1 KiB 为步长，通道数以 1 为步长。示例：调用 `buffer_trial` 并传入 `{"protocol":"airdrop","values":{"tcpSend":4096,"fileRead":384}}`，重新建立连接并传输同一文件，再用 `buffer_status` 查看实际套接字字节数。一次改一项方便归因。

| 协议 | 可调字段 |
| --- | --- |
| airdrop | tcpSend、tcpReceive、httpRead、fileRead、flushThreshold、diskWrite、dvzipRead、zipRead |
| localsend | fileRead、receiveCopy |
| quickshare | lanChunk、bluetoothChunk、relaySend、relayReceive |
| mta | archiveCopy、download |
| xiaomi | download |
| xiaomi-lyra | hashRead、fileRead、sendLanes（1–32）、receiveLanes（1–8） |
| huaweishare | fileRead、streamRead、streamWrite、controlRead |

**导出** 生成 `.nekotune`，包括当前生效的配置（含试调项）。**导入** 核对 nekotune/1 版本、SHA-256、网卡 ID、支持项和参数范围，确认变更后保存。**还原** 恢复调优前的网卡参数和协议默认缓冲区。文件只包含调优值和适配信息。要发布面向指定网卡的新开关，见 [网卡实验包](Experiments)。

## 排障报告与反馈

先描述现象，比如“手机能看到电脑，点发送后一直没反应”。助手用 `diagnose` 对照本次操作的协议、时间、方向、阶段、日志分类和失败记录，说明卡在哪里、可能原因和下一步怎么验证。复测成功就结束。仍需反馈时，`prepare_feedback` 的 `report` 模式先在对话里给出可复制的报告。

报告采用 Markdown，保留 Windows 构建号和 UBR、系统服务状态、网卡和驱动、接口计数器、协议配置与在线状态、无线电参数、缓冲区、传输阶段、错误分类、性能样本与操作结果。初步分析在报告外。助手会问：“你会用 GitHub 提交或补充 Issue 吗？请回答「会」「不会」或「暂不反馈」。”

### 回答「不会」：发到用户群

1. 在对话中找到以 `# windrop 排障报告` 开头的内容，点击复制。只读模式也能复制。
2. 想要文件？允许写入后请助手调用 `save_report`。文件保存在 `%LOCALAPPDATA%\windrop\reports`，扩展名是 `.md`。助手会给你文件路径和一行以 `notepad.exe` 开头的命令。
3. 复制整行命令，按住 Windows 徽标键再按 R，松开后按 Ctrl+V，回车。在记事本里按 Ctrl+A 全选、Ctrl+C 复制。如果打开方式不对，右键文件 → 打开方式 → 记事本。找不到文件就复制聊天里的报告。
4. 打开 QQ，搜索群号 **1137780084**。还没加入时先申请加入 windrop 用户群。点群聊输入框，按 Ctrl+V，检查后发出。另说一句“从什么设备往什么设备发，停在哪一步”。文字太长时直接把 `.md` 文件拖进群聊，手机端可以先传给自己的 QQ 再转发。

### 回答「会」：在 GitHub 反馈

助手先搜索已有帖子并建议反馈位置。已有同类问题就补充新证据；程序故障用 `issue`，新网卡适配用 `new_card`，有代码和测试结果才用 `pull_request`。助手按表单生成标题和正文，给出链接。通过客户端的 GitHub 连接或 gh 提交前先预览。用 `audit` 查看最近 32 条操作记录，`report-regression` 核对引入回归的提交，用 `pr_reference` 关联原 PR 并 @ 作者。

本地桥接使用标准输入输出和 Windows 命名管道。诊断摘要包含网卡型号、协议、阶段和计数，文件名、路径、SSID、账号及密钥留在本机。客户端使用云模型时，返回的数据随客户端的会话发送。
