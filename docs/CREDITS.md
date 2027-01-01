# Credits, contributors and license

> **Fork & Derivative Notice (Archura Windrop v2.0.0):**
> Archura Windrop is an independent GPL-2.0-only derivative work of
> [`zheznanohana/nekodrop`](https://github.com/zheznanohana/nekodrop) (`v3.9.4`).
> See [NOTICE.md](../NOTICE.md) for the summary of modifications by Archura (2027),
> trademark disclaimer, and GPUI linking exception extension. All upstream
> contributor credits, references, and third-party license notices are preserved below.

English · [简体中文](CREDITS.zh-CN.md) · [Back to README](../README.md)

## Contributors

Thanks to everyone who contributed code, documentation, and detailed hardware test reports:

- [@TongWei-TV](https://github.com/TongWei-TV) provided [MTA-rs](https://github.com/TongWei-TV/MTA-rs) protocol notes ([transfer verification and troubleshooting](MTA-rs-TRANSFER.zh-CN.md), CC BY 4.0, Chinese) and two-way interoperability findings on Meizu 17, Meizu 21 and Redmi Note 11T Pro+ ([#739](../../../issues/739)).
- [@BaiBaiAi](https://github.com/BaiBaiAi): Windows → iPhone sending without a client certificate ([#13](../../../pull/13)), pipelined AWDL transmit so large uploads finish ([#15](../../../pull/15)), and the first AX210 test report ([#14](../../../issues/14)).
- [@XXD051030](https://github.com/XXD051030): the balanced Bluetooth coexistence mode for Intel cards, so the PC finds iPhones and Macs in seconds instead of minutes, with a careful before/after study on an AX200 ([#26](../../../pull/26)).
- [@GGBond-cer](https://github.com/GGBond-cer): detailed AX200 test reports that pinned down A-MPDU and speed issues ([#4](../../../issues/4)), uninstaller leftover root cause ([#22](../../../issues/22)), the throughput testing guide ([#28](../../../pull/28)), uninstaller cleanup fix ([#38](../../../pull/38)), deleting the downloaded installer after an update ([#44](../../../pull/44)), keeping the panel and file dialogs on the cursor's screen on mixed-DPI monitors ([#49](../../../pull/49)), live download speed in Settings updates ([#64](../../../pull/64)), choosing main panel or tray launch after an update ([#71](../../../pull/71)), and the manga ink & comic UI themes ([#249](../../../pull/249)).
- [@DaiJiequn](https://github.com/DaiJiequn): MediaTek MT7902 support, a user-mode port of Linux mt76 that runs AirDrop both ways on demand ([#34](../../../pull/34)), and its Concurrent mode (Wi-Fi beside AirDrop with the router's A-MPDUs), whose shared station code MT7921/MT7922 now use too ([#47](../../../pull/47)).
- [@sh17632](https://github.com/sh17632): the AirDrop-style radar and Share sheet design that became the 2.0 interface ([#36](../../../issues/36)), AX211 test reports ([#35](../../../issues/35)), IPv6-only mDNS answers for macOS ([#55](../../../pull/55)), experimental standby BLE beacon (`NEKODROP_BLE_STANDBY=1`, [#69](../../../pull/69)), deep macOS 15 / iOS 18 AWDL & BLE packet analysis ([#51](../../../issues/51), [#67](../../../issues/67)), stable AWDL address derivation ([#168](../../../pull/168)), installer trimming ([#214](../../../pull/214), [#222](../../../pull/222)), MTA v1 discovery ([#223](../../../pull/223)), pinned AirDrop channel ([#251](../../../pull/251)), and importing contacts after Apple ID sign-in ([#253](../../../pull/253)).
- [@YiHoooong](https://github.com/YiHoooong): MediaTek MT7922/MT7921 user-mode radio (`mtkradio`, [#40](../../../pull/40)), MT7922 channel-switch timeout / RX filter recovery and HE80 2SS LWTBL ([#65](../../../pull/65)), and sharing `owly` HE80 + MTU 1500 throughput findings.
- [@Yanlyn](https://github.com/Yanlyn): documented eduroam PEAP setup on Windows with AX201 ([#58](../../../pull/58)) and community MT7927 bring-up research ([#57](../../../issues/57)).
- [@lincoo2019](https://github.com/lincoo2019): Intel AX203 (Arrow Lake, `8086:7740`) hardware bring-up, two-way AirDrop, and concurrent transfer support ([#83](../../../pull/83), [#95](../../../pull/95)).
- [@Futaoj](https://github.com/Futaoj): a run of stability and speed fixes: Block Ack and QoS unicast splitting for concurrent sends on MediaTek Concurrent Wi-Fi ([#139](../../../pull/139)), below-4 GiB DMA page scanning on MT7902 ([#138](../../../pull/138)), service lifecycle races ([#114](../../../pull/114)), radio DMA shutdown order ([#113](../../../pull/113)), launch order after a silent install ([#112](../../../pull/112)), AWDL A-MSDU receive bounds ([#111](../../../pull/111)), mDNS QU unicast hop limit ([#110](../../../pull/110)), MediaTek ROM patch regions ([#106](../../../pull/106)), 40 ms upload completion ([#105](../../../pull/105)), slicing-by-8 CRC-32 ([#104](../../../pull/104)), keeping MT7925 Wi-Fi online across AirDrop toggles ([#163](../../../pull/163)), optional Clash TUN egress switching ([#196](../../../pull/196)), and Android Share / Huawei Share fixes ([#200](../../../pull/200), [#201](../../../pull/201), [#219](../../../pull/219), [#228](../../../pull/228)). Also the bulk of the Rust rewrite ([#460](../../../pull/460), [#464](../../../pull/464), [#465](../../../pull/465), [#466](../../../pull/466), [#470](../../../pull/470), [#471](../../../pull/471)), and the unified engine with on-demand firmware ([#501](../../../pull/501)).
- [@Benson5650](https://github.com/Benson5650): MediaTek MT7925 support, pure user-mode 5 GHz AirDrop and Concurrent Wi-Fi ([#123](../../../pull/123), [#149](../../../pull/149), [#210](../../../pull/210)), idle CPU reduction ([#181](../../../pull/181)), multi-NIC LAN & BLE/RFCOMM Quick Share ([#226](../../../pull/226)), and native web URL sending over AirDrop / LocalSend / Quick Share ([#254](../../../pull/254)).
- [@FaithAluten](https://github.com/FaithAluten): fixed the tray overflow menu closing on hover ([#124](../../../pull/124)).
- [@CaoLiang114](https://github.com/CaoLiang114): BLE beacon under restricted `TEMP` ([#140](../../../pull/140)), AWDL IPv6 interface init error 1168 fix ([#164](../../../pull/164)), and MT7925 RX drop flags & descriptor return ([#211](../../../pull/211)).
- [@LiGonghao3](https://github.com/LiGonghao3): preventing service crash when saving Wi-Fi config fails ([#179](../../../pull/179)), upgrade recovery when the service was disabled after Wi-Fi restore ([#199](../../../pull/199)), fixing BLE bursts delaying on-demand Wi-Fi hand-back ([#212](../../../pull/212)), and waiting for existing TAP readiness on upgrade ([#213](../../../pull/213)).
- [@Zhanyuanium](https://github.com/Zhanyuanium): Intel Wi-Fi 7 BE201 (`8086:A840`) experimental on-demand and Concurrent Wi-Fi support ([#182](../../../pull/182), [#241](../../../pull/241)), creating the BE201 AWDL listener once per firmware boot to prevent rejoin crashes ([#243](../../../pull/243)), and matching transfer requests to peers by address ([#235](../../../pull/235)).
- [@fysdm](https://github.com/fysdm): installer size and runtime memory reductions — sharing the self-contained .NET 8 runtime between client and service, trimming embedded Python, sharing crypto wheels, and releasing hidden MainWindow when idle ([#187](../../../pull/187), [#188](../../../pull/188), [#189](../../../pull/189), [#190](../../../pull/190), [#191](../../../pull/191)).
- [@xiaohei2333](https://github.com/xiaohei2333): RTL8922AE (Wi-Fi 7) card-list support ([#204](../../../pull/204)); the same support later landed with [#233](../../../pull/233).
- [@ZyphrZero](https://github.com/ZyphrZero): scoped Intel AX201 SoF/HR2 (`8086:7AF0` + `SUBSYS_00748086`) support and thorough real-hardware test notes ([#230](../../../pull/230), [docs/AX201-SOF.md](AX201-SOF.md)); the drag-to-send floating window and default send devices ([#260](../../../pull/260)), unified Manga themes ([#261](../../../pull/261)), installer WOW64 fixes ([#262](../../../pull/262)) and the de-duplicated Explorer menu ([#264](../../../pull/264)).
- [@dddd-zdf](https://github.com/dddd-zdf): Realtek RTL8922AE (`10EC:8922`, Wi-Fi 7) user-mode radio (`rtw89radio`, [#233](../../../pull/233)), Block Ack throughput improvements reaching 22–33 MB/s ([#256](../../../pull/256)), and returning Wi-Fi to Windows when quitting from the tray ([#237](../../../pull/237)).
- [@xiaoyueRX](https://github.com/xiaoyueRX): Realtek RTL8852BE (`10EC:B852` / `B85B`) experimental on-demand support and hardware firmware/DMA verification ([#242](../../../pull/242)).
- [@mitang-tal](https://github.com/mitang-tal): Realtek RTL8822CE (`10EC:C822`) experimental on-demand support with hardware test logs ([#462](../../../pull/462)).
- [@Kaleidoscope-C](https://github.com/Kaleidoscope-C): Intel Wi-Fi 7 BE211 (`8086:E440`, Panther Lake) support with A-MPDU sending on the MLD path, 18+ MB/s measured with an iPhone 16 Pro ([#477](../../../pull/477)).
- [@Valtarean](https://github.com/Valtarean): MediaTek MT7920 (`14C3:7920`) on-demand support, tested both ways with an iPhone 16 Pro ([#490](../../../pull/490)).
- [@projecthorizon993](https://github.com/projecthorizon993): MediaTek MT7920 5 GHz Concurrent mode and faster sending ([#505](../../../pull/505)), and recognition of MT7922 cards with ID `0B48:7922` ([#532](../../../pull/532)).
- [@luna-kaze](https://github.com/luna-kaze): faster AX210 uploads in Concurrent mode by letting the firmware negotiate TX Block Ack ([#510](../../../pull/510)).
- [@charleszhang309](https://github.com/charleszhang309): safer HEIC conversion and bounded link-preview downloads ([#512](../../../pull/512), [#514](../../../pull/514)), and intact text attachments in relays ([#513](../../../pull/513)).
- [@GUOLTAI](https://github.com/GUOLTAI): a thorough investigation of Apple ID -22410 that found a stale ADI left by an old iTunes as the cause ([#244](../../../issues/244)), and a quick warning to everyone not to run the commands in a malicious comment.
- [@leod86](https://github.com/leod86): experimental Intel AX211 on Meteor Lake (`8086:7E40`, Ma + GF) support and real-hardware two-way verification ([#246](../../../pull/246)).
- [@jebhi](https://github.com/jebhi): automatically copying received AirDrop plain text and Apple Notes to the clipboard ([#248](../../../pull/248)).
- [@imReker](https://github.com/imReker): On-Demand support for Realtek RTL8832CU (USB, `2357:0150`) with two-way AirDrop tested on an iPhone ([#391](../../../pull/391)); later stability work brought it to Gold ([#531](../../../pull/531)).
- [@RayrenSX](https://github.com/RayrenSX): AirDrop sends and retries stay bound to the chosen receiver, not a namesake ([#507](../../../pull/507)).
- [@konik-yt](https://github.com/konik-yt): aggregated sending on Intel BE200, measured at about 4 to 32 MB/s to an iPhone ([#528](../../../pull/528)).
- [@mihomoQ](https://github.com/mihomoQ): Intel radio receive reordering and hot-path work, DHCP and reconnect fixes, tray hardening, and the option to keep file times ([#328](../../../pull/328), [#333](../../../pull/333), [#355](../../../pull/355), [#378](../../../pull/378), [#379](../../../pull/379), [#380](../../../pull/380), [#381](../../../pull/381), [#392](../../../pull/392)).
- [@eitelkeit0708](https://github.com/eitelkeit0708): AirDrop and AWDL fixes for discovery, previews and original photos, plus MediaTek multi-peer support and receive stall recovery ([#434](../../../pull/434), [#435](../../../pull/435), [#436](../../../pull/436), [#440](../../../pull/440), [#444](../../../pull/444), [#445](../../../pull/445), [#446](../../../pull/446)).
- [@cute-aaa](https://github.com/cute-aaa): Xiaomi Share support, with two-way stability fixes and device testing ([#297](../../../pull/297), [#372](../../../pull/372), [#402](../../../pull/402)).
- [@TakeruF](https://github.com/TakeruF): author of [anDrop](https://github.com/TakeruF/androp), the basis for Huawei Share in NekoDrop. He also shared code and device test results for two-way transfers without signing in via the "Everyone" mode in Xiaomi Share.
- [@Anira-Dev](https://github.com/Anira-Dev): Concurrent Wi-Fi on Intel BE200 and faster cross-channel transfers ([#438](../../../pull/438), [#439](../../../pull/439)).
- [@zero1025](https://github.com/zero1025): Intel AX211 / BE211 (`8086:E440`, GF) support on Panther Lake ([#428](../../../pull/428)).
- [@Windyskr](https://github.com/Windyskr): two-way AirDrop on Realtek RTL8852BE ([#350](../../../pull/350)).
- [@Shigz007](https://github.com/Shigz007): sorting received files by type ([#498](../../../pull/498)).
- [@puppywang](https://github.com/puppywang): receive status and progress in the tray ([#285](../../../pull/285)).
- [@yiming564](https://github.com/yiming564): the default receive folder when Windows Downloads has been moved ([#356](../../../pull/356)).
- Plus everyone who shared full diagnostic logs to help track down real-world bugs across AX211, AX411/AX1690i, BE200, RTL8852CE, MT7922, and Apple ID sign-in ([#30](../../../issues/30), [#37](../../../issues/37), [#42](../../../issues/42), [#53](../../../issues/53), [#54](../../../issues/54), [#61](../../../issues/61), [#62](../../../issues/62), [#66](../../../issues/66)).

### Translations

- [@a3619453-cell](https://github.com/a3619453-cell): Traditional Chinese, 109 strings revised to follow Apple's official wording ([#259](../../../issues/259)).
- [@Benson5650](https://github.com/Benson5650): suggested Crowdin, and having AI fill in new strings for the community to review ([#259](../../../issues/259)).

Translators whose work on [Crowdin](https://crowdin.com/project/nekodrop) is adopted are listed here by language.

## Where the code comes from

nekodrop is built on other open-source projects. This section says exactly what was **used as source code** (copied, ported or bundled) and what was only **studied as a reference**.

### Source code used

| Project | License | What nekodrop takes from it | Where it ends up |
|---|---|---|---|
| [retropineaple/ForbiddenItlwm](https://github.com/retropineaple/ForbiddenItlwm) 0.6.0 (itlwm fork, macOS) | GPL-2.0 | The Intel 22000-series driver `hal_iwx`: firmware loading, TLV parsing, context info, TX/RX rings, firmware commands, the register header `if_iwxreg.h`. Its AWDL strategies too: channel following (the 44/149 min rule, country-code learning), receive Block Ack, promiscuous off during BA, rate stepping, host-side unicast resend, beacon hints | `iwxradio/`, ported from kernel C to a user-mode C++ driver |
| ForbiddenItlwm / linux-firmware | Intel / MediaTek redistribution licenses | iwlwifi / mt76 Wi-Fi firmware | Downloaded on demand per detected card at setup (`v3.3+`), SHA-256 verified, cached in `radio\firmware\` |
| [raph559/winawdl](https://github.com/raph559/winawdl) | MIT / GPL-2.0 (`radio/`) | The way to take over a PCIe Wi-Fi card from user mode on Windows: the UMDF register-proxy driver, user-mode DMA, the radio pipe protocol, and the RTL8852CE radio daemon (`radio/`) | `driver/regproxy/` (Intel + RTL8852CE PCI IDs), `iwxradio/` (pipe and DMA), `radio\nekodrop-radio-rtl.exe` |
| [raph559/devourer](https://github.com/raph559/devourer) (`winawdl/pcie-windows`) | GPL-2.0 | Realtek RTL8852CE user-mode PCIe driver (`KESTREL_8852C`, embedded firmware and A-MPDU stack) | built into `radio\nekodrop-radio-rtl.exe` (`licenses\devourer-GPL-2.0.txt`) |
| [ndpyzwy-0w0/DropBridge](https://github.com/ndpyzwy-0w0/DropBridge) | GPL-2.0 (its devourer patch; original code MIT) | RTL8821CU bring-up fixes for devourer: DLFW firmware-boot poll budget, power-tracking retune, FastRetune completion | carried into `radio\nekodrop-radio-rtl.exe` via `scripts/patches/devourer-8821cu.patch` and `scripts/patch-radio-8821cu.py` |
| [idawnlight/AIC8800DC](https://github.com/idawnlight/AIC8800DC) (`76f12f4`) | GPL-2.0 | AIC8800DC USB register/RF configuration tables (`aicwf_compat_8800dc.c`), RWNX USB wire protocol definitions, and pinned U02 ROM patch / DPD calibration firmware blobs | `aicradio/` (`nekodrop-radio-aic.exe`); firmware fetched on demand and verified by SHA-256 |
| winawdl `awdl/` (`awdld`) | GPL-3.0-or-later (builds on OWL) | The AWDL daemon: OWL's protocol core with a Windows I/O layer and Wintun | built from source, shipped as `awdl\awdld.exe` |
| [zed-industries/gpui](https://github.com/zed-industries/zed) (`gpui` crate) | Apache-2.0 | GPU-accelerated native Rust desktop UI framework | `rust/crates/nekodrop-gpui/` (Stable desktop client since `v3.3.4`) |
| winawdl `airdrop/` | MIT | Earlier (`v3.2.x` and prior) Python AirDrop engine and protocol reference | Rewritten natively in Rust (`rust/crates/nekodrop-airdrop/`) inside `nekodrop-engine.exe` since `v3.3+` |
| [JungyoKim/WirDrop](https://github.com/JungyoKim/WirDrop) | MIT | Its Apple ID sign-in, `appleid` and `appleid-anisette`: Apple's sign-in, the AirDrop certificate from aidc.apple.com, the iCloud contacts. Its identity layout and the record / hash handling of owly-airdrop (MIT) guided `installer/nekodrop_identity.py` | `appleid\appleid.exe`, `appleid\appleid-anisette.exe`, built from source with one patch (`scripts/patch-appleid.py`: phone numbers default to +86) |
| [t4t5/owly](https://github.com/t4t5/owly) `owly-airdrop` (vendored in WirDrop) | MIT, Copyright (c) 2026 T4T5 | The check that an AirDrop sender owns the Apple ID it shows: record signature, certificate chain to Apple Root CA | adapted in `rust/crates/nekodrop-airdrop/src/proof.rs` |
| [seemoo-lab/owl](https://github.com/seemoo-lab/owl) | GPL-3.0 | The AWDL implementation inside `awdld` | through winawdl |
| [TakeruF/androp](https://github.com/TakeruF/androp) (`e16323d`) | GPL-3.0-only | Huawei Share LAN protocol implementation reference: CoAP discovery, RSA identity, AES-GCM, DFile transfers | Built separately as `nekodrop-huaweishare.exe` (`rust/crates/nekodrop-huaweishare/`, GPL-3.0); licence and notice in `licenses\` |
| [adityatelange/quickshare-cli-py](https://github.com/adityatelange/quickshare-cli-py) (`891c73b`) | MIT | Google Quick Share LAN protocol reference (mDNS, UKEY2 encrypted handshake, transfers) | Rewritten natively in Rust (`rust/crates/nekodrop-quickshare/`) inside `nekodrop-engine.exe` since `v3.3+`; upstream license retained |
| [HyperClix](https://github.com/ZeroFormStudio/HyperClix) | MIT | Xiaomi Lyra / MiShare protocol definitions and wire behaviour, including mDNS AppData, KCP, same-account authentication, Networking services, bidirectional `FileSendProtocol`, SDK `server_info`, and receive-side readiness | Independently reimplemented (originally C#, migrated to `rust/crates/nekodrop-xiaomi/` in `v3.3+`); upstream licence in `LICENSE.hyperclix.txt` |
| [QRCoder](https://github.com/codebude/QRCoder) 1.9.0 | MIT | Xiaomi Share pairing QR raster generation | NuGet dependency `QRCoder.dll` |
| [Wintun](https://www.wintun.net/) | Wintun license | The `awdl0` virtual interface | `awdl\wintun.dll` (prebuilt) |
| [TAP-Windows6](https://github.com/OpenVPN/tap-windows6) | GPL-2.0 / OpenVPN | The "nekodrop" virtual Ethernet adapter for Windows' internet | installed by the setup (signed OpenVPN installer) |

### Studied as references (no code copied)

| Project | What it was used for |
|---|---|
| OpenBSD `iwx(4)`, Linux `iwlwifi` | How the firmware, UMAC scan, station mode and keys work |
| [seemoo-lab/opendrop](https://github.com/seemoo-lab/opendrop) | The AirDrop protocol (`/Discover`, `/Ask`, `/Upload`, mDNS records) |
| [microsoft/Windows-driver-samples](https://github.com/microsoft/Windows-driver-samples) | WiFiCx structure for the shelved kernel driver (`kdriver/`) |
| [t4t5/owly](https://github.com/t4t5/owly), [`YiHoooong/owly`](https://github.com/YiHoooong/owly/tree/feat/windows-mtkradio), [JungyoKim/WirDrop](https://github.com/JungyoKim/WirDrop) | Other AirDrop-on-other-platforms implementations, compared during design (including HE80 + MTU 1500 high-throughput reference) |
| [victorlpgazolli/open_share_me](https://github.com/victorlpgazolli/open_share_me) | Xiaomi MiDrop / ShareMe QR pairing, legacy DH/DES control messages, and HTTP/1.0 file-list format; reimplemented in C# rather than copied |
| [est/mtapy](https://github.com/est/mtapy) | MTA v1 BLE service/characteristic identities and the remaining two-way discovery requirements |
| [TongWei-TV/MTA-rs](https://github.com/TongWei-TV/MTA-rs/tree/31b2f776632fbe60a75e07a0f3774c06103cd515) | MTA v1 split advertisements, Wi-Fi Direct groups, batch manifests and status replies. |
| [ndpyzwy-0w0/DropBridge](https://github.com/ndpyzwy-0w0/DropBridge) | UX design references: system toast hero preview + "Copy to clipboard" button (with Bitmap + FileDrop dual-format copy and received-folder boundary check) and automatic sibling JPG copy for HEIC / Live Photos |
| [Ray-lea/Argus](https://github.com/Ray-lea/Argus) | GPUI frontend implementation patterns and layout inspiration, especially navigation switching, hover motion, and the grouping of version info, project links, and support tools on the About & Updates page |

### Written for nekodrop

- `rust/crates/nekodrop-gpui/`, `nekodrop-desktop/`, `nekodrop-win-shell/`, `nekodrop-win-platform/`: native Rust + GPUI desktop client (Stable since `v3.3.4`), unified sidebar window, Fluent materials, radar/list/Finder views, system tray, rich notifications, touch gestures, and 10-language UI.
- `rust/crates/nekodrop-engine/`, `nekodrop-service/`, `nekodrop-core/`, `nekodrop-transfer/`, `nekodrop-plugin-host/`: unified single-binary Rust multi-protocol engine (AirDrop, OPPO Share, Xiaomi Share, Quick Share, LocalSend), `NekoDropService` (adapter custody, radio & `awdld` supervision, DPAPI-encrypted Wi-Fi profiles), AppContainer plugin host, and cross-ecosystem rule-based relay.
- `iwxradio/`, `mtradio/`, `mtkradio/`, `rtw89radio/`, `radiocommon/`: Intel, MediaTek, and Realtek user-mode radio ports and Windows-specific work (dual-MAC Concurrent mode, lock-free 4+4 MiB SHM, WPA2 station, TAP bridge, UMAC scan).
- `app/shellext/`: Windows 11 Explorer context-menu handler (MSIX sparse package).
- `app/service/`, `app/client/`: legacy C# service and WPF client (retained for reference and `v3.2.0` fallback; translations and built-in themes are reused by the Rust client).
- `installer/`: Inno Setup installer, on-demand per-card firmware download & SHA-256 verification, local driver signing, TAP setup, diagnostic report (`report.ps1`), and one-click restore / uninstall.

## License

nekodrop as a whole is **GPL-2.0** (see [LICENSE](../LICENSE)), because `iwxradio/` derives from itlwm/ForbiddenItlwm.

- `if_iwxreg.h`: dual BSD/GPL-2.0.
- `driver/regproxy` and the AirDrop engine: keep winawdl's MIT license.
- `nekodrop-radio-rtl.exe` (`raph559/winawdl` `radio/` + `raph559/devourer`): GPL-2.0 (`licenses\devourer-GPL-2.0.txt`).
- `awdld`: GPL-3.0-or-later, from winawdl/OWL. It is a separate program talking over a pipe.
- The Quick Share worker (`quickshare\`): upstream quickshare-cli-py is MIT. It is a separate program talking over stdin/stdout, off by default.
- `nekodrop-huaweishare.exe`: GPL-3.0-only, Huawei Share worker based on anDrop, off by default.
- [GPUI 0.3.0](GPUI.md) (Zed Industries): Apache-2.0. See the [Windows dependency inventory](GPUI-dependencies.csv) and the [GPLv2 linking exception](GPUI.md#gplv2-linking-exception) for `nekodrop.exe`.
- iwlwifi firmware: Intel's redistribution license (`licenses\iwlwifi-firmware.txt`).
- Wintun and TAP-Windows: their own licenses.

For the license files staged under `licenses\`, see the [installer script](../scripts/build-installer.ps1).
