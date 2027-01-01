// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::control_parser::normalize_radio_line;
fn age(now: Instant, t: Instant) -> Duration {
    now.saturating_duration_since(t)
}
fn seconds(n: u64) -> Duration {
    Duration::from_secs(n)
}
/// Backoff delays (seconds) before relaunching after a transient awdl0 IPv6
/// setup failure (error 1168 when awdld tears down awdl0 before Tcpip6 binds
/// during Windows boot). Covers 10 + 20 + 40 = 70 s plus awdld's 10 s wait
/// per attempt.
const IPV6_RETRY_DELAYS: [u64; 3] = [10, 20, 40];
fn bss(v: &Value) -> Option<WifiAp> {
    let ssid = v["ssid"].as_str().map(str::to_owned).or_else(|| {
        Some(String::from_utf8_lossy(&hex::decode(v["ssid_hex"].as_str()?).ok()?).into_owned())
    })?;
    let bssid = v["bssid"].as_str().filter(|v| !v.is_empty())?;
    let method = crate::wlan::wapi_method(v["security"].as_str().unwrap_or(""), &ssid, bssid);
    Some(WifiAp::new(
        ssid,
        bssid,
        v["channel"].as_i64()?.try_into().ok()?,
        v["dbm"].as_i64()?.try_into().ok()?,
        method,
    ))
}
fn event(text: &str) -> Value {
    if text.starts_with('{') {
        return serde_json::from_str(text).unwrap_or_default();
    }
    if text.contains("transmitting allowed here") {
        return json!({"event":"channel","state":"active"});
    }
    let Some(rest) = text.strip_prefix("event: ") else {
        return Value::Null;
    };
    let (kind, arg) = rest.split_once(' ').unwrap_or((rest, ""));
    match kind {
        "bss" => {
            let f: Vec<_> = arg.split(' ').collect();
            if f.len() != 5 {
                return Value::Null;
            }
            json!({"event":"bss","bssid":f[0],"channel":f[1].parse::<i32>().ok(),"dbm":f[2].parse::<i32>().ok(),"security":f[3],"ssid_hex":f[4]})
        }
        "wifi" => json!({"event":"wifi","state":arg}),
        "wifi-unsupported" => json!({"event":"wifi","state":"unsupported","reason":arg}),
        "wifi-yield" => json!({"event":"wifi_yield","on":arg=="on"}),
        "channel" => {
            let channel = arg
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<i32>().ok());
            json!({"event":"channel","channel":channel,"state":arg.split_whitespace().last()})
        }
        "peer-country" | "country" => json!({"event":"peer","country":arg}),
        "peer-sequence" => {
            json!({"event":"peer","sequence":arg.split_once(' ').map(|(_,s)|s.split(',').filter_map(|n|n.trim().parse::<i32>().ok()).collect::<Vec<_>>())})
        }
        "peer-channel" => json!({"event":"peer","channel":arg.parse::<i32>().ok()}),
        "scan-started" | "scan-done" | "scan-interrupted" => {
            json!({"event":"scan","state":&kind[5..],"reason":arg})
        }
        _ => Value::Null,
    }
}
impl SupervisorInner {
    // A late ready line can change the public state before attachment is
    // confirmed. Keep both output streams out of learning during that gap.
    fn awdl_paused(&self) -> bool {
        self.rt.retained
            || self.rt.switch.is_some()
            || matches!(self.rt.pending, Some(Work::Switch(_)))
    }

