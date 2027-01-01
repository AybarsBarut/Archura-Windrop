# Throughput

Read this once a card does two-way AirDrop and the next goal is speed. Measure first, change one thing, measure again with the same file, the same Apple device, the same channel and the same mode.

## Measure

* Use one large file (several hundred MB) and send it at least twice in each direction. The client's `engine.log` records `sent, at X MB/s` for sends (from acceptance to the end) and `sender announces` … `stored` for receives; divide the size by that time. Record the channel, width, mode, the Apple device and the build.
* The radio prints a status block every 5 s into `service.log` (`radio: rx:`, `tx:`, `aggregate:`, `wifi:`, `coex plan:`). Keep the blocks from the whole transfer; one sample in the middle hides ramp-up and stalls.
* Compare against the card's own earlier numbers, not another card's. An AX201 in Concurrent mode on 5 GHz channel 44, 80 MHz, reaches about 53–66 MB/s to an iPhone; a new backend at 25–35 MB/s after Block Ack is already a good stage.

## Read the radio lines

| Field | What it tells |
|---|---|
| `rate 0x…` and `rate step N (U up, D down)` | The data rate in use. Stuck low with many downshifts means the air is bad or the rate ladder starts too low. |
| `unicast: N resent, N given up` | Air quality. Given-up frames stall TCP; they should be near zero. |
| `aggregate:` queue, waiting, frames, Block Acks and largest | Compare counter deltas during bulk TX. Check for growing Block Ack counts before interpreting aggregate size. |
| `N/16 entries here` | How many AWDL slots the peer spends on our channel. Ignore this count for `schedule none`. |
| `pauses`, `gate holds` | Aggregation held outside our slots; expected, but growing fast with low speed means the schedule is off. |

Compare three possible limits across successive snapshots.

* **Air-limited** links have high queue and waiting counts and near-window aggregates, with frequent resends or rate drops. Check rates, retries, channel and width.
* **Schedule / Yield-limited** links can hold a good MCS with few resends while `pauses` climb rapidly. Repeated `Windows is sending; short AWDL bursts` indicates yields to Windows traffic. Compare `event: peer-sequence` with a valid `aggregate:` schedule for low peer duty cycle (e.g. `2/16 entries here`). Pause background transfers and compare same-channel and cross-channel AP/AWDL runs before tuning radio parameters.
* **Supply-limited** links lack data. The rate sits at the top step with almost no resends, yet the queue is usually 0 and aggregates average well under the window (for example about 20 of 64). The radio is waiting for data. Look upstream: the TCP sender on Windows, the AirDrop engine, awdld, the pipe/shared memory between awdld and the radio, and the peer's TCP receive window. Check the peer first: an iPhone with nearly full storage writes slowly and shrinks its window, which cut PC → iPhone on an AX201 from about 66 to 40–49 MB/s with no change on the PC (2026-12). Ask the user to free space on the Apple device and retry before debugging. Do not change radio code for a supply-limited link.

## Make it faster

Apply what matches the evidence, in about this order:

1. **Block Ack / A-MPDU on transmit.** Ask the peer with ADDBA when bulk data starts, send A-MPDUs, tear the session down when the send ends. Port it from the upstream driver for the chip (Linux `rtw89` for RTL8922AE, `iwlwifi`/ForbiddenItlwm for Intel) rather than inventing it. Check that Block Ack notifications are parsed for the right queue and that every notification type the firmware sends is either handled or logged.
   * If an Apple peer ignores host ADDBA, try a bounded direct QoS TX probe where supported. Verify actual Block Acks before counting it as success.
   * On a confirmed zero-BA stall, always retire stale TLC state and [preserve RX BA](radio-bringup.md#virtual-stations-and-block-ack). Track capabilities per peer. For unverified HE or legacy peers such as older Macs, retry VHT80 immediately with zero cooldown where supported. Preserve proven HE support across transient stalls.
2. **Ring depth.** The aggregation ring must be as deep as the firmware's maximum (256 on the AX210 family; 128 was too shallow to ever form an aggregate). Fall back to single frames when DMA memory for the deeper ring is not available.
3. **Rates.** Use the rates the peer advertises (HT/VHT/HE capabilities in its AWDL frames). Seed the rate ladder from the peer's RSSI at 80 MHz so the first transfer starts fast, step down quickly on consecutive failures or a given-up frame, and fall back per retry so a TCP ACK at a high MCS never stalls the link. Check that an overly low minimum MCS does not leave rate control stuck there in cross-channel Concurrent mode.
4. **A-MSDU.** When the peer accepts A-MSDU in its ADDBA answer, pack queued MSDUs together (RTL8922AE packs two per MPDU). Only request it where the backend can build it.
5. **Receive side.** Let the hardware or firmware aggregate on receive, keep receive buffers large enough for the peer's A-MSDUs (8 KiB on Intel), and strip FCS and padding once. Keep the receive path free of per-frame allocations.
6. **Retire what is done.** Free completed and expired unicast transmissions promptly so the in-flight window never fills with stale entries; the service restarts a radio whose transmit queue stops moving.

## Record

Put before/after numbers, the radio lines that justify the change and the conditions in the pull request and in the card's row of the compatibility tables. Keep a change that helps one card scoped to that card or family; re-run another card of the same backend before widening it.

## Desktop MCP trials

Call overview and ask whether the user has two PCs or a phone. Read buffer_status for the active protocol, save profile_export and run test_begin (peer or phone) followed by test_results. Check both endpoints. Compare like-for-like runs, changing one supported option with trial_start, channel_trial or buffer_trial. Verify worker readback and radio readiness. End with trial_stop or let the user save from the assistant page. For a reusable switch consult the Experiments wiki resource and target the exact hardware ID.
