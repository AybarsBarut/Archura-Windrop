# GPUI dependencies and linking exception / GPUI 依赖与链接例外

The Windows desktop client [`nekodrop-gpui`](https://github.com/zheznanohana/nekodrop/blob/main/rust/crates/nekodrop-gpui/Cargo.toml) (installed as `nekodrop.exe`) uses [GPUI 0.3.0](https://docs.rs/crate/gpui/0.3.0) and `gpui_platform` 0.3.0 with `default-features = false`. The client remains [GPL-2.0-only](https://github.com/zheznanohana/nekodrop/blob/main/LICENSE). GPUI is [Apache-2.0](GPUI-LICENSE-APACHE.txt), copyright 2022–2025 Zed Industries, Inc.

Windows 桌面端直接依赖 GPUI 与 gpui_platform 0.3.0，关闭了默认功能。下表按 [Cargo.lock](https://github.com/zheznanohana/nekodrop/blob/main/rust/Cargo.lock) 锁定的包名和版本去重。[完整清单](GPUI-dependencies.csv) 保留上游许可证原文声明，不改变 nekodrop 的许可。

| Relative to `gpui` / 与 GPUI 的关系 | Normal / 普通 | Proc-macro path / 过程宏路径 | Build path / 构建路径 | Total / 合计 |
| --- | ---: | ---: | ---: | ---: |
| GPUI itself / 本体 | 2 | 0 | 0 | 2 |
| Direct / 直接依赖 | 52 | 1 | 1 | 54 |
| Transitive / 传递依赖 | 162 | 29 | 18 | 209 |

## GPUI family / GPUI 系列

All 12 crates are version **0.3.0**, licensed under **Apache-2.0**. / 以下 12 个包均为 0.3.0 版，采用 Apache-2.0。

| Path / 路径 | Packages / 包名 |
| --- | --- |
| UI framework / 框架 | `gpui`, `gpui_platform` |
| Direct libraries / 直接依赖库 | `gpui_http_client`, `gpui_platform_windows`, `gpui_refineable`, `gpui_scheduler`, `gpui_shared_string`, `gpui_sum_tree`, `gpui_util` |
| Direct procedural macros / 直接依赖的过程宏 | `gpui-macros` |
| Transitive / 传递依赖 | `gpui_derive_refineable`, `gpui_renderer_d3d11` |

## GPLv2 linking exception

As a special exception to the GNU General Public License version 2, the copyright holders of the GPL-2.0-only nekodrop code incorporated into the `nekodrop-gpui` desktop client, including the portions of nekodrop workspace libraries used by that client, give you permission to:

- build and link that client, statically or dynamically, with GPUI 0.3.0, gpui_platform 0.3.0 and the Apache-2.0-licensed portions of the dependencies identified by name and version in the [accompanying inventory](GPUI-dependencies.csv); and
- copy and distribute the resulting combination in source or object form with those Apache-2.0 portions remaining under their own terms.

In all other respects, you must comply with GPLv2 for the covered nekodrop code, including its corresponding source obligations, and with all applicable third-party licenses and notices. This exception does not relicense third-party code or extend to unrelated dependencies, drivers, radio backends or separate programs. If you modify the covered code, you may extend this exception to your changes, but are not required to do so.

**中文说明：** 权利人允许桌面端及编入其中的 nekodrop 自研代码与 GPUI 0.3.0、gpui_platform 0.3.0 及清单所列版本依赖中按 Apache-2.0 授权的部分静态或动态链接，并允许以源码或目标代码形式分发组合成果。这些 Apache-2.0 部分保留原许可。其余 GPLv2 义务（包括提供对应源码）及第三方许可与声明要求不变。例外不适用于无关依赖、驱动、无线后端或独立程序。修改者可自行决定是否将例外延伸至自己的改动。

## Installed files / 安装文件

The Rust installer places this notice, [GPUI-LICENSE-APACHE.txt](GPUI-LICENSE-APACHE.txt), [GPUI-dependencies.csv](GPUI-dependencies.csv) and `nekodrop-GPL-2.0.txt` together in `licenses\`. ZIP support is separate from GPUI: `zip` uses `flate2` for DEFLATE without enabling `zopfli`.

Rust 版安装目录的 `licenses\` 下可离线查阅本说明、GPUI 上游许可、依赖清单和 GPLv2 正文。ZIP 功能不属于 GPUI 子树，使用 `flate2` 读写 DEFLATE，不启用 `zopfli`，无需扩大链接例外。

## Inventory scope / 清单范围

The [265 rows](GPUI-dependencies.csv) cover only the `nekodrop-gpui → {gpui, gpui_platform}` subtrees of the [Windows CI desktop build](https://github.com/zheznanohana/nekodrop/blob/main/.github/workflows/build.yml), not all of `nekodrop.exe`. A build dependency is not necessarily part of the distributed binary.

清单仅统计 Windows CI 联合构建中以 `gpui` 和 `gpui_platform` 为根的子树，不含开发依赖。若同一包有多条路径，优先归入普通依赖，其次为过程宏路径，最后为构建路径。清单不是安装包所含代码的鉴定结果，也不能替代分发时须附带的许可文本和声明。

Regenerate with `python scripts/gpui_inventory.py` in Windows CI. Review the inventory and exception when updating the lockfile.
