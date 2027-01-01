// SPDX-License-Identifier: GPL-2.0-only
//! Pinned default send targets & auto-dispatch session (`app/client/DefaultTarget.cs`).

use crate::device_roster::PeerDevice;
use crate::l10n::L;
use crate::settings::Settings;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// A user-pinned default send target across any supported protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultTarget {
    pub protocol: String,
    pub key: String,
    pub name: String,
}

impl DefaultTarget {
    pub const AIRDROP: &'static str = "airdrop";
    pub const MTA: &'static str = "mta2";
    pub const LOCAL_SEND: &'static str = "localsend";
    pub const QUICK_SHARE: &'static str = "quickshare";
    pub const HUAWEI_SHARE: &'static str = "huawei";
    pub const XIAOMI_SHARE: &'static str = "xiaomi-lyra";

    pub fn new(
        protocol: impl Into<String>,
        key: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            protocol: protocol.into(),
            key: key.into(),
            name: name.into(),
        }
    }

    pub fn serialize(&self) -> String {
        format!("{}\n{}\n{}", self.protocol, self.key, self.name)
    }

    pub fn parse(raw: Option<&str>) -> Option<Self> {
        let raw = raw?;
        if raw.trim().is_empty() {
            return None;
        }
        let mut p = raw.split('\n');
        let proto = p.next()?;
        let key = p.next()?;
        let name = p.next()?;
        if p.next().is_some() || key.is_empty() {
            return None;
        }
        if !matches!(
            proto,
            Self::AIRDROP
                | Self::MTA
                | Self::LOCAL_SEND
                | Self::QUICK_SHARE
                | Self::HUAWEI_SHARE
                | Self::XIAOMI_SHARE
        ) {
            return None;
        }
        Some(Self {
            protocol: proto.to_string(),
            key: key.to_string(),
            name: if name.is_empty() {
                key.to_string()
            } else {
                name.to_string()
            },
        })
    }

    pub fn from_device(d: &PeerDevice) -> Self {
        let name = d.name.trim();
        let key = if d.protocol == Self::LOCAL_SEND {
            d.id.as_str()
        } else {
            name
        };
        Self {
            protocol: d.protocol.clone(),
            key: key.to_string(),
            name: name.to_string(),
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        self.protocol == other.protocol
            && if self.protocol == Self::LOCAL_SEND {
                self.key == other.key
            } else {
                self.key.eq_ignore_ascii_case(&other.key)
            }
    }

    pub fn matches(&self, d: &PeerDevice) -> bool {
        !d.for_ask && !self.key.is_empty() && self.same(&Self::from_device(d))
    }

    pub fn label(&self) -> String {
        format!("{} · {}", self.name, Self::protocol_label(&self.protocol))
    }

    pub fn protocol_label(protocol: &str) -> String {
        match protocol {
            Self::MTA => L::t("mta.tag"),
            "mtav1" => L::t("mtav1.tag"),
            Self::LOCAL_SEND => "LocalSend".to_string(),
            Self::QUICK_SHARE => "Quick Share".to_string(),
            Self::HUAWEI_SHARE => L::t("drag.proto.huawei"),
            Self::XIAOMI_SHARE => L::t("mx.tag"),
            _ => "AirDrop".to_string(),
        }
    }
}

/// Persistence, matching and protocol-availability checks for default send devices.
pub struct DefaultDevices;

impl DefaultDevices {
    pub fn load(raw: &[String]) -> Vec<DefaultTarget> {
        let mut result: Vec<DefaultTarget> = Vec::new();
        for item in raw {
            let Some(t) = DefaultTarget::parse(Some(item)) else {
                continue;
            };
            if !result.iter().any(|x| x.same(&t)) {
                result.push(t);
            }
        }
        result
    }

    pub fn save(targets: &[DefaultTarget]) -> Vec<String> {
        let mut seen: Vec<&DefaultTarget> = Vec::new();
        for t in targets {
            if !t.key.is_empty() && !seen.iter().any(|x| x.same(t)) {
                seen.push(t);
            }
        }
        seen.into_iter().map(DefaultTarget::serialize).collect()
    }

    pub fn contains(list: &[DefaultTarget], d: &PeerDevice) -> bool {
        list.iter().any(|t| t.matches(d))
    }

    /// Adds `d` if absent or removes it if already present; returns `true` when added.
    pub fn toggle(list: &mut Vec<DefaultTarget>, d: &PeerDevice) -> bool {
        let target = DefaultTarget::from_device(d);
        if target.key.is_empty() {
            return false;
        }
        if let Some(idx) = list.iter().position(|x| x.same(&target)) {
            list.remove(idx);
            false
        } else {
            list.push(target);
            true
        }
    }

    pub fn add(list: &mut Vec<DefaultTarget>, target: DefaultTarget) -> bool {
        if target.key.is_empty() || list.iter().any(|x| x.same(&target)) {
            return false;
        }
        list.push(target);
        true
    }

    pub fn remove(list: &mut Vec<DefaultTarget>, target: &DefaultTarget) -> bool {
        if let Some(idx) = list.iter().position(|x| x.same(target)) {
            list.remove(idx);
            true
        } else {
            false
        }
    }

