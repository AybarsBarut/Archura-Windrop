// SPDX-License-Identifier: GPL-2.0-only
use super::*;
impl SupervisorInner {
    pub(super) fn networks(&self) -> Vec<Value> {
        let mut names = HashSet::new();
        let mut selected = vec![];
        for row in &self.rt.scan {
            if !names.insert(&row.ssid) {
                continue;
            }
            let aps: Vec<_> = self
                .rt
                .scan
                .iter()
                .filter(|a| a.ssid == row.ssid)
                .cloned()
                .collect();
            let profile = self.rt.known.selection_profile(&row.ssid);
            let enterprise = self.rt.enterprise.as_ref().is_some_and(|n| n.ssid == row.ssid);
            let ap = aps
                .iter()
                .find(|a| {
                    self.rt.station
                        && self.wifi == "connected"
                        && self.rt.net.as_ref().is_some_and(|n| {
                            n.ssid == a.ssid && n.bssid.eq_ignore_ascii_case(&a.bssid)
                        })
                })
                .or_else(|| selection::best_band(aps.iter().filter(|a| enterprise && a.security == "802.1x")))
                .or_else(|| selection::best_band(aps.iter().filter(|a| a.security == "wapi-cert")))
                .or_else(|| selection::for_name(&aps, profile.as_ref(), None))
                .or_else(|| aps.iter().max_by_key(|a| a.dbm))
                .unwrap();
            let known = self.rt.known.find(&row.ssid)
                .filter(|_| profile.as_ref().is_some_and(|p| selection::can_use(ap, p)));
            selected.push((ap.dbm,json!({"ssid":ap.ssid,"bssid":ap.bssid,"channel":ap.channel,"dbm":ap.dbm,"security":ap.security,"saved":known.is_some_and(|e|e.has_key()),"auto":known.is_some_and(|e|e.auto_connect),"connected":self.ssid==ap.ssid&&self.wifi=="connected"})))
        }
        selected.sort_by_key(|a| std::cmp::Reverse(a.0));
        selected.into_iter().map(|v| v.1).collect()
    }
    pub(super) fn scan(&mut self, ssid: &str, background: bool, now: Instant) {
        if self.state != RadioState::On || self.mode_changing {
            self.rt.pending_scan = Some(ssid.into());
            return;
        }
        let mut cmd = if background && self.traits().slow_scan {
            "scan-bg"
        } else {
            "scan"
        }
        .to_owned();
        if !ssid.is_empty() {
            cmd.push(' ');
            cmd += &hex::encode_upper(ssid.as_bytes())
        }
        self.rt.rows.clear();
        self.scanning = true;
        self.rt.scan_start = Some(now);
        self.rt.commands.push_back(cmd)
    }
    pub(super) fn connect(
        &mut self,
        cmd: &Value,
        automatic: Option<WifiAp>,
        now: Instant,
    ) -> &'static str {
        if self.effective_mode() != NetMode::Concurrent {
            return "needs concurrent mode";
        }
        let ssid = cmd["ssid"].as_str().unwrap_or("");
        let pw = cmd["password"].as_str().filter(|s| !s.is_empty());
        if ssid.is_empty()
            || crate::wlan::has_line_break_or_null(ssid)
            || pw.is_some_and(crate::wlan::has_line_break_or_null)
        {
            return "the network name or password contains invalid characters";
        }
        if let Some(p) = pw {
            if !((8..=63).contains(&p.encode_utf16().count())
                || (p.len() == 64 && p.bytes().all(|v| v.is_ascii_hexdigit())))
            {
                return "the password must be 8 to 63 characters";
            }
        }
        let profile = self.rt.known.selection_profile(ssid);
        let known = self.rt.known.find(ssid);
        let hidden = cmd["hidden"] == true || known.is_some_and(|k| k.hidden);
        let auto = automatic.is_some();
        let pinned = cmd["wapi"].as_bool();
        let cert = cmd["wapiCert"] == true;
        if cert && (pw.is_some() || pinned == Some(true) || cmd["enterprise"] == true || auto) {
            return "unsupported-network:wapi";
        }
        let inherited = self.rt.enterprise.as_ref().filter(|n| n.ssid == ssid);
        let enterprise = cmd["enterprise"].as_bool()
            .unwrap_or(!cert && !auto && inherited.is_some() && pw.is_none() && pinned.is_none());
        if enterprise && (inherited.is_none() || pw.is_some() || pinned == Some(true)) {
            return "unsupported-network:enterprise";
        }
        let aps: Vec<_> = self
            .rt
            .scan
            .iter()
            .filter(|ap| {
                ap.ssid == ssid
                    && (cert == (ap.security == "wapi-cert"))
                    && (!enterprise || ap.security == "802.1x")
                    && pinned.is_none_or(|wapi| wapi == selection::is_wapi_psk(&ap.security))
                    && (cmd["retry"] != true
                        || !selection::is_cooling_down(self.rt.failed.get(&ap.key()).copied(), now))
            })
            .cloned()
            .collect();
        let target = automatic.or_else(|| {
            if enterprise || cert {
                selection::best_band(&aps).cloned()
            } else {
                selection::for_name(&aps, profile.as_ref(), pw).cloned()
            }
        });
        if target.is_none() && (!aps.is_empty()
            || ((cert || enterprise || pinned.is_some()) && self.rt.scan.iter().any(|a| a.ssid == ssid))) {
            return "no compatible access point for this network";
        }
        if target.is_none()
            || !auto
                && self
                    .rt
                    .scan_at
                    .is_none_or(|t| now.saturating_duration_since(t) > Duration::from_secs(20))
                && !self.scanning
        {
            if self.scanning && !hidden {
                return "still scanning; try again in a moment";
            }
            let mut pending = cmd.clone();
            pending["enterprise"] = json!(enterprise);
            if let Some(ap) = target.as_ref() {
                pending["wapi"] = json!(selection::is_wapi_psk(&ap.security));
            }
            self.rt.pending_join = Some(pending);
            if !self.scanning {
                self.scan(ssid, false, now)
            }
            return "";
        }
        let ap = target.unwrap();
        let security = ap.security;
        if cert {
            if security != "wapi-cert" {
                return "unsupported-network:wapi";
            }
            self.rt.net = Some(WlanNetwork {
                ssid: ssid.into(),
                bssid: ap.bssid,
                channel: ap.channel,
                security,
                ..Default::default()
            });
            self.start_join(ssid, false, false);
            return "";
        }
        if enterprise {
            let Some(mut net) = inherited.cloned() else { return "unsupported-network:enterprise" };
            if security != "802.1x" || net.eap_profile.is_none() {
                return "unsupported-network:enterprise";
            }
            net.channel = ap.channel;
            net.bssid = ap.bssid;
            self.rt.net = Some(net);
            self.start_join(ssid, auto, cmd["inherited"] == true);
            return "";
        }
        if !selection::is_joinable(&security) {
            return match security.as_str() {
                "802.1x" => "unsupported-network:enterprise",
                "wep" => "unsupported-network:wep",
                "wapi-unsupported" => "unsupported-network:wapi",
                _ => "this network's security is not supported",
            };
        }
        let open = selection::is_open(&security);
        let wapi = selection::is_wapi_psk(&security);
        let (mut pass, mut psk) = (None, None);
        if !open {
            if let Some(p) = pw {
                if p.len() == 64 && p.bytes().all(|v| v.is_ascii_hexdigit()) {
                    psk = Some(p.to_owned())
                } else if wapi && !(8..=63).contains(&p.len()) {
                    return "WAPI needs 8 to 63 bytes or a 64-digit hexadecimal key";
                } else if (8..=63).contains(&p.encode_utf16().count()) {
                    pass = Some(p.to_owned())
                } else {
                    return "the password must be 8 to 63 characters";
                }
            } else if let Some(k) = known.filter(|k| k.is_wapi() == wapi && !k.open && k.has_key()) {
                let (saved_pass, saved_psk) = k.credentials();
                pass = saved_pass.map(str::to_owned);
                psk = saved_psk.map(str::to_owned)
            } else {
                return "password needed";
            }
            if security == "wpa3-sae" && pass.is_none() {
                return "WPA3 needs the Wi-Fi password itself, not a 64-digit key";
            }
        }
        if self.rt.station
            && self.wifi == "connected"
            && self.rt.net.as_ref().is_some_and(|n| {
                n.ssid == ssid
                    && n.bssid.eq_ignore_ascii_case(&ap.bssid)
                    && selection::is_wapi_psk(&n.security) == wapi
                    && n.passphrase == pass
                    && n.psk_hex == psk
                    && n.open == open
            })
        {
            if !auto {
                self.rt.known.remember_family(
                    ssid,
                    pass,
                    psk,
                    open,
                    cmd["auto"].as_bool(),
                    true,
                    hidden.then_some(true),
                    wapi,
                );
                self.rt.manual = true;
                self.rt.confirmed = false
            }
            return "";
        }
        if !auto {
            self.rt.known.remember_family(
                ssid,
                pass.clone(),
                psk.clone(),
                open,
                cmd["auto"].as_bool(),
                true,
                hidden.then_some(true),
                wapi,
            )
        }
        // Only the wifi-connect dispatch creates this marker. Deferred scans
        // retain it, but auto-selection, inherited scans and retries do not.
        let windows_wpa = if !auto && cmd["manualSelection"] == true {
            crate::wlan::manual_windows_wpa(&security)
        } else {
            None
        };
        self.rt.net = Some(WlanNetwork {
            ssid: ssid.into(),
            bssid: ap.bssid,
            channel: ap.channel,
            security,
            windows_gcmp256: false,
            eap_profile: None,
            wep: None,
            windows_wpa,
            passphrase: pass,
            psk_hex: psk,
            open,
        });
        self.start_join(ssid, auto, cmd["inherited"] == true);
        ""
    }
    fn start_join(&mut self, ssid: &str, auto: bool, inherited: bool) {
        self.rt.manual = !auto && !inherited;
        self.rt.auto_wifi_failures = 0;
        self.rt.pending_join = None;
        self.rt.user_off = false;
        self.wifi_error.clear();
        self.ssid = ssid.into();
        self.note(format!(
            "Wi-Fi: joining \"{ssid}\" ({}, channel {})",
            if auto {
                "auto-connect"
            } else if inherited {
                "inherited from Windows"
            } else {
                "chosen in windrop"
            },
            self.rt.net.as_ref().map_or(0, |n| n.channel)
        ));
        self.relaunch();
    }
    pub(super) fn disconnect(&mut self) {
        self.rt.resume_network = None;
        self.rt.user_off = true;
        self.rt.manual = false;
        self.rt.auto_wifi_failures = 0;
        self.rt.net = None;
        self.rt.pending_join = None;
        self.rt.pending_scan = None;
        self.ssid.clear();
        self.wifi.clear();
        self.rt.joined = None;
        self.relaunch()
    }
    pub(super) fn after_scan(&mut self, now: Instant, wired: bool) {
        self.scanning = false;
        self.rt.scan_at = Some(now);
        self.rt.scan_backoff_at = Some(now);
        self.rt.scan = std::mem::take(&mut self.rt.rows);
        self.rt
            .failed
            .retain(|_, t| selection::is_cooling_down(Some(*t), now));
        if let Some(pc) = self.rt.pending_join.take() {
            let ssid = pc["ssid"].as_str().unwrap_or("");
            if !self.rt.scan.iter().any(|a| a.ssid == ssid) {
                if self.rt.scan_count < 2 {
                    self.rt.scan_count += 1;
                    self.scan(ssid, false, now);
                    self.rt.pending_join = Some(pc);
                    return;
                }
                if pc["inherited"] == true && !self.caps.station_on_24ghz {
                    self.unsupported(ssid.into(), "24ghz-only".into())
                }
                self.wifi_error = format!("\"{ssid}\" was not found")
            } else {
                self.wifi_error = self.connect(&pc, None, now).into()
            }
            self.rt.scan_count = 0;
            return;
        }
        if !self.rt.wanted
            || self.rt.user_off
            || self.wifi == "connected"
            || self.mode_changing
            || self.effective_mode() != NetMode::Concurrent
            || wired
            || self
                .rt
                .down
                .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(20))
            || self.traits().slow_scan
                && now.saturating_duration_since(self.last_use) <= Duration::from_secs(10)
        {
            return;
        }
        if let Some(best) = selection::automatic(
            &self.rt.scan,
            |n| {
                if self.rt.enterprise.as_ref().is_some_and(|e| e.ssid == n) {
                    None
                } else {
                    self.rt.known.selection_profile(n)
                }
            },
            |ap| selection::is_cooling_down(self.rt.failed.get(&ap.key()).copied(), now),
        )
        .cloned()
        {
            self.connect(&json!({"ssid":best.ssid}), Some(best), now);
        } else if let Some(name) = self
            .rt
            .known
            .all()
            .into_iter()
            .find(|e| {
                e.has_key() && e.auto_connect && e.hidden && !self.rt.hidden.contains(&e.ssid)
            })
            .map(|e| e.ssid.clone())
        {
            self.rt.hidden.insert(name.clone());
            self.scan(&name, true, now)
        }
    }
    pub(super) fn wifi_state(&mut self, state: &str, reason: &str, wired: bool, now: Instant) {
        if state == "unsupported" {
            self.wifi_error = format!("unsupported-network:{reason}");
            if !self.rt.manual
                && !self.ssid.is_empty()
                && self.effective_mode() == NetMode::Concurrent
            {
                self.unsupported(self.ssid.clone(), reason.into())
            }
            return;
        }
        // A failure invalidates the current probe, but it is not a failed
        // initial join if the station already passed its gateway probe.
        let was_confirmed = self.rt.confirmed;
        if state != self.wifi {
            self.rt.confirmed = false;
            self.rt.joined = None;
            self.rt.portal_join = None;
            if self.wifi == "connected" {
                self.rt.down = Some(now);
            }
        }
        self.wifi = state.into();
        if state == "connected" {
            self.rt.slow_scans = 0;
            self.rt.auto_wifi_failures = 0;
            self.rt.joined.get_or_insert(now);
            self.wifi_error.clear()
        }
        if state == "failed" {
            if let Some(n) = self.rt.net.clone() {
                let key = (n.ssid.clone(), n.bssid.to_ascii_uppercase(), n.channel);
                if self.rt.station && !self.rt.manual && !was_confirmed {
                    self.rt.failed.insert(key, now);
                    self.rt.auto_wifi_failures = self.rt.auto_wifi_failures.saturating_add(1);
                    if wired || self.rt.auto_wifi_failures >= 3 {
                        self.rt.auto_wifi_failures = 0;
                        self.rt.net = None;
                        self.rt.pending_join = None;
                        self.ssid.clear();
                        self.wifi.clear();
                        self.note(format!(
                            "Wi-Fi: automatic connection to \"{}\" failed{}; continuing AirDrop without it",
                            n.ssid,
                            if wired {
                                " while wired Ethernet is up"
                            } else {
                                " repeatedly"
                            }
                        ));
                        self.relaunch();
                        return;
                    }
                } else {
                    self.rt.failed.entry(key).or_insert(now);
                }
                if self.rt.manual
                    && !self.scanning
                    && self
                        .rt
                        .scan_at
                        .is_none_or(|t| now.saturating_duration_since(t) > Duration::from_secs(20))
                {
                    self.rt.pending_join = Some(json!({"ssid":n.ssid,"retry":true,"wapiCert":n.security == "wapi-cert","wapi":selection::is_wapi_psk(&n.security),"enterprise":n.eap_profile.is_some()}));
                    self.scan(&self.ssid.clone(), false, now)
                }
            }
        }
    }
}
impl Supervisor {
    pub(super) fn probe(&self, now: Instant) {
        let (id, joined, g) = {
            let mut s = self.lock();
            let (Some(id), Some(j)) = (s.config.station_tap_id, s.rt.joined) else {
                return;
            };
            if !s.rt.station
                || !s.rt.wanted
                || s.mode_changing
                || now.saturating_duration_since(j) < Duration::from_secs(20)
                || s.rt.yield_until.is_some_and(|t| now < t)
                || s.rt
                    .probe
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(15))
            {
                return;
            }
            s.rt.probe = Some(now);
            (id, j, s.rt.epoch)
        };
        let reply = self.hw.ping(id);
        let portal = !matches!(reply, Gateway::Missing) && self.hw.captive_portal(id);
        let mut s = self.lock();
        if s.rt.epoch != g || s.rt.joined != Some(joined) || s.config.station_tap_id != Some(id) {
            return;
        }
        s.rt.portal_join = portal.then_some((id, joined));
        let alive = matches!(reply, Gateway::Alive(_));
        match reply {
            Gateway::Missing => {
                if now.saturating_duration_since(joined) <= Duration::from_secs(90) {
                    return;
                }
            }
            Gateway::Alive(ip) | Gateway::Silent(ip) => {
                if s.rt.gateway != Some(ip) {
                    s.rt.gateway = Some(ip);
                    s.rt.failures = 0
                }
                if alive {
                    s.rt.answered.insert(ip);
                    s.rt.failures = 0;
                    if !s.rt.confirmed {
                        let ssid = s.ssid.clone();
                        let manual = s.rt.manual;
                        if !s.rt.net.as_ref().is_some_and(|n| n.eap_profile.is_some() || n.security == "wapi-cert") {
                            s.rt.known.confirm_connection(&ssid, manual, now_ms());
                        }
                        s.rt.confirmed = true
                    }
                } else if !s.rt.answered.contains(&ip) {
                    return;
                }
            }
        }
        if !alive {
            s.rt.failures += 1;
            if s.rt.retained && s.rt.failures >= 4 {
                s.stop()
            } else if s.rt.failures == 4 {
                s.note("the gateway does not answer; joining Wi-Fi again");
                s.rt.commands.push_back("rejoin".into())
            } else if s.rt.failures >= 8 {
                s.rt.failures = 0;
                s.note("the gateway still does not answer; restarting the radio");
                s.relaunch()
            }
        }
        drop(s);
        if alive {
            self.hw.dns(id, joined)
        }
    }
}
