## What and why / 改了什么、为什么

<!-- The problem (issue link if any), the root cause, the change. / 问题（有 issue 请附链接）、根因、改动。 -->

## Tests / 测试

<!-- What you ran and on which hardware. Say what you could not verify. / 跑了什么、在什么硬件上；没能验证的部分请写明。 -->

---

### Adding or changing a Wi-Fi card? / 适配或修改网卡？

Follow [docs/ADDING-A-CARD.md](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/ADDING-A-CARD.md). Reports without code belong in a new card issue. For a PR, mark pending items and attach a handoff:

- [ ] The card: PCI / USB ID (`VEN_xxxx&DEV_yyyy`, subsystem), family, firmware file and where it comes from (pinned commit + SHA-256)
- [ ] A diagnostic report **and** the full log from a real run (Start menu → *Archura Windrop - diagnostic report*): bring-up all `ok`, AWDL frames heard
- [ ] AirDrop both ways (PC → iPhone/Mac and back), with speeds; Concurrent mode tested if the PR claims it / 双向 AirDrop 并写明速度；声称支持「同时连 Wi-Fi」的需实测
- [ ] Cards that already work behave exactly as before: new paths are gated on the new family / 已支持的网卡行为不变：新代码只在新网卡上生效
- [ ] Shared iwxradio code is C++17 and warning-free under MSVC `/W4 /WX` (the kernel compile in CI) / 共用 iwxradio 代码符合 C++17，MSVC `/W4 /WX` 下无警告
- [ ] `installer/install.ps1` and `installer/report.ps1` tables byte-identical and ASCII-only; self-tests updated / 两个脚本的表逐字节一致、纯 ASCII，自检已更新
- [ ] `docs/cards.json`, `python scripts/card_docs.py --write`, `docs/COMPATIBILITY*.md`, release notes when applicable / README 网卡表、兼容性文档、CHANGELOG
- [ ] `./dev.ps1 test`, Rust/C# launch parity, applicable build / verify / report-test checks · 离线自检与适用的 CI。PR 不生成安装包。
