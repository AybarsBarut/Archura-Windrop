# NOTICE — Archura Windrop v2.0.0

Copyright (c) 2026–2027 Archura.

**Archura Windrop v2.0.0** is an independent derivative work of
[`zheznanohana/nekodrop`](https://github.com/zheznanohana/nekodrop) (`v3.9.4`),
licensed under the **GNU General Public License v2.0 only (`GPL-2.0-only`)**
(see [LICENSE](LICENSE)).

## Linking Exception (GPUI 0.3.0)

In accordance with [docs/GPUI.md](docs/GPUI.md), Archura extends the GPLv2
linking exception for the `nekodrop-gpui` desktop client to Archura's
modifications incorporated into that client, allowing linking with `gpui 0.3.0`,
`gpui_platform 0.3.0`, and the Apache-2.0 portions of the dependencies listed in
[docs/GPUI-dependencies.csv](docs/GPUI-dependencies.csv). All other GPLv2
obligations (including corresponding source obligations) and third-party license
terms remain unchanged.

## Modifications by Archura (2027)

Archura made the following changes relative to upstream `zheznanohana/nekodrop` `v3.9.4`:

1. **Rebranding & original artwork**: Replaced user-facing branding, window
   titles, toast titles, installer metadata, sparse MSIX display names, app
   icons (`app/assets/nekodrop.ico`, `app/assets/nekodrop.png`,
   `app/assets/logo150.png`), geometric emblem (`app/assets/cat-mark.svg`), and
   wordmarks (`app/assets/wordmark.svg`, `app/assets/wordmark-dark.svg`, and
   `rust/crates/nekodrop-gpui/src/wordmark.rs`) with original Archura Windrop
   artwork and text.
2. **Product versioning & plugin compatibility**: Set `APP_VERSION` to `2.0.0`
   while preserving `NEKODROP_COMPAT_VERSION = "3.9.4"` for plugin `minNekodrop`
   checks.
3. **Auto-updater & release targets**: Pointed the in-app updater
   (`rust/crates/nekodrop-core/src/updater.rs`) to
   `AybarsBarut/Archura-Windrop` releases and the
   `Archura-Windrop-Setup-v<version>-win-x64.exe` installer naming scheme.
4. **Turkish (`tr`) localization**: Added complete Turkish translations
   (`app/client/Locales/tr.json`, 1,129 keys) and wired Turkish into
   `nekodrop-core` (`l10n.rs`, `receive_sort.rs`), `nekodrop-gpui` (`pages.rs`,
   `shop.rs`), `ui/src/views/SettingsView.ts`, and `installer/nekodrop.iss`.
5. **In-place upgrade compatibility**: Preserved the existing Archura Windrop
   Inno Setup `AppId` (`{B89975A4-38C7-4D3B-A94D-7DA43474C625}`) and added
   cleanup for legacy v1.0.1 executable, shortcut, firewall rules, and autorun
   entries.
6. **Removal of upstream-only endpoints & assets**: Removed upstream private
   feedback worker calls, QQ/Telegram community links, sponsorship docs,
   upstream screenshots, and upstream-only CI workflows. Issue reporting opens
   `https://github.com/AybarsBarut/Archura-Windrop/issues/new`.

## Upstream Attribution & Third-Party Licenses

Full upstream contributor credits and third-party license notices are retained
in [docs/CREDITS.md](docs/CREDITS.md). The `licenses\` directory in the
installed package contains the license texts for GPL-2.0, GPUI (Apache-2.0),
WinAWDL (MIT), OWL / `awdld` (GPL-3.0), devourer (GPL-2.0), ForbiddenItlwm
(GPL-2.0), anDrop / Huawei Share (GPL-3.0), Quick Share reference (MIT),
HyperClix (MIT), Wintun, TAP-Windows6, and Wi-Fi firmware redistribution
notices.

## Disclaimer & Trademarks

- Archura Windrop is an independent open-source project and is **not**
  affiliated with, sponsored by, or endorsed by the upstream `nekodrop` project
  (`zheznanohana`), Apple, Microsoft, Google, Huawei, Xiaomi, OPPO, vivo, Honor,
  Intel, MediaTek, Realtek, or Qualcomm.
- AirDrop, iPhone, iPad, Mac, Windows, Quick Share, Huawei Share, Xiaomi Share,
  OPPO Share, LocalSend, and all other product names are trademarks of their
  respective owners and are used strictly for descriptive compatibility
  purposes.
- This software is provided "AS IS" under GPL-2.0-only without warranty of any
  kind. See [LICENSE](LICENSE) for full terms.
