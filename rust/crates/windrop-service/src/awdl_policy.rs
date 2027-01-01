// SPDX-License-Identifier: GPL-2.0-only
//! Pure AWDL channel-transition, quiet-channel fallback, and radio-health rules.
//!
//! Ported from `app/service/Supervision/AwdlChannelPolicy.cs`.

use std::time::{Duration, Instant};

/// AWDL channel transition, quiet-channel fallback, and TX-stall recovery rules.
#[derive(Debug, Clone, Copy, Default)]
pub struct AwdlChannelPolicy;

impl AwdlChannelPolicy {
    /// Do not follow the same failed peer hint again immediately.
    pub const FAILED_CHANNEL_COOLDOWN: Duration = Duration::from_secs(300);
    /// Minimum wait after a TX-stall restart before another one may move channels.
    pub const TX_STALL_COOLDOWN: Duration = Duration::from_secs(120);
    /// How long a peer must keep naming a new channel before a 44/149 hop.
    pub const PEER_CHANNEL_STEADY: Duration = Duration::from_secs(15);
    /// Never hop this soon after the radio started.
    pub const MOVE_AFTER_START: Duration = Duration::from_secs(45);
    /// A peer heard this recently means the current channel is still useful.
    pub const PEER_HEARD_RECENTLY: Duration = Duration::from_secs(10);
    /// A peer that has held its channel this long needs no recent AWDL frame.
    pub const PEER_CHANNEL_LONG: Duration = Duration::from_secs(120);
    /// Quiet time on 44 before falling back once a peer has visited 149.
    pub const QUIET_PEER_CHANNEL: Duration = Duration::from_secs(300);
    /// Quiet time on 44 after start when no peer has been heard since start.
    pub const QUIET_AFTER_START: Duration = Duration::from_secs(90);
    /// Never fall back in the middle of recent traffic.
    pub const QUIET_MIN_DATA: Duration = Duration::from_secs(60);

    /// The channel to restart on after a stall, or 0 to leave the radio alone.
    pub fn tx_stall_channel(
        channel: i32,
        start_channel: i32,
        pin_channel: i32,
        again: bool,
    ) -> i32 {
        let channel = if channel == 0 { start_channel } else { channel };
        if !again {
            return channel;
        }
        if pin_channel == 0 && channel > 14 && (1..=14).contains(&start_channel) {
            start_channel
        } else {
            0
        }
    }

    /// Whether a quiet channel 44 should fall back to the configured start channel.
    pub fn quiet_channel_fallback(
        channel: i32,
        seen_149: bool,
        since_awdl_heard: Duration,
        since_start: Duration,
        since_data: Duration,
        heard_since_start: bool,
        pin_channel: i32,
    ) -> bool {
        let quiet = if heard_since_start {
            Self::QUIET_PEER_CHANNEL
        } else {
            Self::QUIET_AFTER_START
        };
        pin_channel == 0
            && channel == 44
            && seen_149
            && since_awdl_heard >= quiet
            && since_start >= quiet
            && since_data >= Self::QUIET_MIN_DATA
    }

    /// Whether a queued peer-channel move may run now.
    pub fn channel_move_ready(
        hop: bool,
        since_data: Duration,
        peer_steady: Duration,
        since_start: Duration,
        since_awdl_heard: Duration,
    ) -> bool {
        since_data > Duration::from_secs(10)
            && (!hop
                || (peer_steady >= Self::PEER_CHANNEL_STEADY
                    && since_start >= Self::MOVE_AFTER_START
                    && (since_awdl_heard >= Self::PEER_HEARD_RECENTLY
                        || peer_steady >= Self::PEER_CHANNEL_LONG)))
    }
}

/// The radio reports cumulative, sometimes separate, RX and TX counters.
/// Missing counters are unknown, so they cannot prove a connected radio is
/// stuck. After an in-process retune the first sample may belong to the old
/// channel; only subsequent increases count.
#[derive(Default)]
pub(crate) struct ChannelEvidence {
    retuned: bool,
    passive: bool,
    awdl: Counter,
    submitted: Counter,
    done: Counter,
    protocol: Option<ProtocolRx>,
    unicast: bool,
}

