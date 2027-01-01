// SPDX-License-Identifier: GPL-2.0-only
//! Restart pacing for radios shared by several protocols.
use std::time::{Duration, Instant};

/// How long an advertiser must stay up before its back-off is forgotten.
const SETTLED: Duration = Duration::from_secs(30);

/// Decides when an aborted BLE advertiser may be started again.
///
/// Windows reshuffles every advertising set of the adapter whenever one of
/// them starts, so the others report `Aborted` for a few milliseconds. Acting on
/// that, or retrying on a fixed timer, makes the protocols evict each other
/// forever (#735). A restart needs a lasting abort, and repeated ones back off.
#[derive(Debug, Clone)]
pub struct RestartGate {
    hold: Duration,
    first: Duration,
    max: Duration,
    delay: Duration,
    aborted_since: Option<Instant>,
    running_since: Option<Instant>,
    not_before: Option<Instant>,
}

impl RestartGate {
    /// `hold`: how long the abort must last. `first`..`max`: pause after a restart.
    pub fn new(hold: Duration, first: Duration, max: Duration) -> Self {
        Self {
            hold,
            first,
            max,
            delay: first,
            aborted_since: None,
            running_since: None,
            not_before: None,
        }
    }

    /// Record the current state. True means: restart it now.
    pub fn observe(&mut self, now: Instant, aborted: bool) -> bool {
        if !aborted {
            self.aborted_since = None;
            let since = *self.running_since.get_or_insert(now);
            if now.saturating_duration_since(since) >= SETTLED {
                self.delay = self.first;
                self.not_before = None;
            }
            return false;
        }
        self.running_since = None;
        let since = *self.aborted_since.get_or_insert(now);
        if now.saturating_duration_since(since) < self.hold
            || self.not_before.is_some_and(|at| now < at)
        {
            return false;
        }
        self.aborted_since = Some(now);
        self.not_before = Some(now + self.delay);
        self.delay = (self.delay * 2).min(self.max);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_reshuffle_is_not_a_failure() {
        let mut gate = RestartGate::new(secs(6), secs(10), secs(60));
        let t0 = Instant::now();
        for i in 0..600 {
            // Sampled every 100 ms, aborted for one sample out of fifty.
            assert!(!gate.observe(t0 + Duration::from_millis(i * 100), i % 50 == 0));
        }
    }

    #[test]
    fn a_lasting_abort_restarts_and_backs_off() {
        let mut gate = RestartGate::new(secs(6), secs(10), secs(60));
        let t0 = Instant::now();
        let fired: Vec<u64> = (0..300).filter(|s| gate.observe(t0 + secs(*s), true)).collect();
        assert_eq!(fired, [6, 16, 36, 76, 136, 196, 256]);
    }

    #[test]
    fn only_a_settled_advertiser_clears_the_backoff() {
        let mut gate = RestartGate::new(secs(0), secs(10), secs(60));
        let t0 = Instant::now();
        assert!(gate.observe(t0, true));
        // Up for a moment, then evicted again: still paced.
        assert!(!gate.observe(t0 + secs(2), false));
        assert!(!gate.observe(t0 + secs(5), true));
        assert!(gate.observe(t0 + secs(10), true));
        // Up for half a minute: the next abort is handled at once.
        assert!(!gate.observe(t0 + secs(11), false));
        assert!(!gate.observe(t0 + secs(41), false));
        assert!(gate.observe(t0 + secs(42), true));
        assert!(gate.observe(t0 + secs(52), true));
    }
}
