# aicradio — AICSemi / UGREEN AIC8800DC USB radio (`USB\VID_A69C&PID_88DE`)

Pure user-mode Windows radio daemon (`windrop-radio-aic.exe`) for the **UGREEN AIC8800DC** 2.4 GHz USB Wi-Fi 6 adapter (`USB\VID_A69C&PID_88DE`, `chip_id=0x07`, `sub_id=1`, `mcu_id=1`), communicating directly over the inbox Windows `winusb.sys` driver (`winusb.lib`, no external `libusb` or kernel driver).

## Supported scope (Experimental, Stage 3)

- **Hardware match**: strictly `USB\VID_A69C&PID_88DE` (`chip_id=0x07`, `chip_sub_id=1`). Other AICSemi USB IDs (such as `A69C:8D81`) are not matched.
- **Mode**: **On-Demand only** (`supports_concurrent_wifi = false`). While AirDrop runs, `WinDropService` binds `windrop_winusb.inf` (`WinUSB`); when idle or stopped, the adapter is handed back to the vendor `aicusbwifi` driver.
- **Channel / bandwidth**: 2.4 GHz channel 6 / 20 MHz, single spatial stream (`single_stream = true`).
- **Pending**: Stage 4 throughput tuning / Block Ack aggregation, Stage 5 Concurrent Wi-Fi, and Stage 6 sleep/wake hardening.

## How it works

1. **Cold boot & RF init (`aic8800dc_device.cpp`)**: loads the pinned U02 ROM FMAC patch, patch table, and DPD calibration blobs over USB bulk pipes (`A2E`/`E2A` RWNX commands), uploads LDPC/AGC/TXGAIN/RXGAIN tables, starts the ROM FMAC stack, and configures `MM_MONITOR` on channel 6.
2. **Hardware auto-ACK fix**: AIC8800DC U02 ROM firmware ignores `ME_CONFIG_MONITOR_REQ.auto_reply=1`, leaving `NXMAC_MAC_CNTRL_1 (0x4032004C)` bits `8..10` (`disableACKResp | disableCTSResp | disableBARResp`) set and `MAC_ADDR_HI_MASK (0x4032001C)` non-zero. Plain `DBG_MEM_WRITE_REQ` to `0x4032xxxx` is ignored by the ROM firmware, so `start_monitor()` uses `DBG_MEM_MASK_WRITE_REQ` to clear `0x700` in `0x4032004C` and zero `0x40320018` / `0x4032001C`.
3. **AWDL data path (`radio_main.cpp`)**:
   - Speaks the `\\.\pipe\winawdl-radio` (`radio_link.h`) IPC contract to `awdld`.
   - Declines incoming ADDBA requests (`status=37`) on a dedicated TX worker thread so peers send single MPDUs, and splits/unwraps QoS A-MSDU + RFC1042 AWDL payloads.
   - Uses `radiocommon`'s `awdl::SyncAnchor`, `awdl::PeerTxWindow`, `awdl::TcpAckTracker`, and `airtime.rs` for AWDL-window-aware unicast retries and slot-open multicast mDNS replays on 2.4 GHz channel 6.

## Firmware & provenance

Firmware blobs are **not** checked into this repository. `scripts/fetch-deps.ps1 -AicOnly` and `windrop-core::firmware` fetch and SHA-256-verify the three U02 blobs from [`idawnlight/AIC8800DC`](https://github.com/idawnlight/AIC8800DC) at commit `76f12f44ab397609aaad7be60d6022f9ae4a7779`:

| File | SHA-256 |
|---|---|
| `fmacfw_patch_8800dc_u02.bin` | `69D3AC2038DA3B8E652ED1EC5079598CEB6DF51DB7B87B1D33F6D3C820C86A6F` |
| `fmacfw_patch_tbl_8800dc_u02.bin` | `62D53A223EDA1EA064BA82A6FE67829D0720E9F4E87D26763FD13316CCD2A90B` |
| `fmacfw_calib_8800dc_u02.bin` | `DB3C90BA2336F71B87F2E2B92E71B6B395422E146E64E6863013D553BAA90B48` |

Register/RF configuration tables in `src/aic8800dc_tables.h` and wire-protocol definitions in `src/rwnx_proto.h` are derived from the GPL-2.0 Linux driver in `idawnlight/AIC8800DC` (commit `76f12f44ab397609aaad7be60d6022f9ae4a7779`) and `ggorbi99-dev/aic8800-monitor-injection`.

## Build & offline self-test

```powershell
.\dev.ps1 setup aic
.\dev.ps1 build aic
```

This builds `build\aicradio\windrop-radio-aic.exe`, `build\aicradio\aic8800dc_probe.exe`, and `build\aicradio\aic8800dc_selftest.exe`, then runs both offline self-tests.
