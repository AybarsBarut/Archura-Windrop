# 网卡适配工作台 · Card Lab

[网卡等级与进展](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/COMPATIBILITY.md) · [English workflow](../.agents/skills/add-wifi-card/SKILL.md) · [Radio SDK](../sdk/radio/README.md) · [还原 Wi-Fi](SUPPORT.zh-CN.md)

**先评估，不装驱动。** 在仓库根目录用 PowerShell，已有完整 ID 的人只需 Python 3.10+。硬件 ID 在设备管理器 → 网络适配器 → 属性 → 详细信息 → 硬件 ID 第一行。不是设备实例路径；保留 SUBSYS、REV、MI，不附序列号。

```powershell
.\dev.ps1 doctor
.\dev.ps1 card                         # 本机物理网卡，可能含以太网
.\dev.ps1 card 'PCI\VEN_8086&DEV_4D40&SUBSYS_00948086'
.\dev.ps1 handoff 'PCI\VEN_8086&DEV_4D40&SUBSYS_00948086'
```

无 PowerShell 时可用 `python scripts/card_lab.py card '…'`、`python scripts/card_lab.py check`。离线读取当前检出版本，不连接手机，不更新驱动。已安装带新版 MCP 的客户端可以用 `diagnose → card_identify → card_plan`；远端贡献用给定 ID 调 `card_assess`，不要把开发机当作测试机。按版本核对输出。

## 看懂结果

| 结果 | 现在做什么 |
|---|---|
| listed | 目录有这个 ID，不代表这块板已实测。先查服务选卡、射频和固件。 |
| need-board / interface-mismatch | 补全子系统或选对 USB 接口。不要强制套用相近型号。 |
| LAN-only | 仅局域网，不接管网卡。 |
| L1 / L2 | 已核实同芯片别名 / 板型差异。对照上游、加正反例。 |
| L3 / L4 / L5 | 同族新芯片 / 总线或固件接口变化 / 新后端。先确认范围和资料。 |
| research | 缺证据，先登记或补资料。未知 ID 不按厂商猜等级。 |

这是**开发难度**，和官网基于实测的钻石、铂金等支持等级无关。只有硬件也可以贡献：[登记硬件或加入测试](https://github.com/AybarsBarut/Archura-Windrop/issues/new?template=new_card.yml)。先搜索同一硬件 ID，已有记录就在原帖继续。未排期的申请可能归档，拿到新证据后可以继续。

## 从最小改动开始

[四个示例](../examples/wifi-adapter/README.md) · [技术路径](ADDING-A-CARD.md)。先运行 `dev.ps1 check` 和 `dev.ps1 test`，再只编译目标后端：

```powershell
.\dev.ps1 setup intel     # 仅在缺依赖时运行：会联网下载项目依赖，不安装系统工具
.\dev.ps1 build intel     # 仅构建所选 radio，不安装
.\dev.ps1 status .\run.log
```

| 目标 | 后端 |
|---|---|
| intel | iwxradio |
| mt | mtradio · MT7902 / 7925 / 7927 |
| mtk | mtkradio · MT7920 / 7921 / 7922 |
| rtl | devourer |
| rtw89 | rtw89radio |

原生构建需 MSVC x64、Windows SDK、CMake 和 Ninja。setup 复用 fetch-deps：rtw89 只拉其依赖，其余目标共用完整依赖下载；doctor 不安装软件。完整 Rust 服务与启动参数对照由 CI 验证，不必本地编译客户端。PR 检查不产出安装包，联系维护者获取指定提交的测试包。

## 开发、布局和验证

1. 先确认总线、设备 ID、板型、固件 API 和上游证据。Rust 服务入口为 `rust/crates/windrop-service/src/card_catalog.rs`，然后检查 card.rs、radio_backends.rs、supervisor_launch.rs。C# 目录保留作对照。不要仅为了通过自测修改数量断言。
2. 修订相应的 radio.json、INF 和安装器匹配项后运行 `dev.ps1 sync`。它只更新 MCP 索引、report 的静态表以及 restore 的 Intel/USB 列表。审查 diff，其他厂商的恢复表、服务、子系统、脚本、固件匹配仍须人工核对。再运行 `check` 和 `test`。测试不触碰硬件。
3. 修改等级时编辑 `docs/cards.json`，附合入记录或可复核的双向实测，执行 `python scripts/card_docs.py --write` 更新九种 README 与中英文 Wiki，复核官网同步。峰值不代替全程均速，合并型号的榜单不拆给单卡。
4. 未经机主确认，不接管正在上网的网卡。先备好原厂驱动和[回退入口](SUPPORT.zh-CN.md)，记录基线。仅对同一次运行导出的 service.log 使用 status，未观察到的字段不代表失败。
5. 询问对端是另一台 Windrop 还是手机。用 MCP 的 test_begin 和 radio_test_status 看本机，再用 test_results 对照；分别在两端打开文件。按需模式结束后确认 Windows Wi-Fi 恢复，再做睡眠唤醒。只有本机解码不算空口发送成功。
6. 运行 handoff 或 MCP card_handoff，写明版本、构建哈希、第一处失败、实测与待测，脱敏后交给下一位。报告或复测不需要提交代码。不要把没测过的项目打勾。
