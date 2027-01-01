// SPDX-License-Identifier: GPL-2.0-only
//! Some Bluetooth adapters can only run one or two advertisements at a time. When
//! AirDrop's is still queued, iPhones cannot see this PC (#760). The other
//! protocols then pause theirs until AirDrop's is on the air, and no longer.
use serde_json::Value;
use std::time::{Duration, Instant};

/// Covers the engine's next attempt: three tries of five seconds each.
const PATIENCE: Duration = Duration::from_secs(45);

#[derive(Default)]
pub(super) struct BeaconRoom {
    since: Option<Instant>,
    /// Pausing did not help, so the shortage has another cause.
    useless: bool,
}

impl BeaconRoom {
    /// Reads an AirDrop `looking` event.
    pub fn event(&mut self, data: &Value, now: Instant) {
        if data["on"] != true {
            *self = Self::default();
        } else if data["beacon"] == true {
            self.since = None;
        } else if data["waiting"] == true && self.since.is_none() && !self.useless {
            self.since = Some(now);
        } else if self.since.take().is_some() {
            self.useless = true;
        }
    }
    /// True when the pause ran out just now.
    pub fn expired(&mut self, now: Instant) -> bool {
        let over = self.since.is_some_and(|t| now.duration_since(t) >= PATIENCE);
        if over {
            self.since = None;
            self.useless = true;
        }
        over
    }
    pub fn wanted(&self) -> bool {
        self.since.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn others_pause_only_until_the_beacon_is_on() {
        let now = Instant::now();
        let queued = json!({"on": true, "beacon": false, "waiting": true});
        let mut room = BeaconRoom::default();
        room.event(&queued, now);
        assert!(room.wanted());
        assert!(!room.expired(now + PATIENCE / 2));
        room.event(&json!({"on": true, "beacon": true}), now);
        assert!(!room.wanted());
        // A later restart of the beacon can lose its place again.
        room.event(&queued, now);
        assert!(room.wanted());
        room.event(&json!({"on": false}), now);
        assert!(!room.wanted());
    }

    #[test]
    fn a_pause_that_does_not_help_is_not_repeated() {
        let now = Instant::now();
        let queued = json!({"on": true, "beacon": false, "waiting": true});
        let mut room = BeaconRoom::default();
        room.event(&queued, now);
        room.event(&queued, now);
        assert!(!room.wanted());
        room.event(&queued, now);
        assert!(!room.wanted());

        let mut room = BeaconRoom::default();
        room.event(&queued, now);
        assert!(room.expired(now + PATIENCE));
        assert!(!room.wanted());
        assert!(!room.expired(now + PATIENCE * 2));
        room.event(&queued, now);
        assert!(!room.wanted());
    }

    #[test]
    fn other_failures_leave_the_other_protocols_alone() {
        let mut room = BeaconRoom::default();
        room.event(&json!({"on": true, "beacon": false, "waiting": false}), Instant::now());
        assert!(!room.wanted());
    }
}
