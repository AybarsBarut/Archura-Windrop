# 网卡实验包 · nekoexp/1

[JSON Schema](https://github.com/AybarsBarut/Archura-Windrop/blob/main/examples/nekoexp.schema.json)

## 使用

在 **商店 → 网卡实验包** 选择安装，或用商店顶部的文件按钮打开本地 `.nekoexp`。到 **网卡与高级 → 实验性功能**，匹配当前网卡的功能会出现在固定信道上方。切换时先预览联动的开关，保存后生效。若要撤销，先关闭对应功能并保存；在商店卸载可移除控件。每个用户最多安装 32 个包，同 ID 更新时先卸载旧包。

- `.nekoexp` 定义“这张网卡多出哪些控件”。安装只登记控件，保留当前设置。
- [`.nekotune`](MCP) 保存“这次选了什么值”，包含网卡选项、信道和各协议缓冲区。

## 写一个功能

使用 UTF-8 JSON，单文件最大 32 KiB。按下面的字段描述适用硬件和功能。每个功能的开关动作放在 `on` 和 `off` 对象中。

| 字段 | 规则 |
| --- | --- |
| schema | 固定为 `nekoexp/1` |
| id | 包唯一标识，1–48 位小写字母、数字、下划线或短横线 |
| version / author / name | 版本、作者和包名，分别最多 16、40、28 个字符 |
| hardware | 1–64 个完整设备 ID。可从设备管理器复制并取 PCI 的 VEN/DEV 或 USB 的 VID/PID 部分。按服务当前识别的 hardwareId 精确匹配 |
| features | 1–16 项。每项的 id 在包内唯一，name ≤ 26 字符、hint ≤ 140 字符 |
| on / off | 两组非空动作，键集合相同，每一项的开关值不同。所有 on 条件成立时开关点亮，手动调整原有选项也会同步 |

| 动作 | 类型 | 作用 |
| --- | --- | --- |
| highThroughput | boolean | 高吞吐传输模式 |
| dataPlaneAccel | boolean | 多连接加速 |
| stationWifi6 | boolean | Wi-Fi 6 上网 |
| coexPlan | boolean | 不同信道分时 |
| fastUnlock | boolean | 被动信道解锁 |
| pinChannel | integer | AirDrop 固定信道：0 自动、6、44、149 |

### 绑定传输参数

在 `on` 和 `off` 中使用 `协议.参数` 键，参数名见 [传输参数表](MCP)。缓冲区单位为 KiB，Lyra 并行通道为整数。保存后用于下一次传输。

## 发布

**官方商店**：把文件放在 [windrop-store](https://github.com/AybarsBarut/Archura-Windrop) 的 `experiments/<id>/<id>.nekoexp`，提交 PR。合并后自动生成带 SHA-256 的签名目录。

**自己的商店源**：把文件上传到自己的 GitHub Release。在仓库根目录的 `index.json` 添加 `experiments` 数组，每项复制包的 id、name、author、version、hardware，再写入 HTTPS download 和原始文件的 sha256。用 `(Get-FileHash .\<id>.nekoexp -Algorithm SHA256).Hash.ToLowerInvariant()` 获取校验值。用户在商店添加你的 `owner/repo`，刷新后即可安装。官方目录经过现有签名校验，下载后校验文件散列和包信息。

## 增加底层能力

已有动作在文件中组合即可。新增硬件行为时，先在 Rust 后端实现：在 `windrop-service/src/radio_backends.rs` 声明能力并按芯片加入 supportedOptions；在配置、服务命令和启动链路中接入实现及回读；再更新 `hardware.rs` 的命令映射、`tuning.rs` 的可移植字段和 Schema。实验包通过声明式动作调用这些能力。测试覆盖不支持的芯片、切换网卡、开关回读和恢复。
