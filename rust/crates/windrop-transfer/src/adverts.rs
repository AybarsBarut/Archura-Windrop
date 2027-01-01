// SPDX-License-Identifier: GPL-2.0-only
//! When each protocol may start its BLE adverts again.
//!
//! They share one radio, so the rules live together and are tested together, on
//! a simulated adapter. No WinRT here.
//!
//! With everything on there are ten adverts: MTA v1 has 4, MTA v2 has 2, Quick
//! Share has 2 and a third while it searches, AirDrop has 1 while it searches.

use crate::restart_gate::RestartGate;
use std::time::{Duration, Instant};

/// MTA v1: GATT `0x9955`, marker `0x3331`, brand frame, name frame.
pub const ADVERTISERS: usize = 4;

const HOLD: Duration = Duration::from_secs(6);
const FIRST_PAUSE: Duration = Duration::from_secs(10);
const MAX_PAUSE: Duration = Duration::from_secs(60);
/// Let one start settle before the next: each makes Windows reshuffle them all.
const SPACING: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    None,
    /// Start this one again. The GATT service of the others stays up.
    Restart(usize),
    /// All are gone, for example after Bluetooth was switched off and on.
    Rebuild,
}

/// Recovery of the MTA v1 advertisers.
pub struct AdvertHealth {
    each: [RestartGate; ADVERTISERS],
    all: RestartGate,
    last: Option<Instant>,
}

impl Default for AdvertHealth {
    fn default() -> Self {
        Self::new()
    }
}

impl AdvertHealth {
    pub fn new() -> Self {
        let gate = RestartGate::new(HOLD, FIRST_PAUSE, MAX_PAUSE);
        Self {
            each: std::array::from_fn(|_| gate.clone()),
            all: gate,
            last: None,
        }
    }

    /// `in_use`: a phone is reading or writing our GATT service, or sending files.
    pub fn next(&mut self, now: Instant, aborted: [bool; ADVERTISERS], in_use: bool) -> Recovery {
        if in_use || self.last.is_some_and(|at| now.saturating_duration_since(at) < SPACING) {
            return Recovery::None;
        }
        let all_down = aborted.iter().all(|down| *down);
        if self.all.observe(now, all_down) {
            self.last = Some(now);
            return Recovery::Rebuild;
        }
        if all_down {
            return Recovery::None;
        }
        for (i, gate) in self.each.iter_mut().enumerate() {
            if gate.observe(now, aborted[i]) {
                self.last = Some(now);
                return Recovery::Restart(i);
            }
        }
        Recovery::None
    }
}

/// One Quick Share advert.
pub struct QuickShareAdvert(RestartGate);

impl Default for QuickShareAdvert {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickShareAdvert {
    pub fn new() -> Self {
        // Checked every 5 s, so an abort has to be seen twice.
        Self(RestartGate::new(Duration::from_secs(4), FIRST_PAUSE, MAX_PAUSE))
    }

    /// Whether to start it now. `shared_air`: MTA advertises next to it. Without
    /// MTA an aborted advert is started again at every call, as it always was.
    /// `down`: never started, or stopped, which is not a contest with anyone.
    pub fn start_now(&mut self, now: Instant, shared_air: bool, down: bool, aborted: bool) -> bool {
        let paced = self.0.observe(now, aborted);
        down || (aborted && (paced || !shared_air))
    }
}

/// All of them: the `0xFEF3` GATT advert, its extended copy where the adapter
/// can send one, and the `0xFE2C` wake signal while this PC searches.
#[derive(Default)]
pub struct QuickShareAdverts {
    pub gatt: QuickShareAdvert,
    pub extended: QuickShareAdvert,
    pub fast_init: QuickShareAdvert,
}

/// Pacing of the MTA v2 (OPPO Share) advertisers.
pub fn mta_v2_gate() -> RestartGate {
    RestartGate::new(Duration::from_secs(4), Duration::from_secs(8), MAX_PAUSE)
}

#[cfg(test)]
mod tests {
    use super::*;

    const V2: [usize; 2] = [4, 5];
    const QS_GATT: usize = 6;
    const QS_EXTENDED: usize = 7;
    const QS_FAST_INIT: usize = 8;
    const AIRDROP: usize = 9;
    /// Sent all the time. The other two are only sent while this PC searches.
    const IDLE: usize = 8;
    const ALL: usize = 10;
    const TICKS_PER_SEC: u64 = 2;

