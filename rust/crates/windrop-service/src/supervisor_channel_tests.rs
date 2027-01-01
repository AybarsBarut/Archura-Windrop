// SPDX-License-Identifier: GPL-2.0-only
use super::*;

fn running(country: &str, peer: i32, pin: i32) -> (Supervisor, Arc<MockHardwareBackend>, Instant) {
    let (s, h, t) = setup(
        ServiceConfig {
            country: country.into(),
            peer_channel: peer,
            pin_channel: pin,
            ..Default::default()
        },
        ChipKind::Iwx,
    );
    h.state().current = Some(WlanNetwork {
        ssid: "Home".into(),
        channel: 36,
        passphrase: Some("password".into()),
        ..Default::default()
    });
    s.boot();
    s.tick(t);
    let ch = s.snapshot()["channel"].clone();
    h.line(&format!("ready on channel {ch}"));
    h.line("event: wifi connected");
    s.tick(t + sec(1));
    assert_eq!(s.lock().wifi, "connected");
    (s, h, t)
}

fn saved(h: &MockHardwareBackend) -> i32 {
    h.state().saved_config.as_ref().unwrap().peer_channel
}

#[test]
fn startup_weighs_region_against_history_and_respects_manual_choices() {
    for (country, peer, pin, expected) in [
        ("JP", 149, 0, 44),
        ("de", 149, 0, 44),
        ("US", 149, 0, 149),
        ("CN", 44, 0, 44),
        ("", 149, 0, 149),
        ("00", 149, 0, 149),
        ("ZZ", 149, 0, 149),
        ("JP", 0, 0, 6),
        ("JP", 44, 149, 149),
        ("US", 149, 6, 6),
    ] {
        let (s, h, _) = running(country, peer, pin);
        assert_eq!(s.snapshot()["channel"], expected, "{country}, pin={pin}");
        assert_eq!(saved(&h), peer, "startup alone must not overwrite history");
    }
}

