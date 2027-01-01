// SPDX-License-Identifier: GPL-2.0-only
//! Dual-track parser for radio daemon output lines:
//! - NPP-Radio v1 JSON-Lines (`{"v":1,"event":"ready","channel":149}`)
//! - Legacy plain-text radio output (`ready on channel 149`, `rx: ...`, `tx: ...`)

use regex::Regex;
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RadioControlEvent {
    Ready {
        channel: Option<i32>,
    },
    Channel {
        channel: i32,
    },
    Client {
        attached: bool,
    },
    FactoryMac {
        mac: String,
    },
    Wifi {
        state: String,
    },
    Scan {
        frames: Option<i64>,
        state: Option<String>,
    },
    Stats {
        rx_frames: Option<i64>,
        rx_to_us: Option<i64>,
        rx_awdl: Option<i64>,
        tx_submitted: Option<i64>,
        tx_done: Option<i64>,
        tx_failed: Option<i64>,
    },
    Fault {
        kind: String,
        detail: String,
    },
}

/// These faults require a successful recovery probe before changing driver ownership.
/// An I/O or cleanup failure does not by itself prove that PCIe is physically offline.
pub fn requires_card_recovery(kind: &str) -> bool {
    matches!(kind, "off_bus" | "register_io" | "shutdown_cleanup")
}

pub fn normalize_radio_line(line: &str) -> &str {
    let text = match line.find("radio: ") {
        Some(idx) => &line[idx + 7..],
        None => line,
    };
    if text.starts_with("[+") {
        if let Some(close) = text.find("] ") {
            return &text[close + 2..];
        }
    }
    text
}

pub fn normalize_hex_mac(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    let hex: String = raw
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if hex.len() == 12 {
        Some(format!(
            "{}:{}:{}:{}:{}:{}",
            &hex[0..2],
            &hex[2..4],
            &hex[4..6],
            &hex[6..8],
            &hex[8..10],
            &hex[10..12]
        ))
    } else {
        None
    }
}

pub fn parse_client_attachment(text: &str) -> Option<bool> {
    if text == "client gone" || text == "awdld client disconnected" {
        return Some(false);
    }
    if text == "client connected"
        || text == "awdld client connected"
        || text.starts_with("client connected (")
    {
        return Some(true);
    }
    None
}

pub fn parse_awdl_count(text: &str) -> Option<i64> {
    if !text.starts_with("rx: ") {
        return None;
    }
    let parts: Vec<&str> = text.split_whitespace().collect();
    for i in 1..parts.len() {
        if parts[i]
            .trim_end_matches(&[',', ';'][..])
            .eq_ignore_ascii_case("AWDL")
        {
            if let Ok(n) = parts[i - 1]
                .trim_end_matches(&[',', ';'][..])
                .parse::<i64>()
            {
                return Some(n);
            }
        }
    }
    None
}

pub fn parse_radio_line(raw_line: &str) -> Vec<RadioControlEvent> {
    let mut events = Vec::new();
    let text = normalize_radio_line(raw_line).trim();
    if text.is_empty() {
        return events;
    }
    if text.starts_with('{') && try_parse_json_event(text, &mut events) {
        return events;
    }
    parse_legacy_line(text, &mut events);
    events
}

// A radio reports the actual channel, including non-social channels. Use the
// NPP-Radio manifest range here and leave peer selection to the supervisor.
fn radio_channel(n: i64) -> Option<i32> {
    i32::try_from(n).ok().filter(|ch| (1..=233).contains(ch))
}