    /// Parses `awdld` output for activity timestamps and throttles repetitive
    /// `"unhandled frame"` warnings (matching `Supervisor.Lines.cs`: first line
    /// is logged once, then one summary per minute so `service.log` and MCP
    /// buffers are not flooded on noisy links, e.g. #537).
    fn awdl_line<'a>(&mut self, line: &'a str, now: Instant) -> Option<std::borrow::Cow<'a, str>> {
        if line.contains("unhandled frame") {
            match self.rt.unhandled_at {
                None => {
                    self.rt.unhandled_at = Some(now);
                    return Some(std::borrow::Cow::Owned(format!(
                        "{line} (repeats are counted once a minute)"
                    )));
                }
                Some(since) => {
                    self.rt.unhandled_count = self.rt.unhandled_count.saturating_add(1);
                    if now.saturating_duration_since(since) >= seconds(60) {
                        let count = std::mem::take(&mut self.rt.unhandled_count);
                        self.rt.unhandled_at = Some(now);
                        return Some(std::borrow::Cow::Owned(format!(
                            "{count} more unhandled frames"
                        )));
                    }
                    return None;
                }
            }
        }
        if self.awdl_paused() {
            return Some(std::borrow::Cow::Borrowed(line));
        }
        if let Some((_, stats)) = line.split_once("| rx action ") {
            let (unicast, legacy) = if let Some((_, value)) = stats.split_once("| unicast rx ") {
                (
                    value.split_whitespace().next().and_then(|v| v.parse().ok()),
                    None,
                )
            } else {
                let data = stats
                    .split('|')
                    .next()
                    .and_then(|rx| rx.split_once(", data "))
                    .and_then(|(_, value)| value.split_whitespace().next()?.parse().ok());
                (None, data)
            };
            if self.rt.evidence.observe_protocol(unicast, legacy) {
                self.last_data = now;
                self.last_use = now
            }
        }
        Some(std::borrow::Cow::Borrowed(line))
    }
    fn fault(&mut self, detail: String, now: Instant) {
        self.state = RadioState::Error;
        self.detail = detail;
        self.mode_changing = false;
        if self.rt.hold || self.rt.retries >= 5 {
            if !self.rt.hold {
                if self.detail.to_ascii_lowercase().contains("dma")
                    || self.detail.contains("lockable 4 KiB")
                {
                    self.rt.dma_until = Some(now + seconds(60))
                }
                self.note(format!("last failure: {}", self.detail));
                if self.detail != crate::control_parser::FRAGMENTED_DMA {
                    self.detail = "the radio keeps failing".into()
                }
            }
            self.note(format!("{}; giving the card back", self.detail));
            self.rt.hold = true;
            self.stop()
        } else {
            let wait = (5u64 << self.rt.retries).min(30);
            self.note(format!(
                "start failed: {}; trying again in {wait} s",
                self.detail
            ));
            self.rt.retry_at = Some(now + seconds(wait))
        }
    }
    fn automatic_channel(&self) -> bool {
        self.effective_pin() == 0
            && self.trial.is_none()
            && !(self.traits().station_on_awdl_channel && self.rt.station)
    }

    // Either process may report the last piece of evidence.
    fn learn_channel(&mut self) -> bool {
        if self.state != RadioState::On
            || !self.rt.wanted
            || self.mode_changing
            || self.awdl_paused()
            || !self.automatic_channel()
            || !matches!(self.channel, 6 | 44 | 149)
            || self.automatic_target(self.channel) != self.channel
            || self.rt.passive.is_some()
            || !self
                .rt
                .evidence
                .confirmed(self.rt.peer.is_some_and(|p| p.0 == self.channel))
        {
            return false;
        }
        self.rt.probing = None;
        // Communication can validate a remapped probe on 6, but only a
        // 5 GHz social channel can become the saved preference.
        if self.channel == 6 {
            return false;
        }
        let (previous, current) = (self.config.peer_channel, self.channel);
        if previous == current {
            return false;
        }
        self.note(format!(
            "AirDrop saved channel {previous} -> {current}: confirmed peer and AWDL TX"
        ));
        self.config.peer_channel = current;
        true
    }

    fn reported_channel(&mut self, ch: i32, now: Instant) {
        if ch != self.channel {
            self.channel = ch;
            self.rt.peer = None;
            self.rt.probing = None;
            self.rt.passive = None;
            self.rt.evidence.retune();
            self.last_awdl_heard = now;
            self.tx_stall.reset();
        }
    }

    fn recovery_channel(&self, now: Instant) -> Option<(i32, &'static str)> {
        // A peer's 5 GHz hint can launch a probe on 6. Only that probe
        // may roll back from 6; a normal discovery start stays there.
        let probing = self.rt.probing == Some(self.channel);
        if self.active_profile.is_none()
            || !(matches!(self.channel, 44 | 149) || self.channel == 6 && probing)
        {
            return None;
        }
        let idle = age(now, self.last_data);
        let passive = self.traits().passive_channel_fallback
            && self.rt.passive.is_some_and(|t| age(now, t) >= seconds(30))
            && self.rt.evidence.unsuccessful()
            && idle >= seconds(30)
            && (self.wifi != "connected" || self.rt.evidence.blocked());
        // On a connected passive channel, neither a probe timeout nor silence
        // can substitute for explicit evidence that both RX and TX are idle.
        if self.wifi == "connected" && self.rt.passive.is_some() && !passive {
            return None;
        }
        let failed_probe = probing
            && age(now, self.started_at) >= AwdlChannelPolicy::QUIET_AFTER_START
            && idle >= AwdlChannelPolicy::QUIET_MIN_DATA
            && self.rt.evidence.unsuccessful();
        // A cached channel can also go quiet without a passive notification.
        // Count the grace period from the last retune, even when the same
        // radio process has already been running for several minutes.
        let stale = self.channel == self.config.peer_channel
            && !self.visible_panels.is_empty()
            && self.rt.evidence.silent()
            && age(now, self.last_awdl_heard) >= AwdlChannelPolicy::QUIET_PEER_CHANNEL
            && idle >= AwdlChannelPolicy::QUIET_MIN_DATA;
        let quiet = (self.wifi != "connected" || !self.visible_panels.is_empty())
            && !self.rt.retry_channel_after.contains_key(&149)
            && AwdlChannelPolicy::quiet_channel_fallback(
                self.channel,
                self.config.peer_visits_149,
                age(now, self.last_awdl_heard),
                age(now, self.started_at),
                idle,
                self.rt.evidence.heard_awdl(),
                self.effective_pin(),
            );
        let reason = if passive {
            "passive channel with no AWDL progress"
        } else if failed_probe {
            "peer channel did not work"
        } else if stale {
            "no peer heard while searching on the saved channel"
        } else if quiet {
            "quiet channel after a peer visited 149"
        } else {
            return None;
        };
        let regional = radio_backends::known_5ghz_social_channel(&self.config.country);
        // Roll back to a working preference first. Never infer permission for
        // 149 from a sequence alone. Some radios remap 6 back to the same 5 GHz
        // channel, in which case relaunching would accomplish nothing.
        [self.saved_channel(), regional.unwrap_or(44), 6, 44]
            .into_iter()
            .filter(|ch| matches!(ch, 6 | 44 | 149))
            .map(|ch| self.automatic_target(ch))
            .find(|ch| *ch != self.channel && !self.rt.retry_channel_after.contains_key(ch))
            .map(|ch| (ch, reason))
    }
    /// Looks after the card once Windows has woken; true when that queued work.
    fn wake_up(&mut self, at: Instant) -> bool {
        if self.rt.shutdown || self.rt.stopping
            || self.rt.hold && self.config.card_off_bus && self.traits().quiesce_before_suspend {
            return false;
        }
        if !self.rt.wanted {
            // Sleep can revive a card that had fallen off the PCIe bus (#338).
            if self.config.card_off_bus {
                self.queue(Work::Return)
            }
            return self.config.card_off_bus;
        }
        // Windows reports one wake more than once, and a little late.
        if self.state == RadioState::Off || at < self.started_at + seconds(5) {
            return false;
        }
        if self.rt.retained {
            self.stop()
        } else {
            self.rt.retries = 0;
            self.rt.failures = 0;
            self.rt.ipv6_retries = 0;
            self.rt.ipv6_retry_at = None;
            self.relaunch()
        }
        self.rt.pending.is_some()
    }
    fn auto_scan_delay(&self) -> Duration {
        if self.traits().slow_scan {
            seconds((30u64 << self.rt.slow_scans.min(4)).min(300))
        } else {
            seconds(30)
        }
    }
    fn auto_scan_ready(&self, now: Instant) -> bool {
        let delay = self.auto_scan_delay();
        self.effective_mode() == NetMode::Concurrent
            && !self.mode_changing
            && !self.rt.user_off
            && self.wifi != "connected"
            && !self.scanning
            && self.rt.down.is_none_or(|t| age(now, t) > seconds(20))
            && self.rt.scan_at.is_none_or(|t| age(now, t) > delay)
            && self.rt.scan_backoff_at.is_none_or(|t| age(now, t) > delay)
            && (!self.traits().slow_scan
                || age(now, self.last_use) > seconds(10)
                    && self
                        .rt
                        .known
                        .all()
                        .iter()
                        .any(|k| k.has_key() && k.auto_connect))
    }
    fn watch(&mut self, now: Instant, radio: bool, awdl: bool, tap: bool, wired: bool) {
        // Leases belong to control pipes, not a radio generation. Keep live
        // owners across restarts but expire them even when the radio is off.
        self.rt.air_leases.retain(|_, lease| lease.until > now);
        if self.rt.pending.is_some() {
            return;
        }
        if self.rt.woke.take().is_some_and(|at| self.wake_up(at)) {
            return;
        }
        if let Some(t) = self.rt.retry_at {
            if now >= t {
                if self.rt.stopping {
                    self.queue(Work::Return)
                } else if self.rt.wanted {
                    self.rt.retries += 1;
                    self.relaunch()
                }
            }
            return;
        }
        if !self.rt.wanted {
            return;
        }
        if let Some((resume, version, start)) = self.rt.switch {
            if !radio || !tap || self.wifi != "connected" || age(now, start) >= seconds(5) {
                self.switch_failed()
            } else if awdl_pipe_confirmed(
                resume,
                self.awdl_attached,
                true,
                version,
                self.rt.version,
            ) && resume == awdl
            {
                self.switched(resume, now)
            }
            return;
        }
        if self.rt.retained {
            if !radio || self.wifi != "connected" {
                self.stop()
            }
            return;
        }
        if self.state == RadioState::On
            && !self.mode_changing
            && self.rt.ipv6_retry_at.is_some_and(|t| now >= t)
        {
            self.rt.ipv6_retry_at = None;
            // Full relaunch (rather than restarting awdld alone) keeps pipe/SHM
            // ring state and supervisor counters consistent across all radio backends.
            self.relaunch();
            return;
        }
        // RTL8821 family radios can apply PHY/RF tables for ~50 s before they
        // announce "ready on channel"; awdld only waits ~15 s for the radio's
        // greeting, so it starts after the radio is ready, and the radio gets
        // a longer startup budget than the faster cards.
        let slow_start = self.rt.card.as_ref().is_some_and(|c| {
            matches!(
                c.profile.chip,
                crate::card_catalog::ChipKind::Rtl8821Usb
                    | crate::card_catalog::ChipKind::Rtl8821
                    | crate::card_catalog::ChipKind::Plugin  // windrop: plugin card, same slow start
                    | crate::card_catalog::ChipKind::Rtl8851Usb  // windrop: 8851BU bring-up is also slow
            )
        });
        let startup_timed_out = self.state == RadioState::Starting
            && age(now, self.started_at) > if slow_start { seconds(180) } else { seconds(60) };
        if !radio || self.state == RadioState::On && !awdl || startup_timed_out {
            if self.state == RadioState::Starting
                && (!radio || startup_timed_out)
                && self.traits().restore_driver_on_failed_start
            {
                self.rt.hold = true;
            }
            self.fault(
                if !radio {
                    "radio exited"
                } else if !awdl && !startup_timed_out {
                    "awdld exited"
                } else {
                    "radio startup timed out"
                }
                .into(),
                now,
            );
            return;
        }
        if self.state != RadioState::On {
            return;
        }
        if age(now, self.started_at) > seconds(120) {
            self.rt.retries = 0
        }
        if self.scanning
            && self
                .rt
                .scan_start
                .is_some_and(|t| age(now, t) > seconds(30))
        {
            self.scanning = false;
            self.rt.rows.clear()
        }
        if !self.visible_panels.is_empty() {
            self.last_use = now
        }
        let air_idle = self.rt.air_leases.is_empty();
        let quick = self.config.quick_release_ondemand && self.rt.quick.is_some_and(|t| now >= t);
        if self.effective_mode() == NetMode::OnDemand
            && air_idle
            && (quick
                || age(now, self.last_use)
                    > seconds(self.config.idle_seconds.clamp(15, 600) as u64))
        {
            self.note(if quick {
                "stopping: the transfer is done"
            } else {
                "stopping: idle"
            });
            self.passive_wake_gate.begin_hand_back(now, quick);
            self.stop();
            return;
        }
        self.rt.retry_channel_after.retain(|_, until| *until > now);
        // Connection attempts keep the radio and suppress unrelated peer hops,
        // but cannot pin a dead channel. Any established offer or transfer wins.
        if self.automatic_channel()
            && !self.mode_changing
            && self.rt.air_leases.values().all(|lease| lease.connecting)
        {
            if let Some((next, reason)) = self.recovery_channel(now) {
                self.rt.peer = None;
                self.rt.probing = None;
                self.rt.retry_channel_after.insert(
                    self.channel,
                    now + AwdlChannelPolicy::FAILED_CHANNEL_COOLDOWN,
                );
                // Silence alone is also normal when no peer is nearby.
                if self.config.peer_channel == self.channel && self.rt.passive.is_some() {
                    self.config.peer_channel = 0;
                }
                self.note(format!(
                    "AirDrop channel {} -> {next}: {reason}, saved channel {}",
                    self.channel, self.config.peer_channel
                ));
                self.queue(Work::Launch(next));
                return;
            }
            if let Some((peer_ch, t)) = self.rt.peer.filter(|_| air_idle) {
                let ch = self.automatic_target(peer_ch);
                if ch != self.channel
                    && !self.rt.retry_channel_after.contains_key(&ch)
                    && AwdlChannelPolicy::channel_move_ready(
                        matches!(self.channel, 44 | 149),
                        age(now, self.last_data),
                        age(now, t),
                        age(now, self.started_at),
                        age(now, self.last_awdl_heard),
                    )
                {
                    self.rt.probing = Some(ch);
                    self.note(format!(
                        "AirDrop channel {} -> {ch}: trying a peer hint, saved channel {}",
                        self.channel, self.config.peer_channel
                    ));
                    self.queue(Work::Launch(ch));
                    return;
                }
            }
        }
        if !wired && self.auto_scan_ready(now) {
            if self.traits().slow_scan {
                self.rt.slow_scans = (self.rt.slow_scans + 1).min(4)
            }
            self.scan("", true, now)
        }
    }
}
impl Supervisor {
    pub fn ingest_radio_line(&self, line: &str, now: Instant) -> Vec<RadioControlEvent> {
        let text = normalize_radio_line(line).trim();
        let v = event(text);
        let mut parsed = if text.starts_with("event: ") {
            parse_radio_line(&v.to_string())
        } else {
            parse_radio_line(line)
        };
        if let Some(mac) = crate::tap_mac::mt7925_firmware_mac(text) {
            parsed.push(RadioControlEvent::FactoryMac { mac })
        }

        let check_wired = v["state"] == "done"
            || parsed
                .iter()
                .any(|ev| matches!(ev, RadioControlEvent::Wifi { state } if state == "failed"));
        let wired = check_wired && self.hw.wired();
        let mut s = self.lock();
        let mut save = false;
        let mut changed = false;
        match v["event"].as_str() {
            Some("bss") => {
                if let Some(ap) =
                    bss(&v).filter(|a| selection::supports(a, s.caps.station_on_24ghz))
                {
                    s.rt.rows.push(ap)
                }
            }
            Some("peer") => {
                if let Some(country) = v["country"].as_str().filter(|c| c.len() == 2) {
                    if s.config.country != country {
                        s.config.country = country.into();
                        changed = true;
                        save = true
                    }
                }
                if !s.config.peer_visits_149
                    && s.automatic_channel()
                    && (v["sequence"]
                        .as_array()
                        .is_some_and(|a| a.contains(&json!(149)))
                        || v["channel"] == 149)
                {
                    s.config.peer_visits_149 = true;
                    save = true
                }
                if let Some(ch @ (44 | 149)) = v["channel"].as_i64() {
                    let ch = ch as i32;
                    // Remember the advertised channel, even during cooldown.
                    // A remapped launch target is not a matching announcement.
                    if s.automatic_channel() && s.rt.peer.is_none_or(|p| p.0 != ch) {
                        s.rt.peer = Some((ch, now))
                    }
                }
            }
            Some("wifi_yield") => s.rt.yield_until = Some(now + seconds(30)),
            _ => {}
        }
        for ev in &parsed {
            use RadioControlEvent::*;
            match ev {
                Ready { channel } => {
                    if s.config.card_off_bus && s.traits().quiesce_before_suspend {
                        // A delayed greeting from the same output batch is not
                        // evidence that the failed shutdown has been recovered.
                        continue;
                    }
                    if s.state != RadioState::On {
                        s.last_use = now
                    }
                    s.state = RadioState::On;
                    s.mode_changing = false;
                    s.rt.retry_at = None;
                    if s.config.card_off_bus {
                        s.config.card_off_bus = false;
                        save = true;
                    }
                    if let Some(ch) = channel {
                        s.reported_channel(*ch, now);
                    }
                    if let Some(name) = s.rt.pending_scan.take() {
                        s.rt.down = None;
                        let background = s.rt.pending_join.is_none();
                        s.scan(&name, background, now)
                    }
                    changed = true;
                }
                Channel { channel } => {
                    s.reported_channel(*channel, now);
                    changed = true
                }
                Client { attached } => {
                    s.awdl_attached = *attached;
                    s.rt.version += 1
                }
                FactoryMac { mac } => {
                    if let Some(c) = &s.rt.card {
                        let id = c.instance_id.clone();
                        s.config.hardware_mac_card = id;
                        s.config.hardware_mac = mac.clone();
                        save = true
                    }
                }
                Wifi { state } => {
                    s.wifi_state(state, v["reason"].as_str().unwrap_or(""), wired, now);
                    changed = true;
                    save |= state == "unsupported"
                }
                Scan { state, frames } => {
                    if let Some(f) = frames {
                        s.rx_deaf.scanned(*f)
                    }
                    match state.as_deref() {
                        Some("done") => {
                            s.after_scan(now, wired);
                            changed = true;
                            save |= s.rt.stopping
                        }
                        Some("interrupted") => {
                            s.scanning = false;
                            s.rt.rows.clear();
                            s.rt.scan_backoff_at = Some(now);
                            if let Some(pc) = s.rt.pending_join.take() {
                                if v["reason"] == "air-drop" {
                                    s.scan(pc["ssid"].as_str().unwrap_or(""), false, now);
                                    s.rt.pending_join = Some(pc)
                                } else {
                                    s.wifi_error =
                                        "could not return to the AirDrop channel during the scan"
                                            .into()
                                }
                            }
                            changed = true
                        }
                        _ => {}
                    }
                }
                Stats {
                    rx_frames,
                    rx_to_us,
                    rx_awdl,
                    tx_submitted,
                    tx_done,
                    tx_failed,
                } => {
                    if !s.awdl_paused() && s.rt.evidence.observe(*rx_awdl, *tx_submitted, *tx_done) {
                        s.last_awdl_heard = now
                    }
                    // Some backends count A1 matches before filtering by BSSID.
                    // Keep this diagnostic out of both learning and idle timers.
                    if let Some(n) = rx_to_us {
                        s.rx_to_us = *n
                    }
                    if let Some(n) = rx_awdl {
                        s.rx_awdl = *n
                    }
                    let ch = s.channel;
                    if let Some(n) = rx_frames {
                        changed |= s.rx_deaf.observe(*n, ch, now)
                    }
                    if let (Some(sub), Some(done)) = (tx_submitted, tx_done) {
                        if s.state == RadioState::On
                            && s.rt.wanted
                            && !s.awdl_paused()
                            && s.tx_stall.observe(*sub, *done, tx_failed.unwrap_or(0), now)
                        {
                            s.stop_trial(now);
                            if ch > 14
                                && s.config.ax201_sof_narrow_149.is_none()
                                && s.rt.card.as_ref().is_some_and(|c| {
                                    crate::card_catalog::is_ax201_sof_hr_7a70(&c.profile)
                                })
                            {
                                s.config.ax201_sof_narrow_149 = Some(true);
                                save = true;
                                s.rt.stall = Some(now);
                                s.note(format!(
                                    "AX201 (SoF/HR2 7A70) stopped sending at 80 MHz; switching channel {ch} to 20 MHz"
                                ));
                                s.queue(Work::Launch(ch));
                                changed = true;
                            } else {
                                let again = s.rt.stall.is_some_and(|t| {
                                    age(now, t) < AwdlChannelPolicy::TX_STALL_COOLDOWN
                                });
                                let next = AwdlChannelPolicy::tx_stall_channel(
                                    ch,
                                    s.default_start_channel(),
                                    s.effective_pin(),
                                    again,
                                );
                                if next > 0 {
                                    s.rt.stall = Some(now);
                                    s.note(format!(
                                        "the radio stopped sending; restarting it on channel {next}"
                                    ));
                                    s.queue(Work::Launch(next));
                                    changed = true
                                }
                            }
                            s.tx_stall.reset()
                        }
                    }
                }
                Fault { kind, detail } => {
                    let mut msg = detail.clone();
                    if requires_card_recovery(&kind) {
                        s.config.card_off_bus = true;
                        save = true;
                        s.rt.hold = true
                    }
                    if kind == "early_firmware"
                        && (!s.traits().early_firmware_fault
                            || age(now, s.started_at) > seconds(30))
                    {
                        continue;
                    }
                    if kind == "early_firmware" {
                        s.rt.hold = true;
                        msg =
                            "The Wi-Fi firmware stopped during startup. Select Retry to try again."
                                .into()
                    }
                    s.fault(msg, now);
                    changed = true
                }
            }
        }
        if v["event"] == "channel"
            && (v.get("channel").is_none()
                || parsed.iter().any(|ev| matches!(ev, RadioControlEvent::Channel { .. })))
        {
            // Apply the state after the channel number. The legacy beacon
            // notice has a state only, with no separate Channel event.
            if v["state"] == "active" && s.rt.passive.take().is_some() {
                s.rt.evidence.resume();
            } else if v["state"] == "passive" && s.rt.passive.is_none() {
                s.rt.passive = Some(now);
                s.rt.evidence.begin_passive();
            }
        }
        save |= s.learn_channel();
        if save {
            self.save(&s)
        }
        drop(s);
        if changed {
            self.publish()
        }
        parsed
    }
    /// awdld found no IPv6 on awdl0 (#504): check Windows IPv6 state in the background.
    /// - `Repaired`: ms_tcpip6 was unticked on awdl0 and re-enabled -> relaunch once.
    /// - `Unknown`: awdld already closed awdl0 after its 10 s timeout (common during
    ///   Windows boot before Tcpip6 attaches to Wintun) -> schedule bounded non-blocking
    ///   relaunch with exponential backoff (10s / 20s / 40s).
    /// - `Off` / `Bound` (or retries exhausted): keep `RadioState::On` so concurrent Wi-Fi
    ///   stays intact, surface the message in `detail`, and stop retrying.
    fn repair_awdl_ipv6(&self, now: Instant) {
        let (epoch, attempt) = {
            let mut s = self.lock();
            if s.rt.ipv6_retries > IPV6_RETRY_DELAYS.len() as u32 {
                if !s.rt.ipv6_detail {
                    s.detail = crate::awdl_ipv6::message(crate::awdl_ipv6::Ipv6::Unknown);
                    s.rt.ipv6_detail = true;
                    s.rt.ipv6_publish = true;
                }
                return;
            }
            if s.rt.ipv6_in_flight
                || s.rt.ipv6_retry_at.is_some()
            {
                return;
            }
            s.rt.ipv6_in_flight = true;
            (s.rt.epoch, s.rt.ipv6_retries)
        };
        let (hw, inner) = (self.hw.clone(), self.inner.clone());
        self.hw.background(Box::new(move || {
            let state = hw.repair_awdl_ipv6();
            let mut s = inner.lock().unwrap_or_else(|e| e.into_inner());
            if s.rt.epoch != epoch || !s.rt.wanted || s.rt.stopping || !s.rt.ipv6_in_flight {
                return;
            }
            s.rt.ipv6_in_flight = false;
            let msg = crate::awdl_ipv6::message(state);
            s.note(msg.clone());
            match state {
                crate::awdl_ipv6::Ipv6::Repaired => {
                    s.rt.ipv6_retries = IPV6_RETRY_DELAYS.len() as u32 + 1;
                    // Even a late successful repair needs a new awdld.
                    // Keep the exhausted sentinel until the ready line arrives.
                    s.relaunch();
                }
                crate::awdl_ipv6::Ipv6::Unknown => {
                    if let Some(&delay) = IPV6_RETRY_DELAYS.get(attempt as usize) {
                        s.rt.ipv6_retries = attempt + 1;
                        s.rt.ipv6_retry_at = Some(now + seconds(delay));
                        s.note(format!(
                            "AirDrop: awdl0 IPv6 not ready yet; retrying in {delay} s ({}/{})",
                            attempt + 1,
                            IPV6_RETRY_DELAYS.len()
                        ));
                    } else {
                        s.rt.ipv6_retries = IPV6_RETRY_DELAYS.len() as u32 + 1;
                        s.detail = msg;
                        s.rt.ipv6_detail = true;
                        s.rt.ipv6_publish = true;
                    }
                }
                crate::awdl_ipv6::Ipv6::Off(_) | crate::awdl_ipv6::Ipv6::Bound => {
                    s.rt.ipv6_retries = IPV6_RETRY_DELAYS.len() as u32 + 1;
                    s.detail = msg;
                    s.rt.ipv6_detail = true;
                    s.rt.ipv6_publish = true;
                }
            }
        }));
    }
    pub fn tick(&self, now: Instant) {
        {
            let mut s = self.lock();
            if let Some((_, until, _, _)) = s.trial {
                if now >= until || s.state == RadioState::Error || s.rx_deaf.is_deaf()
                    || !s.concurrent_fallback.is_empty() || s.config.card_off_bus {
                    s.stop_trial(now);
                }
            }
        }
        let _gate = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if self.lock().rt.suspended {
            return;
        }
        let before = self.snapshot();
        for output in self.hw.output() {
            let log_line = {
                let mut s = self.lock();
                if !output.is_current(s.rt.generation, s.rt.awdl_generation)
                    || !output.radio && !s.rt.awdl_started
                {
                    continue;
                }
                if !s.rt.wanted
                    || s.rt.retry_at.is_some()
                    || matches!(s.rt.pending, Some(Work::Launch(_) | Work::Return))
                {
                    if output.radio
                        && parse_radio_line(&output.line).iter().any(
                            |v| matches!(v,RadioControlEvent::Fault{kind,..} if requires_card_recovery(kind)),
                        )
                    {
                        s.config.card_off_bus = true;
                        s.rt.hold = true;
                        self.save(&s);
                        drop(s);
                        self.log(&format!("radio: {}", output.line));
                    }
                    continue;
                }
                // During a live mode switch the new awdld may announce IPv6
                // before the radio confirms attachment. Keep those notifications
                // but do not learn or refresh activity until the switch finishes.
                if output.radio {
                    Some(std::borrow::Cow::Borrowed(output.line.as_str()))
                } else {
                    let line = s.awdl_line(&output.line, now);
                    if s.learn_channel() {
                        self.save(&s);
                    }
                    line
                }
            };
            if let Some(logged) = log_line {
                self.log(&format!(
                    "{}: {logged}",
                    if output.radio { "radio" } else { "awdld" },
                ));
            }
            if output.radio {
                self.ingest_radio_line(&output.line, now);
            } else if crate::awdl_ipv6::is_missing(&output.line) {
                self.repair_awdl_ipv6(now);
            } else if crate::awdl_ipv6::is_ready(&output.line) {
                let mut s = self.lock();
                s.rt.ipv6_retries = 0;
                s.rt.ipv6_retry_at = None;
                s.rt.ipv6_in_flight = false;
                if std::mem::take(&mut s.rt.ipv6_detail) {
                    s.detail.clear();
                }
            }
        }
        let (need, check) = {
            let s = self.lock();
            (
                s.rt.wanted && s.rt.pending.is_none(),
                s.config.station_tap_id.filter(|_| s.rt.switch.is_some()),
            )
        };
        let radio = need && self.hw.alive(true);
        let mut awdl = need && self.hw.alive(false);
        let start = {
            let s = self.lock();
            // RTL8821 family radios can apply PHY/RF tables for ~50 s before they
            // announce ready; awdld times out after ~15 s waiting for that
            // greeting, so start it only once the radio is ready. Faster cards
            // keep the 10 s head start they have always had.
            let slow_start = s.rt.card.as_ref().is_some_and(|c| {
                matches!(
                    c.profile.chip,
                    crate::card_catalog::ChipKind::Rtl8821Usb
                        | crate::card_catalog::ChipKind::Rtl8821
                        | crate::card_catalog::ChipKind::Plugin  // windrop: plugin card, same slow start
                        | crate::card_catalog::ChipKind::Rtl8851Usb  // windrop: 8851BU bring-up is also slow
                )
            });
            need && radio
                && !awdl
                && (s.state == RadioState::On
                    || s.state == RadioState::Starting
                        && age(now, s.started_at) >= seconds(10)
                        && !slow_start)
                && s.rt.switch.is_none()
                && !s.rt.retained
                && s.rt.retry_at.is_none()
                && !s.rt.awdl_started
        };
        if start {
            match self.start_awdl() {
                Ok(()) => {
                    self.lock().rt.awdl_started = true;
                    awdl = true
                }
                Err(e) => self.lock().fault(e, now),
            }
        }
        let tap = check.is_some_and(|id| self.hw.has_gateway(id));
        let should_scan = {
            let s = self.lock();
            s.rt.wanted && s.state == RadioState::On && s.auto_scan_ready(now)
        };
        let wired = should_scan && self.hw.wired();
        let woke = self.lock().rt.woke.is_some();
        self.lock().watch(now, radio, awdl, tap, wired);
        if woke && self.lock().rt.pending.is_some() {
            self.log("Windows woke from sleep; checking the Wi-Fi card again")
        }
        self.probe(now);
        self.log_notes();
        let (work, epoch, commands) = {
            let mut s = self.lock();
            (
                s.rt.pending.take(),
                s.rt.epoch,
                std::mem::take(&mut s.rt.commands),
            )
        };
        for cmd in commands {
            if self.lock().rt.epoch == epoch {
                self.hw.command(&cmd)
            }
        }
        if matches!(work, Some(Work::Launch(_) | Work::Return)) {
            self.release_category();
        }
        let result = match work {
            Some(Work::Launch(ch)) => {
                self.lock().rt.awdl_started = false;
                self.launch(epoch, ch, now)
            }
            Some(Work::Return) => self.hand_back(epoch, now),
            Some(Work::Switch(resume)) => {
                self.switch(epoch, resume, now);
                Ok(())
            }
            None => Ok(()),
        };
        if let Err(e) = result {
            self.log(&e);
            let mut s = self.lock();
            if s.rt.epoch == epoch {
                if work == Some(Work::Return) {
                    s.rt.proxy_ready = false;
                    s.state = RadioState::Error;
                    s.rt.stopping = false;
                    s.rt.quit_return = false;
                    s.mode_changing = false;
                    s.detail = e
                } else {
                    s.fault(e, now)
                }
            }
        }
        self.log_notes();
        self.refresh_category(now);
        let force_publish = std::mem::take(&mut self.lock().rt.ipv6_publish);
        let snap = self.snapshot();
        if force_publish || snap != before {
            self.emit_change(&snap)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn awdl_unhandled_frame_warnings_are_rate_limited() {
        let t0 = Instant::now();
        let mut inner = SupervisorInner {
            trial: None,
            next_trial: None,
            rt: SupervisorRuntime::new(KnownNetworks::memory(), t0),
            config: ServiceConfig::default(),
            state: RadioState::On,
            mode_changing: false,
            channel: 149,
            detail: String::new(),
            wifi: String::new(),
            ssid: String::new(),
            wifi_error: String::new(),
            concurrent_fallback: String::new(),
            scanning: false,
            card_name: String::new(),
            active_profile: None,
            active_instance_id: String::new(),
            caps: AdapterCapabilities::INTEL_DEFAULT,
            profiles: builtin_profiles(),
            visible_panels: HashSet::new(),
            radio_holds: HashSet::new(),
            tx_stall: TxStallDetector::new(),
            rx_deaf: RxDeafDetector::new(),
            passive_wake_gate: PassiveWakeGate::new(),
            rx_to_us: 0,
            rx_awdl: 0,
            awdl_attached: false,
            last_use: t0,
            last_data: t0,
            last_awdl_heard: t0,
            started_at: t0,
        };

        let first = inner.awdl_line("19:15:57 WARN : unhandled frame (-3)", t0);
        assert_eq!(
            first.as_deref(),
            Some("19:15:57 WARN : unhandled frame (-3) (repeats are counted once a minute)")
        );

        assert!(inner.awdl_line("19:15:58 WARN : unhandled frame (-3)", t0 + seconds(1)).is_none());
        assert!(inner.awdl_line("19:15:59 WARN : unhandled frame (-3)", t0 + seconds(59)).is_none());

        let normal = inner.awdl_line(
            "19:16:00 INFO : peers 1 | rx action 10, data 5 | unicast rx 3 | sync tree",
            t0 + seconds(59),
        );
        assert_eq!(
            normal.as_deref(),
            Some("19:16:00 INFO : peers 1 | rx action 10, data 5 | unicast rx 3 | sync tree")
        );

        let summary = inner.awdl_line("19:16:57 WARN : unhandled frame (-3)", t0 + seconds(60));
        assert_eq!(summary.as_deref(), Some("3 more unhandled frames"));
        assert!(inner.awdl_line("19:16:58 WARN : unhandled frame (-3)", t0 + seconds(61)).is_none());
    }

    #[test]
    fn multicast_only_awdl_data_does_not_refresh_last_data_when_unicast_is_known() {
        let t0 = Instant::now();
        let mut inner = SupervisorInner {
            trial: None,
            next_trial: None,
            rt: SupervisorRuntime::new(KnownNetworks::memory(), t0),
            config: ServiceConfig::default(),
            state: RadioState::On,
            mode_changing: false,
            channel: 6,
            detail: String::new(),
            wifi: String::new(),
            ssid: String::new(),
            wifi_error: String::new(),
            concurrent_fallback: String::new(),
            scanning: false,
            card_name: String::new(),
            active_profile: None,
            active_instance_id: String::new(),
            caps: AdapterCapabilities::INTEL_DEFAULT,
            profiles: builtin_profiles(),
            visible_panels: HashSet::new(),
            radio_holds: HashSet::new(),
            tx_stall: TxStallDetector::new(),
            rx_deaf: RxDeafDetector::new(),
            passive_wake_gate: PassiveWakeGate::new(),
            rx_to_us: 0,
            rx_awdl: 0,
            awdl_attached: false,
            last_use: t0,
            last_data: t0,
            last_awdl_heard: t0,
            started_at: t0,
        };

        // Prime initial counters.
        inner.awdl_line(
            "01:25:17 INFO : peers 1 | rx action 6, data 10 | tx action 225, data 85 | unicast rx 0 | sync tree",
            t0 + seconds(5),
        );
        assert_eq!(inner.last_data, t0);

        // Background multicast mDNS increases `data` while `unicast rx` stays 0:
        // must not refresh `last_data` so channel_move_ready can move from ch 6 to 149.
        inner.awdl_line(
            "01:25:22 INFO : peers 1 | rx action 16, data 14 | tx action 310, data 130 | unicast rx 0 | sync tree",
            t0 + seconds(15),
        );
        assert_eq!(inner.last_data, t0);
        assert_eq!(inner.last_use, t0);

        // Real unicast RX traffic refreshes both `last_data` and `last_use`.
        inner.awdl_line(
            "01:25:25 INFO : peers 1 | rx action 20, data 15 | tx action 340, data 140 | unicast rx 1 | sync tree",
            t0 + seconds(20),
        );
        assert_eq!(inner.last_data, t0 + seconds(20));
        assert_eq!(inner.last_use, t0 + seconds(20));
    }
}