#[test]
fn peer_move_needs_fresh_awdl_rx_and_successful_tx_before_saving() {
    let (s, h, t) = running("US", 0, 0);
    h.line(r#"{"event":"stats","awdl":50,"tx_done":10}"#);
    h.line("event: peer-channel 149");
    s.tick(t + sec(12));
    assert_eq!(s.snapshot()["channel"], 149);
    assert_eq!(saved(&h), 0);
    h.line("ready on channel 149");
    h.line("event: peer-channel 149");
    h.line("rx: 100 frames, 4 AWDL action frames, 0 addressed to us");
    h.line("tx: 3 submitted, 0 done, 3 failed");
    s.tick(t + sec(13));
    assert_eq!(saved(&h), 0);
    h.line("tx: 5 submitted, 2 done, 3 failed");
    s.tick(t + sec(14));
    assert_eq!(saved(&h), 149);
}

#[test]
fn passive_concurrent_wifi_waits_for_explicit_zero_counters_then_recovers() {
    let (s, h, t) = running("", 149, 0);
    h.line("event: peer-country JP");
    h.line("event: channel 149 passive");
    h.line("rx: 12345 frames, 0 AWDL action frames, 0 addressed to us");
    s.tick(t + sec(2));
    h.line("event: channel 149 passive");
    s.tick(t + sec(33));
    assert_eq!(
        s.snapshot()["channel"],
        149,
        "TX counters are still missing"
    );
    h.line("rx: 25000 frames, 0 AWDL action frames, 81 addressed to us");
    h.line("tx: 0 submitted, 0 done, 0 failed; 9623 held (passive channel)");
    s.dispatch(1, &json!({"do":"touch"}), t + sec(34));
    s.tick(t + sec(34));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 0);
    h.line("ready on channel 44");
    h.line("event: channel 44 passive");
    h.line("event: peer-channel 44");
    h.line(r#"{"event":"stats","awdl":3,"tx_done":2}"#);
    s.tick(t + sec(35));
    assert_eq!(saved(&h), 0);
    h.line("beacon heard on channel 44: transmitting allowed here");
    s.tick(t + sec(36));
    assert_eq!(saved(&h), 0, "completions while passive must not count");
    h.line(r#"{"event":"stats","awdl":4,"tx_done":3}"#);
    s.tick(t + sec(37));
    assert_eq!(saved(&h), 44);
}

#[test]
fn searching_on_a_passive_cached_channel_waits_for_both_tx_counters() {
    for stats in [
        r#"{"event":"stats","awdl":0}"#,
        r#"{"event":"stats","awdl":0,"tx_submitted":0}"#,
        r#"{"event":"stats","awdl":0,"tx_done":0}"#,
    ] {
        let (s, h, t) = running("US", 149, 0);
        s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
        h.line("event: channel 149 passive");
        h.line(stats);
        s.tick(t + sec(2));
        let generation = h.state().generation;
        for elapsed in [33, 301] {
            s.tick(t + sec(elapsed));
            assert_eq!(s.snapshot()["channel"], 149, "{stats} at {elapsed}s");
            assert_eq!(h.state().generation, generation);
            assert_eq!(saved(&h), 149);
        }

        h.line("tx: 0 submitted, 0 done, 0 failed");
        s.tick(t + sec(302));
        assert_eq!(s.snapshot()["channel"], 6);
        assert_eq!(saved(&h), 0);
    }
}

#[test]
fn quiet_history_cannot_bypass_a_passive_channel_waiting_for_tx() {
    let (s, h, t) = running("JP", 44, 0);
    s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
    h.line("event: peer-sequence 3 6,44,149");
    h.line("event: channel 44 passive");
    h.line(r#"{"event":"stats","awdl":0}"#);
    s.tick(t + sec(2));
    s.tick(t + sec(93));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 44);

    // Once transmission is allowed, ordinary silence can trigger exploration.
    h.line("beacon heard on channel 44: transmitting allowed here");
    s.tick(t + sec(94));
    assert_eq!(s.snapshot()["channel"], 6);
    assert_eq!(saved(&h), 44);
}

#[test]
fn a_passive_peer_probe_waits_for_tx_evidence_before_rolling_back() {
    let (s, h, t) = running("US", 44, 0);
    h.line("event: peer-channel 149");
    s.tick(t + sec(12));
    s.tick(t + sec(46));
    h.line("ready on channel 149");
    h.line("event: wifi connected");
    h.line("event: channel 149 passive");
    h.line(r#"{"event":"stats","awdl":0}"#);
    s.tick(t + sec(47));
    s.tick(t + sec(137));
    assert_eq!(s.snapshot()["channel"], 149);
    assert_eq!(saved(&h), 44);

    h.line("tx: 0 submitted, 0 done, 0 failed");
    s.tick(t + sec(138));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 44);
}

#[test]
fn failed_move_rolls_back_and_temporarily_ignores_repeated_hints() {
    let (s, h, t) = running("US", 44, 0);
    h.line("event: peer-channel 149");
    s.tick(t + sec(12));
    s.tick(t + sec(46));
    assert_eq!(s.snapshot()["channel"], 149);
    h.line("ready on channel 149");
    s.tick(t + sec(47));
    s.tick(t + sec(136));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(
        s.lock().rt.retry_channel_after.get(&149),
        Some(&(t + sec(436)))
    );
    assert_eq!(saved(&h), 44);
    h.line("ready on channel 44");
    h.line("event: wifi connected");
    h.line("event: peer-channel 149");
    s.tick(t + sec(137));
    s.tick(t + sec(190));
    assert_eq!(s.snapshot()["channel"], 44);
    s.tick(t + sec(435));
    assert_eq!(s.snapshot()["channel"], 44);
    // The radio emits this hint once, even when it arrives during cooldown.
    s.tick(t + sec(437));
    assert_eq!(s.snapshot()["channel"], 149);
}

#[test]
fn connecting_heartbeats_allow_passive_recovery_only_with_zero_progress() {
    let (s, h, t) = running("", 149, 0);
    h.line("event: peer-country JP");
    h.line("event: channel 149 passive");
    h.line("rx: 30 frames, 0 AWDL action frames, 0 addressed to us");
    s.tick(t + sec(2));
    let connecting = json!({"do":"touch","airActive":true,"airConnecting":true});
    for elapsed in [3, 13, 23, 33] {
        s.dispatch(1, &connecting, t + sec(elapsed));
        s.tick(t + sec(elapsed));
        assert_eq!(s.snapshot()["channel"], 149, "missing TX at {elapsed}s");
    }
    h.line("tx: 0 submitted, 0 done, 0 failed; 426 held (passive channel)");
    s.tick(t + sec(34));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 0);
}

#[test]
fn a_live_offer_or_transfer_wins_over_connecting_clients_until_retry_or_release() {
    for retry in [true, false] {
        let (s, h, t) = running("US", 149, 0);
        h.line("event: channel 149 passive");
        h.line(r#"{"event":"stats","awdl":0,"tx_submitted":0,"tx_done":0}"#);
        s.tick(t + sec(2));
        let connecting = json!({"do":"touch","airActive":true,"airConnecting":true});
        s.dispatch(1, &connecting, t + sec(25));
        // A client without the optional qualifier still holds the channel.
        s.dispatch(1, &json!({"do":"touch","airActive":true}), t + sec(30));
        s.dispatch(2, &connecting, t + sec(31));
        s.dispatch(1, &json!({"do":"touch"}), t + sec(32));
        s.tick(t + sec(33));
        assert_eq!(s.snapshot()["channel"], 149);
        if retry {
            s.dispatch(1, &connecting, t + sec(34));
        } else {
            s.on_client_disconnect_at(1, t + sec(34));
        }
        s.tick(t + sec(35));
        assert_eq!(s.snapshot()["channel"], 6);
    }
}

#[test]
fn connecting_allows_silent_cache_recovery_but_not_when_a_peer_is_heard() {
    for heard in [false, true] {
        let (s, h, t) = running("US", 149, 0);
        s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
        h.line(r#"{"event":"stats","awdl":0,"tx_done":3}"#);
        s.tick(t + sec(2));
        let connecting = json!({"do":"touch","airActive":true,"airConnecting":true});
        s.dispatch(1, &connecting, t + sec(295));
        if heard {
            h.line(r#"{"event":"stats","awdl":1,"tx_done":3}"#);
        }
        s.tick(t + sec(299));
        assert_eq!(s.snapshot()["channel"], 149);
        s.tick(t + sec(301));
        assert_eq!(s.snapshot()["channel"], if heard { 149 } else { 6 });
        assert_eq!(saved(&h), 149);
    }
}

#[test]
fn connecting_still_prevents_unrelated_peer_hops_and_on_demand_hand_back() {
    let (s, h, t) = setup(
        ServiceConfig {
            mode: NetMode::OnDemand,
            quick_release_ondemand: true,
            idle_seconds: 15,
            ..Default::default()
        },
        ChipKind::Iwx,
    );
    s.boot();
    s.tick(t);
    s.dispatch(1, &json!({"do":"wake"}), t);
    s.tick(t);
    h.line("ready on channel 6");
    s.tick(t);
    let connecting = json!({"do":"touch","airActive":true,"airConnecting":true});
    s.dispatch(1, &connecting, t + sec(1));
    s.dispatch(2, &json!({"do":"transfer-done"}), t + sec(2));
    h.line("event: peer-channel 44");
    s.tick(t + sec(20));
    assert!(h.state().radio);
    assert_eq!(s.snapshot()["channel"], 6);
    s.tick(t + sec(37));
    assert!(
        !h.state().radio,
        "expired connection must release the radio"
    );
}

#[test]
fn passive_does_not_override_pins_or_an_active_transfer() {
    for pin in [0, 149] {
        let (s, h, t) = running("US", 149, pin);
        h.line("event: channel 149 passive");
        h.line(r#"{"event":"stats","awdl":0,"tx_submitted":0,"tx_done":0}"#);
        s.tick(t + sec(2));
        for id in [1, 2] {
            s.dispatch(id, &json!({"do":"touch","airActive":true}), t + sec(25));
        }
        s.dispatch(1, &json!({"do":"transfer-done"}), t + sec(33));
        s.tick(t + sec(34));
        assert_eq!(s.snapshot()["channel"], 149);
        s.on_client_disconnect_at(2, t + sec(35));
        s.tick(t + sec(35));
        assert_eq!(s.snapshot()["channel"], if pin == 0 { 6 } else { 149 });
    }
}

#[test]
fn client_leases_expire_even_while_the_radio_is_off() {
    let (s, h, t) = running("US", 44, 0);
    s.dispatch(1, &json!({"do":"touch","airActive":true}), t + sec(2));
    s.dispatch(2, &json!({"do":"stop"}), t + sec(3));
    s.tick(t + sec(3));
    assert!(!h.state().radio);
    assert!(s.lock().rt.air_leases.contains_key(&1));
    s.tick(t + sec(37));
    assert!(s.lock().rt.air_leases.is_empty());
}

#[test]
fn active_transfer_blocks_peer_hops_until_released_or_expired() {
    for release in [true, false] {
        let (s, h, t) = running("US", 0, 0);
        s.dispatch(1, &json!({"do":"touch","airActive":true}), t + sec(1));
        h.line("event: peer-channel 44");
        s.tick(t + sec(20));
        assert_eq!(s.snapshot()["channel"], 6);
        if release {
            s.dispatch(1, &json!({"do":"touch","airActive":false}), t + sec(21));
        }
        s.tick(t + sec(if release { 22 } else { 37 }));
        assert_eq!(s.snapshot()["channel"], 44);
    }
}

#[test]
fn in_process_retune_does_not_reuse_old_cumulative_stats() {
    let (s, h, t) = running("US", 0, 0);
    let old = r#"{"event":"stats","awdl":4,"tx_done":20}"#;
    h.line(old);
    h.line("event: channel 44 active");
    h.line("event: peer-channel 44");
    h.line(old);
    s.tick(t + sec(2));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 0);
    h.line(r#"{"event":"stats","awdl":5,"tx_done":21}"#);
    s.tick(t + sec(3));
    assert_eq!(saved(&h), 44);
    h.line(r#"{"event":"channel","channel":149,"state":"active"}"#);
    h.line("event: peer-channel 149");
    h.line(r#"{"event":"stats","awdl":5,"tx_done":21}"#);
    s.tick(t + sec(4));
    assert_eq!(saved(&h), 44);
}

#[test]
fn silent_cache_is_only_explored_while_searching() {
    let (s, h, t) = running("US", 149, 0);
    h.line(r#"{"event":"stats","awdl":0,"tx_done":3}"#);
    s.tick(t + sec(301));
    assert_eq!(s.snapshot()["channel"], 149);
    s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(302));
    h.line("rx: 245 frames, 0 AWDL action frames, 45 addressed to us");
    s.tick(t + sec(302));
    assert_eq!(s.snapshot()["channel"], 6);
    assert_eq!(saved(&h), 149, "ordinary silence does not disprove history");
}

#[test]
fn retuning_to_a_saved_channel_starts_a_new_silence_window() {
    let (s, h, t) = running("US", 149, 0);
    s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
    h.line("event: channel 6 active");
    s.tick(t + sec(2));
    assert_eq!(s.snapshot()["channel"], 6);

    h.line("event: channel 149 active");
    h.line(r#"{"event":"stats","awdl":0}"#);
    s.tick(t + sec(301));
    assert_eq!(s.snapshot()["channel"], 149);
    s.tick(t + sec(600));
    assert_eq!(s.snapshot()["channel"], 149);
    s.tick(t + sec(601));
    assert_eq!(s.snapshot()["channel"], 6);
    assert_eq!(saved(&h), 149);
}

fn on_44(chip: ChipKind) -> (Supervisor, Arc<MockHardwareBackend>, Instant) {
    let (s, h, t) = setup(
        ServiceConfig {
            mode: NetMode::Dedicated,
            start_channel: 44,
            ..Default::default()
        },
        chip,
    );
    h.state().no_auto_saved = true;
    s.boot();
    s.tick(t);
    assert_eq!(s.snapshot()["channel"], 44, "{chip:?}");
    h.line("ready on channel 44");
    s.tick(t + sec(1));
    (s, h, t)
}

#[test]
fn radio_counters_alone_never_substitute_for_protocol_unicast() {
    use ChipKind::*;
    for (chip, rx, tx) in [
        (
            Iwx,
            "radio: rx: 916 frames, 25 AWDL action frames (5 PSF, 20 MIF; last -39 dBm), \
             47 addressed to us, 451 data, FCS removed 437",
            "radio: tx: 170 submitted, 170 done, 0 failed; unicast: 0 resent",
        ),
        (
            QcaWcn7850,
            "radio: rx: 25 frames, 5 addressed to us, 3 AWDL action frames",
            "radio: tx: 9 submitted, 4 done, 5 failed",
        ),
        (
            Mt792x,
            "08:14:33.100 mtkradio: rx: 25 frames, 3 awdl, 2 addressed to us, 1 our own echoes, \
             ba=0/0/0/0; tx: 4 acked, 5 failed",
            "",
        ),
        (
            Mt7925,
            "[+005.024s] radio: rx: 25 frames, 3 awdl, 2 addressed to us (0% repeats); \
             tx: 9 sent, 4 acked, 5 failed, 1 refused",
            "",
        ),
        (
            Rtw89,
            "radio: rx: 25 frames (1 self, 3 AWDL action, 12 data, 7 AWDL data [1 group, \
             2 to us, 0 AWDL hardware A1 matches]), 5 addressed to us (0 hardware A1 matches) \
             (tx 9 [8 CH0 data], ok 6 [2 ACK requested, 4 no ACK], retry_fail 3, drop 0)",
            "",
        ),
        (
            Iwm,
            "radio: stats ch=44 rx=25 awdl=3 fwd=2 tx=9 ack=7 fail=2 agg_ack=8 st_txok=99",
            "",
        ),
    ] {
        let (s, h, t) = on_44(chip);
        let before = {
            let s = s.lock();
            (s.last_data, s.last_use)
        };
        h.line(rx);
        if !tx.is_empty() {
            h.line(tx);
        }
        h.unicast(17);
        h.unicast(17);
        s.tick(t + sec(2));
        assert_eq!(saved(&h), 0, "{chip:?}");
        {
            let s = s.lock();
            assert_eq!((s.last_data, s.last_use), before, "{chip:?}");
            if chip == Rtw89 {
                assert_eq!(s.rx_to_us, 2, "keep the AWDL-specific diagnostic");
            }
        }
        h.unicast(31);
        s.tick(t + sec(3));
        assert_eq!(saved(&h), 44, "{chip:?}: no further radio line");
    }
}

#[test]
fn an_old_hint_plus_broadcast_completions_is_insufficient() {
    let (s, h, t) = running("US", 0, 0);
    h.line("event: peer-channel 44");
    s.tick(t + sec(12));
    h.line("ready on channel 44");
    h.line(r#"{"event":"stats","awdl":4,"tx_done":9,"to_us":0}"#);
    s.tick(t + sec(13));
    assert_eq!(saved(&h), 0);
    h.line(r#"{"event":"stats","to_us":1}"#);
    h.line("event: peer-channel 149");
    s.tick(t + sec(14));
    assert_eq!(saved(&h), 0);
    h.line("event: peer-channel 44");
    s.tick(t + sec(15));
    assert_eq!(saved(&h), 44);
}

#[test]
fn relaunch_rejects_both_old_output_streams_and_requires_new_unicast_growth() {
    let (s, h, t) = running("US", 0, 0);
    h.line("event: peer-channel 44");
    s.tick(t + sec(2));
    h.unicast(5);
    h.unicast(6);
    h.line("event: peer-channel 44");
    let late = std::mem::take(&mut h.state().lines);
    s.tick(t + sec(12));
    h.line("ready on channel 44");
    s.tick(t + sec(13));
    h.line(r#"{"event":"stats","awdl":1,"tx_done":1}"#);
    h.unicast(1);
    h.state().lines.extend(late);
    s.tick(t + sec(14));
    assert_eq!(saved(&h), 0);
    h.unicast(2);
    s.tick(t + sec(15));
    assert_eq!(saved(&h), 44);
}

#[test]
fn only_current_protocol_progress_protects_a_passive_channel() {
    let (s, h, t) = running("US", 149, 0);
    h.line("event: channel 149 passive");
    h.line(r#"{"event":"stats","awdl":0,"tx_submitted":0,"tx_done":0}"#);
    h.unicast(17);
    h.unicast(31);
    s.tick(t + sec(2));
    s.tick(t + sec(95));
    assert_eq!(s.snapshot()["channel"], 149);
    h.unicast(1);
    s.tick(t + sec(96));
    assert_eq!(s.snapshot()["channel"], 6);
}

#[test]
fn a_retune_does_not_extend_quiet_time_with_old_actions_or_unrelated_data() {
    let (s, h, t) = running("US", 149, 0);
    s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
    h.line("event: peer-sequence 3 6,44,149");
    h.line(r#"{"event":"stats","awdl":7}"#);
    h.line("event: channel 44 active");
    s.tick(t + sec(2));
    h.line(r#"{"event":"stats","awdl":8,"to_us":35}"#);
    s.tick(t + sec(91));
    assert_eq!(s.snapshot()["channel"], 44);
    h.line(r#"{"event":"stats","awdl":8,"to_us":40}"#);
    s.tick(t + sec(92));
    assert_eq!(s.snapshot()["channel"], 149);
}

#[test]
fn protocol_unicast_still_requires_both_radio_directions_in_either_order() {
    let rx = "rx: 100 frames, 4 AWDL action frames, 0 addressed to us";
    let tx = "tx: 5 submitted, 2 done, 3 failed";
    for (first, last) in [(rx, tx), (tx, rx)] {
        let (s, h, t) = on_44(ChipKind::Iwx);
        h.unicast(17);
        h.unicast(31);
        h.line("tx: 3 submitted, 0 done, 3 failed");
        h.line(first);
        s.tick(t + sec(2));
        assert_eq!(saved(&h), 0);
        h.line(last);
        s.tick(t + sec(3));
        assert_eq!(saved(&h), 44);
    }
}

#[test]
fn retune_discards_protocol_progress_and_rebases_the_first_late_sample() {
    let (s, h, t) = on_44(ChipKind::Iwx);
    h.unicast(17);
    h.unicast(31);
    h.line("event: peer-channel 44");
    h.line("event: channel 149 active");
    h.line(r#"{"event":"stats","awdl":10,"tx_done":15}"#);
    s.tick(t + sec(2));
    h.line(r#"{"event":"stats","awdl":11,"tx_done":16}"#);
    h.unicast(38);
    s.tick(t + sec(3));
    assert_eq!(saved(&h), 0);
    assert_eq!(s.lock().last_data, t + sec(2));
    h.unicast(39);
    s.tick(t + sec(4));
    assert_eq!(saved(&h), 149);
}

#[test]
fn missing_or_invalid_protocol_fields_cannot_confirm_a_channel() {
    let (s, h, t) = on_44(ChipKind::Iwx);
    let legacy = "INFO : peers 1 | rx action 6, data 10 | tx action 8, data 9 | sync tree";
    h.awdl_line(legacy);
    h.awdl_line(&legacy.replace("data 10", "data 11"));
    h.line(r#"{"event":"stats","awdl":4,"tx_done":2,"to_us":7}"#);
    s.tick(t + sec(2));
    assert_eq!(saved(&h), 0);
    assert_eq!(s.lock().last_data, t + sec(2), "legacy activity only");
    h.unicast(5);
    h.awdl_line(&legacy.replace("data 10", "data 12"));
    h.awdl_line("INFO : peers 1 | rx action 8, data 13 | tx action 9, data 9 | unicast rx -1");
    h.line("INFO : peers 1 | rx action 6, data 14 | tx action 8, data 9 | unicast rx 6");
    s.tick(t + sec(3));
    assert_eq!(saved(&h), 0);
    assert_ne!(s.lock().last_data, t + sec(3));
    h.line("event: peer-channel 44");
    s.tick(t + sec(4));
    assert_eq!(saved(&h), 44);
}

#[test]
fn counter_rollbacks_do_not_mix_old_and_new_progress() {
    let (s, h, t) = on_44(ChipKind::Iwx);
    h.unicast(17);
    h.unicast(31);
    h.unicast(1);
    h.line(r#"{"event":"stats","awdl":5,"tx_done":4}"#);
    s.tick(t + sec(2));
    assert_eq!(saved(&h), 0);
    h.line(r#"{"event":"stats","awdl":0,"tx_done":0}"#);
    h.unicast(2);
    h.unicast(3);
    s.tick(t + sec(3));
    assert_eq!(saved(&h), 0);
    h.line(r#"{"event":"stats","awdl":1,"tx_done":1}"#);
    s.tick(t + sec(4));
    assert_eq!(saved(&h), 44);
}

#[test]
fn five_ghz_only_avoids_relaunching_on_the_same_or_cooling_channel() {
    for (country, peer, expected) in [("US", 149, 44), ("DE", 44, 44)] {
        let (s, h, t) = setup(
            ServiceConfig {
                mode: NetMode::Dedicated,
                country: country.into(),
                peer_channel: peer,
                ..Default::default()
            },
            ChipKind::Mt7925,
        );
        h.state().no_auto_saved = true;
        s.boot();
        s.tick(t);
        h.line(&format!("ready on channel {peer}"));
        h.line(r#"{"event":"stats","awdl":0,"tx_done":12}"#);
        s.tick(t + sec(1));
        let generation = h.state().generation;
        s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
        s.tick(t + sec(301));
        assert_eq!(s.snapshot()["channel"], expected);
        assert_eq!(h.state().generation == generation, peer == expected);

        // Hand-back clears the current channel. A request for 6 on this
        // backend must not map straight back to the failed 149 on reopen.
        h.line(&format!("ready on channel {expected}"));
        s.tick(t + sec(302));
        s.dispatch(1, &json!({"do":"client-quit"}), t + sec(303));
        s.tick(t + sec(303));
        assert_eq!(s.snapshot()["radio"], "off");
        assert_eq!(saved(&h), peer);
        s.dispatch(2, &json!({"do":"client-open"}), t + sec(304));
        s.tick(t + sec(304));
        assert_eq!(s.snapshot()["channel"], expected);
    }
}

#[test]
fn a_manual_trial_neither_learns_nor_recovers() {
    let (s, h, t) = running("US", 44, 0);
    s.dispatch(
        1,
        &json!({"do":"radio-trial","key":"pinChannel","on":149}),
        t + sec(1),
    );
    s.tick(t + sec(1));
    h.line("ready on channel 149");
    h.line("event: peer-channel 149");
    h.line(r#"{"event":"stats","awdl":1,"tx_done":1,"to_us":1}"#);
    s.tick(t + sec(2));
    assert_eq!(s.snapshot()["channel"], 149);
    assert_eq!(saved(&h), 44);
    assert!(!s.lock().config.peer_visits_149);
    s.on_client_disconnect_at(1, t + sec(3));
    assert_eq!(s.lock().next_trial, Some(t + sec(123)));
    s.tick(t + sec(3));
    assert_eq!(s.snapshot()["channel"], 44);
}

#[test]
fn passive_connected_recovery_requires_both_directions_to_be_idle() {
    for (rx, submitted, done) in [(0, 1, 0), (1, 0, 0), (0, 1, 1)] {
        let (s, h, t) = running("", 149, 0);
        s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(1));
        h.line("event: channel 149 passive");
        h.line(
            &json!({"event":"stats","awdl":rx,"tx_submitted":submitted,"tx_done":done}).to_string(),
        );
        s.tick(t + sec(1));
        s.tick(t + sec(65));
        assert_eq!(s.snapshot()["channel"], 149);
        s.tick(t + sec(301));
        assert_eq!(s.snapshot()["channel"], 149);
        assert_eq!(saved(&h), 149);
    }
}

#[test]
fn passive_without_a_prior_sample_needs_a_second_reading_of_nonzero_counters() {
    let (s, h, t) = running("", 149, 0);
    let stats = r#"{"event":"stats","awdl":10,"tx_submitted":47,"tx_done":45}"#;
    h.line("event: channel 149 passive");
    h.line(stats);
    s.tick(t + sec(2));
    s.tick(t + sec(33));
    assert_eq!(s.snapshot()["channel"], 149, "no evidence of idle yet");
    h.line(stats);
    s.tick(t + sec(34));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 0);
}

#[test]
fn malformed_channel_cannot_release_passive_or_corrupt_the_tuned_channel() {
    let (s, h, t) = running("US", 44, 0);
    h.line("event: channel 44 passive");
    h.line("event: channel 0 active");
    h.line(r#"{"event":"channel","channel":4294967445,"state":"active"}"#);
    s.tick(t + sec(2));
    assert_eq!(s.snapshot()["channel"], 44);
    assert!(s.lock().rt.passive.is_some());
    h.line("beacon heard on channel 44: transmitting allowed here");
    s.tick(t + sec(3));
    assert!(s.lock().rt.passive.is_none());
}

#[test]
fn stale_sequence_history_does_not_restart_idle_wifi() {
    let (s, h, t) = running("DE", 149, 0);
    h.line("event: peer-sequence 3 6,44,149");
    h.line("event: peer-channel 44");
    h.line(r#"{"event":"stats","awdl":5,"tx_done":4}"#);
    s.tick(t + sec(2));
    assert_eq!(saved(&h), 44);
    let generation = h.state().generation;
    s.tick(t + sec(601));
    assert_eq!(h.state().generation, generation);
}

#[test]
fn a_failed_probe_with_rx_but_no_tx_rolls_back() {
    let (s, h, t) = running("US", 44, 0);
    h.line("event: peer-channel 149");
    s.tick(t + sec(12));
    s.tick(t + sec(46));
    h.line("ready on channel 149");
    h.line("event: peer-channel 149");
    h.line(r#"{"event":"stats","awdl":4,"tx_done":0}"#);
    s.tick(t + sec(47));
    h.line(r#"{"event":"stats","to_us":18}"#);
    s.tick(t + sec(136));
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(saved(&h), 44);
}

#[test]
fn passive_timeout_uses_progress_since_entering_passive() {
    let (s, h, t) = running("", 149, 0);
    let stats = r#"{"event":"stats","awdl":10,"to_us":3,"tx_submitted":47,"tx_done":45}"#;
    h.line(stats);
    h.unicast(17);
    s.tick(t + sec(5));
    h.line("event: channel 149 passive");
    h.unicast(31); // The first protocol sample can include pre-passive traffic.
    s.tick(t + sec(10));
    s.tick(t + sec(41));
    assert_eq!(s.snapshot()["channel"], 149, "no new sample yet");
    h.line(stats);
    s.tick(t + sec(42));
    assert_eq!(s.snapshot()["channel"], 44);
}

#[test]
fn restarting_only_awdld_discards_queued_protocol_output_and_old_evidence() {
    let (s, h, t) = setup(
        ServiceConfig {
            start_channel: 44,
            ..Default::default()
        },
        ChipKind::Mt7925,
    );
    h.state().current = Some(WlanNetwork {
        ssid: "Home".into(),
        channel: 36,
        passphrase: Some("password".into()),
        ..Default::default()
    });
    s.boot();
    s.tick(t);
    h.line("ready on channel 44");
    h.line("client connected");
    h.line("event: wifi connected");
    s.tick(t + sec(1));
    h.unicast(3);
    h.unicast(4);
    h.line("event: peer-channel 44");
    h.line("event: peer-sequence 3 6,44,149");
    h.line("tx: 42 submitted, 0 done, 0 failed");
    s.tick(t + sec(2));
    let radio = h.state().generation;
    s.dispatch(1, &json!({"do":"mode","mode":"off"}), t + sec(3));
    s.tick(t + sec(3));
    h.line("client gone");
    s.tick(t + sec(4));
    assert_eq!(s.snapshot()["stationRetained"], true);
    h.unicast(88);
    let late = h.state().lines.pop().unwrap();
    let t = t + sec(310);
    s.dispatch(1, &json!({"do":"mode","mode":"concurrent"}), t + sec(5));
    s.tick(t + sec(5));
    s.lock().rt.ipv6_retries = 1;
    let last_data = s.lock().last_data;
    h.awdl_line("WARN : unhandled frame (-3)");
    h.awdl_line("WARN : unhandled frame (-3)");
    h.unicast(90);
    h.unicast(91);
    h.awdl_line("INFO : host interface awdl0, index 47");
    h.line("client connected");
    s.tick(t + sec(6));
    assert_eq!(s.lock().rt.unhandled_count, 1);
    assert_eq!(s.lock().last_data, last_data);
    assert_eq!(s.lock().rt.ipv6_retries, 0);
    assert_eq!(s.lock().last_awdl_heard, t + sec(6));
    assert_eq!(h.state().generation, radio);
    assert_eq!(s.snapshot()["radio"], "on");
    h.line("tx: 42 submitted, 0 done, 0 failed");
    h.line(r#"{"event":"stats","awdl":10,"tx_done":15}"#);
    h.line(r#"{"event":"stats","awdl":11,"tx_done":16}"#);
    h.unicast(5);
    h.state().lines.push(late);
    s.tick(t + sec(7));
    assert_eq!(
        h.state().generation,
        radio,
        "a fresh TX stall needs 15 seconds"
    );
    assert_eq!(saved(&h), 0);
    h.unicast(6);
    s.tick(t + sec(8));
    assert_eq!(saved(&h), 44);
}

#[test]
fn a_late_ready_cannot_learn_while_the_station_is_retained_or_switching() {
    for phase in ["queued", "switching", "retained"] {
        let (s, h, t) = running("US", 0, 0);
        // All evidence except a peer hint has arrived before the switch.
        h.line("ready on channel 44");
        h.line(r#"{"event":"stats","awdl":1,"tx_done":1}"#);
        h.line(r#"{"event":"stats","awdl":2,"tx_done":2}"#);
        s.tick(t + sec(2));
        assert!(s.lock().rt.evidence.confirmed(true));
        let heard = s.lock().last_awdl_heard;
        {
            let mut state = s.lock();
            match phase {
                "queued" => state.queue(Work::Switch(false)),
                "switching" => {
                    state.rt.switch = Some((false, 0, t));
                    state.mode_changing = true;
                }
                _ => state.switched(false, t),
            }
        }
        for line in [
            "ready on channel 44",
            "event: peer-channel 44",
            r#"{"event":"stats","awdl":3,"tx_done":3}"#,
        ] {
            s.ingest_radio_line(line, t + sec(3));
        }
        assert_eq!(s.lock().last_awdl_heard, heard, "{phase}");
        assert_eq!(s.lock().rx_awdl, 3, "diagnostics still reflect the radio");
        assert_eq!(saved(&h), 0, "{phase}");
    }
}

fn guaxe54(
    start_channel: i32,
    peer_channel: i32,
) -> (Supervisor, Arc<MockHardwareBackend>, Instant) {
    let profile = crate::card_catalog::match_active(r"USB\VID_0DB0&PID_991D").unwrap();
    let h = Arc::new(MockHardwareBackend::with_profile(profile));
    h.state().no_auto_saved = true;
    let s = Supervisor::with_backend(
        ServiceConfig {
            mode: NetMode::Dedicated,
            country: "US".into(),
            start_channel,
            peer_channel,
            ..Default::default()
        },
        &RadioPluginHost::default(),
        h.clone(),
    );
    let t = Instant::now();
    s.boot();
    s.tick(t);
    assert_eq!(s.snapshot()["channel"], start_channel);
    h.line(&format!("ready on channel {start_channel}"));
    (s, h, t)
}

fn failed_remapped_probe(peer: i32) -> (Supervisor, Arc<MockHardwareBackend>, Instant) {
    let (s, h, t) = guaxe54(44, peer);
    h.line("event: peer-channel 44");
    h.line("event: peer-channel 149");
    h.line(r#"{"event":"stats","awdl":3,"tx_done":1}"#);
    s.tick(t + sec(1));
    assert_eq!(saved(&h), peer, "the earlier 44 hint was superseded");
    s.tick(t + sec(46));
    assert_eq!(s.snapshot()["channel"], 6);
    h.line("ready on channel 6");
    h.line(r#"{"event":"stats","awdl":0,"tx_done":0}"#);
    s.tick(t + sec(47));
    let failed = t + sec(136);
    s.tick(failed);
    assert_eq!(s.snapshot()["channel"], 44);
    assert_eq!(
        s.lock().rt.retry_channel_after.get(&6),
        Some(&(failed + sec(300)))
    );
    assert!(!s.lock().rt.retry_channel_after.contains_key(&149));
    h.line("ready on channel 44");
    s.tick(failed + sec(1));
    (s, h, failed)
}

#[test]
fn a_remapped_probe_ends_on_handback_or_verified_traffic_without_saving_six() {
    for quit in [true, false] {
        let (s, h, t) = guaxe54(6, 0);
        h.line("event: peer-channel 44");
        s.tick(t + sec(12));
        assert_eq!(s.snapshot()["channel"], 44);
        h.line("ready on channel 44");
        h.line("event: peer-channel 149");
        s.tick(t + sec(13));
        s.tick(t + sec(57));
        assert_eq!(s.lock().rt.probing, Some(6));
        h.line("ready on channel 6");
        s.tick(t + sec(58));
        if quit {
            s.dispatch(1, &json!({"do":"client-quit"}), t + sec(59));
            s.tick(t + sec(59));
            s.dispatch(2, &json!({"do":"client-open"}), t + sec(60));
            s.tick(t + sec(60));
            h.line("ready on channel 6");
        } else {
            h.unicast(1);
            h.unicast(2);
            h.line(r#"{"event":"stats","awdl":2,"tx_done":2}"#);
        }
        s.tick(t + sec(61));
        assert_eq!(s.lock().rt.probing, None);
        h.line(r#"{"event":"stats","awdl":0,"tx_done":0}"#);
        s.tick(t + sec(151));
        assert_eq!(s.snapshot()["channel"], 6);
        assert!(s.lock().rt.retry_channel_after.is_empty());
        assert_eq!(saved(&h), 0);
    }
}

#[test]
fn usb_remap_uses_the_actual_target_for_cooldown_but_not_for_learning() {
    let (s, h, t) = failed_remapped_probe(0);
    let generation = h.state().generation;
    h.line("event: peer-channel 149");
    s.tick(t + sec(2));
    s.tick(t + sec(299));
    assert_eq!(h.state().generation, generation);
    s.tick(t + sec(300));
    assert_eq!(s.snapshot()["channel"], 6);
    assert_eq!(saved(&h), 0);

    // Even an unexpected in-process retune must not make a restricted
    // automatic channel eligible for persistence.
    h.line("ready on channel 6");
    s.tick(t + sec(301));
    h.line("event: channel 149 active");
    h.line("event: peer-channel 149");
    h.line(r#"{"event":"stats","awdl":4,"tx_done":2}"#);
    h.line(r#"{"event":"stats","awdl":5,"tx_done":3}"#);
    h.unicast(1);
    h.unicast(2);
    s.tick(t + sec(302));
    assert_eq!(s.snapshot()["channel"], 149);
    assert!(s.lock().rt.evidence.confirmed(false));
    assert_eq!(saved(&h), 0);
}

#[test]
fn quiet_recovery_checks_cooldown_after_the_adapter_remaps_149_to_6() {
    let (s, h, t) = failed_remapped_probe(44);
    h.line(r#"{"event":"stats","awdl":0}"#);
    s.tick(t + sec(2));
    s.dispatch(1, &json!({"do":"panel-visible","on":true}), t + sec(2));
    let generation = h.state().generation;
    // The 149 visit makes the quiet condition true at 90 s, but the
    // mapped target remains on cooldown until 300 s.
    s.tick(t + sec(90));
    s.tick(t + sec(299));
    assert_eq!(h.state().generation, generation);
    s.tick(t + sec(300));
    assert_eq!(s.snapshot()["channel"], 6);
    assert_eq!(saved(&h), 44);
}

#[test]
fn single_band_radio_does_not_restart_or_learn_for_5ghz_hints() {
    let (s, h, t) = setup(
        ServiceConfig {
            mode: NetMode::Dedicated,
            start_channel: 149,
            ..Default::default()
        },
        ChipKind::Aic8800Dc,
    );
    h.state().no_auto_saved = true;
    boot(&s, &h, t);
    assert_eq!(s.snapshot()["channel"], 6);
    let generation = h.state().generation;
    for (elapsed, ch) in [(20, 44), (60, 149)] {
        h.line(&format!("event: peer-channel {ch}"));
        h.line(r#"{"event":"stats","awdl":5,"tx_done":3}"#);
        s.tick(t + sec(elapsed));
        assert_eq!(h.state().generation, generation);
        assert_eq!(saved(&h), 0);
    }
}

#[test]
fn mt7921_concurrent_resume_needs_new_radio_and_protocol_evidence() {
    let id = r"PCI\VEN_14C3&DEV_7961&SUBSYS_46801A3B&REV_00\TEST";
    let profile = crate::card_catalog::match_active(id).unwrap();
    let h = Arc::new(MockHardwareBackend::with_profile(profile));
    h.state().instance_id = Some(id.into());
    h.state().current = Some(WlanNetwork {
        ssid: "Home".into(),
        channel: 161,
        passphrase: Some("password".into()),
        ..Default::default()
    });
    let cfg = ServiceConfig {
        start_channel: 44,
        mode: NetMode::OnDemand,
        ..Default::default()
    };
    let s = Supervisor::with_backend(cfg, &RadioPluginHost::default(), h.clone());
    let t = Instant::now();
    s.boot();
    s.tick(t);
    s.dispatch(1, &json!({"do":"mode","mode":"concurrent"}), t + sec(1));
    s.tick(t + sec(2));
    h.line("ready on channel 44");
    h.line("event: wifi connected");
    s.tick(t + sec(3));
    assert_eq!(s.snapshot()["wifi"], "connected");
    assert!(h.state().awdl);
    h.unicast(3);
    h.unicast(4);
    s.tick(t + sec(4));
    assert_eq!(s.lock().last_data, t + sec(4));
    assert_eq!(saved(&h), 0);
    h.line("event: peer-channel 44");
    h.unicast(99);
    let late = std::mem::take(&mut h.state().lines);
    s.suspend();
    s.woke(t + sec(50));
    s.tick(t + sec(51));
    s.tick(t + sec(52));
    assert_eq!(s.snapshot()["channel"], 44);
    h.line("ready on channel 44");
    h.line("event: wifi connected");
    s.tick(t + sec(53));
    assert_eq!(s.snapshot()["effectiveMode"], "concurrent");
    assert_eq!(s.snapshot()["wifi"], "connected");
    assert!(h.state().awdl);
    // Queue old lines behind a live baseline, after the new daemon starts.
    h.unicast(1);
    h.state().lines.extend(late);
    h.line(
        "mtkradio: rx: 25 frames, 3 awdl, 2 addressed to us, 1 our own echoes, \
            ba=0/0/0/0; tx: 4 acked, 0 failed",
    );
    s.tick(t + sec(54));
    assert!(s.lock().rt.evidence.confirmed(true));
    assert!(!s.lock().rt.evidence.confirmed(false));
    assert_eq!(saved(&h), 0, "ignore both pre-suspend output streams");
    h.unicast(2);
    s.tick(t + sec(55));
    assert_eq!(saved(&h), 44);
    assert!(h
        .state()
        .saved_config
        .as_ref()
        .unwrap()
        .concurrent_allowed(id));
}

#[test]
fn mediatek_channel_changes_isolate_protocol_and_radio_counters() {
    for (chip, line) in [
        (ChipKind::Mt792x, "08:14:33.100 mtkradio: channel 44 -> 149"),
        (ChipKind::Mt7925, "[+005.024s] radio: channel 44 -> 149"),
    ] {
        let (s, h, t) = on_44(chip);
        h.unicast(5);
        h.unicast(6);
        h.line(line);
        h.line("radio: channel 149 -> 44 failed");
        h.line(r#"{"event":"stats","awdl":4,"tx_done":5}"#);
        h.line(r#"{"event":"stats","awdl":5,"tx_done":6}"#);
        h.unicast(7);
        s.tick(t + sec(2));
        assert_eq!(s.snapshot()["channel"], 149);
        assert_eq!(saved(&h), 0);
        h.unicast(8);
        s.tick(t + sec(3));
        assert_eq!(saved(&h), 149);
    }
}
