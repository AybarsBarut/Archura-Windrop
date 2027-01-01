// SPDX-License-Identifier: GPL-2.0-only
//! User-mode radio policy. No allocator, OS handles, or per-device globals.
//! The adapter owns one state per ladder/window and supplies monotonic us.
//! These are Windows policies, not firmware settings.
#![cfg_attr(not(test), no_std)]

#[repr(C)]
#[derive(Default)]
pub struct Rate {
    step: u32,
    ok: u32,
    failed: u32,
    consecutive: u32,
    ups: u32,
    downs: u32,
    probation: u32,
}

impl Rate {
    fn reset(&mut self) {
        self.ok = 0;
        self.failed = 0;
        self.consecutive = 0;
    }

    fn drop_steps(&mut self, by: u32) {
        if self.step != 0 {
            self.step = self.step.saturating_sub(by);
            self.downs = self.downs.saturating_add(1);
            self.probation = by;
        }
        self.reset();
    }
}

/// Outcome: 0 missed, 1 confirmed, 2 abandoned. #91 fast fallback
/// always wins. After falling, require another clean window before a
/// climb. A one-stream adapter can still request the 10% threshold.
#[no_mangle]
pub extern "C" fn nd_rate(r: &mut Rate, outcome: u32, top: u32, up_div: u32) {
    if outcome == 2 { return r.drop_steps(2); }
    let highest = top.saturating_sub(1);
    r.step = r.step.min(highest);
    if outcome == 1 {
        r.ok = r.ok.saturating_add(1);
        r.consecutive = 0;
    } else {
        r.failed = r.failed.saturating_add(1);
        r.consecutive = r.consecutive.saturating_add(1);
        if r.consecutive >= 4 && r.step > 0 { return r.drop_steps(1); }
    }
    let n = r.ok.saturating_add(r.failed);
    if n < 16 { return; }
    if r.failed.saturating_mul(5) > n { return r.drop_steps(1); }
    if r.failed.saturating_mul(up_div) < n && r.step < highest {
        if r.probation > 0 {
            r.probation -= 1;
        } else {
            r.step += 1;
            r.ups = r.ups.saturating_add(1);
        }
    }
    r.reset();
}

/// Keep the initial fast retries, then spread long retry trains over
/// the original 600 ms deadline. No multiplication by an unbounded count.
#[no_mangle]
pub extern "C" fn nd_retry_us(attempts: u32, probation: u32) -> u64 {
    match attempts {
        0 | 1 => 0,
        2 => 2_000,
        3..=7 => 5_000,
        _ => (5_000 + 250 * (attempts - 7).min(20) + 500 * probation.min(2)) as u64,
    }
}

/// Time already excludes the closing guard. Never promote a small
/// hardware queue to a larger budget. Retain the MT7925 taper points.
#[no_mangle]
pub extern "C" fn nd_air_budget(left_us: u64, cap: u32) -> u32 {
    let wide = cap > 64;
    let allowance = match left_us {
        0 => 0,
        1..=999 => 1,
        1_000..=4_999 => if wide { 4 } else { 2 },
        5_000..=9_999 => if wide { 16 } else { 6 },
        10_000..=17_999 => if wide { 48 } else { 16 },
        _ => cap,
    };
    allowance.min(cap)
}

/// A continuous-channel peer is not limited by an artificial window.
/// Cap depth only for a real upcoming transition or a recovering queue.
#[no_mangle]
pub extern "C" fn nd_agg_depth(cap: u32, until_away_us: u64, stalls: u32, probation: u32) -> u32 {
    let usable = nd_air_budget(until_away_us.saturating_sub(6_000), cap);
    let penalty = stalls.min(2).max(probation.min(2));
    usable.min((cap >> penalty).max(1))
}

#[no_mangle]
pub extern "C" fn nd_drain_us(pressure: u32) -> u64 {
    9_000 + 125 * pressure.saturating_sub(16).min(24) as u64
}

/// Score the 16 cyclic phase hypotheses. Reject ties, noisy schedules
/// and insufficient evidence. 16 means unknown.
#[no_mangle]
pub extern "C" fn nd_phase(channels: &[u8; 16], bins: &[u32; 16], channel: u8, threshold: u32) -> u32 {
    let total: u64 = bins.iter().map(|&n| n as u64).sum();
    if total < 300 { return 16; }
    let mut best = u64::MAX;
    let mut next = best;
    let mut offset = 16;
    for shift in 0..16 {
        let mut away = 0;
        for (i, &count) in bins.iter().enumerate() {
            if channels[(i + shift) & 15] != channel { away += count as u64; }
        }
        if away < best {
            next = best;
            best = away;
            offset = shift as u32;
        } else {
            next = next.min(away);
        }
    }
    if best * 100 > total * threshold.min(100) as u64 || next <= best { 16 } else { offset }
}

/// Range limits apply per peer, not across the whole channel. Explicit
/// power save / invalid timestamps are encoded as a maximal elapsed time.
#[no_mangle]
pub extern "C" fn nd_asleep(entries: u32, idle_us: u64) -> bool {
    (1..=5).contains(&entries) && idle_us > 100_000
}

