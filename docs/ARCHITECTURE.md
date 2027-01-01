# Architecture overview

English · [简体中文](ARCHITECTURE.zh-CN.md) · [Back to README](../README.md) · [How it works](HOW-IT-WORKS.md)

This is the architecture of windrop `v3.3.4+` (Stable and newer). The client, written in Rust with GPUI, handles interaction. Rust engines transfer files, a Rust service manages the network adapter, and the radio drivers are written in C / C++.

Versions 3.2.x and earlier use a C# WPF client. Its source stays in `app/` and no longer ships in new installers.

```mermaid
flowchart TB
    subgraph Peers["Nearby Devices · Six Sharing Protocols"]
        direction LR
        Apple["Apple Devices<br/>iPhone · iPad · Mac<br/>Native AirDrop (AWDL + BLE)"]
        Android["OPPO Share phones<br/>OPPO · OnePlus · realme<br/>MTA v2 (BLE + LAN)"]
        Xiaomi["Xiaomi / HyperOS (Experimental)<br/>Xiaomi Share (LAN)"]
        QsPeer["Quick Share Devices (Experimental)<br/>Pixel · Samsung · others"]
        HwPeer["Huawei / HarmonyOS (Experimental)<br/>Huawei Share (LAN)"]
        LocalSend["Cross-Platform Peers<br/>LocalSend v2 (mTLS LAN)"]
    end

    subgraph Store["Plugin Store (GitHub)"]
        direction LR
        Official["windrop-store (official)<br/>Listed after review · index.json signed (ECDSA P-256)"]
        Sources["Sources you add<br/>Any module or catalog repository (not reviewed)"]
    end

    subgraph Client["User Session · windrop.exe (Rust · GPUI)"]
        direction TB
        UI["User Interface<br/>Radar / List / Grid · Tray · Explorer Menu · Finder Window · Toasts"]
        Modules["Module Layer (one plugin.json format)<br/>Settings → Plugins: windrop's own modules on/off (modules.json)<br/>Settings → Store: install · update · from file · submit"]
        Relay["Rule-Based Cross-Ecosystem Relay<br/>One-way / two-way per-device rules"]
        subgraph Engines["Rust Protocol Engines · One process each, started on demand"]
            direction LR
            AirDropEng["AirDrop (windrop-engine.exe)<br/>mDNS · HTTPS 8771 · BLE Wake"]
            subgraph Host["LAN Protocols (windrop-engine.exe) · Loaded when on, released when off"]
                direction LR
                MtaEng["OPPO Share<br/>BLE + LAN"]
                LsEng["LocalSend<br/>mTLS · 53317"]
                QsEng["Quick Share<br/>mDNS · UKEY2"]
                MiEng["Xiaomi Share<br/>Account Lyra both ways · QR fallback"]
            end
            HwEng["Huawei Share (windrop-huaweishare.exe)<br/>Separate program · CoAP · DFile"]
            Plugins["Third-Party Modules (windrop-plugin-host.exe)<br/>AppContainer sandbox · JSON lines<br/>Enforced permissions · Own settings"]
        end
        UI --- Modules
        UI --- Relay
        Relay <--> AirDropEng
        Relay <--> Host
        Relay <--> HwEng
        Modules -. "on/off · install" .-> Host
        Modules -. "on/off · install" .-> HwEng
        Modules -. "on/off · install" .-> Plugins
    end

    subgraph NetSvc["Virtual Interfaces & System Service"]
        direction LR
        Awdl["awdl0 Virtual Interface<br/>Wintun IPv6 · awdld (OWL AWDL Stack)"]
        Lan["LAN Data Path (IPv4)<br/>windrop TAP Adapter<br/>or Native Windows Wi-Fi / Ethernet"]
        Svc["WinDropService (Rust · SYSTEM)<br/>Also run by windrop-engine.exe<br/>Card Catalog · Concurrent / On-Demand · Wi-Fi Manager · Watchdogs<br/>One backend per vendor: Intel / MediaTek / Realtek<br/>One chip module per chip family (launch and behaviour)"]
    end

    subgraph Driver["Pure User-Mode Radio & Hardware (No Kernel Driver by Default)"]
        direction TB
        Fw["Wi-Fi Firmware<br/>Downloaded per card at setup · SHA-256 checked"]
        Radio["5 User-Mode Radio Programs (C / C++ · one per chip)<br/>Intel: iwxradio (AX200~AX211 / AX203 / 9560 / BE200 / BE201 / BE211)<br/>MediaTek: mtradio (MT7902 / MT7925 / MT7927) · mtkradio (MT7920 / MT7921 / MT7922)<br/>Realtek: devourer (RTL8852BE / CE / RTL8822CE / USB RTL8832CU · 8821CU) · rtw89radio (RTL8922AE), AirDrop only"]
        Proxy["UMDF Register-Proxy Driver (winawdl_regproxy) · WinUSB for USB cards<br/>User-Mode DMA · No Secure Boot Off / No Test Signing"]
        Nic["PCIe / CNVi / USB Wi-Fi Card<br/>MAC 0: AWDL (ch 6 / 44 / 149) · MAC 1: Router Wi-Fi Station"]
        Fw --> Radio
        Radio --> Proxy --> Nic
    end

    Official -->|"signature checked"| Modules
    Sources -->|"marked not reviewed"| Modules

    Apple <-->|"AWDL + BLE"| AirDropEng
    Android <-->|"BLE + LAN"| MtaEng
    LocalSend <-->|"LAN 53317"| LsEng
    Xiaomi <-->|"LAN"| MiEng
    QsPeer <-->|"LAN"| QsEng
    HwPeer <-->|"LAN"| HwEng

    AirDropEng <--> Awdl
    MtaEng & LsEng & QsEng & MiEng <--> Lan
    HwEng <--> Lan
    Plugins <--> Lan
    UI -.->|"JSON Named Pipe"| Svc

    Awdl <-->|"Lock-Free SHM"| Radio
    Lan <-->|"Ethernet Bridge (Concurrent)"| Radio
    Svc -->|"Card Ownership & Supervision"| Radio

    style Peers fill:transparent,stroke:#8b5cf6,stroke-width:1.5px
    style Store fill:transparent,stroke:#ec4899,stroke-width:1.5px
    style Client fill:transparent,stroke:#3b82f6,stroke-width:1.5px
    style Engines fill:transparent,stroke:#60a5fa,stroke-dasharray: 4 3
    style Host fill:transparent,stroke:#94a3b8,stroke-dasharray: 2 2
    style NetSvc fill:transparent,stroke:#10b981,stroke-width:1.5px
    style Driver fill:transparent,stroke:#f59e0b,stroke-width:1.5px
```

