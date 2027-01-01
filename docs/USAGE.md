# Using windrop

English · [简体中文](USAGE.zh-CN.md) · [Back to README](../README.md)

## Linked devices

1. Right-click a nearby device and choose **Linked devices**. Select additional endpoints, edit the local name and save. To merge groups, open one and choose **Merge group** beside the other, then save.
2. Right-click the group to move a route up with **↑** or remove it with **×**. The first entry is preferred. Select an entry to reach its original menu. Saving fewer than two entries dissolves the group.
3. Click a card or drop files onto it. Check the protocol and select **Send** on one available row. A recommendation never starts a transfer. Changes apply to future transfers. Cancel a running job explicitly before starting over.
4. Open the main status menu → **Linked devices** to manage offline groups or switch suggestions off. After discovery ends, a temporary endpoint appears independently. Select its restore hint and check the destination group before confirming. If several devices share a name, compare the model and ID suffix. Choose **Ignore for now** to use the independent card.

Links are local to this PC. A valid HTTPS LocalSend fingerprint can be saved as a certificate pin. A plugin may supply a stable node ID scoped to the signed-in account or network. Other entries, including AirDrop, require confirmation after discovery ends. Names and models only inform suggestions. Unknown presence requires manual choice. Automatic dispatch skips overlapping default targets and lists them for manual selection. Other defaults remain active. Authentication, receiving, relay and history still use the original protocol.

## What it does

- **Receive from iPhone, iPad, and Mac.** Your PC shows up in the Apple AirDrop sheet like any Apple device. Files land in the folder you choose (default `Downloads\windrop`, with optional auto-sorting by file type), and you can accept or decline each transfer right from the Windows notification.
- **Send from anywhere.**
  - Right-click files in Explorer → **Send with windrop** (Windows 11 top-level menu, classic menu, and *Send to*), or pick windrop in the Windows **Share** sheet.
  - Drag files, links, or browser-cached images onto the main panel, a device bubble, or the floating drag-to-send window.
  - Press `Ctrl+V` (or click **Paste**) in the main panel to send clipboard files, screenshots, URLs, or text.
  - Select files in Explorer and press your global shortcut (`Win+Shift+D` by default; customizable in Settings).
- **Six sharing protocols + cross-ecosystem relay.** Beyond native AirDrop (up to **74.6 MB/s** measured with the Rust engine), windrop includes **OPPO Share** (OPPO / OnePlus / realme), **Xiaomi Share** (two-way Lyra with Same-account/Everyone mode + QR fallback), **Google Quick Share**, **Huawei Share** (separate GPL-3.0 process), and **LocalSend v2**, plus rule-based one-way or two-way relay across ecosystems.
- **Stay online while using AirDrop.** On cards that support Concurrent mode, windrop drives the Wi-Fi chip directly — one virtual interface joins your Wi-Fi router while the other runs AWDL. Windows sees your internet connection as a virtual Ethernet adapter named **windrop**. The built-in Wi-Fi view supports scanning, hidden networks, auto-joining saved Windows profiles, and captive-portal sign-in pages.
- **Native Rust + GPUI desktop client (`v3.3.4+` Stable).** Zero .NET, zero WebView2. The unified window combines Home and Settings behind a collapsible sidebar (`☰`, remembering independent Home/Settings widths, sliding away from the taskbar, staying open on click-away, and remembering its dragged position). Supports native Windows **Mica / Mica Alt / Acrylic / Solid** materials, 9 instant-switch UI languages, a top-bar light/dark/system toggle, a live **card corner-radius** slider, a **UI font selector** with automatic Windows font validation & fallback, and **touch gestures** for single-finger tap, list scrolling, and slider dragging (`v3.3.6+`).
- **Radar, List, Grid, and Finder-style views.** Nearby devices appear on a fixed-center radar with a soft breathing halo and progress arcs, or in List, Grid, or a macOS Finder-like window. Outbound AirDrop sends stay bound to the selected peer's certificate handle so retries never target a namesake.
- **Rich Windows notifications & clipboard integration.** Received photos show inline previews with one-click copy; videos show extracted cover frames; `.url` / `.webloc` web links fetch Bilibili (`b23.tv`) and YouTube titles and covers; received plain text and Apple Notes copy straight to the clipboard. Supports 3-tier auto-accept (**Off**, **Contacts**, **Everyone**) and media format preference (**Compatible** JPEG/H.264 or **Original** HEIC/HEVC with optional sibling JPG conversion).
- **Contacts Only (Apple ID).** Sign in with your Apple ID (including the optional **Apple ID Plus** module for security-key accounts) or import a Mac's AirDrop certificate so your PC appears on your iPhone like a Mac and works with Contacts Only devices.
- **Self-healing background service.** `WinDropService` supervises the radio, AWDL daemon, and protocol engines, restarting anything that exits. A Windows Job object ensures radio processes are cleaned up automatically if the service crashes.