    /// Empty when the target's protocol is enabled; otherwise a concise reason why it cannot be discovered.
    pub fn protocol_blocked_reason(target: &DefaultTarget, s: &Settings) -> String {
        match target.protocol.as_str() {
            DefaultTarget::MTA if !s.mta_on => L::f(
                "def.protoOff",
                &[&target.name, &DefaultTarget::protocol_label(&target.protocol)],
            ),
            DefaultTarget::LOCAL_SEND if !s.local_send_on => L::f(
                "def.protoOff",
                &[&target.name, &DefaultTarget::protocol_label(&target.protocol)],
            ),
            DefaultTarget::QUICK_SHARE if !s.quick_share_on => L::f(
                "def.protoOff",
                &[&target.name, &DefaultTarget::protocol_label(&target.protocol)],
            ),
            DefaultTarget::HUAWEI_SHARE if !s.huawei_share_on => L::f(
                "def.protoOff",
                &[&target.name, &DefaultTarget::protocol_label(&target.protocol)],
            ),
            DefaultTarget::XIAOMI_SHARE if !s.xiaomi_share_on => L::f(
                "def.protoOff",
                &[&target.name, &DefaultTarget::protocol_label(&target.protocol)],
            ),
            _ => String::new(),
        }
    }
}

/// Tracks one automatic send session targeting the user's configured default devices.
#[derive(Debug)]
pub struct DefaultAutoDispatch {
    targets: Vec<DefaultTarget>,
    ambiguous: HashSet<usize>,
    dispatched_indices: HashSet<usize>,
    dispatched_device_ids: HashSet<String>,
    sent_device_ids: HashSet<String>,
    failed_device_ids: HashSet<String>,
    pending: Vec<DefaultTarget>,
    disabled: Vec<DefaultTarget>,
    deadline: Instant,
    session_active: bool,
    waiting: bool,
    timed_out: bool,
    cancelled: bool,
}

impl Default for DefaultAutoDispatch {
    fn default() -> Self {
        Self::new()
    }
}

impl DefaultAutoDispatch {
    pub const DEFAULT_WAIT_WINDOW: Duration = Duration::from_secs(12);

    pub fn new() -> Self {
        Self {
            targets: Vec::new(),
            ambiguous: HashSet::new(),
            dispatched_indices: HashSet::new(),
            dispatched_device_ids: HashSet::new(),
            sent_device_ids: HashSet::new(),
            failed_device_ids: HashSet::new(),
            pending: Vec::new(),
            disabled: Vec::new(),
            deadline: Instant::now(),
            session_active: false,
            waiting: false,
            timed_out: false,
            cancelled: false,
        }
    }

    pub fn session_active(&self) -> bool {
        self.session_active
    }
    pub fn is_waiting(&self) -> bool {
        self.waiting
    }
    pub fn timed_out(&self) -> bool {
        self.timed_out
    }
    pub fn cancelled(&self) -> bool {
        self.cancelled
    }
    pub fn targets(&self) -> &[DefaultTarget] {
        &self.targets
    }
    pub fn pending(&self) -> &[DefaultTarget] {
        &self.pending
    }
    pub fn disabled(&self) -> &[DefaultTarget] {
        &self.disabled
    }
    pub fn dispatched_device_ids(&self) -> &HashSet<String> {
        &self.dispatched_device_ids
    }

    pub fn reset(&mut self) {
        self.targets.clear();
        self.ambiguous.clear();
        self.dispatched_indices.clear();
        self.dispatched_device_ids.clear();
        self.sent_device_ids.clear();
        self.failed_device_ids.clear();
        self.pending.clear();
        self.disabled.clear();
        self.session_active = false;
        self.waiting = false;
        self.timed_out = false;
        self.cancelled = false;
    }

    pub fn start(&mut self, targets: &[DefaultTarget], now: Instant, wait_window: Option<Duration>) {
        self.reset();
        if targets.is_empty() {
            return;
        }
        self.targets.extend_from_slice(targets);
        self.deadline = now + wait_window.unwrap_or(Self::DEFAULT_WAIT_WINDOW);
        self.session_active = true;
        self.waiting = true;
    }

    pub fn stop_waiting(&mut self) {
        if !self.waiting {
            return;
        }
        self.waiting = false;
        self.cancelled = true;
    }

    pub fn remaining_seconds(&self, now: Instant) -> u64 {
        if !self.waiting || now >= self.deadline {
            return 0;
        }
        let rem = self.deadline.duration_since(now).as_secs_f64();
        rem.ceil().max(0.0) as u64
    }

