# Troubleshooting, restore and diagnostic report

English · [简体中文](SUPPORT.zh-CN.md) · [Back to README](../README.md)

## Troubleshooting

| Symptom | Try |
|---|---|
| iPhone doesn't see the PC | Set the iPhone's AirDrop to *Everyone for 10 Minutes* (or *Contacts Only* if this PC has an Apple ID identity), toggle it off and on to clear stale cache, and keep the phone unlocked nearby. On stuck iOS 18+ AWDL stacks, **restart the phone** |
| The PC takes long to find the iPhone | Make sure Bluetooth is enabled: the PC wakes iPhones via a BLE beacon. When it cannot send one, the diagnostic report shows `beacon: false` and the reason |
| Sending to the iPhone is slow | If windrop's 5 GHz Wi-Fi is on a different channel from AirDrop (44 or 149), throughput drops. Disconnect Wi-Fi in windrop, move the router to the same channel, or turn on cross-channel time sharing in Advanced settings |
| AirDrop stops working once windrop joins Wi-Fi | The router's 5 GHz channel differs from AirDrop's (44 or 149): enable *Settings → Adapter & advanced → Time sharing when Wi-Fi and AirDrop use different channels*, or disconnect Wi-Fi in windrop if the PC uses Ethernet ([#35](../../../issues/35)) |
| The PC shows up twice on the iPhone | Cached record from an earlier run. Toggle AirDrop off and on on the iPhone |
| `v3.3+` first install fails to fetch firmware | `v3.3+` installers (~19 MB) download only your card's firmware on demand and verify its SHA-256. Ensure internet / proxy access on first install and retry |
| Custom Windows system font causes hover or UI issues | Upgrade to `v3.3.6+`, which validates Windows system fonts with automatic fallback and adds a **UI font** selector under *Settings → General* |
| Legacy `.windroptheme` XAML styles don't apply after upgrading to `v3.3.4+` | `v3.3.4+` uses the native Rust + GPUI client: it reuses `.windroptheme` colors, backdrop materials, and corner radii, but no longer executes legacy WPF `styles.xaml`. Stay on `v3.2.0` from Releases if you need WPF XAML themes |
| No internet | Open **Wi-Fi** from the bottom of the left rail or tray menu and verify connection. The network may require captive-portal login, or be WPA3-only / 802.1X Enterprise (see [Using windrop](USAGE.md)) |
| Sites stop loading when you enable Clash TUN | Enable the built-in **Clash TUN switching** plugin, or manually [set the outbound interface to windrop](#flclash-and-mihomo-tun) |
| The Windows Wi-Fi icon disappeared | Expected in Concurrent mode: windrop owns the card. Use windrop's **Wi-Fi** panel, or switch to *On-Demand* |
| An app or game refuses to log in / shows no QR code in Concurrent mode | Some apps check for a Windows wireless adapter, whereas windrop exposes a wired-type TAP adapter. Switch to *On-Demand* for those apps ([#33](../../../issues/33)) |
| USB RTL8832CU shows up as a driver CD after replug | `v3.3.5+` automatically switches it out of `0BDA:1A2B` CD mode back to Wi-Fi mode when taking the card |
| USB RTL8821CU stalls at `polling FW boot` or finds no devices | Disable the dongle's built-in `MI_00` Bluetooth in Device Manager and use a separate external BLE adapter that supports the LE peripheral role (see [Card Compatibility](COMPATIBILITY.md)) |
| Unsupported legacy card such as Intel AC 3165 | `v3.3.5+` lets you install without touching the vendor Wi-Fi driver so you can use Xiaomi Share, LocalSend, Quick Share, and other LAN protocols |
| Something else | Open an [issue](../../../issues) with the [diagnostic report](#reporting-a-problem-the-diagnostic-report) |

### FlClash and mihomo TUN

If FlClash or mihomo starts TUN successfully but sites that worked with TUN off stop loading, check the outbound interface. In *Wi-Fi and AirDrop together* mode, windrop may be your only internet connection, and automatic interface selection can skip its TAP adapter. With TUN off, run this in PowerShell and look for the windrop adapter in the `InterfaceAlias` column.

```powershell
Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' | Format-Table InterfaceAlias, NextHop
```

If the adapter has no default route, check the connection in windrop’s **Wi-Fi** panel first.

- In **FlClash for Windows (v0.9.5)**, open **Network → Options**, set **Outbound interface** to **Custom** and enter the alias in **Interface name** (normally `windrop`).
- In **mihomo**, set `interface-name: "windrop"` at the top level of the active YAML configuration, using the alias shown above. Reload the configuration. [mihomo outbound interface setting](https://wiki.metacubex.one/en/config/general/#outbound-interface)

An explicit outbound interface takes precedence over `tun.auto-detect-interface`. Enable TUN and retry the same site. When you switch to another internet connection, restore the previous interface setting (remove the YAML entry if you added it) and reload the client configuration.

#### Follow windrop's connection automatically

windrop turns on the **Clash TUN switching** module when it finds the TUN adapter of a Clash client with a mihomo core (since v2.8.8). You can also add or remove it in **Settings → Plugins**; once removed, it is not turned on by itself again. The watcher starts at sign-in and discovers compatible running proxy cores.

The same rules apply to every adapter supported by windrop. The watcher uses the exact TAP ID reported by the service with a live IPv4 address and gateway.

| windrop mode | Proxy outbound interface |
|---|---|
| Wi-Fi and AirDrop together | Select the connected station TAP when the card provides one. |
| AirDrop only when sharing | Restore the original setting when Wi-Fi goes back to Windows. |
| AirDrop off | Keep the TAP while Wi-Fi stays connected through it. Restore the original setting if the TAP goes away. |

Cards without a station TAP keep the proxy's existing setting. Changes to the core's runtime `interface-name` apply to new connections. A native driver handoff can still interrupt Wi-Fi until Windows reconnects.

| Client | What the installer option can discover |
|---|---|
| FlClash for Windows | Its existing authenticated IPv4 loopback controller via FlClash preferences. Turn on **External Controller** once in FlClash if it is disabled, with an address on `127.0.0.1` and a secret. |
| Clash Verge Rev | Its existing local mihomo named pipe. The external HTTP controller can stay disabled. |
| Clash clients with a compatible core, including standalone mihomo | A local named pipe or authenticated IPv4 loopback controller configured in the core's active YAML. The watcher checks the core's absolute `-f` or `-d`, its installation folder, and the standard Clash and mihomo config folders. |

The core must support reading and updating `interface-name` via `/configs`. Original Dreamacro Clash v1.18.0 lacks that API support. The watcher writes per-client status in `%LOCALAPPDATA%\windrop\flclash-link`.

## Something went wrong? One-click restore

Start menu → **windrop - restore Windows Wi-Fi** (or double-click `restore.cmd` in `C:\Program Files\windrop`). It is standalone (works even if windrop's install folder is damaged), stops windrop, hands PCIe, CNVi, or USB adapters back to their vendor driver, removes windrop's driver packages, and brings Windows Wi-Fi back regardless of what state the card was left in. windrop stays installed — rerun the installer whenever you want to re-enable it. See `C:\ProgramData\windrop\restore.log` for the recovery log.

> Note: `v3.3+` binds radio child processes to a Windows Job object under `WinDropService`, so even an unexpected service crash terminates the radio cleanly instead of leaving the card wedged.

## Reporting a problem: the diagnostic report

Logs are what let us fix things, especially on cards we don't have. Please attach them to every [issue](../../../issues).

1. Open **About & Updates** (the `ⓘ` icon at the bottom of the left rail) and click **Generate diagnostic report…** (also available from Start menu → **windrop - diagnostic report** or the tray menu). Click **Collect logs** beside it if you need the raw log bundle. Allow the administrator prompt so service logs and driver state can be read.
2. Two files appear on your Desktop and the report opens automatically:
   - `windrop-report-<time>.md`: a summary, step-by-step radio startup checks (driver bind → firmware → PNVM → init → ready), system/card/driver/network/Bluetooth info, unified `windrop-engine.exe` AirDrop worker status, a discovery timeline with timing breakdowns, and key log lines (with stale logs flagged). It is also copied to your clipboard — **paste it directly into the issue**.
   - `windrop-logs-<time>.txt`: the full redacted logs — **drag it into the issue** as an attachment.
3. SSIDs, MAC and private IP addresses, your user name, and computer name are replaced with placeholders such as `<SSID-1>` and `<MAC-2>`. Nothing is uploaded automatically. Review the file before posting.

**On an older windrop or before installing**, download [`installer/report.ps1`](../installer/report.ps1) and run `powershell -ExecutionPolicy Bypass -File report.ps1`. You can also inspect local logs manually:

| File | What's in it |
|---|---|
| `C:\ProgramData\windrop\service.log` (and `service.log.1`) | the service, radio (firmware, AWDL, Wi-Fi), and `awdld` (administrator read access) |
| `%LocalAppData%\windrop\engine.log` (and `engine.log.old`) | AirDrop and LAN protocol engines: discovery, Bluetooth beacon, transfers |
| `%LocalAppData%\windrop\airdrop-speed.log` | AirDrop receive phase timing and throughput samples |
| `%LocalAppData%\windrop\appleid\appleid.log` | Apple ID sign-in & Anisette helper log (auto-redacted in diagnostic reports and exportable from Settings → Accounts) |
| `C:\ProgramData\windrop\install.log` | installer: on-demand firmware download, driver, TAP adapter, firewall, service |
| `C:\ProgramData\windrop\restore.log` | one-click restore log |
