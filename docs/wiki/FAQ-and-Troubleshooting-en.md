# FAQ and troubleshooting

[简体中文](FAQ-and-Troubleshooting) · English

The two most important things first:

- **Something's badly wrong, or you've lost internet**: Start menu → **windrop - restore Windows Wi-Fi** gives the card straight back to Windows (see [Uninstall and restore](Uninstall-and-Restore-Wi-Fi-en)).
- **You want the developers to look**: click the `ⓘ` icon in the lower-left sidebar to open **About & updates → Generate diagnostic report** (also available from the tray menu or Start menu) and open an issue (see [Diagnostics and feedback](Diagnostics-and-Feedback-en)). Since `v3.3.6`, diagnostics recognize the unified AirDrop worker and flag stale logs from earlier runs ([#545](https://github.com/AybarsBarut/Archura-Windrop/issues/545)).

---

## 1. Finding devices

### The iPhone can't see the PC

Try in order:

1. Set AirDrop on the iPhone to **Everyone for 10 Minutes** (Contacts Only also works if the PC has an Apple ID identity).
2. Turn AirDrop off and on again on the iPhone (clears stale cached entries).
3. Unlock the iPhone, keep the screen on and the share sheet open, near the PC; turn off Focus.
4. **Make sure the PC's Bluetooth is on and working.** AirDrop says hello over Bluetooth first; without it iPhones rarely see the PC. If the radar says "Windows did not start Bluetooth advertising…", Bluetooth is the problem.
5. Check windrop says "Ready to share" and the receiving dropdown at the top is not set to Off.
6. In **On-demand mode**, the iPhone sees the PC only after the PC has taken the card, a few seconds later. You can also click **Start looking** on the radar.

### The PC sees the iPhone, but the iPhone doesn't list the PC (iPhone → PC still works)

This is usually the iPhone's AirDrop state getting stuck: it spins forever and never lists the PC. On one iPhone 14 Pro (iOS 18.7.8), the only fix was **restarting the iPhone**. Try in this order:

1. Restart the Apple device;
2. Toggle Bluetooth off and on, and Wi-Fi off and on;
3. Set AirDrop to Everyone for 10 Minutes and stay on the share sheet;
4. Unlock the screen and turn off Focus.

If no phone can see this PC, Windows Firewall may have a Block rule for windrop. Run the latest installer again; it removes such rules ([#277](https://github.com/AybarsBarut/Archura-Windrop/issues/277)).

### iPadOS 26.4 / Apple N1 devices can't see the PC, or the PC vanishes mid-transfer

- **MediaTek MT7921 (RZ608) with iPadOS 26.4 / Apple N1**: iPadOS 26.4 on Apple N1 drops plain AWDL Data frames. Update to `v3.3.5+`, which sends AWDL data as QoS Data (unicast TID 0, multicast TID 6; multicast on MT7922 / MT7920 is QoS Data too) just like Apple devices.
- **Transfers stall mid-way and the PC disappears from the share sheet**: iPhones and iPads often go 2–9 seconds mid-transfer without sending an Action frame the PC hears. `v3.3.5+` keeps peers in `awdld` for **10 seconds** after their last Action or Data frame (instead of dropping them after 2 seconds without an Action frame), preventing premature stalls and AWDL address rotation.
- **iOS 18+ / 26+ devices still can't find the PC**: update to the latest release (which also includes automatic Apple N1 unicast black-hole recovery) and restart the Apple device to reset a stuck AWDL stack, as noted above.

### After the PC wakes from sleep, the iPhone can't find it

Fixed in v2.6.5 ([#263](https://github.com/AybarsBarut/Archura-Windrop/issues/263)); please update. If it still happens, choose **AirDrop off** under **Wi-Fi and AirDrop** in the tray menu, switch back to your usual mode, and send a diagnostic report.

### The PC sees the iPhone but not the Mac

A Mac's AirDrop sometimes stays on channel 6 while the PC follows the iPhone on 149. Set **Settings → Card & advanced → Experimental → "Pin AirDrop to a channel"** to 6 and try again. Set it back to Automatic afterwards, or sharing with iPhones may suffer ([#234](https://github.com/AybarsBarut/Archura-Windrop/issues/234)).

### The PC only sees the iPhone while it is sending, never otherwise

Two common causes:

1. **The iPhone's AirDrop is "Contacts Only" and the PC has no Apple ID signed in.** The iPhone tells its name only to devices it knows, so it is never listed; the moment you open the share sheet it broadcasts fully, which is why it shows up "only while sending". Set the iPhone's AirDrop to **Everyone for 10 Minutes**, or sign the PC in with the same Apple ID (see [Apple ID and Contacts Only](Apple-ID-Contacts-Only-en)). The radar says so directly.
2. **The phone and the PC are on two different access points whose 5 GHz channels differ.** AWDL is only visible on one channel: with the phone roamed to the second AP and the PC still on channel 149 of the first, the two cannot hear each other at all. A mesh with a wired backhaul does not need different channels to avoid interference: set both APs' 5 GHz to the same channel (149/80, for example), or "forget" the second AP on the phone so it stays on the main one.

### The PC is slow to find the iPhone

The PC wakes iPhones with a Bluetooth beacon. Make sure Bluetooth is on; if the beacon can't be sent, the diagnostic report says why. Versions v3.0.8–v3.1.0 also auto-retry the wake beacon after ~8 seconds (up to twice), wake again when you reopen or return to the send window within 90 seconds, and retry after 0.15 s if the iPhone drops a warmup connection ([#473](https://github.com/AybarsBarut/Archura-Windrop/issues/473)).

### The PC appears twice on the iPhone

A stale cached entry from an earlier run. Turn AirDrop off and on again on the iPhone.

### AirDrop stops working once windrop joins Wi-Fi

Most likely the router's 5 GHz channel differs from AirDrop's (44 or 149) and the card can't keep up hopping between them. You can:

- turn on **Settings → Card & advanced → Experimental → "Apple-style time sharing when Wi-Fi and AirDrop use different channels"** ([#35](https://github.com/AybarsBarut/Archura-Windrop/issues/35));
- if the PC is on Ethernet, disconnect windrop's Wi-Fi in the **Wi-Fi…** window;
- or move the router's 5 GHz channel to 44 or 149.

### In some countries/regions the iPhone never sees the PC

Where the card refuses the country code, the 5 GHz AirDrop channel starts "passive": the PC sends nothing until it hears an iPhone or a nearby router. Try **Experimental → "Faster unlock of a passive 5 GHz channel"**.

### Both sides see each other, but every transfer times out

Older versions had a bug that caused this; it's fixed ([#30](https://github.com/AybarsBarut/Archura-Windrop/issues/30)), so update to the latest version first. If transfers still time out, send a [diagnostic report](Diagnostics-and-Feedback-en).

---

## 2. Speed

### Sending to the iPhone is slow

- It's slower when windrop's 5 GHz Wi-Fi is on a different channel than AirDrop. Disconnecting windrop's Wi-Fi (for example while on Ethernet), or moving the router to AirDrop's channel, helps a lot.
- With an Intel card, update to v2.7.10 or later. It improves sending across different channels: one tested PC went from 5.5 MB/s to 38.3 MB/s ([#333](https://github.com/AybarsBarut/Archura-Windrop/issues/333)).
- Try **Experimental → "High-throughput mode (Wi-Fi 6 HE80 + MTU 1500)"** (for AX200 and newer, MT7922, MT7925; turn it off if transfers stall).

### Large files from the iPhone arrive slowly

Before v2.7.10, receiving large files on Intel cards could drop to tens of KB/s. After updating, one AX210 went from 20 KB/s to 26.4 MB/s ([#328](https://github.com/AybarsBarut/Archura-Windrop/issues/328)). Sending on Intel BE200 was boosted to ~32 MB/s in `v3.3.0` ([#528](https://github.com/AybarsBarut/Archura-Windrop/pull/528)); with a BE201, On demand is still recommended for receiving large files.

### Internet is slower in Concurrent mode

Expected: the card time-shares between your router and AirDrop. For full-speed internet, switch to **AirDrop only when sharing**. Intel cards also have two experimental switches, off by default: "Experimental Wi-Fi 6 internet" and "Experimental data-plane acceleration". Turn them off if anything misbehaves.

---

## 3. Internet and Windows Wi-Fi

### The Windows Wi-Fi icon is gone / WLAN is missing from Settings

**Expected in Concurrent mode**: windrop holds the card, Windows doesn't see a Wi-Fi card, and internet goes through the "wired" adapter named windrop. Change networks with tray → **Wi-Fi…**. For Windows' own Wi-Fi, switch to **AirDrop only when sharing** or **AirDrop off**. See [Modes](Modes-Concurrent-vs-On-Demand-en).

### After boot I'm offline until windrop starts

In Concurrent mode the card belongs to windrop from boot on, so Windows can't connect first. To be online right at boot, use On demand ([#159](https://github.com/AybarsBarut/Archura-Windrop/issues/159)).

### Mobile hotspot won't start

You can't run a hotspot while windrop holds the card, and hotspot mode isn't planned for now. Switch to **AirDrop only when sharing** or **AirDrop off** when you need one ([#156](https://github.com/AybarsBarut/Archura-Windrop/issues/156)).

### Some apps or games can't sign in or don't show a QR code

Some apps need a Windows wireless adapter, and Concurrent mode has none. Switch to On demand for them ([#33](https://github.com/AybarsBarut/Archura-Windrop/issues/33)).

### No internet in Concurrent mode

Open tray → **Wi-Fi…** and check you're connected, then:

| Situation | Fix |
|---|---|
| Campus, hotel or airport network with a web sign-in | Click **Open sign-in page** under the current network in **Wi-Fi…** |
| Enterprise / 802.1X | Connect in Windows first. Check that the profile specifies a trusted root and server name. For an interactive sign-in, use On demand. |
| WEP / TKIP | Inherit the existing Windows connection. TKIP requires compatible IWX firmware; if you can change the router, choose WPA2-AES or WPA3. |
| MediaTek card and your Wi-Fi is 2.4 GHz only | These cards join only 5 GHz in Concurrent; turn on the router's 5 GHz or use On demand ([#162](https://github.com/AybarsBarut/Archura-Windrop/issues/162)) |
| WPA3-Personal | Use the Wi-Fi password, not a raw WPA2 key. Check that the access point supports protected management frames. |

### Web pages stop loading after the PC sits idle for a long time

Older versions had several causes of this, now fixed; update to the latest version. If it still happens, make a diagnostic report while you're offline and open an issue.

### Web pages fail with FlClash or mihomo TUN on

In Concurrent mode, a proxy tool picking its interface automatically may skip windrop's virtual adapter. 

**Recommended: let windrop handle it.** Since v2.8.8, windrop turns on **Clash TUN switching** and shows a notification when it finds the TUN adapter of a Clash client (mihomo core). If you remove it in **Settings → Plugins**, it stays off until you add it there again. With it on, the proxy's outbound interface then follows windrop's connection. It works with FlClash, Clash Verge Rev (for service mode, use v2.7.3 or later) and mihomo. In FlClash, turn on the local external controller once, with the address `127.0.0.1`. Leftover Clash Start-menu shortcuts from v2.5/v2.6 are cleaned up automatically when updating to or uninstalling v3.1.5+ ([#481](https://github.com/AybarsBarut/Archura-Windrop/issues/481)).

**By hand**: turn TUN off and run in PowerShell:

```powershell
Get-NetRoute -AddressFamily IPv4 -DestinationPrefix '0.0.0.0/0' | Format-Table InterfaceAlias, NextHop
```

Find windrop's adapter name in the `InterfaceAlias` column (usually `windrop`), then:

- **FlClash (Windows)**: Network → Options → Outbound interface → Custom, and enter that name.
- **mihomo**: add `interface-name: "windrop"` at the top level of your YAML config and reload it.

Change it back when you go online through another adapter. Details in the repository's [Support page](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/SUPPORT.md).

### After the card went back to Windows, the Wi-Fi password was gone

- **Home Wi-Fi**: a bug in older versions, now fixed ([#157](https://github.com/AybarsBarut/Archura-Windrop/issues/157)). Update.
- **Enterprise / campus (802.1X) keeps asking for your sign-in**: since v2.7.12 it's put back too. You may have to enter it once more after updating, and not again after that ([#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)).

### In On-demand mode the card isn't given back after a transfer

The idle time is 90 seconds by default, counted from when AirDrop is ready. To get the card back sooner, shorten **On-demand idle timeout** or turn on **Release Wi-Fi card right after transfer (On demand)** in Settings → Network. If it takes far longer than that, update first, then send a diagnostic report.

### Windows doesn't reconnect to Wi-Fi after getting the card back

Fixed in v2.7.11 ([#334](https://github.com/AybarsBarut/Archura-Windrop/issues/334)), and since v3.0.8 Windows reconnects to the exact Wi-Fi it was on before (including campus / enterprise 802.1X networks, [#473](https://github.com/AybarsBarut/Archura-Windrop/issues/473)); please update.

---

## 4. Installing and starting

### Why does `v3.3+` first install need internet?

Starting in `v3.3.0`, the native **Rust + GPUI** rewrite (zero .NET, zero WebView2) shrank the installer from ~78 MB to **19 MB** ([#501](https://github.com/AybarsBarut/Archura-Windrop/pull/501)). Most transfer engines share one binary, and Wi-Fi firmware is no longer bundled in full. On first install, Setup checks local cache and downloads only the firmware your Wi-Fi card needs, verifying its **SHA-256** checksum before applying it.

### Why does Windows SmartScreen say "Windows protected your PC"?

This is expected for now. The installer is signed by SignPath Foundation using a **test certificate**, so Windows SmartScreen still shows the prompt. Click **More info → Run anyway**; all releases are built directly from the open-source repository.

### The installer fails at the card step

This PC has no Wi-Fi card windrop supports for AirDrop. The installer lists the cards it found and why; see [Supported cards](Supported-Cards-en). Wired Ethernet adapters cannot run AirDrop; supported USB Wi-Fi adapters (such as RTL8832CU and experimental RTL8821CU) are covered below ([#144](https://github.com/AybarsBarut/Archura-Windrop/issues/144)).

### Can I install windrop on a PC with only an Intel AC 3165?

Yes, starting in `v3.3.5` ([#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494)). PCs with only an Intel AC 3165 can install windrop's **LAN sharing** features (Xiaomi Share, OPPO Share, Quick Share, Huawei Share, LocalSend) while keeping the stock Windows Wi-Fi driver, without taking over the card or enabling AirDrop.

### USB Wi-Fi adapters (RTL8832CU / RTL8821CU) notes

- **Realtek RTL8832CU (Gold, `v3.3.0+`)**: if the adapter re-enumerates in virtual driver-CD mode (`0BDA:1A2B`) after being replugged, `v3.3.0+` automatically switches it back to Wi-Fi mode ([#531](https://github.com/AybarsBarut/Archura-Windrop/pull/531)).
- **Realtek RTL8821CU (experimental, `v3.3.5+`, `0BDA:C820`)**: you **must disable its built-in `MI_00` Bluetooth** in Device Manager before use (otherwise the radio stalls at `polling FW boot`), and PC → iPhone discovery and on-demand wake require a **separate external BLE adapter** supporting the LE peripheral role.

### The installer says Windows is too old

You need Windows 10 2004 (build 19041) or later ([#154](https://github.com/AybarsBarut/Archura-Windrop/issues/154)).

### I can't find OPPO Share, themes, the floating window or the list view

A new install turns on only AirDrop and the radar view; add the rest in **Settings → Plugins**. For OPPO Share, LocalSend and other protocols, also turn on the switch in **Settings → Sharing & relay**. See [Plugins, store and themes](Plugins-Store-and-Themes-en).

### Updates download slowly

Click the `ⓘ` icon in the lower-left sidebar to open **About & updates → Update settings → Update download source** and pick a mirror; see [Updates and release channels](Release-Channels-en).

### An MT7921 / MT7922 vanished from the PC, and restarting doesn't help

Since v3.1.1, windrop resets MT7921 / MT7922 before returning the card to Windows, fixing sleep-wake Code 10 errors ([#474](https://github.com/AybarsBarut/Archura-Windrop/issues/474)); update first. If the card still gets stuck, an ordinary restart doesn't cut its power — **shut down, unplug the PC (or switch off a desktop's power supply), wait a minute, then start it again** ([#338](https://github.com/AybarsBarut/Archura-Windrop/issues/338)).

### The log shows `WinError 10013` / `os error 10013` and receiving fails

Windows has reserved the ports AirDrop receives on, which is common with Hyper-V, WSL2 or Docker. windrop tries 27 ports in turn: 8771–8779, 18771–18779 and 28771–28779. **Receiving only really fails when all of them are reserved.** To see the reserved ranges:

```powershell
netsh int ipv6 show excludedportrange protocol=tcp
```

If all three groups are covered, restart the PC and look again; these ranges usually change at every boot. If they're still covered, open an issue with a diagnostic report.

### "No card detected"

If your card is in the supported list, choose its model by hand in **Settings → Card & advanced → Wi-Fi card**.

### "AirDrop error", or the radio won't start

1. Click the `ⓘ` icon in the lower-left sidebar and run **About & updates → Generate diagnostic report** (or **Collect logs** for full logs); see [Diagnostics and feedback](Diagnostics-and-Feedback-en). The report includes a step-by-step check of the last radio start (driver binding → firmware → initialization → ready).
2. To get online first: Start menu → **windrop - restore Windows Wi-Fi**.
3. Open an issue with the report.

### Do I need to turn off Secure Boot or enable test mode?

No. windrop's driver is user-mode, and the certificate is created on your PC with its private key deleted straight away. See [How it works](How-It-Works-en).

### The cat disappeared from the tray

Start menu → **windrop** opens it again. Settings → General has "Start when I sign in to Windows".

---

## 5. Interface and drag-and-drop

### Why did my legacy `.windroptheme` XAML styles stop working after `v3.3.4`?

`v3.3.4` Stable moved the desktop client from C# WPF to native **Rust + GPUI**. GPUI still reuses **colors, Fluent materials, and corner radii** from existing `.windroptheme` packs (v1 / v2 / v3), but no longer executes legacy WPF `styles.xaml` (see [Plugins, store and themes](Plugins-Store-and-Themes-en)). If you depend on XAML-based themes, the legacy `v3.2.0` WPF release remains available on GitHub Releases.

### Hovering or UI crashes on Windows with a custom system font

Fixed in `v3.3.6+` ([#542](https://github.com/AybarsBarut/Archura-Windrop/issues/542)). windrop now validates Windows fonts before rendering tooltips with automatic DirectWrite fallback, and adds a **UI font** selector under **Settings → General** (defaulting to Windows, with safe fallback).

### Dropping a file from Explorer on windrop does nothing (the cursor says no)

**windrop is running as administrator.** Windows UIPI silently refuses to hand a drag from Explorer to an elevated window, so the drop never reaches the program and the window says nothing.

Start it normally instead: the Start menu or a desktop shortcut, not "Run as administrator". If an installer script started it, it may have inherited elevation; quit it and open it again. Settings → General now shows a note about this.

### Finder's AirDrop shows the same device twice

One of them is the "receiving" entry: when a device sends to you, macOS lists that device for the duration of the transfer. It disappears afterwards; it is not a duplicate registration, and it is not something windrop does.

---

## 6. Privacy

### Does windrop upload my data?

No. windrop has no telemetry and no server of its own. It connects only when you use the matching feature: nearby devices (AirDrop / sharing), GitHub (update checks and the plugin store, or a download mirror when GitHub can't be reached), Apple (only when you sign in with an Apple ID), Xiaomi (only when you sign in with a Xiaomi account), and a link's website when you receive one (for the preview). Third-party modules you install may contact other addresses; the permissions they ask for are listed before you install. Diagnostic reports are made on your PC and you decide whether to share them. Full list: [Privacy](https://github.com/AybarsBarut/Archura-Windrop/blob/main/docs/PRIVACY.md).

---

Didn't find your problem? Search the [Issues](https://github.com/AybarsBarut/Archura-Windrop/issues), or open a new one following [Diagnostics and feedback](Diagnostics-and-Feedback-en). There's also a QQ group: **1137780084**.