    /// Evaluates currently discovered devices against remaining default targets.
    /// Returns newly matched idle devices ready to send immediately.
    pub fn poll(
        &mut self,
        live_devices: &[PeerDevice],
        settings: &Settings,
        now: Instant,
    ) -> Vec<PeerDevice> {
        let mut ready = Vec::new();
        if !self.session_active {
            return ready;
        }

        let live: Vec<&PeerDevice> = live_devices.iter().filter(|d| !d.for_ask).collect();
        self.pending.clear();
        self.disabled.clear();

        for (i, target) in self.targets.iter().enumerate() {
            if self.dispatched_indices.contains(&i) {
                continue;
            }
            // Losing one namesake later cannot resolve the original ambiguity.
            if live.iter().filter(|d| target.matches(d)).nth(1).is_some() {
                self.ambiguous.insert(i);
            }
            if self.ambiguous.contains(&i) || !DefaultDevices::protocol_blocked_reason(target, settings).is_empty() {
                self.disabled.push(target.clone());
                continue;
            }
            if !self.waiting {
                self.pending.push(target.clone());
                continue;
            }

            let matched = live
                .iter()
                .copied()
                .find(|d| {
                    target.matches(d) && !self.dispatched_device_ids.contains(&d.id) && !d.busy
                })
                .or_else(|| {
                    live.iter()
                        .copied()
                        .find(|d| target.matches(d) && !self.dispatched_device_ids.contains(&d.id))
                });

            if let Some(m) = matched.filter(|d| !d.busy) {
                self.dispatched_indices.insert(i);
                self.dispatched_device_ids.insert(m.id.clone());
                ready.push(m.clone());
            } else {
                self.pending.push(target.clone());
            }
        }

        if self.waiting {
            if self.pending.is_empty() {
                self.waiting = false;
            } else if now >= self.deadline {
                self.waiting = false;
                self.timed_out = true;
            }
        }
        ready
    }

    pub fn observe_devices(&mut self, live_devices: &[PeerDevice]) {
        if !self.session_active || self.dispatched_device_ids.is_empty() {
            return;
        }
        for d in live_devices {
            if !self.dispatched_device_ids.contains(&d.id) {
                continue;
            }
            match d.state.as_str() {
                "sent" => {
                    self.sent_device_ids.insert(d.id.clone());
                    self.failed_device_ids.remove(&d.id);
                }
                "declined" | "failed" | "cancelled" | "partial" => {
                    self.failed_device_ids.insert(d.id.clone());
                    self.sent_device_ids.remove(&d.id);
                }
                "asking" | "sending" | "finishing" => {
                    self.failed_device_ids.remove(&d.id);
                }
                _ => {}
            }
        }
    }

    pub fn is_all_succeeded(&mut self, live_devices: &[PeerDevice]) -> bool {
        self.observe_devices(live_devices);
        if !self.session_active
            || self.waiting
            || self.timed_out
            || self.cancelled
            || !self.disabled.is_empty()
            || self.dispatched_device_ids.is_empty()
        {
            return false;
        }
        if !self.failed_device_ids.is_empty() {
            return false;
        }
        for id in &self.dispatched_device_ids {
            if let Some(live) = live_devices.iter().find(|d| &d.id == id) {
                if live.busy
                    || matches!(
                        live.state.as_str(),
                        "asking" | "sending" | "finishing"
                    )
                {
                    return false;
                }
            }
            if !self.sent_device_ids.contains(id) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_defaults_stay_blocked_until_a_new_batch() {
        let mut dispatch = DefaultAutoDispatch::new();
        let now = Instant::now();
        let targets = [DefaultTarget::new("airdrop", "iPhone", "iPhone")];
        let a = PeerDevice::new("a", "iPhone", "airdrop");
        let mut b = PeerDevice::new("b", "iPhone", "airdrop");
        b.busy = true;
        let s = Settings::default();
        dispatch.start(&targets, now, None);
        assert!(dispatch.poll(&[a.clone(), b], &s, now).is_empty());
        assert_eq!(dispatch.disabled(), &targets);
        assert!(dispatch.poll(std::slice::from_ref(&a), &s, now).is_empty());
        dispatch.start(&targets, now, None);
        assert_eq!(dispatch.poll(&[a], &s, now).len(), 1);
    }

    #[test]
    fn default_targets_roundtrip_toggle_and_dispatch() {
        let t1 = DefaultTarget::new("airdrop", "iPhone", "iPhone");
        let t2 = DefaultTarget::new("localsend", "ls:fp1", "Pixel");
        let raw = DefaultDevices::save(&[t1.clone(), t2.clone(), t1.clone()]);
        assert_eq!(raw.len(), 2);
        let loaded = DefaultDevices::load(&raw);
        assert_eq!(loaded, vec![t1.clone(), t2.clone()]);

        let mut dispatch = DefaultAutoDispatch::new();
        let now = Instant::now();
        dispatch.start(&loaded, now, Some(Duration::from_secs(12)));
        assert!(dispatch.is_waiting());

        let mut d1 = PeerDevice::new("ad:1", "iPhone", "airdrop");
        let d2 = PeerDevice::new("ls:fp1", "Pixel", "localsend");
        let s = Settings {
            local_send_on: true,
            ..Settings::default()
        };

        let ready = dispatch.poll(&[d1.clone(), d2.clone()], &s, now);
        assert_eq!(ready.len(), 2);
        assert!(!dispatch.is_waiting());

        d1.state = "sent".into();
        let mut d2_done = d2.clone();
        d2_done.state = "sent".into();
        assert!(dispatch.is_all_succeeded(&[d1, d2_done]));
    }
}
