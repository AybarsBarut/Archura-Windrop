// SPDX-License-Identifier: GPL-2.0-only
use super::*;
impl SupervisorInner {
    pub(super) fn relaunch(&mut self) {
        if self.rt.wanted
            && !self.rt.retained
            && !self.rt.stopping
            && self.effective_mode() != NetMode::Off
        {
            self.queue(Work::Launch(self.channel()))
        }
    }
    pub(super) fn unsupported(&mut self, ssid: String, reason: String) {
        self.config.unsupported_networks.insert(
            ssid,
            crate::config::UnsupportedNetwork {
                reason: reason.clone(),
                seen_utc: utc(now_ms()),
            },
        );
        self.note(format!(
            "Wi-Fi: this network cannot be joined beside AirDrop ({reason}); AirDrop runs on demand"
        ));
        self.concurrent_fallback = reason;
        self.stop()
    }
}
impl Supervisor {
    pub(super) fn launch(&self, epoch: u64, requested: i32, now: Instant) -> Result<()> {
        self.wait_restore();
        let radio_alive = self.hw.alive(true);
        let (old, traits, generation, native_retry, continuing_proxy) = {
            let mut s = self.lock();
            if s.rt.epoch != epoch {
                return Ok(());
            }
            // An already running proxy session may restart its radio without
            // pretending that its native driver recovered. Failed starts and
            // a fresh service instance do not inherit this permission.
            let continuing_proxy = radio_alive && s.state == RadioState::On
                && s.rt.proxy_ready && s.rt.card.is_some() && !s.rt.hold;
            s.state = RadioState::Starting;
            // A new launch after terminal failure gets its own budget.
            // Scheduled retries, including the one repair restart, keep theirs.
            if s.rt.ipv6_detail {
                s.rt.ipv6_retries = 0;
            }
            s.detail.clear();
            s.rt.ipv6_detail = false;
            let generation = s.rt.generation;
            s.rt.generation += 1;
            s.rt.station = false;
            s.rt.retained = false;
            s.awdl_attached = false;
            s.scanning = false;
            s.rt.rows.clear();
            s.rt.joined = None;
            s.wifi.clear();
            s.rt.confirmed = false;
            s.rt.auto_wifi_failures = 0;
            s.rt.probe = None;
            s.rt.passive = None;
            s.rt.peer = None;
            s.rt.evidence = ChannelEvidence::default();
            s.rt.unhandled_at = None;
            s.rt.unhandled_count = 0;
            let native_retry = s.rt.native_retry_epoch.take() == Some(epoch);
            (s.rt.card.clone(), s.traits(), generation, native_retry, continuing_proxy)
        };
        self.publish();
        let (clean, needs_recovery) = self.stop_radio(traits, generation, epoch);
        if needs_recovery {
            return Err(CARD_RECOVERY_DETAIL.into());
        }
        if !clean && traits.finish_scan_before_stop {
            // hand_back stops again, finds no radio left, and must still know (#474).
            let mut s = self.lock();
            s.rt.unclean = true;
            s.rt.hold = true;
            return Err("unclean station radio shutdown".into());
        }
        let fresh = old.is_none();
        let c = match old.or_else(|| self.hw.find(None)) {
            Some(c) => c,
            None => {
                // A power cycle while taken leaves a Realtek USB adapter in
                // driver-CD mode with no vendor driver to switch it; eject it
                // back to the Wi-Fi function before giving up.
                if !card::switch_realtek_cd_mode() {
                    return Err("no supported Wi-Fi card".into());
                }
                self.hw.find(None).ok_or("no supported Wi-Fi card")?
            }
        };
        // Without a probe (radio plugins) starting the radio is the only test there
        // is, and its ready line clears the fault. Blocking it would be for good.
        if c.profile.chip == crate::card_catalog::ChipKind::Mt792x || !card::bound_to_our_proxy(&c) {
            self.check_card_off_bus(&c, epoch)?;
        }
        let continuing_proxy = continuing_proxy && clean
            && self.hw.find(Some(&c.instance_id)).is_some_and(|d| {
                d.instance_id.eq_ignore_ascii_case(&c.instance_id)
                    && d.started && d.problem == 0 && card::taken_by_our_proxy(&d)
            });
        self.check_power_cycle_required(&c, epoch, native_retry || continuing_proxy)?;
        let concurrent = {
            let mut s = self.lock();
            if s.rt.epoch != epoch {
                return Ok(());
            }
            if s.card(&c) { self.save(&s); }

            s.effective_mode() == NetMode::Concurrent
        };
        let native = fresh && !card::bound_to_proxy(&c);
        if native {
            let mut data = self.hw.native(&c);
            {
                let mut s = self.lock();
                let previous = s.rt.resume_network.take();
                if concurrent && !s.rt.user_off && data.current.is_none() {
                    // Resume the association the user already had. This does not
                    // opt saved networks into automatic connection.
                    data.current = previous;
                }
            }
            let windows_private = concurrent && c.network_interface_id.zip(data.current.as_ref())
                .is_some_and(|(id, net)| self.hw.native_private(id, net));
            let wired = data.current.is_none() && self.hw.wired();
            {
                let mut s = self.lock();
                if s.rt.epoch != epoch {
                    return Ok(());
                }
                if !c.inf_path.is_empty() {
                    s.config.vendor_inf = c.inf_path.clone()
                }
                if let Some(mac) = data.mac {
                    s.config.windows_mac = mac;
                    s.config.windows_mac_card = c.instance_id.clone()
                }
                s.rt.radio_before = if concurrent { None } else { data.radio };
                // Not connected now (a wake right after a hand-back): keep the last one.
                if let Some(net) = &data.current {
                    s.rt.windows_ssid = net.ssid.clone()
                }
                s.rt.enterprise = data.current.as_ref()
                    .filter(|net| concurrent && net.eap_profile.is_some())
                    .cloned();
                if concurrent {
                    s.rt.known.import_profiles(data.saved);
                    if let Some(net) = data.current.as_ref().filter(|_| s.rt.user_off || s.rt.manual) {
                        s.learn_category(net, windows_private);
                    }
                    if data.current_denied {
                        s.note("Wi-Fi: Windows denied access to the current network (5); enable Location services in Settings > Privacy & security > Location");
                    }
                    if wired {
                        s.note("Wi-Fi: a wired connection is up; not joining a saved network on its own");
                    } else if !s.rt.user_off && !s.rt.manual {
                        if let Some(net) = data.current {
                            let expired = utc(now_ms() - 604800000);
                            s.config
                                .unsupported_networks
                                .retain(|_, v| v.seen_utc > expired);
                            if s.config.unsupported_networks.get(&net.ssid)
                                .is_some_and(|v| crate::wlan::retry_profile(&net, &v.reason))
                            {
                                s.config.unsupported_networks.remove(&net.ssid);
                            }
                            if let Some(reason) =
                                s.config.unsupported_networks.get(&net.ssid).map(|b| b.reason.clone())
                            {
                                s.note(format!(
                                    "Wi-Fi: this network is remembered as unsupported ({reason}); AirDrop runs on demand"
                                ));
                                s.concurrent_fallback = reason;
                                s.stop();
                                return Ok(());
                            }
                            let bad = crate::wlan::unjoinable(&net).map(str::to_owned);
                            if let Some(reason) = bad {
                                s.unsupported(net.ssid, reason);
                                self.save(&s);
                                return Ok(());
                            }
                            if net.security == "wapi-psk" {
                                s.rt.known.remember_family(
                                    &net.ssid, net.passphrase.clone(), net.psk_hex.clone(),
                                    false, None, true, None, true,
                                );
                            } else if net.security != "wapi-cert" && net.eap_profile.is_none() && net.wep.is_none()
                                && matches!(net.windows_wpa, None | Some(crate::wlan::WindowsWpa::RsnCcmp))
                            {
                                s.rt.known.remember(
                                    &net.ssid,
                                    net.passphrase.clone(),
                                    net.psk_hex.clone(),
                                    net.open,
                                    None,
                                    true,
                                    None,
                                );
                            }
                            s.learn_category(&net, windows_private);
                            if !s.caps.station_on_24ghz && net.channel <= 14 {
                                s.note(format!(
                                    "Wi-Fi: Windows is on 2.4 GHz (channel {}); scanning for a 5 GHz AP",
                                    net.channel
                                ));
                                s.rt.pending_join = Some(json!({
                                    "ssid": net.ssid, "inherited": true,
                                    "wapi": net.security == "wapi-psk",
                                    "wapiCert": net.security == "wapi-cert",
                                    "enterprise": net.eap_profile.is_some(),
                                }));
                                s.rt.pending_scan = Some(net.ssid)
                            } else {
                                s.rt.net = Some(net)
                            }
                        } else if s
                            .rt
                            .known
                            .all()
                            .iter()
                            .any(|k| k.auto_connect && k.has_key())
                        {
                            s.note("Wi-Fi: no current network available; scanning saved networks");
                            s.rt.pending_scan = Some(String::new())
                        } else {
                            s.note("Wi-Fi: no current network available; AirDrop runs without it");
                        }
                    }
                }
                self.save(&s)
            }
            self.hw.backup(&c)?;
        }
        let (net, cfg, gen) = {
            let mut s = self.lock();
            if s.rt.epoch != epoch {
                return Ok(());
            }
            s.rt.card = Some(c.clone());
            s.rt.vendor_returned = false;
            let n = if concurrent && !s.rt.user_off {
                s.rt.net.clone()
            } else {
                None
            };
            if let Some(n) = n.as_ref().filter(|n| {
                s.traits().station_on_awdl_channel && !matches!(n.channel, 6 | 44 | 149)
            }) {
                // Not remembered as unsupported: the router may change channel.
                s.note(format!(
                    "Wi-Fi: the access point is on channel {}, which this card cannot share with AirDrop; AirDrop runs on demand",
                    n.channel
                ));
                s.concurrent_fallback = "channel".into();
                s.stop();
                return Ok(());
            }
            s.ssid = n.as_ref().map(|n| n.ssid.clone()).unwrap_or_default();
            (n, s.launch_config(), s.rt.generation)
        };
        let tap = net.as_ref().and_then(|_| self.hw.tap());
        if self.lock().rt.epoch != epoch {
            return Ok(());
        }
        if let Err(e) = self.hw.ensure_firmware(&c) {
            self.log(&format!("firmware check failed: {e}"));
            return Err(e);
        }
        let bind = {
            let mut s = self.lock();
            if s.rt.epoch != epoch {
                return Ok(());
            }
            let bind = !(s.rt.proxy_ready || (c.started && card::taken_by_our_proxy(&c)));
            if bind {
                s.rt.bind_attempted = true;
            }
            bind
        };
        if bind {
            let inf = c.inf_path.rsplit(['\\', '/']).next().unwrap_or_default();
            self.log(&format!("taking the card from {inf}"));
            if let Err(e) = self.hw.bind_proxy(&c) {
                self.log(&format!("taking the card failed: {e}"));
                let mut s = self.lock();
                if s.rt.epoch == epoch {
                    s.rt.hold = true
                }
                return Err(e);
            }
        }
        self.lock().rt.proxy_ready = true;
        if self.lock().rt.epoch != epoch {
            return Ok(());
        }
        let id = tap.as_ref().map(|t| t.id);
        if let Some(old) = cfg.station_tap_id.filter(|i| Some(*i) != id) {
            self.hw.release(old)?
        }
        // Persist ownership before applying a static address. A superseding
        // stop must release this TAP even if it cancels the launch during netsh.
        {
            let mut s = self.lock();
            s.config.station_tap_id = id;
            self.save(&s);
            if s.rt.epoch != epoch {
                return Ok(());
            }
        }
        let mut sta = None;
        if let (Some(n), Some(t)) = (&net, &tap) {
            sta = Some(self.hw.station(t, n, &cfg, &c.instance_id)?)
        } else if net.is_some() {
            let mut s = self.lock();
            s.wifi = "failed".into();
            s.wifi_error = "a dedicated TAP-Windows adapter was not found".into()
        }

        let ch = radio_backends::chip_channel_for(
            c.profile.chip,
            if let Some(n) = net
                .as_ref()
                .filter(|_| chip_traits(c.profile.chip).station_on_awdl_channel && sta.is_some())
            {
                n.channel
            } else {
                c.profile.launch_channel(requested, cfg.pin_channel)
            },
            Some(&cfg.country),
        );
        let mut start = RadioStart::new(c.profile.clone(), ch);
        start.instance_id = Some(c.instance_id.clone());
        start.country = cfg.country;
        start.sta_conf = sta;
        start.aggregate = true;
        start.fast_unlock = cfg.fast_unlock;
        start.coex_plan = cfg.coex_plan;
        start.bt_coex_balanced = true;
        start.high_throughput = cfg.high_throughput;
        start.ax201_sof_narrow_149 = cfg
            .ax201_sof_narrow_149
            .unwrap_or(!crate::card_catalog::is_ax201_sof_hr_7a70(&c.profile));
        let width = cfg.channel_widths.get(&c.profile.hardware_id()).copied().unwrap_or(0);
        let launch = radio_backends::build_radio_launch_with_width(&start, width);
        {
            let mut s = self.lock();
            if s.rt.epoch != epoch {
                return Ok(());
            }
            s.rt.he = launch.awdl_he80_override.unwrap_or(cfg.high_throughput);
            if s.channel == 0
                && s.effective_pin() == 0
                && s.config.peer_channel != 0
                && s.config.peer_channel != ch
            {
                let saved = s.config.peer_channel;
                s.note(format!(
                    "AirDrop automatic start on {ch}, bypassing saved channel {saved}"
                ));
            }
            s.channel = ch;
            if s.rt.probing != Some(ch) {
                s.rt.probing = None;
            }
            s.started_at = now;
            s.last_awdl_heard = now;
            s.rx_to_us = 0;
            s.rx_awdl = 0;
            s.tx_stall.reset();
            s.rx_deaf.reset();
            s.rt.station = id.is_some();
            self.save(&s)
        }
        self.log(&format!("starting {} on channel {ch}", launch.exe_name));
        if self.lock().rt.epoch != epoch { return Ok(()); }
        let started = self.hw.radio(launch, gen);
        let created = started.is_ok() || self.hw.radio_present() != Some(false);
        let mut s = self.lock();
        // A failed/cancelled spawn without a handle preserves prior cleanup evidence.
        // A returned or unverifiable process still creates a cleanup obligation.
        if created { s.rt.radio_cleanup_verified = false; }
        if created && s.rt.suspend_epoch.is_some_and(|cancelled| epoch < cancelled) {
            s.config.card_off_bus = true;
            s.rt.hold = true;
            s.rt.resume_after_suspend = false;
            s.rt.resume = false;
            s.rt.resume_network = None;
            s.state = RadioState::Error;
            s.detail = CARD_RECOVERY_DETAIL.into();
            self.save(&s);
        }
        if s.rt.epoch != epoch { return Ok(()); }
        if let Err(error) = started {
            if chip_traits(c.profile.chip).restore_driver_on_failed_start {
                s.rt.hold = true;
            }
            return Err(error);
        }
        if !s.visible_panels.is_empty() && s.traits().panel_hints {
            s.rt.commands.push_back("panel-open".into())
        }
        Ok(())
    }
    pub(super) fn start_awdl(&self) -> Result<()> {
        let (ch, he, single, stable, no_rotation, no_ldpc, g) = {
            let mut s = self.lock();
            s.rt.awdl_generation += 1;
            // A concurrent BE200 or BE201 listener cannot change its MAC without a firmware restart.
            // A card whose radio daemon keeps the advertised MAC (for example RTL8851BU)
            // declares the trait instead; speculative host rotation only churns discovery.
            // A WCN7850 radio in dedicated or concurrent station mode skips periodic MAC rotation
            // so long-running sessions do not tear down and recreate the STA+TDLS VDEV and peers.
            let no_rotation = s.traits().disable_awdl_black_hole_rotation
                || s.rt.card.as_ref().is_some_and(|c| {
                    use crate::card_catalog::{is_be200, is_be201, ChipKind};
                    (s.rt.station
                        && (is_be200(&c.profile)
                            || is_be201(&c.profile)
                            || c.profile.chip == ChipKind::QcaWcn7850))
                        || (s.effective_mode() == NetMode::Dedicated
                            && c.profile.chip == ChipKind::QcaWcn7850)
                });
            (
                s.channel,
                s.rt.he,
                s.traits().single_stream,
                s.config.stable_awdl_address,
                no_rotation,
                s.traits().no_rx_ldpc,
                s.rt.awdl_generation,
            )
        };
        self.hw.awdl(ch, he, single, stable, no_rotation, no_ldpc, g)
    }
    pub(super) fn switch(&self, epoch: u64, resume: bool, now: Instant) {
        let (id, traits, version, attached) = {
            let s = self.lock();
            (
                s.config.station_tap_id,
                s.traits(),
                s.rt.version,
                s.awdl_attached,
            )
        };
        let changed = self.hw.alive(false) != resume;
        let ok = id.is_some_and(|id| self.hw.has_gateway(id))
            && self.hw.alive(true)
            && (!changed
                || if resume {
                    !attached && self.start_awdl().is_ok()
                } else {
                    self.hw.stop(traits, true)
                });
        let mut s = self.lock();
        if s.rt.epoch != epoch {
            return;
        }
        if !ok {
            s.switch_failed()
        } else if awdl_pipe_confirmed(resume, attached, changed, version, version) {
            s.switched(resume, now)
        } else {
            s.rt.switch = Some((resume, version, now))
        }
    }
}
impl SupervisorInner {
    pub(super) fn switch_failed(&mut self) {
        if self.effective_mode() == NetMode::Off {
            self.stop()
        } else {
            self.start(true)
        }
    }
    pub(super) fn switched(&mut self, resume: bool, now: Instant) {
        // The radio keeps counting while only the station is running.
        // Start with new baselines when the AWDL pipe is reattached.
        if resume {
            self.rt.evidence.retune();
            self.tx_stall.reset();
            self.rt.peer = None;
            self.rt.probing = None;
            self.rt.passive = self.rt.passive.map(|_| now);
            self.last_awdl_heard = now;
        }
        self.rt.retained = !resume;
        self.state = if resume {
            RadioState::On
        } else {
            RadioState::Off
        };
        self.mode_changing = false;
        self.rt.switch = None;
        self.detail.clear()
    }
}