AirDrop, LocalSend, Quick Share, OPPO Share, Xiaomi Share and the system service share one program, `windrop-engine.exe`. Its launch arguments select the function, and each still runs as its own process. Huawei Share is built separately because its license differs (GPL-3.0). The system service manages the adapter without handling file contents.

The installer does not bundle Wi-Fi firmware. Setup checks the local cache, downloads only the firmware this card needs, and verifies its SHA-256 before stopping the old service.

## How does a file reach another device?

1. **Choose a device.** Start from the radar in `windrop.exe`, the tray, or the Explorer context menu. The client routes the request to the appropriate engine and displays approvals, progress, and results. A relay rule can forward a received file to another engine based on the devices involved.
2. **Select the protocol.** The Rust core loads engines on demand. Each engine handles its own discovery, handshake, and transfer. [`windrop-transfer`](../rust/crates/windrop-transfer) provides shared file naming, disk space checks, progress tracking, and atomic writes.
3. **Use the appropriate network.** AirDrop uses `awdl0`, the IPv6 interface provided by `awdld` and Wintun. LocalSend, Quick Share, Huawei Share, OPPO Share, and Xiaomi Share can use the LAN. Native Windows Wi-Fi and Ethernet bypass the radio programs shown below the LAN. In concurrent mode, a TAP adapter bridges LAN traffic to the radio.

## What manages the adapter?

The client talks over a named pipe to `WinDropService`, which runs as SYSTEM. The service identifies the adapter, switches between concurrent and on-demand modes, manages Wi-Fi connections, monitors the radio process, and returns the adapter to Windows when needed.

The five radio backends are alternatives. The service selects one for the chipset. PCIe and CNVi adapters use a UMDF register proxy, while supported USB adapters use WinUSB. See [card compatibility](COMPATIBILITY.md) for supported modes.

## How do plugins fit in?

Built-in modules and third-party plugins share the `plugin.json` format. `windrop-plugin-host.exe` starts third-party plugins in separate processes, exchanges JSON Lines messages, and enforces manifest permissions. The client verifies the signed [official store](https://github.com/AybarsBarut/Archura-Windrop) index and flags unreviewed sources. See the [module guide](MODULE-GUIDE.md) and [plugin specification](PLUGINS.md).

## Implementation and testing

Rust engines handle all six built-in protocols shown in the diagram. See [protocol routing](../rust/crates/windrop-core/src/transport.rs), the [Rust workspace](../rust/Cargo.toml), and the [changelog](../CHANGELOG.md).

Further reading: [Design notes](DESIGN.md) · [Client and service](CLIENT.md)
