# windrop Wiki

[简体中文](Home) · English

windrop is an open-source Windows app that lets **the Wi-Fi card already built into your laptop (or desktop) send and receive AirDrop with iPhones, iPads and Macs**. The Apple device needs no app, and the PC needs no USB dongle (though selected USB adapters are also supported), no Secure Boot changes and no virtual machine.

It can also share with Android phones (**OPPO Share**, **Xiaomi Share**, **Google Quick Share**, **Huawei Share**) and devices running **LocalSend**, plus rule-based cross-ecosystem relay.

> Starting with `v3.3.4`, the Stable release uses a **native Rust + GPUI client** and a **unified Rust protocol engine** (zero .NET, zero WebView2, installer slimmed to **~19 MB**). The legacy C# WPF client stays available as `v3.2.0` on Releases.

This wiki explains, in plain language, what windrop does, how to install it, why things like "my Windows Wi-Fi icon disappeared" happen, and what to do when something goes wrong.

![The windrop GPUI panel showing nearby devices on the radar (Chinese interface shown)](https://raw.githubusercontent.com/AybarsBarut/Archura-Windrop/main/docs/screenshots/gpui-home.png)

## Start here

| I want to… | Read |
|---|---|
| Check whether my Wi-Fi card works | [Supported cards](Supported-Cards-en) |
| Install windrop | [Installation](Installation-en) |
| Send and receive my first file | [Sending and receiving](Sending-and-Receiving-en) |
| Understand "Wi-Fi and AirDrop together" vs "AirDrop only when sharing" | [Modes: Concurrent vs On demand](Modes-Concurrent-vs-On-Demand-en) |
| Learn how it actually works | [How it works](How-It-Works-en) |
| Be visible to iPhones set to Contacts Only | [Apple ID and Contacts Only](Apple-ID-Contacts-Only-en) |
| Share with Android phones or LocalSend | [Android and LocalSend](Android-and-LocalSend-en) |
| Add OPPO Share, the floating drop window, themes and other extras | [Plugins, store and themes](Plugins-Store-and-Themes-en) |
| Fix a problem | [FAQ and troubleshooting](FAQ-and-Troubleshooting-en) |
| Report a bug to the developers | [Diagnostics and feedback](Diagnostics-and-Feedback-en) |
| Give the card back to Windows / uninstall | [Uninstall and restore Windows Wi-Fi](Uninstall-and-Restore-Wi-Fi-en) |
| Choose stable or preview builds | [Updates and release channels](Release-Channels-en) |

## windrop in thirty seconds

- **AirDrop needs the card to speak Apple's dialect.** Apple devices transfer files over a direct wireless link called AWDL. The Wi-Fi driver Windows ships doesn't speak it.
- **So windrop temporarily takes over your Wi-Fi card.** It swaps the vendor's driver for a tiny proxy driver (or WinUSB on supported USB cards), then drives the card from its own user-mode programs so it can speak AWDL and (on supported cards) stay connected to your router at the same time.
- **While windrop holds the card, Windows can't see a Wi-Fi card any more.** That's why the taskbar Wi-Fi icon disappears and the mobile hotspot won't start. This is expected — manage Wi-Fi from the **Wi-Fi** panel at the bottom of windrop's sidebar; see [Modes](Modes-Concurrent-vs-On-Demand-en).
- **Bluetooth has to work.** iPhones use Bluetooth to notice nearby AirDrop devices, and the PC uses Bluetooth to wake the iPhone.
- **A new install starts with the essentials:** AirDrop and the radar view. Turn on OPPO Share, Xiaomi Share, Quick Share, LocalSend, the floating drop window, Apple ID Plus, and more in **Settings → Plugins** (disabled modules free memory immediately); see [Plugins, store and themes](Plugins-Store-and-Themes-en).
- **You can always undo it in one click:** Start menu → **windrop - restore Windows Wi-Fi** hands the card straight back to the vendor's Windows driver.

## Requirements

- Windows 10 version 2004 (build 19041) or later, or Windows 11, 64-bit.
- A [supported Wi-Fi card](Supported-Cards-en) (Intel, selected MediaTek / AMD, selected Realtek PCIe / USB; LAN-share-only cards like Intel AC 3165 can also install for LAN protocols without AirDrop).
- Bluetooth turned on and working (required for AirDrop and OPPO Share).
- Internet access on first install (`v3.3+` downloads only your card's Wi-Fi firmware on demand and verifies its SHA-256).

## Links

- Official website and downloads: <https://github.com/AybarsBarut/Archura-Windrop>
- Source code and downloads: <https://github.com/AybarsBarut/Archura-Windrop>
- Latest release: <https://github.com/AybarsBarut/Archura-Windrop/releases/latest>
- Changelog: <https://github.com/AybarsBarut/Archura-Windrop/blob/main/CHANGELOG.md>
- Help translate the app: <https://crowdin.com/project/windrop>
- User QQ group: **1137780084**

> windrop is an independent open-source project (GPL-2.0), not affiliated with Apple, Google, Huawei, Xiaomi, Intel, MediaTek or Realtek. It temporarily takes over your Wi-Fi card, is experimental, and comes with no warranty.
