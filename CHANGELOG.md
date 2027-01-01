# Changelog

## v2.1.0

- New look: borderless grouped cards, rounder corners, grey secondary buttons, larger switches and raised segmented controls, in light and dark. Animations are unchanged.
- Accept and Decline labels are no longer cut off in list and grid view.
- The online plugin store is gone, along with its MCP tools `store_list` and `plugin_install`. Built-in modules, installed plugins and **Install from file** stay under Settings > Plugins.

## v2.0.1

- New droplet logo in the system tray, the drag-and-drop window and the radar view.
- One-colour tray icon no longer turns into a solid square during transfers.

## v2.0.0 (Stable)

### Major upgrade — Multi-protocol sharing engine

Archura Windrop v2.0.0 replaces the legacy AirPrint/IPP receive bridge with a new multi-protocol sharing engine under **GPL-2.0-only** (with the GPUI 0.3.0 Apache-2.0 linking exception; see [NOTICE.md](NOTICE.md) and [docs/GPUI.md](docs/GPUI.md)).

- **Apple AirDrop (native AWDL)**: Built-in Wi-Fi card support with Concurrent and On-Demand modes across 7 user-mode radio backends (Intel AX200/AX201/AX203/AX210/AX211/BE200/BE201/BE211/9560/9260/8265, Realtek RTL8852BE/RTL8852CE/RTL8922AE/RTL8832CU/RTL8821CU, MediaTek MT7902/MT7920/MT7921/MT7922/MT7925/MT7927, Qualcomm WCN7850, AIC8800DC USB), Contacts Only (Apple ID / Apple ID Plus / Mac cert import), and iOS/iPadOS 26 compatibility.
- **Six sharing protocols in one native Rust + GPUI app**:
  - **Apple AirDrop** (native AWDL)
  - **OPPO Share** (OPPO, OnePlus, realme) & **MTA v1** (experimental)
  - **Xiaomi Share** (HyperOS / MIUI, same-account & Everyone modes + QR fallback)
  - **Google Quick Share** (LAN bidirectional with PIN verification)
  - **Huawei Share** (LAN bidirectional via `windrop-huaweishare.exe`)
  - **LocalSend v2** (mutual TLS LAN fallback)
- **Cross-ecosystem relay & linked devices**: Rule-based relay across protocols and linked multi-endpoint device cards.
- **Desktop integration**: Native GPUI UI, radar/list/grid/Finder-style views, drag-float drop window, Windows 11 Explorer context menu & Share target, global hotkey, live transfer speed, HEIC/Live Photo sibling JPG conversion, category auto-sorting, and optional AI assistant MCP server.
- **Plugin host & theme store**: Sandboxed AppContainer plugin host with `WINDROP_COMPAT_VERSION = "3.9.4"` compatibility for Windrop `minWindrop` checks.
- **Archura Windrop branding & original artwork**: Custom Archura Windrop icons, geometric emblem (`cat-mark.svg`), light/dark SVG wordmarks, and clean titlebar mood indicator.
- **Complete Turkish (`tr`) localization**: Added all 1,129 Turkish keys (`app/locales/tr.json`), receive-sort category folders, UI picker, and Inno Setup installer messages — bringing total supported languages to **12**.
- **Updater & repository wiring**: In-app SHA-256-verified updater now targets `AybarsBarut/Archura-Windrop` releases (`Archura-Windrop-Setup-v<ver>-win-x64.exe`).
- **Seamless upgrade from v1.0.1**: Preserves the existing Inno Setup `AppId` (`{B89975A4-38C7-4D3B-A94D-7DA43474C625}`) and automatically cleans up legacy `Archura.Windrop.exe`, Start Menu shortcut, autorun key, and AirPrint/IPP firewall rules.
- **License transition**: Relicensed from MIT to **GPL-2.0-only** with copyright notices and third-party license texts in [LICENSE](LICENSE), [NOTICE.md](NOTICE.md), and [docs/CREDITS.md](docs/CREDITS.md).

---

## 1.0.1 - 2026-08-12

- Fix installer firewall command quoting so IPP and mDNS rules are created and removed reliably.
- Keep the Apps & Features display name stable across versions for WinGet package correlation.
- Add manually maintained WinGet Community Repository manifests.

## 1.0.0 - 2026-08-11

- First public Windows release of Archura Windrop.
- Receive AirPrint jobs from iPhone, iPad, and macOS over the local network.
- Convert incoming PDFs to maximum-quality PNG or JPEG, or extract text-only documents.
- Prompt for the destination folder and output format when configured.
- Use `Documents\Windrop\Received` as the default receive folder.
- Support English, Turkish, German, Spanish, Russian, and Simplified Chinese.
- Improve tray-menu responsiveness by keeping it on a dedicated UI message loop.
- Add the branded application, taskbar, tray, and installer icon.
- Add a self-contained x64 Windows setup package with firewall configuration.
