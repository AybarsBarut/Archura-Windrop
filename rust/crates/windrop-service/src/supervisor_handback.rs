// SPDX-License-Identifier: GPL-2.0-only
use super::*;
impl Supervisor {
    // A successful INF update is not proof the device started. Stop passive
    // wake from reclaiming a failed adapter; an explicit retry remains possible.
    pub(super) fn handback_failure(&self, c: &CardInfo, epoch: u64, cause: String) -> String {
        let failed = self.hw.find(Some(&c.instance_id)).filter(|d| {
            d.instance_id.eq_ignore_ascii_case(&c.instance_id)
                && !card::bound_to_proxy(&d)
                && d.problem == 10
        });
        let code10 = failed.is_some();
        let bind_pending = code10 && self.hw.bind_pending(c);
        let mut s = self.lock();
        // This is a physical adapter failure, independent of which request is current.
        let save_error = if let Some(failed) = failed.as_ref() {
            s.config.power_cycle_required.insert(failed.instance_id.to_ascii_uppercase(), failed.inf_path.clone());
            self.hw.persist(&s.config).err()
        } else {
            None
        };
        if s.rt.epoch == epoch {
            s.rt.hold = true;
            s.rt.resume = false;
            s.rt.retry_at = None;
            s.rt.dma_until = None;
            if !bind_pending {
                if let Some(failed) = failed {
                    // The native INF is attached and no bind can arrive late.
                    // Keep the failure hold, but release our stale ownership
                    // so a passive reopen does not restart this native card.
                    s.rt.card = Some(failed);
                    s.rt.bind_attempted = false;
                    s.rt.proxy_ready = false;
                }
            }
        }
        drop(s);
        if let Some(error) = save_error {
            self.log(&format!("power-cycle requirement could not be saved: {error}"));
            return format!("Windows Wi-Fi driver still reports Code 10. Fully power off the PC before retrying; its recovery requirement could not be saved: {error}");
        }
        if code10 {
            "Windows Wi-Fi driver still reports Code 10 after restart. Automatic takeover paused. Save your work and fully power off the PC before retrying.".into()
        } else {
            cause
        }
    }

    // A warm reboot or reopening the client is not proof that a wedged card recovered.
    // Only observing a verified native driver running clears the persisted lock.
    // A deliberate takeover or a necessary hand-back may attempt once without
    // clearing that fact, after the independent cleanup gate has been checked.
    pub(super) fn check_power_cycle_required(&self, c: &CardInfo, epoch: u64, allow_native_attempt: bool) -> Result<()> {
        let key = c.instance_id.to_ascii_uppercase();
        let inf = {
            let s = self.lock();
            if s.rt.epoch != epoch {
                return Err("Wi-Fi operation was superseded".into());
            }
            s.config.power_cycle_required.get(&key).cloned()
        };
        let Some(inf) = inf else {
            return Ok(());
        };
        let current = self.hw.find(Some(&c.instance_id));
        let recovered = current.filter(|d| {
            card::vendor_driver_started(Some(d), &c.instance_id, &inf)
                || d.instance_id.eq_ignore_ascii_case(&c.instance_id)
                    && d.started && d.problem == 0 && !d.inf_path.is_empty()
                    && !card::bound_to_our_proxy(d)
                    && crate::card_catalog::is_vendor_provider_match(&d.profile, &d.provider)
        });
        let mut s = self.lock();
        if s.rt.epoch != epoch {
            return Err("Wi-Fi operation was superseded".into());
        }
        if let Some(current) = recovered {
            s.config.power_cycle_required.remove(&key);
            // A native driver update can change its published OEM INF number.
            s.config.vendor_inf = current.inf_path;
            self.save(&s);
            return Ok(());
        }
        if allow_native_attempt && !s.config.card_off_bus {
            return Ok(());
        }
        s.rt.hold = true;
        s.rt.resume = false;
        s.rt.retry_at = None;
        s.rt.dma_until = None;
        if s.config.card_off_bus {
            return Err(CARD_RECOVERY_DETAIL.into());
        }
        Err("Windows Wi-Fi driver still needs a full power cycle. Automatic takeover paused. Shut the PC down and unplug its power before retrying.".into())
    }