    /// How Windows shares the radio out. In both cases, as in the #735 log, the
    /// adverts that are up keep their place and a newcomer without one aborts.
    #[derive(Clone, Copy, PartialEq)]
    enum Air {
        /// The #735 log: with v1 up and Quick Share's GATT advert refused every
        /// 5 s, the AirDrop beacon started 32 times out of 32 and v1 did not
        /// notice. So publishers do not compete with GATT adverts there.
        GattOnly(usize),
        /// The worst case for another adapter: one pool, and every start
        /// interrupts everyone.
        OnePool(usize),
    }

    struct Adapter {
        air: Air,
        powered: bool,
        up: Vec<usize>,
        /// Retries and first starts, without AirDrop's own.
        starts: Vec<u64>,
        disturbed: bool,
    }

    impl Adapter {
        fn start(&mut self, tick: u64, advert: usize) {
            let publisher = matches!(advert, QS_EXTENDED | QS_FAST_INIT | AIRDROP);
            let free = match self.air {
                Air::GattOnly(_) if publisher => true,
                Air::GattOnly(slots) => {
                    self.up.iter().filter(|a| **a <= QS_GATT).count() < slots
                }
                Air::OnePool(slots) => self.up.len() < slots,
            };
            self.disturbed |= !publisher || matches!(self.air, Air::OnePool(_));
            if advert != AIRDROP {
                self.starts.push(tick);
            }
            if self.powered && free && !self.up.contains(&advert) {
                self.up.push(advert);
            }
        }

        fn stop(&mut self, advert: usize) {
            self.up.retain(|a| *a != advert);
        }

        fn is_up(&self, advert: usize) -> bool {
            self.up.contains(&advert)
        }

        fn aborted(&self, advert: usize) -> bool {
            self.disturbed || !self.is_up(advert)
        }
    }

    /// The AirDrop beacon as `windrop-airdrop/src/beacon.rs` runs it during a
    /// search: 2.5 s of silence and a new start for every wake signal and every
    /// 14 minutes, three tries a second apart, then a growing pause.
    #[derive(Default)]
    struct Beacon {
        search_began: Option<u64>,
        next_start: Option<u64>,
        tries: u32,
        failures: u32,
        missing: u64,
    }

    impl Beacon {
        fn step(&mut self, tick: u64, adapter: &mut Adapter) {
            const GAP: u64 = 5; // 2.5 s
            let Some(began) = self.search_began else { return };
            let secs = (tick - began) / TICKS_PER_SEC;
            let wake = (tick - began) % TICKS_PER_SEC == 0
                && (matches!(secs, 8 | 16 | 40 | 80) || (secs > 0 && secs % (14 * 60) == 0));
            if self.next_start.is_none() && (wake || !adapter.is_up(AIRDROP)) {
                adapter.stop(AIRDROP);
                self.next_start = Some(tick + GAP);
            }
            if self.next_start.is_some_and(|at| tick >= at) {
                adapter.start(tick, AIRDROP);
                self.tries += 1;
                if adapter.is_up(AIRDROP) {
                    (self.next_start, self.tries, self.failures) = (None, 0, 0);
                } else if self.tries < 3 {
                    self.next_start = Some(tick + TICKS_PER_SEC);
                } else {
                    self.tries = 0;
                    self.failures = (self.failures + 1).min(6);
                    self.next_start = Some(tick + GAP + (TICKS_PER_SEC << self.failures));
                }
            }
            self.missing += u64::from(self.failures > 0 && !adapter.is_up(AIRDROP));
        }
    }

    /// All the protocols, each checking at its own real cadence.
    struct Pc {
        adapter: Adapter,
        tick: u64,
        t0: Instant,
        v1: AdvertHealth,
        v2: RestartGate,
        quick_share: QuickShareAdverts,
        beacon: Beacon,
        /// Some MTA version is on, so Quick Share backs off.
        shared_air: bool,
        enabled: Vec<usize>,
    }

    impl Pc {
        /// `order`: the adverts in the order they are switched on.
        fn new(air: Air, shared_air: bool, order: &[usize]) -> Self {
            let mut pc = Self {
                adapter: Adapter { air, powered: true, up: vec![], starts: vec![], disturbed: false },
                tick: 0,
                t0: Instant::now(),
                v1: AdvertHealth::new(),
                v2: mta_v2_gate(),
                quick_share: QuickShareAdverts::default(),
                beacon: Beacon::default(),
                shared_air,
                enabled: order.to_vec(),
            };
            for advert in order {
                pc.adapter.start(0, *advert);
            }
            pc.adapter.starts.clear();
            pc
        }

