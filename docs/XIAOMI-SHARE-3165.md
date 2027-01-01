# Xiaomi HyperOS Share on Intel AC 3165

This guide describes the LAN-share-only installation path for Intel Dual Band Wireless-AC 3165 (`PCI\VEN_8086&DEV_3165`) with Xiaomi / Redmi phones.

The AC 3165 is **not** an AirDrop/AWDL radio supported by windrop. It can still use windrop's LAN-based share protocols: Windows keeps its normal Intel Wi-Fi driver, and Xiaomi HyperOS Share communicates over the existing local network. No Wi-Fi driver replacement, AWDL radio takeover, or windrop TAP adapter is used.

## What the installer does

When the installer finds AC 3165 and no AirDrop-supported card, it selects LAN-share-only mode:

- Keeps the Intel Wi-Fi card bound to the installed Windows driver.
- Skips AWDL/register-proxy and WinUSB driver signing / installation.
- Skips creating the windrop TAP adapter.
- Leaves the AirDrop service stopped without rewriting its mode; the Windrop client still starts for LAN sharing.
- Includes the Xiaomi Share module and opens Settings.
- Opens local-subnet firewall rules for Xiaomi mDNS discovery and the legacy QR receive fallback.

The installer does not install Xiaomi's official Windows companion application. Windrop implements the Xiaomi HyperOS Share receiver and Lyra LAN client itself.

## Requirements

- Windows has a working Intel AC 3165 driver and is connected to the local network.
- The Xiaomi / Redmi phone and PC are on the same Wi-Fi / LAN and can reach each other. Guest-network client isolation, VLAN isolation, VPN routing, or firewall policies can block discovery or transfers.
- Xiaomi Share / 小米互传 is enabled on the phone.
- Choose Same-account mode (sign in to your Xiaomi account once in Windrop when prompted) or Everyone mode (no sign-in). In Everyone mode, also allow Everyone/visible devices in the phone's Xiaomi Share so PC-to-phone sending can find the PC.

The Xiaomi Lyra LAN path uses the normal Wi-Fi network; Bluetooth is not required for its discovery or transfer.

## First use

1. Install Windrop using the AC 3165 LAN-share-only installer.
2. Enable Xiaomi Share in Settings. For Same-account mode, open Accounts and scan the Xiaomi account QR code with your Xiaomi phone and complete sign-in. This is a one-time account authorization, not a per-transfer pairing QR code. Everyone mode needs no account.
3. In Same-account mode, open Windrop Settings → **Accounts** and confirm the Xiaomi account is signed in.
4. Open Settings → **Sharing & relay** and confirm **Xiaomi HyperOS Share** is enabled.
5. On the Redmi phone, enable **小米互传 / Xiaomi Share** and keep the phone unlocked.
6. Keep both devices on the same local network. Windrop should discover the phone through Xiaomi Lyra mDNS.
7. For **phone → PC**, open a file in the phone's File Manager, long-press it, choose Share / Send, and select the PC entry (Same-account mode may label it **我的笔记本**; Everyone mode shows the configured computer name).
8. For **PC → phone**, use Windrop's **Send to Xiaomi phone** action and select the discovered phone.

If the Lyra identity / receiver path is unavailable on a particular phone build, the older Xiaomi Share QR receiver remains as a receive-only compatibility fallback.

## Network and firewall

- Xiaomi Lyra discovery uses mDNS (UDP 5353).
- The legacy QR receiver listens on TCP 38181–38200.
- Lyra transfer sessions use the phone's advertised local endpoint; keep outbound local-network traffic available.
- Windrop's inbound firewall rules are scoped to **LocalSubnet**, not public networks.

Both devices must be able to exchange local-network multicast and unicast traffic. If discovery fails, first check that both devices are on the same non-isolated subnet and that Windows Firewall has the Windrop Xiaomi Share discovery rule enabled.

## Validation checklist

- [ ] Windrop starts without starting the AirDrop radio engine.
- [ ] Windows WLAN stays connected to the original Wi-Fi network.
- [ ] In Same-account mode, Xiaomi account sign-in completes and is retained after restarting Windrop.
- [ ] The Redmi phone is discovered in Windrop's nearby-device list.
- [ ] The phone's native Xiaomi Share sheet lists the PC (Same-account mode may label it **我的笔记本**; Everyone mode shows the configured computer name).
- [ ] Phone → PC transfer completes and the received file opens correctly.
- [ ] PC → phone transfer completes and the received file opens correctly.
- [ ] Large-file transfer remains stable; compare SHA-256 hashes on both ends.
- [ ] The legacy QR receive fallback works if the Lyra receive identity is unavailable.

## Hardware validation status

The Windrop project documents Xiaomi Share / Lyra tests on Xiaomi 12S Ultra and Xiaomi 17 Pro Max. The test build was installed and tested by the reporter on a Redmi K80 Ultra running Android 16 with Intel AC 3165. See the pull request discussion for the exact test scope and results.
