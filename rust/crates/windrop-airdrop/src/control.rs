// SPDX-License-Identifier: GPL-2.0-only
//! Per-discovery, in-memory controller. Observations are scoped to the
//! verified route. No address, name, certificate or file is persisted.
//! All estimates here are local policy, not peer-advertised capabilities.
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;
const HISTORY: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Queued, Preflight, Connect, Ask, Stream, Receipt,
}

impl Phase {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued", Self::Preflight => "preflight",
            Self::Connect => "connect", Self::Ask => "ask",
            Self::Stream => "upload", Self::Receipt => "receipt",
        }
    }
}

#[derive(Default)]
pub(crate) struct History {
    last: Option<Instant>,
    rate: u64,
    latency: Duration,
    jitter: Duration,
    bad: u8,
    clean: u8,
    reduced: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct Plan {
    pub read: usize,
    pub send_buffer: usize,
    pub connect: Duration,
    pub receipt: Duration,
}

impl History {
    fn fresh(&self, now: Instant) -> bool {
        self.last.is_some_and(|last| now.checked_duration_since(last).is_some_and(|d| d < HISTORY))
    }

    pub(crate) fn sample_latency(&mut self, t: Duration, now: Instant) {
        if !self.fresh(now) { *self = Self::default(); }
        let t = t.min(Duration::from_secs(60));
        if self.latency.is_zero() {
            self.latency = t;
            self.jitter = t / 2;
        } else {
            self.jitter = (self.jitter * 3 + self.latency.abs_diff(t)) / 4;
            self.latency = (self.latency * 7 + t) / 8;
        }
        self.last = Some(now);
    }

    fn evidence(&mut self, degraded: bool) {
        if degraded {
            self.clean = 0;
            self.bad = self.bad.saturating_add(1);
            if self.bad >= 2 { self.reduced = true; }
        } else {
            self.bad = 0;
            self.clean = self.clean.saturating_add(1);
            if self.clean >= 3 { self.reduced = false; }
        }
    }

    pub(crate) fn failed(&mut self) {
        let now = Instant::now();
        if !self.fresh(now) { *self = Self::default(); }
        self.last = Some(now);
        self.evidence(true);
    }

    pub(crate) fn completed(&mut self, wire: u64, elapsed: Duration, stalls: u64) {
        // Do not train on links, tiny files, or a TCP send buffer fill.
        if wire < 4 * MIB || elapsed < Duration::from_millis(100) { return; }
        let measured = (wire as f64 / elapsed.as_secs_f64()).min((2048 * MIB) as f64) as u64;
        self.evidence(stalls >= 3 || (self.rate != 0 && measured * 2 < self.rate));
        self.rate = if self.rate == 0 { measured } else { (self.rate * 3 + measured) / 4 };
        self.last = Some(Instant::now());
    }

    pub(crate) fn plan(&self, now: Instant, discover: Duration, total: u64, pressure: bool) -> Plan {
        let warm = self.fresh(now);
        let reduced = warm && self.reduced;
        let rtt = if warm && !self.latency.is_zero() { self.latency } else { discover };
        let variation = if warm { self.jitter } else { Duration::ZERO };
        let connect = (rtt * 4 + variation * 4).clamp(Duration::from_secs(10), Duration::from_secs(30));
        let receipt = (connect * 2).max(Duration::from_secs(30));
        let mut read = if total <= 64 * 1024 || reduced { 64 * 1024 } else { 128 * 1024 };
        if pressure { read = read.min(64 * 1024); }
        let mut send_buffer = if total <= MIB { 512 * 1024 } else { 8 * MIB };
        if warm && self.rate != 0 && (reduced || pressure) {
            // Conservative four-flight BDP estimate; discovery includes TLS.
            let bdp = (self.rate as f64 * rtt.as_secs_f64() * 4.) as u64;
            send_buffer = send_buffer.min(bdp.clamp(MIB, 8 * MIB));
        }
        if pressure { send_buffer = send_buffer.min(2 * MIB); }
        Plan { read, send_buffer: send_buffer as usize, connect, receipt }
    }
}

// Candidate ranking only. A high score never substitutes for checking the
// selected certificate. Age is time since a real peer announcement.
pub(crate) fn confidence(age: Duration, failures: u32, reluctant: bool, verified: bool) -> u32 {
    let freshness = 32u32.saturating_sub(age.as_secs().min(32) as u32);
    (freshness + if verified { 64 } else { 0 })
        .saturating_sub(failures.min(4) * 6 + if reluctant { 8 } else { 0 })
}

/// Budget application buffers in MiB; OS buffers are capped separately by
/// tune_socket. A receive lease includes both wire slots and the decoder.
pub(crate) fn memory() -> &'static tokio::sync::Semaphore {
    static MEMORY: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(64);
    &MEMORY
}
pub(crate) fn pressure() -> bool { memory().available_permits() < 32 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolated_slow_sample_does_not_change_profile() {
        let mut h = History::default();
        let n = Instant::now();
        h.sample_latency(Duration::from_millis(30), n);
        h.completed(32*MIB, Duration::from_secs(1), 0);
        h.completed(4*MIB, Duration::from_secs(1), 3);
        assert_eq!(h.plan(Instant::now(), Duration::ZERO, 8*MIB, false).read, 128*1024);
        h.completed(4*MIB, Duration::from_secs(1), 3);
        let plan = h.plan(Instant::now(), Duration::ZERO, 8*MIB, false);
        assert_eq!(plan.read, 64*1024);
        assert!(plan.send_buffer <= 8*1024*1024);
        assert_eq!(h.plan(n + HISTORY * 2, Duration::ZERO, 8*MIB, false).read, 128*1024);
        for _ in 0..3 { h.completed(32*MIB, Duration::from_secs(1), 0); }
        assert!(!h.reduced);
    }

    #[test]
    fn bounds_and_evidence() {
        let h = History::default();
        for s in [0, 1, 7, 30, 90] {
            let p = h.plan(Instant::now(), Duration::from_secs(s), 99*MIB, true);
            assert!((10..=30).contains(&p.connect.as_secs()));
            assert!(p.send_buffer <= 2*1024*1024);
        }
        assert!(confidence(Duration::ZERO, 0, false, true) > confidence(Duration::ZERO, 0, false, false));
        assert!(confidence(Duration::ZERO, 0, false, false) > confidence(Duration::from_secs(6), 3, true, false));
    }
}