#[no_mangle]
pub extern "C" fn nd_ba_expired(since: u64, now: u64, limit: u64) -> bool {
    since != 0 && now >= since && now - since >= limit
}

#[no_mangle]
pub extern "C" fn nd_reorder_wait(buffered: u32, window: u32) -> u64 {
    // Never shrink negotiated sequence space. Expedite a gap only if
    // pressure already threatens to evict the oldest pending frame.
    if window >= 8 && buffered.saturating_mul(4) >= window.saturating_mul(3) { 20_000 }
    else { 40_000 }
}

#[no_mangle]
pub extern "C" fn nd_acked(seq: u32, payload: u32, flags: u8, ack: u32) -> bool {
    payload != 0 && flags & 7 == 0 && ack.wrapping_sub(seq.wrapping_add(payload)) < (64 << 20)
}

/// A newly negotiated BA session keeps its full warmup. Afterwards,
/// latency-sensitive station uplink gets an earlier visit than bulk RX.
#[no_mangle]
pub extern "C" fn nd_ap_pause(warmup: bool, interactive: bool, grace: u64, busy: u64) -> u64 {
    if warmup { grace } else if interactive { busy.min(100_000) } else { busy }
}

/// One second of quiet before an optional scan; a live upload cannot
/// defer a scan forever. Join and DHCP protections remain independent.
#[no_mangle]
pub extern "C" fn nd_defer_scan(background: bool, pending_us: u64, idle_us: u64) -> bool {
    background && pending_us < 10_000_000 && idle_us < 1_000_000
}

#[no_mangle]
pub extern "C" fn nd_batch_ready(batch: u32, last: u32, limit: u32) -> bool {
    batch >= limit || (last <= 256 && batch >= 4096)
}

#[no_mangle]
pub extern "C" fn nd_ring_fits(used: u32, needed: u32, size: u32) -> bool {
    used <= size && needed <= size - used
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_is_monotonic_and_bounded() {
        for cap in [0, 1, 2, 6, 16, 32, 64, 65, 128, 256] {
            let mut prev = 0;
            for t in 0..25_000 {
                let slots = nd_air_budget(t, cap);
                assert!(slots >= prev && slots <= cap);
                prev = slots;
            }
        }
        assert_eq!(nd_agg_depth(32, 6_000, 0, 0), 0);
        assert_eq!(nd_agg_depth(32, 100_000, 1, 0), 16);
        assert_eq!(nd_drain_us(0), 9_000);
        assert_eq!(nd_drain_us(63), 12_000);
    }

    #[test]
    fn recovery_does_not_ping_pong() {
        let mut r = Rate { step: 6, ..Rate::default() };
        for _ in 0..4 { nd_rate(&mut r, 0, 7, 20); }
        assert_eq!(r.step, 5);
        for _ in 0..16 { nd_rate(&mut r, 1, 7, 20); }
        assert_eq!(r.step, 5);
        for _ in 0..16 { nd_rate(&mut r, 1, 7, 20); }
        assert_eq!(r.step, 6);
        nd_rate(&mut r, 2, 0, 0);
        assert_eq!(r.step, 4);
        assert!(nd_retry_us(50, 2) > nd_retry_us(5, 0));
    }

    #[test]
    fn calibration_ambiguity_and_clock_discontinuities() {
        let mut ch = [0; 16];
        ch[1] = 44;
        let mut samples = [0; 16];
        samples[15] = 300;
        assert_eq!(nd_phase(&ch, &samples, 44, 3), 2);
        ch[3] = 44;
        assert_eq!(nd_phase(&ch, &samples, 44, 3), 16);
        assert!(!nd_ba_expired(90, 80, 1));
        assert!(nd_ba_expired(90, 91, 1));
        assert!(!nd_asleep(6, u64::MAX));
        assert!(nd_asleep(5, 100_001));
    }

    #[test]
    fn reorder_ack_and_latency_bounds() {
        assert_eq!(nd_reorder_wait(47, 64), 40_000);
        assert_eq!(nd_reorder_wait(48, 64), 20_000);
        assert!(nd_acked(u32::MAX - 1, 3, 16, 1));
        assert!(!nd_acked(1, 1, 16, 1));
        assert!(!nd_acked(1, 1, 17, 2));
        assert_eq!(nd_ap_pause(true, true, 1_500_000, 200_000), 1_500_000);
        assert_eq!(nd_ap_pause(false, true, 1_500_000, 200_000), 100_000);
        assert!(nd_defer_scan(true, 1000, 0));
        assert!(!nd_defer_scan(true, 10_000_000, 0));
        assert!(!nd_defer_scan(false, 0, 0));
        assert!(nd_batch_ready(8192, 90, 65536));
        assert!(!nd_batch_ready(8192, 1500, 65536));
        assert!(!nd_ring_fits(u32::MAX, 1, 8192));
    }
}