fn try_parse_json_event(text: &str, events: &mut Vec<RadioControlEvent>) -> bool {
    let Ok(val) = serde_json::from_str::<Value>(text) else {
        return false;
    };
    let Some(obj) = val.as_object() else {
        return false;
    };
    let Some(kind) = obj.get("event").and_then(Value::as_str) else {
        return false;
    };

    let i64_opt = |k: &str| obj.get(k).and_then(Value::as_i64);
    let bool_opt = |k: &str| obj.get(k).and_then(Value::as_bool);

    match kind {
        "ready" => {
            events.push(RadioControlEvent::Ready {
                channel: i64_opt("channel").and_then(radio_channel),
            });
            if let Some(mac) = normalize_hex_mac(obj.get("mac").and_then(Value::as_str)) {
                events.push(RadioControlEvent::FactoryMac { mac });
            }
            true
        }
        "channel" => {
            if let Some(ch) = i64_opt("channel").and_then(radio_channel) {
                events.push(RadioControlEvent::Channel { channel: ch });
            }
            true
        }
        "client" => {
            if let Some(attached) = bool_opt("attached") {
                events.push(RadioControlEvent::Client { attached });
            }
            true
        }
        "mac" => {
            if let Some(mac) = normalize_hex_mac(obj.get("mac").and_then(Value::as_str)) {
                events.push(RadioControlEvent::FactoryMac { mac });
            }
            true
        }
        "wifi" => {
            if let Some(state) = obj.get("state").and_then(Value::as_str) {
                if !state.is_empty() {
                    events.push(RadioControlEvent::Wifi {
                        state: state.to_string(),
                    });
                }
            }
            true
        }
        "scan" => {
            let state = obj
                .get("state")
                .and_then(Value::as_str)
                .map(|s| s.to_ascii_lowercase());
            let frames = i64_opt("frames");
            if state.is_some() || frames.is_some() {
                events.push(RadioControlEvent::Scan { frames, state });
            }
            true
        }
        "stats" => {
            events.push(RadioControlEvent::Stats {
                rx_frames: i64_opt("rx"),
                rx_to_us: i64_opt("to_us"),
                rx_awdl: i64_opt("awdl"),
                tx_submitted: i64_opt("tx_submitted"),
                tx_done: i64_opt("tx_done"),
                tx_failed: i64_opt("tx_failed"),
            });
            true
        }
        "fault" => {
            let fault_kind = obj
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            let detail = obj
                .get("detail")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !fault_kind.is_empty() {
                events.push(RadioControlEvent::Fault {
                    kind: fault_kind,
                    detail,
                });
            }
            true
        }
        _ => true,
    }
}

fn tx_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^tx: (\d+) submitted, (\d+) done, (\d+) failed").unwrap())
}

// MediaTek and rtw89 append AWDL completions to the RX report. Ignore
// attempts (sent/tx) and leave tx_submitted unset for the stall detector.
fn awdl_tx_done(text: &str) -> Option<i64> {
    if let Some((_, tx)) = text.split_once("; tx: ") {
        let acked = tx
            .split_once(" acked, ")
            .map(|(count, _)| count)
            .or_else(|| tx.strip_suffix(" acked"))?;
        return acked.rsplit(" sent, ").next()?.parse().ok();
    }
    let (_, tx) = text.split_once("(tx ")?;
    let (_, ok) = tx.split_once(" CH0 data], ok ")?;
    ok.split_whitespace().next()?.parse().ok()
}

pub(crate) const FRAGMENTED_DMA: &str =
    "DMA memory is fragmented. Restart Windows and try again.";