        /// Open or close the search. Either signal can be the first one out.
        fn search(&mut self, on: bool, airdrop_first: bool) {
            let mut adverts = [AIRDROP, QS_FAST_INIT];
            if !airdrop_first {
                adverts.reverse();
            }
            for advert in adverts {
                if on {
                    self.adapter.start(self.tick, advert);
                    self.enabled.push(advert);
                } else {
                    self.adapter.stop(advert);
                    self.enabled.retain(|a| *a != advert);
                }
            }
            self.beacon.search_began = on.then_some(self.tick);
            self.beacon.next_start = None;
        }

        fn run(&mut self, secs: u64) {
            for _ in 0..secs * TICKS_PER_SEC {
                self.tick += 1;
                let tick = self.tick;
                let now = self.t0 + Duration::from_millis(tick * 1000 / TICKS_PER_SEC);
                self.adapter.disturbed = false;
                self.beacon.step(tick, &mut self.adapter);
                if tick % (5 * TICKS_PER_SEC) == 0 {
                    let q = &mut self.quick_share;
                    for (advert, gate) in [
                        (QS_FAST_INIT, &mut q.fast_init),
                        (QS_EXTENDED, &mut q.extended),
                        (QS_GATT, &mut q.gatt),
                    ] {
                        if self.enabled.contains(&advert)
                            && gate.start_now(now, self.shared_air, false, self.adapter.aborted(advert))
                        {
                            self.adapter.start(tick, advert);
                        }
                    }
                }
                if tick % (4 * TICKS_PER_SEC) == 0
                    && self.enabled.contains(&V2[0])
                    && self.v2.observe(now, V2.iter().any(|a| self.adapter.aborted(*a)))
                {
                    V2.iter().for_each(|a| self.adapter.start(tick, *a));
                }
                if self.enabled.contains(&0) {
                    let aborted = std::array::from_fn(|a| self.adapter.aborted(a));
                    match self.v1.next(now, aborted, false) {
                        Recovery::None => {}
                        Recovery::Restart(a) => self.adapter.start(tick, a),
                        Recovery::Rebuild => (0..ADVERTISERS).for_each(|a| self.adapter.start(tick, a)),
                    }
                }
            }
        }

        /// Half an hour of opening and closing the search every two minutes.
        fn use_it(&mut self, airdrop_first: bool) {
            for _ in 0..8 {
                self.run(120);
                self.search(true, airdrop_first);
                self.run(120);
                self.search(false, airdrop_first);
            }
        }

        /// Starts by MTA and Quick Share in the last ten minutes.
        fn recent_starts(&self) -> usize {
            let since = self.tick.saturating_sub(600 * TICKS_PER_SEC);
            self.adapter.starts.iter().filter(|t| **t > since).count()
        }
    }

    fn orders() -> [Vec<usize>; 2] {
        [(0..IDLE).collect(), (0..IDLE).rev().collect()]
    }

    #[test]
    fn with_room_for_all_ten_nobody_is_ever_restarted() {
        for order in orders() {
            let mut pc = Pc::new(Air::OnePool(ALL), true, &order);
            pc.search(true, true);
            pc.adapter.starts.clear();
            pc.run(3600);
            assert_eq!((pc.adapter.up.len(), pc.recent_starts()), (ALL, 0));
            assert_eq!(pc.beacon.missing, 0);
        }
    }

    #[test]
    fn airdrop_always_gets_out_on_the_adapter_of_the_735_log() {
        // No extended adverts there, and v1 holds all four GATT places.
        let order: Vec<usize> = (0..ADVERTISERS).chain([QS_GATT]).collect();
        let mut pc = Pc::new(Air::GattOnly(ADVERTISERS), true, &order);
        for _ in 0..8 {
            pc.use_it(false);
            assert_eq!(pc.beacon.missing, 0);
            assert!((0..ADVERTISERS).all(|a| pc.adapter.is_up(a)));
        }
    }

    #[test]
    fn in_one_pool_airdrop_is_only_safe_with_ten_places() {
        for order in orders() {
            for airdrop_first in [true, false] {
                let missing = |slots| {
                    let mut pc = Pc::new(Air::OnePool(slots), true, &order);
                    pc.use_it(airdrop_first);
                    pc.beacon.missing
                };
                assert_eq!(missing(ALL), 0);
                // A known limit, not a wish. The idle adverts take every place
                // and nothing makes them give one up. With nine, Quick Share's
                // wake signal can still slip into AirDrop's 2.5 s of silence.
                assert!(missing(IDLE) > 0);
            }
        }
    }