// Old awdld versions only report aggregate data (including multicast).
// Once unicast is available, a missing or malformed field breaks its baseline
// without enabling the legacy activity fallback.
enum ProtocolRx {
    Data(u64),
    Unicast(Option<u64>),
}

#[derive(Default)]
struct Counter {
    last: Option<i64>,
    sampled: bool,
    advanced: bool,
}

impl Counter {
    fn regressed(&self, value: Option<i64>) -> bool {
        self.last
            .zip(value)
            .is_some_and(|(old, n)| n >= 0 && n < old)
    }

    fn observe(&mut self, value: Option<i64>, needs_baseline: bool) -> bool {
        let Some(n) = value.filter(|n| *n >= 0) else {
            return false;
        };
        let old = self.last.replace(n);
        self.sampled |= !needs_baseline || old.is_some() || n == 0;
        let increased = old.map_or(!needs_baseline && n > 0, |v| n > v);
        self.advanced |= increased;
        increased
    }

    fn idle(&self) -> bool {
        self.sampled && !self.advanced
    }
}

impl ChannelEvidence {
    pub fn retune(&mut self) {
        self.retuned = true;
        self.awdl = Counter::default();
        self.submitted = Counter::default();
        self.done = Counter::default();
        self.reset_protocol();
    }

    fn reset_protocol(&mut self) {
        // The two processes report independently. The next awdld sample
        // may still include traffic from before the radio's transition.
        self.protocol = match self.protocol {
            Some(ProtocolRx::Unicast(_)) => Some(ProtocolRx::Unicast(None)),
            _ => None,
        };
        self.unicast = false;
    }

    pub fn begin_passive(&mut self) {
        // Keep the radio baselines but measure only this passive period.
        self.passive = true;
        self.reset_protocol();
        for counter in [&mut self.awdl, &mut self.submitted, &mut self.done] {
            counter.advanced = false;
            counter.sampled = false;
        }
    }

    pub fn resume(&mut self) {
        // Require a new completion after the firmware enables transmission.
        self.passive = false;
        self.done.advanced = false;
    }

    /// Returns true only for a new AWDL action on this channel.
    pub fn observe(
        &mut self,
        awdl: Option<i64>,
        submitted: Option<i64>,
        done: Option<i64>,
    ) -> bool {
        if self.awdl.regressed(awdl)
            || self.submitted.regressed(submitted)
            || self.done.regressed(done)
        {
            self.retune();
        }
        // A first nonzero total can predate the passive notice. It proves
        // neither progress nor an idle counter until another sample arrives.
        let needs_baseline = self.retuned || self.passive;
        self.submitted.observe(submitted, needs_baseline);
        self.done.observe(done, needs_baseline);
        self.awdl.observe(awdl, needs_baseline)
    }

    /// Returns activity for the idle timers. Only growth of awdld's decoded
    /// unicast counter can stand in for a matching peer-channel announcement.
    pub fn observe_protocol(&mut self, unicast: Option<u64>, legacy_data: Option<u64>) -> bool {
        use ProtocolRx::*;
        if let (None, Some(data)) = (unicast, legacy_data) {
            if !matches!(self.protocol, Some(Unicast(_))) {
                return matches!(self.protocol.replace(Data(data)), Some(Data(old)) if data > old);
            }
        }
        let previous = self.protocol.replace(Unicast(unicast));
        match (previous, unicast) {
            (Some(Unicast(Some(old))), Some(n)) if n >= old => {
                self.unicast |= n > old;
                n > old
            }
            _ => {
                self.unicast = false;
                false
            }
        }
    }

    pub fn heard_awdl(&self) -> bool {
        self.awdl.advanced
    }

    pub fn confirmed(&self, matching_peer: bool) -> bool {
        self.awdl.advanced && self.done.advanced && (matching_peer || self.unicast)
    }

