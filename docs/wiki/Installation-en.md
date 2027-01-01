# Installation

[简体中文](Installation) · English

## Check four things first

1. **Windows**: Windows 10 version 2004 (build 19041) or later, or Windows 11, 64-bit. Older Windows 10 (such as 1903) can't install it because the proxy driver needs UMDF 2.31, which arrived in 2004. Upgrading to Windows 10 22H2 is recommended ([#154](https://github.com/AybarsBarut/Archura-Windrop/issues/154)).
2. **Wi-Fi card**: listed in [Supported cards](Supported-Cards-en). If it isn't, setup stops at the card check and explains why. (For LAN-share-only cards such as Intel AC 3165, `v3.3.5+` lets you install without touching the vendor Wi-Fi driver so you can use Xiaomi Share, LocalSend, and other LAN protocols.)
3. **Bluetooth**: on and working. Without Bluetooth, iPhones rarely discover the PC.
4. **Internet access on first install**: `v3.3+` installers are slimmed to **~19 MB** and no longer bundle firmware for every vendor; setup downloads only the firmware your detected card needs and checks its SHA-256 (skipped if already cached).

Making a Windows restore point beforehand is good practice: search the Start menu for "Create a restore point".

## Steps

1. Open the [Releases page](https://github.com/AybarsBarut/Archura-Windrop/releases/latest) or the official website [github.com/AybarsBarut/Archura-Windrop](https://github.com/AybarsBarut/Archura-Windrop) (**the only official download sources** — never download from lookalike sites like `neko-drop.com`) and download `windrop-<version>-setup.exe`.
2. Run it. If Windows SmartScreen says "Windows protected your PC", click **More info → Run anyway**.
   - Release installers are signed via SignPath, currently using a test certificate until the production SignPath Foundation certificate is issued. Every binary is built directly from the open-source repository.
3. Click through the wizard (administrator rights required).
4. When it finishes, the cat icon appears in the system tray. Open the panel and verify the top status shows **Ready** with receiving turned on.

## What the installer does

Knowing this makes later behaviour easier to understand:

- Copies the app to `C:\Program Files\windrop` (the unified Rust protocol engine `windrop-engine.exe` + native Rust/GPUI client `windrop.exe`, with no .NET runtime or embedded Python; upgrading over `v3.2.x` automatically cleans up legacy WPF files).
- **Fetches Wi-Fi firmware on demand**: checks the local cache first, downloads only the firmware for your card if missing, and verifies its SHA-256 before stopping any running service.
- **On your own PC**, generates a local code-signing certificate, uses it to sign and trust the tiny UMDF register-proxy driver, then **deletes the private key immediately**. That certificate can never sign anything else, and you don't need to disable Secure Boot or turn on Windows test signing. (Supported USB adapters use WinUSB instead.)
- Creates a virtual network adapter named **windrop** (TAP-Windows, signed by OpenVPN). In Concurrent mode Windows reaches the internet through it and treats it as a wired adapter.
- Adds inbound firewall rules: AirDrop allows link-local addresses only (TCP 8771-8779, 18771-18779, 28771-28779 and UDP 5353 for mDNS); OPPO Share, Xiaomi Share, LocalSend, Quick Share, and Huawei Share allow the local subnet only. Old Block rules targeting windrop are also cleaned up ([#277](https://github.com/AybarsBarut/Archura-Windrop/issues/277)).
- Installs and starts the background service **WinDropService** (also backed by `windrop-engine.exe`), set to start with Windows.
- Adds three Start menu shortcuts under the **windrop** folder: **windrop**, **windrop - restore Windows Wi-Fi** (one-click rollback), and **windrop - diagnostic report**.

## What happens on first start

The default mode is **Wi-Fi and AirDrop together**. On cards that support Concurrent mode:

- windrop takes the card from the vendor driver and **reconnects automatically to the Wi-Fi Windows was using** (it reads saved SSID and credentials from Windows so you don't have to retype them).
- **The Windows taskbar Wi-Fi icon disappears.** This is expected. Use the **Wi-Fi** panel at the bottom of windrop's sidebar or from the tray menu to manage Wi-Fi.
- Your connection pauses for a few seconds during the handoff.

If your card [supports On demand only](Supported-Cards-en) (BE200, most MT7921 boards, MT7927, and all Realtek PCIe / USB cards), or your [network profile](Modes-Concurrent-vs-On-Demand-en) needs an interactive 802.1X sign-in, windrop automatically switches to **AirDrop only when sharing** and leaves Windows Wi-Fi untouched.

Not sure which mode fits best? See [Modes](Modes-Concurrent-vs-On-Demand-en).

## Why some features aren't visible at first

**A fresh install enables only AirDrop and the radar view.** Everything else is an optional module: OPPO Share, Xiaomi Share, LocalSend, Quick Share, Huawei Share, relay, the floating drop window, list / grid / Finder views, Apple ID Plus, and more. Turn them on in **Settings → Plugins** (nothing extra to download; turning a module off frees its memory right away). Upgrading over an existing install keeps your settings, accounts, history, and enabled modules. See [Plugins, store and themes](Plugins-Store-and-Themes-en).

## Language

The UI ships in 10 languages — 简体中文, English, 繁體中文, 日本語, 한국어, Français, Español, Русский, Українська, and ไทย — with instant switching under **Settings → General → Language**. Help improve translations on [Crowdin](https://crowdin.com/project/windrop).

## Next

- Sending and receiving: [Sending and receiving](Sending-and-Receiving-en).
- iPhone can't see the PC: set AirDrop on the iPhone to **Everyone for 10 Minutes**, then check the [FAQ](FAQ-and-Troubleshooting-en).
- Want to back out: Start menu → **windrop - restore Windows Wi-Fi**; see [Uninstall and restore](Uninstall-and-Restore-Wi-Fi-en).

## Upgrading & legacy fallback

windrop checks for updates automatically and notifies you — click **Update** to install in place without uninstalling first. If you need the previous C# WPF client (for example for legacy XAML themes), `v3.2.0` stays downloadable on Releases. See [Updates and release channels](Release-Channels-en).