    #[test]
    fn on_a_crowded_adapter_nobody_loses_the_place_it_has() {
        for order in orders() {
            for slots in 1..IDLE {
                let mut pc = Pc::new(Air::OnePool(slots), true, &order);
                let before = pc.adapter.up.clone();
                pc.run(3600);
                assert_eq!(pc.adapter.up, before);
                // Eight adverts, each retried once a minute at most.
                assert!(pc.recent_starts() <= 80, "{slots}: {}", pc.recent_starts());
            }
        }
    }

    #[test]
    fn quick_share_no_longer_interrupts_mta_every_five_seconds() {
        let v1_then = |quick_share: &[usize]| -> Vec<usize> {
            (0..ADVERTISERS).chain(quick_share.iter().copied()).collect()
        };
        let interruptions = |air, shared_air, order: &[usize]| {
            let mut pc = Pc::new(air, shared_air, order);
            pc.run(3600);
            pc.recent_starts()
        };
        // The #735 log: v1 holds every GATT place.
        let (air, order) = (Air::GattOnly(ADVERTISERS), v1_then(&[QS_GATT]));
        assert_eq!(interruptions(air, false, &order), 120);
        assert_eq!(interruptions(air, true, &order), 10);
        // The worst case: the extended advert finds no place either.
        let (air, order) = (Air::OnePool(ADVERTISERS), v1_then(&[QS_GATT, QS_EXTENDED]));
        assert_eq!(interruptions(air, false, &order), 240);
        assert_eq!(interruptions(air, true, &order), 20);
    }

    #[test]
    fn all_protocols_come_back_after_bluetooth_was_off() {
        for off in [3, 30, 600] {
            let mut pc = Pc::new(Air::OnePool(ALL), true, &orders()[0]);
            pc.search(true, true);
            pc.run(60);
            pc.adapter.powered = false;
            pc.adapter.up.clear();
            pc.run(off);
            pc.adapter.powered = true;
            pc.run(90);
            assert_eq!(pc.adapter.up.len(), ALL, "off for {off} s");
        }
    }

    #[test]
    fn quick_share_backs_off_only_next_to_mta() {
        let starts = |shared| {
            let mut advert = QuickShareAdvert::new();
            let t0 = Instant::now();
            (0..24)
                .map(|tick| tick * 5)
                .filter(|s| advert.start_now(t0 + Duration::from_secs(*s), shared, false, true))
                .collect::<Vec<u64>>()
        };
        // MTA off: every 5 s tick, as before.
        assert_eq!(starts(false), (0..24).map(|t| t * 5).collect::<Vec<u64>>());
        assert_eq!(starts(true), [5, 15, 35, 75]);

        // A first start is never delayed, and a running advert is left alone.
        let (mut advert, now) = (QuickShareAdvert::new(), Instant::now());
        for shared in [false, true] {
            assert!(advert.start_now(now, shared, true, false));
            assert!(!advert.start_now(now, shared, false, false));
        }
    }

    fn run(health: &mut AdvertHealth, t0: Instant, secs: std::ops::Range<u64>, aborted: [bool; 4]) -> Vec<(u64, Recovery)> {
        secs.map(|s| (s, health.next(t0 + Duration::from_secs(s), aborted, false)))
            .filter(|(_, r)| *r != Recovery::None)
            .collect()
    }

    #[test]
    fn every_frame_is_recovered_including_the_name() {
        // Before #735 only the first two were looked at, so a lost name frame
        // stayed lost and the phone had nothing to list.
        for lost in 0..ADVERTISERS {
            let mut aborted = [false; ADVERTISERS];
            aborted[lost] = true;
            let got = run(&mut AdvertHealth::new(), Instant::now(), 0..10, aborted);
            assert_eq!(got, [(6, Recovery::Restart(lost))]);
        }
    }

    #[test]
    fn two_lost_frames_are_not_started_together() {
        let got = run(&mut AdvertHealth::new(), Instant::now(), 0..10, [false, false, true, true]);
        assert_eq!(got, [(6, Recovery::Restart(2)), (8, Recovery::Restart(3))]);
    }

    #[test]
    fn a_dead_radio_rebuilds_everything_with_backoff() {
        let got = run(&mut AdvertHealth::new(), Instant::now(), 0..40, [true; ADVERTISERS]);
        assert_eq!(got, [(6, Recovery::Rebuild), (16, Recovery::Rebuild), (36, Recovery::Rebuild)]);
    }

    #[test]
    fn a_phone_in_the_middle_of_a_handshake_is_left_alone() {
        let mut health = AdvertHealth::new();
        let t0 = Instant::now();
        for s in 0..120 {
            assert_eq!(health.next(t0 + Duration::from_secs(s), [true; ADVERTISERS], true), Recovery::None);
        }
    }
}