    pub fn unsuccessful(&self) -> bool {
        // A timed-out probe may only have local broadcast completions.
        // Connected passive recovery additionally requires blocked().
        !self.unicast && (!self.awdl.advanced || self.done.idle())
    }

    pub fn silent(&self) -> bool {
        self.awdl.idle() && !self.unicast
    }

    pub fn blocked(&self) -> bool {
        self.silent() && self.submitted.idle() && self.done.idle()
    }
}

/// Notices a radio whose transmit has stopped: frames still in flight and no
/// TX completion for [`TxStallDetector::LIMIT`].
#[derive(Debug, Clone)]
pub struct TxStallDetector {
    completed: i64,
    since: Option<Instant>,
}

impl TxStallDetector {
    /// No TX status for this long means the transmit is stuck.
    pub const LIMIT: Duration = Duration::from_secs(15);
    /// Fewer frames than this in flight is ordinary waiting, not a stall.
    pub const MIN_IN_FLIGHT: i64 = 32;

    pub fn new() -> Self {
        Self {
            completed: -1,
            since: None,
        }
    }

    /// True when the transmit has been stuck for [`Self::LIMIT`]; call
    /// [`Self::reset`] after acting on it.
    pub fn observe(&mut self, submitted: i64, done: i64, failed: i64, now: Instant) -> bool {
        let completed = done.saturating_add(failed);
        if completed != self.completed
            || submitted.saturating_sub(completed) < Self::MIN_IN_FLIGHT
        {
            self.completed = completed;
            self.since = Some(now);
            return false;
        }
        match self.since {
            Some(since) => now.saturating_duration_since(since) >= Self::LIMIT,
            None => {
                self.since = Some(now);
                false
            }
        }
    }

    pub fn reset(&mut self) {
        self.completed = -1;
        self.since = None;
    }
}

impl Default for TxStallDetector {
    fn default() -> Self {
        Self::new()
    }
}

/// Notices a card that runs but hears nothing.
///
/// A quiet 5 GHz channel alone is ordinary, so it also requires a whole scan
/// without a frame, or a 2.4 GHz channel.
#[derive(Debug, Clone)]
pub struct RxDeafDetector {
    since: Option<Instant>,
    empty_scan: bool,
    deaf: bool,
}

impl RxDeafDetector {
    /// No received frame for this long is suspicious.
    pub const LIMIT: Duration = Duration::from_secs(60);

    pub fn new() -> Self {
        Self {
            since: None,
            empty_scan: false,
            deaf: false,
        }
    }

    pub fn is_deaf(&self) -> bool {
        self.deaf
    }

    /// Records whether the last scan returned any frames.
    pub fn scanned(&mut self, frames: i64) {
        self.empty_scan = frames == 0;
    }

    /// `frames` is the radio's total since it started. Returns true when
    /// [`Self::is_deaf`] changed.
    pub fn observe(&mut self, frames: i64, channel: i32, now: Instant) -> bool {
        let was = self.deaf;
        if frames > 0 {
            self.since = None;
            self.deaf = false;
        } else if self.since.is_none() {
            self.since = Some(now);
        } else if now.saturating_duration_since(self.since.unwrap_or(now)) >= Self::LIMIT
            && (self.empty_scan || (1..=14).contains(&channel))
        {
            self.deaf = true;
        }
        self.deaf != was
    }

    pub fn reset(&mut self) {
        self.since = None;
        self.empty_scan = false;
        self.deaf = false;
    }
}