    fn check_unclean_restart(&self, c: &CardInfo, epoch: u64) -> Result<()> {
        if !self.reset_card(c, false) && !self.hw.vendor_running(c) {
            return Err(self.handback_failure(
                c, epoch, "Windows Wi-Fi driver did not start after radio shutdown".into(),
            ));
        }
        Ok(())
    }

    fn confirm_vendor_driver(&self, c: &CardInfo, epoch: u64, reset: bool) -> Result<()> {
        if reset {
            return self.check_unclean_restart(c, epoch);
        }
        if !self.hw.vendor_running(c) {
            if !self.reset_card(c, true) {
                return Err(self.handback_failure(
                    c, epoch, "the Windows Wi-Fi driver failed to start".into(),
                ));
            }
            self.log("the Windows driver started after a device restart");
        }
        Ok(())
    }

    /// Restarts the device after an unclean radio stop or vendor Code 10; true when
    /// the Windows driver runs afterwards. `failed`: it did not start, so try a second time.
    fn reset_card(&self, c: &CardInfo, failed: bool) -> bool {
        for _ in 0..if failed { 2 } else { 1 } {
            self.log(if failed {
                "restarting the Wi-Fi device after the Windows driver failed to start"
            } else {
                "restarting the Wi-Fi device after an unclean radio shutdown"
            });
            if self.hw.restart(c) && self.hw.vendor_running(c) {
                return true;
            }
        }
        false
    }
    pub(super) fn hand_back(&self, epoch: u64, now: Instant) -> Result<()> {
        self.wait_restore();
        let wired = self.hw.wired();
        let (card, traits, mut cfg, before, preferred, reconnect, claimed, generation) = {
            let mut s = self.lock();
            let generation = s.rt.generation;
            s.rt.generation += 1;
            s.rt.station = false;
            s.rt.retained = false;
            let preferred =
                s.rt.net
                    .as_ref()
                    .map(|n| n.ssid.clone())
                    .or_else(|| Some(s.rt.windows_ssid.clone()).filter(|n| !n.is_empty()))
                    .or_else(|| {
                        s.rt.known
                            .all()
                            .into_iter()
                            .filter(|e| e.auto_connect)
                            .min_by_key(|e| e.hidden)
                            .map(|e| e.ssid.clone())
                    })
                    .unwrap_or_default();
            (
                s.rt.card.clone(),
                s.traits(),
                s.config.clone(),
                s.rt.radio_before,
                preferred,
                // With a cable in, only a Wi-Fi network Windows itself was on comes back.
                !s.rt.user_off && !(wired && s.rt.windows_ssid.is_empty()),
                s.rt.bind_attempted || s.rt.proxy_ready,
                generation,
            )
        };
        let (stopped, needs_recovery) = self.stop_radio(traits, generation, epoch);
        let reset = {
            let mut s = self.lock();
            s.rt.unclean |= !stopped && traits.finish_scan_before_stop;
            if s.rt.epoch != epoch {
                return Ok(());
            }
            s.rt.unclean
        };
        if let Some(id) = cfg.station_tap_id {
            match self.hw.release(id) {
                Ok(()) => {
                    let mut s = self.lock();
                    s.config.station_tap_id = None;
                    self.save(&s)
                }
                Err(e) => self.log(&e),
            }
        }
        if needs_recovery {
            return Err(CARD_RECOVERY_DETAIL.into());
        }
        let selected_card = card.is_some();
        let mut native_only_hold = false;
        if let Some(c) = card.or_else(|| self.hw.find(None)) {
            let current = self.hw.find(Some(&c.instance_id));
            let native_locked = cfg.power_cycle_required.contains_key(&c.instance_id.to_ascii_uppercase());
            // A timed-out proxy bind may still complete after the native INF
            // was observed. Keep ownership until it settles and is returned.
            let ours = card::bound_to_proxy(&c)
                || current.as_ref().is_some_and(card::bound_to_proxy)
                || claimed;
            if !ours && native_locked {
                let mut s = self.lock();
                if s.rt.epoch == epoch && !s.config.card_off_bus {
                    // Keep passive wake blocked while reporting a plain Off:
                    // there is no ownership to return to this native device.
                    s.rt.hold = true;
                    native_only_hold = true;
                }
            }
            if selected_card && current.is_none() && !cfg.card_off_bus {
                if ours && !c.profile.proxy_inf_name.is_empty() {
                    return Err(
                        "claimed Wi-Fi adapter is not present; cannot restore driver without touching other adapters"
                            .into(),
                    );
                }
                self.log("claimed Wi-Fi adapter is no longer present; skipping hand-back without touching other adapters");
            } else {
            if ours && !c.profile.proxy_inf_name.is_empty() {
                self.check_card_off_bus(&c, epoch)?;
                self.check_power_cycle_required(&c, epoch, true)?;
                if native_locked {
                    cfg.vendor_inf = self.lock().config.vendor_inf.clone();
                }
                if self.hw.bind_pending(&c) {
                    let mut s = self.lock();
                    if s.rt.epoch == epoch {
                        s.rt.retry_at = Some(now + Duration::from_secs(2));
                        s.rt.stopping = true;
                    }
                    return Ok(());
                }
                let vendor = card::vendor_driver_bound(current.as_ref(), &c.instance_id, &cfg.vendor_inf);
                if !vendor {
                    self.log("returning Wi-Fi card to Windows");
                    if let Err(e) = self.hw.bind_vendor(&c, &cfg.vendor_inf) {
                        if !self.hw.bind_pending(&c) && e != "driver bind pending" {
                            // A card that lost its state (sleep #474, or MT7922 after failed
                            // firmware start #598) can fail the vendor driver's first start
                            // with Code 10; restart the device even after a clean stop.
                            if !self.reset_card(&c, true) {
                                return Err(self.handback_failure(&c, epoch, e));
                            }
                            self.log("the Windows driver started after a device restart");
                        } else {
                            let mut s = self.lock();
                            if s.rt.epoch == epoch {
                                s.rt.retry_at = Some(now + Duration::from_secs(2));
                                s.rt.stopping = true;
                                s.detail = e;
                                s.state = RadioState::Error;
                            }
                            return Ok(());
                        }
                    } else {
                        self.confirm_vendor_driver(&c, epoch, reset)?;
                    }
                } else {
                    // Code 10 does not mean the INF needs reinstalling. Recover its start.
                    self.confirm_vendor_driver(&c, epoch, reset)?;
                }
                self.check_power_cycle_required(&c, epoch, false)?;
                {
                    let mut s = self.lock();
                    if s.rt.epoch != epoch {
                        return Err("Wi-Fi operation was superseded".into());
                    }
                    if native_locked && !s.config.card_off_bus {
                        s.rt.hold = false;
                    }
                    s.rt.unclean = false;
                }
            }
            let hw = self.hw.clone();
            let inner = self.inner.clone();
            let task = self.hw.background(Box::new(move || {
                let cancel = || inner.lock().unwrap_or_else(|e| e.into_inner()).rt.epoch != epoch;
                if !cancel()
                    && !hw.restore(&c, &preferred, before, reconnect && ours, &cancel)
                    && ours
                    && !cancel()
                    && hw.restart(&c)
                    && !cancel()
                {
                    hw.restore(&c, &preferred, before, reconnect, &cancel);
                }
                if !cancel() {
                    hw.sync_wake(&c, &cancel)
                }
            }));
            *self.reconnect.lock().unwrap_or_else(|e| e.into_inner()) = task;
            }
        }
        let mut s = self.lock();
        s.rt.proxy_ready = false;
        s.rt.bind_attempted = false;
        s.rt.card = None;
        s.rt.radio_before = None;
        s.rt.vendor_returned = true;
        if s.rt.epoch != epoch {
            return Ok(());
        }
        s.rt.stopping = false;
        s.mode_changing = false;
        s.awdl_attached = false;
        s.channel = 0;
        s.wifi.clear();
        s.ssid.clear();
        s.scanning = false;
        s.rt.net = None;
        s.rt.enterprise = None;
        s.rt.manual = false;
        s.rt.joined = None;
        s.rt.scan.clear();
        s.rt.scan_at = None;
        s.rt.scan_backoff_at = None;
        if s.rt.hold && (!native_only_hold || s.config.card_off_bus) {
            s.state = RadioState::Error
        } else {
            s.state = RadioState::Off;
            s.detail.clear()
        }
        s.rt.quit_return = false;
        let native_retry = s.rt.native_retry_epoch == Some(epoch);
        if std::mem::take(&mut s.rt.resume) && !s.rt.shutdown {
            s.start(false);
            if native_retry {
                s.allow_native_retry_once();
            }
        }
        Ok(())
    }
}
