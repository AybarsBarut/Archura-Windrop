# Android and LocalSend (experimental)

[简体中文](Android-and-LocalSend) · English

Besides AirDrop, windrop can share with Android phones and with devices running LocalSend. These features are **all experimental and off by default**.

## Turning them on (two steps)

1. **Add the module**: in Settings → **Plugins**, click **Add** on the protocols you want, then **Apply changes**. Windows asks for administrator rights and windrop restarts itself.
2. **Turn on the switch**: in Settings → **Sharing & relay**, turn on that protocol.

Until a module is added, its switch doesn't appear in Sharing & relay. Upgrading from an older version keeps whatever you had on. More about modules: [Plugins, store and themes](Plugins-Store-and-Themes-en).

## The big difference from AirDrop: same local network

AirDrop is a direct wireless link between the PC and the iPhone, with no router involved. The Android / LocalSend options below **go over your local network**: the PC and the phone should be on **the same Wi-Fi (or the same LAN)**. Only Quick Share can fall back to Bluetooth (RFCOMM) when the LAN doesn't work, and that's slow. They don't need to take the Wi-Fi card, only a connection to that network — starting in `v3.3.5`, PCs with LAN-only cards that cannot run AirDrop (such as Intel AC 3165) can still install LAN sharing while keeping the stock Windows Wi-Fi driver and without enabling AirDrop ([#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494)).

All five LAN protocols now run on **native Rust engines**: OPPO Share, Xiaomi Share, Quick Share, and LocalSend share the unified `windrop-engine.exe`, while Huawei Share runs in its own GPL-3.0 process (`windrop-huaweishare.exe`). Each protocol loads on demand and releases immediately when turned off.

## At a glance

