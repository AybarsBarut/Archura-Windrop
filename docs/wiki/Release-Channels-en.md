# Updates and release channels

[简体中文](Release-Channels) · English

## Two channels

| Channel | What it is | Who it's for |
|---|---|---|
| **Stable** (marked Latest on GitHub) | Proven and locked release. Current Stable is **`v3.9.4`** (see [latest stable release](https://github.com/AybarsBarut/Archura-Windrop/releases/latest)) | People who just want it to work reliably |
| **Preview** (marked Pre-release on GitHub) | Built as fixes and new features land (e.g. `v3.3.6`); brings the latest fixes and card support, occasionally with rough edges | People waiting on a specific fix, new Wi-Fi card support, or happy to help test |

Many bug fixes and hardware additions land in Preview first. If an issue says a fix is in a Preview build, keep **Include preview releases** turned on to get it right away.

Every release's full notes are in the [changelog](https://github.com/AybarsBarut/Archura-Windrop/blob/main/CHANGELOG.md), labelled Stable or Preview.

GitHub Releases keeps the latest 5 non-stable releases (previews/betas) and every Stable release since `v2.8.0` (except withdrawn ones); older builds remain available as Git tags.

> **Need the legacy C# WPF client?** Starting with `v3.3.4`, Stable ships the native Rust + GPUI client (~19 MB). If you rely on legacy WPF XAML themes or the old UI, [`v3.2.0`](https://github.com/AybarsBarut/Archura-Windrop/releases/tag/v3.2.0) remains downloadable on Releases.

## Configuring updates in "About & Updates"

Click the **`ⓘ` About & Updates** icon at the bottom of the left rail and expand **Update settings**:

- **Check for updates automatically**: on by default; turn off to disable background checks.
- **Include preview releases**: on by default; turn off to stay on Stable releases only.
- **Download source**: **Auto** (GitHub first, falling back to mirrors), **GitHub**, or **Mirror**. Pick a mirror if GitHub downloads are slow — mirrors only serve the installer, while the **SHA-256 verification hash always comes from GitHub**.
- **Delete installer after installation**: on by default; deletes the downloaded file only after a successful install (kept if installation fails or is cancelled so you can retry).

The page also puts **Check for updates**, **Release notes**, and direct links to the website, GitHub repo, Wiki, Issues, QQ group (`1137780084`), Telegram channel, License, and Credits in one place.

## How automatic updates work

- windrop checks GitHub about one minute after startup and every 6 hours afterwards, using your Windows system proxy and falling back to GitHub web pages if `api.github.com` is blocked or rate-limited.
- When a newer build is found, a notification appears. Clicking **Update** downloads the installer (in `v3.3.6+`, the cat icon animates fill progress as it downloads) → checks its SHA-256 against GitHub → launches the installer (Windows asks for administrator rights).
- **It never installs silently without confirmation.** Click **Later** to skip.
- Updating installs in place, keeping your settings, accounts, history, and plugins — no need to uninstall first. Upgrading from `v3.2.x` to `v3.3+` automatically cleans up leftover WPF files.

## When an automatic update fails

- **Slow or dropped download**: switch *Download source* under *Update settings* to a mirror and retry.
- **GitHub API rate limit or check failed**: usually caused by a shared exit IP or proxy. Try again later, or download `windrop-<version>-setup.exe` manually from [Releases](https://github.com/AybarsBarut/Archura-Windrop/releases) and install over your existing copy.
- **Firmware fetch error when upgrading to `v3.3+`**: `v3.3+` fetches only your detected card's Wi-Fi firmware on demand during setup; ensure internet access is working and retry.

## Installer signing

Release installers receive free code signing from [SignPath Foundation](https://signpath.org), currently using SignPath's test certificate until the production certificate is issued. Until then Windows SmartScreen may still warn — click **More info → Run anyway**. Every binary is built from the open-source repo; see the [code signing policy](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/CODE-SIGNING.md).
