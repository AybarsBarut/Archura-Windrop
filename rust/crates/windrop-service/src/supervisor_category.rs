// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::network_category::{matches_saved, secured, Category, Preference};

#[derive(Default)]
pub(super) struct State {
    ticket: Option<Uuid>,
    joined: Option<Instant>,
    applied: Option<Category>,
    checked: Option<Instant>,
    consecutive_writes: u8,
    // The old station may already have been replaced in rt.net on a manual switch.
    promoted: Option<Uuid>,
}

impl State {
    fn interval(&self, now: Instant) -> Duration {
        let settling = self.joined.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(30));
        let seconds = match self.applied {
            // If a policy keeps undoing our change, avoid a tight write loop.
            _ if self.consecutive_writes >= 3 => 10,
            Some(Category::Managed) => 10,
            Some(Category::Confirming) => 1,
            _ if settling => 1,
            Some(Category::Unavailable) => 2,
            _ => 10,
        };
        Duration::from_secs(seconds)
    }
}

impl SupervisorInner {
    pub(super) fn learn_category(&mut self, net: &WlanNetwork, private: bool) {
        if !self.rt.known.learn_windows_category(net, private) {
            self.note("Wi-Fi: could not save the Windows network category");
        }
    }

    fn active_station(&self) -> Option<(Uuid, &WlanNetwork)> {
        if !self.rt.station || !self.rt.wanted || self.rt.pending.is_some()
            || self.rt.shutdown || self.wifi != "connected" || self.rt.joined.is_none() {
            return None;
        }
        let net = self.rt.net.as_ref()?;
        if self.ssid != net.ssid { return None; }
        Some((self.config.station_tap_id?, net))
    }

    fn preference(&self, net: &WlanNetwork) -> Option<&Preference> {
        self.rt.known.find(&net.ssid).filter(|k| matches_saved(k, net)).map(|k| &k.category)
    }

    pub(super) fn category_view(&self) -> Option<Value> {
        let (_, net) = self.active_station()?;
        let pref = self.preference(net)?;
        let state = &self.rt.category;
        if state.joined != self.rt.joined { return None; }
        Some(json!({"ticket":state.ticket?, "mode":pref.mode(net),
            "actual":state.applied.map(Category::label).unwrap_or("pending"),
            "canTrust":secured(net)}))
    }

    pub(super) fn choose_category(&mut self, cmd: &Value) -> bool {
        let Some((_, net)) = self.active_station() else { return false };
        let Some(ticket) = self.rt.category.ticket else { return false };
        if self.rt.category.joined != self.rt.joined { return false; }
        if cmd["ticket"].as_str() != Some(ticket.to_string().as_str())
            || self.rt.category.applied == Some(Category::Managed) { return false; }
        let Some(mut pref) = self.preference(net).cloned() else { return false };
        if !pref.choose(net, cmd["mode"].as_str().unwrap_or("")) { return false; }
        let ssid = net.ssid.clone();
        if !self.rt.known.set_category(&ssid, pref) { return false; }
        self.rt.category.checked = None;
        self.rt.category.applied = None;
        self.rt.category.consecutive_writes = 0;
        true
    }
}

impl Supervisor {
    // The worker gate serializes these calls with station changes. Never hold
    // the state lock across a network-list COM call.
    pub(super) fn release_category(&self) {
        let old = std::mem::take(&mut self.lock().rt.category);
        let Some(id) = old.promoted else { return };
        // Launch and hand_back may release this TAP in the same tick. Retry
        // here, while we still own it, without keeping the old ticket alive.
        for delay_ms in [0, 50, 100, 150, 200] {
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            match self.hw.tap_category(id, false) {
                Category::Public | Category::Managed => return,
                _ => continue,
            }
        }
        self.log("Wi-Fi: could not confirm TAP category reset after 5 attempts");
    }

    pub(super) fn refresh_category(&self, now: Instant) {
        let (id, private, ticket, epoch) = {
            let mut s = self.lock();
            let Some((id, net)) = s.active_station() else {
                drop(s);
                self.release_category();
                return;
            };
            let private = s.preference(net).is_some_and(|pref| pref.private(net));
            let joined = s.rt.joined;
            let state = &mut s.rt.category;
            if state.joined != joined {
                state.ticket = None;
                state.checked = None;
                state.applied = None;
                state.consecutive_writes = 0;
                state.joined = joined;
            }
            if state.checked.is_some_and(|t| now.saturating_duration_since(t) < state.interval(now)) {
                return;
            }
            state.checked = Some(now);
            let ticket = *state.ticket.get_or_insert_with(Uuid::new_v4);
            (id, private, ticket, s.rt.epoch)
        };
        let result = self.hw.tap_category(id, private);
        let mut s = self.lock();
        // A failed read-back does not guarantee that SetCategory failed.
        if matches!(result, Category::Private | Category::Confirming)
            || (private && result == Category::Unavailable) {
            s.rt.category.promoted = Some(id);
        } else if result == Category::Public {
            s.rt.category.promoted = None;
        }
        if s.rt.epoch != epoch || s.rt.category.ticket != Some(ticket)
            || s.rt.category.checked != Some(now) {
            drop(s);
            if private { self.release_category(); }
            return;
        }
        let state = &mut s.rt.category;
        state.consecutive_writes = if result == Category::Confirming {
            state.consecutive_writes.saturating_add(1)
        } else {
            0
        };
        state.applied = Some(if state.consecutive_writes >= 3 {
            Category::Unavailable
        } else {
            result
        });
    }
}