impl Default for RxDeafDetector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn passive_counters_with_no_baseline_need_a_second_nonzero_sample() {
        let mut e = ChannelEvidence::default();
        e.begin_passive();
        assert!(!e.observe(Some(10), Some(47), Some(45)));
        assert!(!e.blocked());
        assert!(!e.confirmed(true));
        e.observe(Some(10), None, Some(45));
        assert!(!e.blocked(), "submissions still lack a second sample");
        e.observe(None, Some(47), None);
        assert!(e.blocked());
        assert!(e.observe(Some(11), None, None));
        assert!(!e.blocked());
    }

    #[test]
    fn passive_preserves_known_baselines_and_resume_requires_fresh_tx() {
        let mut e = ChannelEvidence::default();
        e.observe(Some(5), None, None);
        e.begin_passive();
        assert!(e.observe(Some(6), Some(0), None));
        e.resume();
        e.observe(None, None, Some(1));
        assert!(e.confirmed(true), "first TX since launch was after resume");

        e.begin_passive();
        e.observe(Some(7), None, Some(2));
        e.resume();
        assert!(!e.confirmed(true), "passive completion cannot count");
        e.observe(None, None, Some(3));
        assert!(e.confirmed(true));
    }

    #[test]
    fn missing_rx_can_expire_a_probe_but_does_not_prove_a_connected_block() {
        let mut e = ChannelEvidence::default();
        e.observe(None, Some(1), Some(1));
        assert!(e.unsuccessful(), "TX alone does not prove a peer");
        assert!(!e.blocked());
        e.begin_passive();
        e.observe(None, Some(1), Some(1));
        assert!(!e.blocked(), "RX is unknown");
        e.observe(Some(0), None, None);
        assert!(e.blocked());
    }

    #[test]
    fn tx_stall_channel_follows_start_and_avoids_5ghz_loops() {
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(0, 6, 0, false), 6);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(44, 6, 0, false), 44);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(0, 0, 0, false), 0);

        // The first stall restarts on the current channel.
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(149, 6, 0, false), 149);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(149, 6, 0, true), 6);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(44, 6, 0, true), 6);

        // A pinned channel, a 2.4 GHz current channel, or an unusable start
        // channel all mean "leave the radio alone".
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(149, 6, 44, true), 0);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(6, 6, 0, true), 0);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(149, 0, 0, true), 0);
        assert_eq!(AwdlChannelPolicy::tx_stall_channel(149, 149, 0, true), 0);
    }

    #[test]
    fn quiet_fallback_requires_44_149_and_enough_silence() {
        // Heard a peer since start: five quiet minutes on both clocks.
        assert!(AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(300),
            secs(300),
            secs(60),
            true,
            0
        ));
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(299),
            secs(300),
            secs(60),
            true,
            0
        ));
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(300),
            secs(299),
            secs(60),
            true,
            0
        ));
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(300),
            secs(300),
            secs(59),
            true,
            0
        ));

        // Nothing heard since start: only 90 quiet seconds are needed.
        assert!(AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(90),
            secs(90),
            secs(60),
            false,
            0
        ));
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(89),
            secs(90),
            secs(60),
            false,
            0
        ));

        // Only channel 44, a known 149 visit, and automatic selection qualify.
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            6,
            true,
            secs(600),
            secs(600),
            secs(600),
            false,
            0
        ));
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            44,
            false,
            secs(600),
            secs(600),
            secs(600),
            false,
            0
        ));
        assert!(!AwdlChannelPolicy::quiet_channel_fallback(
            44,
            true,
            secs(600),
            secs(600),
            secs(600),
            false,
            44
        ));
    }

    #[test]
    fn channel_move_ready_waits_for_idle_and_a_steady_peer() {
        // No hop: only the 10 s data-idle rule applies.
        assert!(AwdlChannelPolicy::channel_move_ready(
            false,
            Duration::from_millis(10_001),
            secs(0),
            secs(0),
            secs(0)
        ));
        assert!(!AwdlChannelPolicy::channel_move_ready(
            false,
            secs(10),
            secs(0),
            secs(0),
            secs(0)
        ));

        // A hop needs 10 s idle, a steady peer, time since start, and either a
        // recently heard peer or a long-held peer channel.
        assert!(AwdlChannelPolicy::channel_move_ready(
            true,
            secs(11),
            secs(15),
            secs(45),
            secs(10)
        ));
        assert!(!AwdlChannelPolicy::channel_move_ready(
            true,
            secs(11),
            secs(14),
            secs(45),
            secs(10)
        ));
        assert!(!AwdlChannelPolicy::channel_move_ready(
            true,
            secs(11),
            secs(15),
            secs(44),
            secs(10)
        ));
        assert!(!AwdlChannelPolicy::channel_move_ready(
            true,
            secs(11),
            secs(15),
            secs(45),
            secs(9)
        ));
        assert!(AwdlChannelPolicy::channel_move_ready(
            true,
            secs(11),
            secs(120),
            secs(45),
            secs(0)
        ));
    }

    #[test]
    fn tx_stall_detector_requires_15s_and_32_frames_in_flight() {
        let t0 = Instant::now();
        let mut detector = TxStallDetector::new();

        // The first sample only establishes the completion count.
        assert!(!detector.observe(100, 60, 0, t0));
        assert!(!detector.observe(100, 60, 0, t0 + secs(14)));
        assert!(detector.observe(100, 60, 0, t0 + secs(15)));

        // A completion or failed frame changes the count and restarts the clock.
        detector.reset();
        assert!(!detector.observe(110, 60, 0, t0 + secs(20)));
        assert!(!detector.observe(110, 70, 0, t0 + secs(40)));
        assert!(!detector.observe(110, 70, 0, t0 + secs(50)));
        assert!(!detector.observe(110, 70, 0, t0 + secs(54)));
        assert!(detector.observe(110, 70, 0, t0 + secs(55)));

        detector.reset();
        assert!(!detector.observe(100, 50, 10, t0 + secs(100)));
        assert!(!detector.observe(100, 50, 10, t0 + secs(114)));
        assert!(detector.observe(100, 50, 10, t0 + secs(115)));

        // Fewer than 32 in flight is ordinary waiting, so it restarts the clock.
        detector.reset();
        assert!(!detector.observe(100, 70, 0, t0 + secs(200)));
        assert!(!detector.observe(100, 70, 0, t0 + secs(210)));
        assert!(!detector.observe(100, 70, 0, t0 + secs(220)));
        assert!(!detector.observe(100, 70, 0, t0 + secs(224)));
        assert!(!detector.observe(100, 70, 0, t0 + secs(225)));
        // Once in-flight reaches 32, a 15 s stall triggers.
        assert!(!detector.observe(102, 70, 0, t0 + secs(230)));
        assert!(detector.observe(102, 70, 0, t0 + secs(245)));
    }

    #[test]
    fn rx_deaf_detector_needs_a_quiet_minute_and_a_reason() {
        let t0 = Instant::now();
        let mut detector = RxDeafDetector::new();
        assert!(!detector.is_deaf());

        // A 5 GHz channel with no completed scan stays healthy no matter how quiet.
        assert!(!detector.observe(0, 149, t0));
        assert!(!detector.observe(0, 149, t0 + secs(59)));
        assert!(!detector.observe(0, 149, t0 + secs(60)));
        assert!(!detector.is_deaf());

        // A whole scan without a frame is evidence.
        detector.scanned(0);
        assert!(detector.observe(0, 149, t0 + secs(61)));
        assert!(detector.is_deaf());
        assert!(!detector.observe(0, 149, t0 + secs(62)));

        // Receiving a frame clears it.
        assert!(detector.observe(1, 149, t0 + secs(63)));
        assert!(!detector.is_deaf());
        assert!(!detector.observe(5, 149, t0 + secs(64)));

        // A 2.4 GHz channel is evidence on its own.
        detector.reset();
        assert!(!detector.observe(0, 6, t0 + secs(200)));
        assert!(!detector.observe(0, 6, t0 + secs(259)));
        assert!(detector.observe(0, 6, t0 + secs(260)));
        assert!(detector.is_deaf());

        // Reset also forgets an empty scan.
        detector.reset();
        assert!(!detector.is_deaf());
        detector.scanned(3);
        assert!(!detector.observe(0, 149, t0 + secs(300)));
        assert!(!detector.observe(0, 149, t0 + secs(360)));
        assert!(!detector.is_deaf());
    }
}
