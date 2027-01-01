// SPDX-License-Identifier: GPL-2.0-only
//! Coalesces repeated BLE advertisements after AirDrop hands back the card.
//!
//! Ported from `app/service/PassiveWakeGate.cs`.

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HandBack {
    started_at: Instant,
    quick: bool,
}

/// Gate that suppresses immediate passive BLE re-wakes while Windows recovers
/// the Wi-Fi card or while an already-running BLE burst is still continuing.
#[derive(Debug, Clone, Default)]
pub struct PassiveWakeGate {
    hand_back: Option<HandBack>,
    last_signal: Option<Instant>,
    waiting_for_quiet: bool,
}

impl PassiveWakeGate {
    /// Minimum silence between BLE advertisements before a burst is considered finished.
    /// The client forwards at most one advertisement per 15 seconds.
    pub const QUIET_PERIOD: Duration = Duration::from_secs(30);
    /// Short cooldown preserved for quick-release hand-backs when no prior burst was active.
    pub const QUICK_RELEASE_COOLDOWN: Duration = Duration::from_secs(15);
    /// Upper bound on suppressing a continuous BLE burst after hand-back.
    pub const MAX_QUIET_WAIT: Duration = Duration::from_secs(120);

    pub fn new() -> Self {
        Self::default()
    }

    /// Records a passive BLE advertisement at `now`.
    ///
    /// Returns `true` when the service may wake the radio, or `false` when the
    /// advertisement should be coalesced/suppressed (because recovery is still in
    /// progress, quick-release cooldown is active, or a burst has not yet gone quiet).
    pub fn observe(&mut self, now: Instant, recovering: bool) -> bool {
        let was_quiet = match self.last_signal {
            None => true,
            Some(last) => now.saturating_duration_since(last) >= Self::QUIET_PERIOD,
        };
        self.last_signal = Some(now);

        if recovering {
            // Advertisements first seen during hand-back can also continue after recovery.
            self.waiting_for_quiet = self.hand_back.is_some();
            return false;
        }

        if let Some(hand_back) = self.hand_back {
            let elapsed = now.saturating_duration_since(hand_back.started_at);
            if (hand_back.quick && elapsed < Self::QUICK_RELEASE_COOLDOWN)
                || (self.waiting_for_quiet && !was_quiet && elapsed < Self::MAX_QUIET_WAIT)
            {
                return false;
            }
            self.hand_back = None;
            self.waiting_for_quiet = false;
        }

        true
    }

    /// Starts a hand-back window at `now`.
    ///
    /// If a BLE advertisement was seen within [`Self::QUIET_PERIOD`], the gate
    /// enters quiet-wait mode so the ongoing burst cannot immediately retake the card.
    pub fn begin_hand_back(&mut self, now: Instant, quick: bool) {
        self.waiting_for_quiet = self
            .last_signal
            .is_some_and(|last| now.saturating_duration_since(last) < Self::QUIET_PERIOD);
        self.hand_back = Some(HandBack {
            started_at: now,
            quick,
        });
    }

    /// True while a hand-back suppression window has not yet cleared.
    pub fn is_handing_back(&self) -> bool {
        self.hand_back.is_some()
    }

    /// Resets all tracked hand-back and signal state.
    pub fn reset(&mut self) {
        self.hand_back = None;
        self.last_signal = None;
        self.waiting_for_quiet = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, seconds: u64) -> Instant {
        base + Duration::from_secs(seconds)
    }

    #[test]
    fn continuous_ble_burst_respects_two_minute_cap_and_quiet_reset() {
        let base = Instant::now();
        let mut passive = PassiveWakeGate::new();

        // First BLE discovery can wake the radio.
        assert!(passive.observe(at(base, 0), false));
        assert!(passive.observe(at(base, 85), false));

        // Continuous BLE burst cannot immediately retake a returned card.
        passive.begin_hand_back(at(base, 90), false);
        assert!(passive.is_handing_back());
        for i in 0..8 {
            assert!(!passive.observe(at(base, 95 + i * 15), false));
        }
        assert!(!passive.observe(at(base, 209), false));

        // Once the two-minute hand-back limit is reached, continuous BLE can wake the radio.
        assert!(passive.observe(at(base, 210), false));
        assert!(!passive.is_handing_back());

        // A later hand-back starts a new window and can still end early after silence.
        passive.begin_hand_back(at(base, 230), false);
        assert!(!passive.observe(at(base, 235), false));
        assert!(passive.observe(at(base, 265), false));
    }

    #[test]
    fn burst_starting_during_recovery_must_go_quiet_before_retaking_card() {
        let base = Instant::now();
        let mut gate = PassiveWakeGate::new();

        gate.begin_hand_back(at(base, 90), false);
        assert!(!gate.observe(at(base, 95), true));
        assert!(!gate.observe(at(base, 110), false));
        assert!(gate.observe(at(base, 140), false));
    }

    #[test]
    fn late_wlan_recovery_blocks_even_past_max_quiet_wait() {
        let base = Instant::now();
        let mut gate = PassiveWakeGate::new();

        gate.begin_hand_back(at(base, 90), true);
        assert!(!gate.observe(at(base, 210), true));
        assert!(!gate.observe(at(base, 225), true));
        assert!(gate.observe(at(base, 240), false));
    }

    #[test]
    fn quick_release_preserves_short_cooldown_without_prior_burst() {
        let base = Instant::now();
        let mut gate = PassiveWakeGate::new();

        gate.begin_hand_back(at(base, 50), true);
        assert!(!gate.observe(at(base, 60), false));
        assert!(gate.observe(at(base, 65), false));
    }

    #[test]
    fn recovery_without_hand_back_still_suppresses_until_recovery_ends() {
        let base = Instant::now();
        let mut gate = PassiveWakeGate::new();

        assert!(!gate.observe(at(base, 10), true));
        assert!(gate.observe(at(base, 12), false));
    }
}