| Feature | Engine process | Switch in Settings | Peers | App on the peer? | Status |
|---|---|---|---|---|---|
| OPPO Share | `windrop-engine.exe` (Rust) | Enable OPPO Share (same network) | OPPO, OnePlus, realme | No | Experimental |
| Xiaomi Share | `windrop-engine.exe` (Rust) | Enable Xiaomi HyperOS Share | Xiaomi, Redmi, HyperOS / MIUI | Phone: no; PC: optional account sign-in or Everyone (no sign-in) | Experimental; two-way transfers verified with 12S Ultra and 17 Pro Max |
| Google Quick Share | `windrop-engine.exe` (Rust) | Enable Quick Share (same network) | Pixel, Samsung and other Android phones with Quick Share built in | No | Experimental |
| Huawei Share | `windrop-huaweishare.exe` (Rust, GPL-3.0) | Enable Huawei Share (same network) | Huawei and HarmonyOS phones and tablets | No | Experimental, **not yet tested with a Huawei device on Windows** |
| LocalSend | `windrop-engine.exe` (Rust) | Enable LocalSend (same network) | Android, iPhone, Mac, Windows, Linux | Yes, [LocalSend](https://localsend.org/) | Experimental |

## OPPO Share

Before v3.1.8 this module was called Android Share / Mutual Transmission Alliance. Only the name changed: your switch, default devices and relay rules are kept.

- **Receiving**: turn the switch on and keep the PC's Bluetooth on. OPPO / OnePlus / realme phones see this PC directly in the system share sheet (under your Windows computer name). **The computer name needs at least 8 characters**, or the phone cannot find it: OPPO Share takes the first 7 as an ID and shows the name from the 8th on ([#389](https://github.com/AybarsBarut/Archura-Windrop/issues/389)).
- **Sending**: turn on Share / O+ Connect on the phone, then click it on windrop's radar or list. Since v3.1.11, failed sends retry automatically and clearly say whether Bluetooth couldn't reach the phone or the phone's Share wasn't ready, instead of a bare `0x8000000B` ([#491](https://github.com/AybarsBarut/Archura-Windrop/issues/491)).
- Discovery uses **Bluetooth**; files go over the LAN.
- **Speed note**: in Concurrent mode Android → PC is fast; PC → Android can be only about 2 MB/s on some routers. For big files, switch to On demand, or get online through Ethernet or a second network card.
- **Phone not found?** Settings → Sharing & relay has **Scan & export BLE diagnostics…**: turn on Share on the phone, scan for about 8 seconds, and the exported report has device names and Bluetooth MAC addresses removed. Attach it to a new [issue](https://github.com/AybarsBarut/Archura-Windrop/issues) so we can look into it.
- It is not the same protocol as the Mutual Transmission Alliance (v1) that other brands use, which windrop does not support yet.
- Uses TCP 38771–38779 and UDP 38772–38780.

## Google Quick Share

- Set Quick Share on the phone to receive from **Everyone**.
- When receiving, **compare the code** on both devices, then accept by hand. There's no "Always accept" here.
- Supports native web URL sharing as well as receiving text and links (saved as `Quick Share text.txt` / `Quick Share link.txt`; links are never opened for you).
- With several network adapters, the PC discovers and transfers over LAN across all active NICs, with BLE helping discovery. If the LAN doesn't work, the transfer falls back to Bluetooth (RFCOMM), which is slow and best for small files.
- Contacts and Wi-Fi Direct aren't supported, and Quick Share devices can't be used in relay rules.
- Uses TCP 53318 and mDNS (UDP 5353).
- If something doesn't work, open an [issue](https://github.com/AybarsBarut/Archura-Windrop/issues) with your phone model, Android version and the direction.

## Xiaomi Share (HyperOS / MIUI)

- In **Settings → Sharing & relay**, turn on **Enable Xiaomi HyperOS Share**. For Same-account mode, click **Xiaomi account…** to sign in once by QR. This is account sign-in, not a per-transfer device pairing QR. The same action is also available in **Settings → Accounts**.
- **Xiaomi Share mode** offers **Same Xiaomi account** or **Everyone (no sign-in)**. Same account uses the Xiaomi account certificate; Everyone needs no sign-in and transfers in both directions on the same LAN, showing the peer as unverified. Auto-receiving still follows **Auto-accept (Off / Contacts / Everyone)**: only **Everyone** auto-accepts offers in Everyone mode; Contacts has no verifiable identity there and still asks. For PC-to-phone sending, Xiaomi Share on the phone must also allow Everyone/visible devices; phones limited to same-account visibility are not listed in Everyone mode. In Everyone mode the phone shows the configured computer name; in Same-account mode HyperOS still labels it “My laptop”, and the PC-side protocol fields do not override that label.
- Installing Xiaomi Share from Plugins enables the module automatically. In Same-account mode, if no Xiaomi account is signed in, Windrop opens the login guide once; cancelling it does not make later launches prompt again.
- Keep the phone and PC on the same Wi-Fi / LAN and leave the built-in Xiaomi Share enabled. Windrop then discovers the phone over native Lyra / mDNS; send from the radar or **Send to Xiaomi phone…**. If the phone isn't found, make sure you have v2.7.4 or later ([#310](https://github.com/AybarsBarut/Archura-Windrop/issues/310)). On PCs with LAN-only cards such as Intel AC 3165 (`v3.3.5+`, [#494](https://github.com/AybarsBarut/Archura-Windrop/issues/494)), Xiaomi Share works without enabling AirDrop.
- **PC → phone**: sent directly and encrypted, with no need for Xiaomi PC Manager or ADB. Verified with Xiaomi 12S Ultra and 17 Pro Max.
- **Phone → PC**: on the same LAN, long-press the file in the phone's file manager → **Send** → choose the PC entry. In Same-account mode, the first account sign-in registers separate sender and LAN-receiver identities, so no QR is needed for normal transfers, and files from a phone signed in to the same Xiaomi account follow your auto-accept setting directly ([#511](https://github.com/AybarsBarut/Archura-Windrop/issues/511)). Verified on Xiaomi 12S Ultra and 17 Pro Max; a file appears in the save folder only once it has arrived complete and been checked (full bidirectional support on the Rust engine, including videos and 16 MiB chunks for large files, [#487](https://github.com/AybarsBarut/Archura-Windrop/issues/487)). Keep **Phone → PC QR receive…** as a compatibility fallback for legacy protocols or a missing receiver identity. In Same-account mode HyperOS normally labels this PC category as “My laptop” rather than showing its custom computer name; Everyone mode shows the configured computer name.
- windrop doesn't read the Wi-Fi password saved on the PC. To include the network in the QR code, type it in that window; the password isn't saved.
- Native Lyra transfers use mDNS and dynamic UDP/TCP ports; legacy QR receiving uses TCP 38181–38200. The installer maintains local-subnet-only firewall rules.
- **Performance acceptance baseline**: with the same file and network, Windrop's steady-state data throughput must not be lower than official Xiaomi sharing. On the test Xiaomi 17 Pro Max over 1 Gbps Ethernet with a 256 MiB file, official sharing measured about 60.41 MB/s; Windrop's data phase measured about 95.5–110.2 MB/s, with matching SHA-256 on the phone and PC.

## Huawei Share

- For the first transfer, set Huawei Share on the phone to **Everyone**; afterwards "devices you've shared with" works too.
- The protocol runs as a standalone native Rust process (`windrop-huaweishare.exe`, GPL-3.0) based on [anDrop](https://github.com/TakeruF/androp). anDrop's author tested it on a Huawei Pura 70 / HarmonyOS 7, but it **has not been tested with a Huawei device on Windows**. Feedback is welcome.
- In **Concurrent mode**, Huawei Share prefers windrop's station TAP Wi-Fi adapter even when Ethernet is also connected, so Huawei phones can still find the PC ([#527](https://github.com/AybarsBarut/Archura-Windrop/issues/527)).
- No "Always accept", and Huawei Share devices can't be used in relay rules.
- IPv4 LAN only; uses UDP 5684 (discovery) and TCP 38790–38819 (receiving).

## LocalSend

- Share with any device running LocalSend: Android, iPhone, Mac, Windows, Linux. Devices appear on the radar and in "Send with windrop".
- Supports native web URL sharing; incoming offers **ask for confirmation by default**, with hardened receiver verification ([#415](https://github.com/AybarsBarut/Archura-Windrop/pull/415)).
- Uses TCP / UDP port 53317, so **the official LocalSend can't run on the same PC at the same time**.
- Receivers that ask for a PIN aren't supported yet.
- Keep LocalSend in the foreground on the other device (it may stop receiving when locked or in the background).

## Relay: pass files on automatically

Add **Relay between protocols** in **Settings → Plugins** first. Then, in **Settings → Sharing & relay → Relay: pass files on by rule**, turn relay on and add rules that say "whose files go on to which device". For example: photos a OnePlus phone sends to the PC go straight on to your iPhone.

- Any mix of iPhone, OPPO Share and LocalSend devices; **Add both ways** adds a rule in each direction.
- One destination per source. Only the sources in rules are accepted and passed on automatically; anyone else's files are received as usual.
- If the destination isn't around, the files stay on the PC. "Also keep a local copy on this PC when relaying" decides whether a copy stays after a successful relay.
- Text attachments (`.txt`) are forwarded intact, keeping link actions for text shares, trailing parentheses in standalone URLs, and the `URL` key in `.webloc` shortcuts ([#513](https://github.com/AybarsBarut/Archura-Windrop/issues/513)).
- AirDrop and OPPO Share devices are matched by device name (re-add a phone after renaming it); LocalSend devices by certificate fingerprint.
- Quick Share, Xiaomi Share and Huawei Share devices can't be used in rules yet.

## Firewall and ports

The installer adds the firewall rules these need (local subnet only). If you use a third-party firewall and transfers keep timing out, check that the ports above aren't blocked. If Windows Firewall has a Block rule for windrop, running the installer again removes it ([#277](https://github.com/AybarsBarut/Archura-Windrop/issues/277)).