fn parse_legacy_line(text: &str, events: &mut Vec<RadioControlEvent>) {
    if text.contains("register proxy I/O failed") {
        events.push(RadioControlEvent::Fault {
            kind: "register_io".into(),
            detail: text.to_string(),
        });
        return;
    }
    if text.contains("could not clear emergency close operations")
        || text.contains("could not register emergency close operations")
        || text.contains("shutdown: DMA stop could not be verified")
    {
        events.push(RadioControlEvent::Fault {
            kind: "shutdown_cleanup".into(),
            detail: text.to_string(),
        });
        return;
    }
    // #625: a missing large block alone is not fatal: the driver can use
    // individual pages. Match only the terminal allocation failure.
    if text.contains("PcieTransport: could not get ")
        && text.contains("locked 2 MiB blocks")
        && text.contains("free memory is too fragmented")
    {
        events.push(RadioControlEvent::Fault {
            kind: "bringup_failed".into(),
            detail: FRAGMENTED_DMA.into(),
        });
        return;
    }
    if text.contains("the card stopped answering on PCIe")
        || text.contains("off-bus")
        || text.contains("0xFFFFFFFF")
    {
        events.push(RadioControlEvent::Fault {
            kind: "off_bus".into(),
            detail: text.to_string(),
        });
        return;
    }

    if let Some(attached) = parse_client_attachment(text) {
        events.push(RadioControlEvent::Client { attached });
        return;
    }

    if let Some(rest) = text.strip_prefix("ready on channel ") {
        let ch = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.trim_end_matches(&[',', ';', '.'][..]).parse().ok())
            .and_then(radio_channel);
        events.push(RadioControlEvent::Ready { channel: ch });
        return;
    }

    // MediaTek reports an in-process AWDL retune as "channel <old> -> <new>".
    if let Some((from, to)) = text
        .strip_prefix("channel ")
        .and_then(|s| s.split_once(" -> "))
    {
        let channel = to.parse().ok().and_then(radio_channel);
        if let (Ok(_), Some(channel)) = (from.parse::<u8>(), channel) {
            events.push(RadioControlEvent::Channel { channel });
            return;
        }
    }

    if let Some(detail) = text.strip_prefix("bring-up failed: ") {
        events.push(RadioControlEvent::Fault {
            kind: "bringup_failed".into(),
            detail: detail.to_string(),
        });
        return;
    }

    if text.starts_with("firmware/DMA error:") {
        events.push(RadioControlEvent::Fault {
            kind: "early_firmware".into(),
            detail: text.to_string(),
        });
        return;
    }

    // "wifi: connected, 1352 packets in, ..." is the periodic statistics line, not a
    // state: the state comes as "event: wifi <state>" (or the JSON "wifi" event).

    if let Some(rest) = text.strip_prefix("scan: ") {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        if parts.len() >= 2 && parts[1].trim_end_matches(',') == "frames" {
            if let Ok(n) = parts[0].parse::<i64>() {
                events.push(RadioControlEvent::Scan {
                    frames: Some(n),
                    state: None,
                });
                return;
            }
        }
    }
    if text == "scan done" || text.starts_with("scan done ") {
        events.push(RadioControlEvent::Scan {
            frames: None,
            state: Some("done".into()),
        });
        return;
    }

    if let Some(caps) = tx_regex().captures(text) {
        let sub = caps[1].parse::<i64>().ok();
        let done = caps[2].parse::<i64>().ok();
        let fail = caps[3].parse::<i64>().ok();
        events.push(RadioControlEvent::Stats {
            rx_frames: None,
            rx_to_us: None,
            rx_awdl: None,
            tx_submitted: sub,
            tx_done: done,
            tx_failed: fail,
        });
        return;
    }

    // iwmradio mixes AWDL and station statistics. Match the standalone
    // ack= field and ignore agg_ack= and st_txok=.
    if let Some(rest) = text.strip_prefix("stats ch=") {
        let count = |key: &str| {
            rest.split_whitespace()
                .find_map(|field| field.strip_prefix(key)?.parse::<i64>().ok())
        };
        if let Some(awdl) = count("awdl=") {
            events.push(RadioControlEvent::Stats {
                rx_frames: None,
                rx_to_us: None,
                rx_awdl: Some(awdl),
                tx_submitted: None,
                tx_done: count("ack="),
                tx_failed: None,
            });
        }
        return;
    }

    if let Some(rest) = text.strip_prefix("rx: ") {
        let parts: Vec<&str> = rest.split_whitespace().collect();
        let rx_frames = if parts.len() >= 2 && parts[1].trim_end_matches(',') == "frames" {
            parts[0].parse::<i64>().ok()
        } else {
            None
        };
        // Prefer rtw89's AWDL-specific diagnostic over its all-BSSID total.
        let rx_to_us = if let Some((_, data)) = rest.split_once(" AWDL data [") {
            data.split_once(" group, ")
                .and_then(|(_, counts)| counts.split_once(" to us, "))
                .and_then(|(n, _)| n.parse().ok())
        } else {
            parts
                .iter()
                .position(|&p| p == "addressed")
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| parts[i].parse::<i64>().ok())
        };
        let rx_awdl = parse_awdl_count(text);
        if rx_frames.is_some() || rx_to_us.is_some() || rx_awdl.is_some() {
            events.push(RadioControlEvent::Stats {
                rx_frames,
                rx_to_us,
                rx_awdl,
                tx_submitted: None,
                tx_done: rx_awdl.and_then(|_| awdl_tx_done(text)),
                tx_failed: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mtk_io_and_cleanup_faults_require_recovery_without_claiming_off_bus() {
        for (line, expected) in [
            ("bring-up failed: register proxy I/O failed (Windows error 31)", "register_io"),
            ("bring-up failed: register proxy I/O failed: register mapping is unreadable (L1=0xffffffff)", "register_io"),
            ("bring-up failed: register proxy I/O failed: invalid WFSYS reset register 0xdeadfeed", "register_io"),
            ("shutdown: could not clear emergency close operations (Windows error 31)", "shutdown_cleanup"),
            ("shutdown: DMA stop could not be verified", "shutdown_cleanup"),
            ("bring-up failed: could not register emergency close operations (Windows error 31)", "shutdown_cleanup"),
        ] {
            let events = parse_radio_line(line);
            assert!(matches!(events.as_slice(), [RadioControlEvent::Fault { kind, .. }] if kind == expected && requires_card_recovery(kind)));
        }
        assert!(!requires_card_recovery("bringup_failed"));
        assert!(parse_radio_line("card check: PCIe_PM=0xffffffff LPCTL=0xffffffff WFSYS_RST=0xffffffff proxy_error=31").is_empty());
    }

    #[test]
    fn parses_npp_radio_v1_json_events() {
        let evs = parse_radio_line(
            r#"radio: [+1.2s] {"v":1,"event":"ready","channel":149,"mac":"aa:bb:cc:dd:ee:ff"}"#,
        );
        assert_eq!(evs.len(), 2);
        assert_eq!(evs[0], RadioControlEvent::Ready { channel: Some(149) });
        assert_eq!(
            evs[1],
            RadioControlEvent::FactoryMac {
                mac: "aa:bb:cc:dd:ee:ff".into()
            }
        );

        let stats = parse_radio_line(
            r#"{"v":1,"event":"stats","rx":120,"awdl":45,"to_us":12,"tx_submitted":80,"tx_done":78,"tx_failed":2}"#,
        );
        assert_eq!(
            stats,
            vec![RadioControlEvent::Stats {
                rx_frames: Some(120),
                rx_to_us: Some(12),
                rx_awdl: Some(45),
                tx_submitted: Some(80),
                tx_done: Some(78),
                tx_failed: Some(2),
            }]
        );
    }

    #[test]
    fn parses_legacy_plain_text_lines() {
        assert_eq!(
            parse_radio_line("radio: [+0.5s] ready on channel 44"),
            vec![RadioControlEvent::Ready { channel: Some(44) }]
        );
        assert_eq!(
            parse_radio_line("client connected (shm)"),
            vec![RadioControlEvent::Client { attached: true }]
        );
        assert_eq!(
            parse_radio_line("client gone"),
            vec![RadioControlEvent::Client { attached: false }]
        );
        assert_eq!(
            parse_radio_line("rx: 500 frames, 12 addressed to us, 90 AWDL action frames"),
            vec![RadioControlEvent::Stats {
                rx_frames: Some(500),
                rx_to_us: Some(12),
                rx_awdl: Some(90),
                tx_submitted: None,
                tx_done: None,
                tx_failed: None,
            }]
        );
        assert_eq!(
            parse_radio_line("tx: 100 submitted, 95 done, 5 failed"),
            vec![RadioControlEvent::Stats {
                rx_frames: None,
                rx_to_us: None,
                rx_awdl: None,
                tx_submitted: Some(100),
                tx_done: Some(95),
                tx_failed: Some(5),
            }]
        );
    }

    #[test]
    fn reported_channels_follow_radio_capabilities_without_integer_wraparound() {
        for (ch, expected) in [
            (1, Some(1)),
            (36, Some(36)),
            (233, Some(233)),
            (-1, None),
            (0, None),
            (234, None),
            (4_294_967_340_i64, None), // would wrap to 44
        ] {
            for line in [
                format!(r#"{{"event":"channel","channel":{ch}}}"#),
                format!("channel 44 -> {ch}"),
            ] {
                let events = parse_radio_line(&line);
                match expected {
                    Some(channel) => assert_eq!(events, [RadioControlEvent::Channel { channel }]),
                    None => assert!(events.is_empty(), "{line}"),
                }
            }
            for line in [
                format!(r#"{{"event":"ready","channel":{ch}}}"#),
                format!("ready on channel {ch}, waiting for a client"),
            ] {
                assert_eq!(
                    parse_radio_line(&line),
                    [RadioControlEvent::Ready { channel: expected }]
                );
            }
        }
    }

    #[test]
    fn parses_only_successful_awdl_completions_from_combined_reports() {
        for (line, expected) in [
            (
                "08:14:33.100 mtkradio: rx: 25 frames, 3 awdl, 2 addressed to us, 1 our own echoes, \
                 ba=0/0/0/0; tx: 4 acked, 5 failed",
                Some(4),
            ),
            (
                "[+005.024s] radio: rx: 25 frames, 3 awdl, 2 addressed to us (0% repeats); \
                 tx: 9 sent, 0 acked, 9 failed, 1 refused",
                Some(0),
            ),
            (
                "radio: rx: 25 frames (1 self, 3 AWDL action, 12 data, 7 AWDL data [1 group, \
                 2 to us, 0 AWDL hardware A1 matches]), 2 addressed to us (0 hardware A1 matches) \
                 (tx 9 [8 CH0 data], ok 6 [2 ACK requested, 4 no ACK], retry_fail 3, drop 0)",
                Some(6),
            ),
            (
                "radio: stats ch=44 rx=25 awdl=3 fwd=2 tx=9 ack=7 fail=2 agg_ack=8 st_txok=99",
                Some(7),
            ),
            (
                "stats ch=149 rx=25 awdl=3 fwd=2 tx=9 fail=9 agg_ack=8 st_txok=99",
                None,
            ),
            (
                "rx: 25 frames, 3 awdl, 2 addressed to us; tx: 9 sent, 9 failed",
                None,
            ),
            ("rx: 25 frames, 3 awdl; tx: 4 acked", Some(4)),
            ("rx: 25 frames, 3 awdl; tx: 9 sent, 0 acked", Some(0)),
            ("rx: 25 frames, 3 awdl; tx: 9 sent, 4 acked_late", None),
        ] {
            let events = parse_radio_line(line);
            assert!(
                matches!(
                    events.as_slice(),
                    [RadioControlEvent::Stats {
                        rx_awdl: Some(3),
                        tx_submitted: None,
                        tx_done,
                        ..
                    }] if *tx_done == expected
                ),
                "{line}: {events:?}"
            );
        }
    }

    #[test]
    fn wifi_statistics_line_is_not_a_state() {
        for line in [
            "radio: 08:14:33.100 radio: wifi: connected, 1352 packets in, 1450 out; frames to the AP 1457 submitted",
            "wifi: connected, 1352 packets in, 1450 out; frames to the AP 1457 sent, 1456 acked",
            "wifi: joining, 0 packets in, 0 out; frames to the AP 0 submitted",
        ] {
            assert_eq!(parse_radio_line(line), vec![], "{line}");
        }
    }
}