## Interface Preview

Starting with `v3.3.4`, Home and Settings live in one native GPUI window. Expand or collapse the left rail anytime, switch themes from the top right, drop or paste files on Home, and jump straight to **About & Updates** or **Wi-Fi** from the bottom of the sidebar.

<table>
  <tr>
    <td align="center"><img src="screenshots/gpui-home.png" width="320" alt="Main window: radar and recent transfers"><br><sub>Home: fixed-center radar, drop/paste zone, recent transfers</sub></td>
    <td align="center"><img src="screenshots/gpui-settings.png" width="440" alt="Settings: general and appearance"><br><sub>Settings: receive folder, sort by type, accent colour, card radius</sub></td>
  </tr>
</table>

## Install

> **Download only from official channels:** [GitHub Releases](../../../releases) or [github.com/AybarsBarut/Archura-Windrop](https://github.com/AybarsBarut/Archura-Windrop). Avoid third-party lookalike sites.

1. Download `windrop-<version>-setup.exe` and run it (`v3.3+` installers are slimmed down to **~19 MB**).
2. Setup will:
   - copy files to `C:\Program Files\windrop`;
   - **download only the Wi-Fi firmware your card needs** (checks local cache first, downloads on demand, and verifies SHA-256 before stopping any old service — internet access may be needed on first install);
   - generate a local code-signing certificate **on your PC**, sign and trust the tiny UMDF register-proxy driver, and **immediately delete the private key** (supported USB cards use WinUSB instead);
   - create the **windrop** TAP virtual adapter (TAP-Windows, signed by OpenVPN);
   - add inbound link-local-only firewall rules (`TCP 8771-8779, 18771-18779, 28771-28779` to avoid Hyper-V excluded port blocks, and `UDP 5353`);
   - install and start **WinDropService**.
3. The cat icon appears in the system tray. Open the panel and verify receiving is set to **Everyone** or **Contacts Only**.

- **SmartScreen notice:** Release installers are signed via SignPath (currently using SignPath's test certificate until the production SignPath Foundation certificate is issued, so SmartScreen may still prompt). See [Code Signing Policy](CODE-SIGNING.md).
- **Upgrading from older versions:** Running the new installer keeps your settings, signed-in accounts, history, and plugins while cleaning up legacy `v3.2.x` WPF files. If you ever need the legacy C# WPF client as a fallback, `v3.2.0` stays available on Releases.
- **LAN-share-only cards** (such as Intel AC 3165): Setup keeps Windows' native Wi-Fi driver untouched so you can use Xiaomi Share, LocalSend, Quick Share, and other LAN protocols immediately.

On first start in Concurrent mode, windrop takes the Wi-Fi card from the vendor driver and automatically reconnects to the Wi-Fi network Windows was using. The Windows Wi-Fi icon disappears; manage Wi-Fi from windrop's **Wi-Fi** panel at the bottom of the sidebar or from the tray menu.

### Updates

windrop checks GitHub for updates one minute after startup and every 6 hours thereafter, respecting your Windows system proxy and falling back to mirrors if GitHub is unreachable. When an update is available, a notification offers **Update**. windrop verifies the SHA-256 published on GitHub before running the installer (the cat icon animates fill progress while downloading in `v3.3.6+`) and never installs silently without confirmation.

From the **About & Updates** page you can:
- click **Check for updates** or inspect **Release notes**;
- expand **Update settings** to toggle auto-check, include or exclude preview releases, choose the download source (Auto / GitHub / Mirror), or auto-delete the installer after installation;
- click **Generate diagnostic report** or **Collect logs**, and jump to the website, GitHub Wiki, Issues, QQ group (`1137780084`), Telegram channel, License, and Credits.

There are two release channels:
- **Stable:** currently `v3.4.0`;
- **Preview:** built as fixes and new features land (e.g. `v3.3.6`). Untick *Include preview releases* to stay on Stable only.

### Uninstall

Use *Windows Settings → Apps → windrop → Uninstall*, or run `uninstall.ps1` in `C:\Program Files\windrop`. Uninstalling hands the Wi-Fi card back to its vendor driver, then removes the service, driver package, local certificate trust, and firewall rules.

## Everyday Usage

| I want to… | Do this |
|---|---|
| Receive files | Keep receiving on (top status bar shows *Ready*). On your iPhone, tap Share → AirDrop and select your PC |
| Choose who can send | Click the receiving status in the top bar or tray menu: **Receiving Off**, **Contacts Only** (configure under Settings → Accounts), or **Everyone** |
| Send files or links | Right-click files → **Send with windrop**, drag onto the main panel or floating drop window, or press `Ctrl+V` on Home to paste clipboard files, screenshots, URLs, or text |
| View transfer history | Switch between *Recent received* / *Recent sent* on Home, or click **All history** |
| Change Wi-Fi / hidden network | Open **Wi-Fi** from the bottom of the left rail or tray menu; pick a network or choose *Hidden network* |
| Campus / hotel sign-in page | After connecting, open **Wi-Fi** and click **Open sign-in page** under the current connection |
| Hand the card back to Windows | Tray or Settings → *Networking mode* → **Take the card on demand** |
| Change device name, save folder, auto-sort | Settings → **General** |
| Change theme, corner radius, font, or language | Settings → **General** (toggle Light / Dark / System anytime from the top-right icon) |
| Change global shortcut | Settings → **General**, click the shortcut field and press your new key combo (default `Win+Shift+D`) |

### Networking Modes

| Mode | Internet | AirDrop |
|---|---|---|
| **Wi-Fi and AirDrop together (Concurrent)** | Through windrop's own Wi-Fi connection ("windrop" virtual adapter) | Always available |
| **Take the card on demand** | Native Windows vendor driver at full speed | windrop takes the card only when a nearby iPhone opens AirDrop or you send, then hands it right back (card is offline during the transfer) |
| **AirDrop off / paused** | MT7925 keeps its active windrop Wi-Fi connection; other cards return Wi-Fi to Windows | Off |

> Some adapters (Realtek PCIe/USB cards, most MT7921 boards and MT7927) support On-Demand only. See [Card Compatibility](COMPATIBILITY.md) for the full list.

### Supported Wi-Fi Security (Concurrent Mode)

| Network type | Together mode |
|---|---|
| Open | ✅ |
| WPA / WPA2-Personal | ✅ |
| WPA2 / WPA3 transition | ✅ (joins with WPA2) |
| WPA2 with PMF required, WPA2-PSK-SHA256 | 🧪 Experimental |
| Captive portal (web login) | ✅ Open sign-in page from the Wi-Fi panel |
| Hidden SSID | ✅ |
| WPA3-Personal only (SAE) | 🧪 Experimental (hash-to-element-only networks, mostly 6 GHz, not yet supported) |
| Enhanced Open (OWE) | 🧪 Experimental |
| WPA2 / WPA3-Enterprise (802.1X, PEAP…) | ❌ Not yet supported; falls back to On-Demand |
| WEP, WPA/TKIP | ❌ Insecure; not planned |

### Contacts Only (Apple ID & Apple ID Plus)

Configure an Apple ID identity under **Settings → Accounts** to enable **Contacts Only** receiving and let your own iPhone see this PC just like one of your Macs:

- **Standard Apple ID sign-in:** Requests an AirDrop certificate from Apple just like a Mac (based on WirDrop's `appleid`, MIT), renews it automatically, and reads iCloud contacts (you can also import a `.vcf` contact file after signing in). First sign-in downloads a ~160 MB iCloud for Windows component from Apple (iCloud itself is not installed). Includes automatic `-27952` / 2FA 503 retries; your password is used once and never stored.
- **Apple ID Plus (`v3.3.5+`, optional):** For Apple ID accounts protected by hardware security keys (FIDO). Enable the built-in plugin under **Settings → Plugins → Accounts**, then turn on Apple ID Plus in Apple ID settings (see the [Apple ID Plus guide](APPLE-ID-PLUS.en.md)).
- **Import from a Mac:** Export `certificate.pem`, `key.pem` (encrypted PEM keys are supported with a passphrase prompt), and `validation_record.cms` on a Mac signed in to your Apple ID using [airdrop-keychain-extractor](https://github.com/seemoo-lab/airdrop-keychain-extractor), then select the folder in the import dialog (optionally with a `.vcf` contacts export).

Receiver-side Contacts Only filtering checks the sender's record against your contact hashes without verifying Apple's signature; it is a convenience filter that decides who can see this PC. Accepting without a prompt (**Always accept**, or automatic acceptance for contacts) is stricter: the sender must prove its Apple ID with a certificate and record signed by Apple.

### Multi-Ecosystem Sharing & Relay

Enable protocols as needed in **Settings → Sharing & relay** (turning one off immediately stops its engine process and frees memory):

- **OPPO Share (MTA v1 / v2):** Two-way transfers with OPPO / OnePlus / realme phones on the same Wi-Fi, discovered over Bluetooth. In Concurrent mode Android → PC is fast; PC → Android can be slow on routers that ignore `ADDBA` — switch to On-Demand or use Ethernet / a second NIC for large uploads.
- **Xiaomi Share (HyperOS / MIUI):** Choose Same-account (sign in once via QR) or Everyone (no sign-in) for native two-way Lyra / mDNS sharing. Auto-accept follows the global setting: only Everyone auto-accepts public Xiaomi offers. The no-login QR fallback remains. Works purely over LAN, even on cards without AWDL support (such as Intel AC 3165).
- **Google Quick Share:** Two-way transfers with Pixel, Samsung, and other Android devices with built-in Quick Share over LAN (multi-NIC + BLE/RFCOMM), with no extra phone app. Verify the pairing code before accepting; supports files and web URLs.
- **Huawei Share (experimental):** Two-way LAN sharing with Huawei / HarmonyOS phones and tablets. Powered by [anDrop](https://github.com/TakeruF/androp) (GPL-3.0) in its own `windrop-huaweishare.exe` process; prefers the station TAP interface in Concurrent mode.
- **LocalSend v2:** Two-way file and URL sharing with any device running [LocalSend](https://localsend.org/) (Android, iOS, macOS, Windows, Linux) over mTLS on port `53317`. Devices appear right on the radar. Avoid running the official LocalSend app on the same PC at the same time.
- **Rule-based cross-ecosystem relay:** Define "from device → to device" rules (or add two-way pairs in one click) to automatically receive and forward files and text attachments across AirDrop, OPPO Share, and LocalSend. Only sources matching a rule are auto-forwarded; if the destination is offline, files stay safely on your PC.

### Advanced & Experimental Options

Available under **Settings → Adapter & advanced**:

- **High-throughput mode (Wi-Fi 6 HE80 + MTU 1500):** Advertises Apple AWDL Wi-Fi 6 (HE80) in 5 GHz 80 MHz and raises `awdl0` MTU to `1500`. Combined with the Rust engine and lock-free SHM data plane, AX201, MT7922, and MT7925 reach **40–74 MB/s** in real-world tests.
- **Cross-channel time sharing:** Signals to Apple devices when windrop's Concurrent Wi-Fi is on a different 5 GHz channel than AirDrop (44 / 149); you can also pin a fixed AirDrop channel.
- **Experimental Wi-Fi 6 internet (Intel):** Joins Wi-Fi 6 routers with 802.11ax in Concurrent mode (conservative profile, no 6 GHz). Turn off if connections drop.
- **Bluetooth diagnostic scan:** Scans nearby sharing advertisements with MAC addresses and private fields automatically redacted for bug reports.
- **Standby BLE beacon (`WINDROP_BLE_STANDBY=1`):** Optional environment variable (off by default) to keep a low-duty-cycle BLE AirDrop advertisement active while idle.

### A device does not appear in the list

An Apple device must enter AirDrop listening mode before it lists nearby receivers, and iOS/macOS's AWDL stack occasionally gets stuck: the phone spins endlessly and never lists the PC, while the PC sees the phone and transfers *from* the phone still work.

Try these steps on the Apple device first:

1. **Restart the Apple device** (the most reliable fix on stuck iOS 18+ stacks);
2. Toggle Bluetooth off and on, then Wi-Fi off and on;
3. Set AirDrop to *Everyone for 10 Minutes* and leave the share sheet open;
4. Unlock the device and disable Focus mode.

If the issue persists, export a redacted report from **About & Updates → Generate diagnostic report** — see [Troubleshooting & Diagnostics](SUPPORT.md).
