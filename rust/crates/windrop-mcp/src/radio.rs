// SPDX-License-Identifier: GPL-2.0-only
//! Fixed radio counters and recovery transitions, independent of the error rollup.
//! Store no text from the radio or peer, including recovery error details.
use serde_json::{json, Value};
use std::collections::VecDeque;

const HOUR: u64 = 3_600_000;
const COUNTERS: &[&str] = &["rx", "tx", "sta", "awdl"];
const TRANSITIONS: &[&str] = &[
    "ready",
    "rx_rearm",
    "rx_reset",
    "rx_recovered",
    "rx_recovery_failed",
    "rx_ba_enabled",
    "rx_ba_disabled",
    "awdl_add_peer",
    "awdl_remove_peer",
    "peer",
    "peer_gone",
    "looking",
    "unwilling",
    "discover_timeout",
    "discover_local_block",
    "discover_refused",
    "discover_unanswered",
    "beacon_no_answer",
    "beacon_repulse",
    "airdrop_started",
    "airdrop_stopped",
    "airdrop_start_failed",
];
const FIELDS: &[&str] = &[
    "peers",
    "rx_action",
    "joined",
    "tx_action",
    "tx_data",
    "unicast_rx",
    "on",
    "beacon",
    "waiting",
    "count",
    "channel",
    "quiet_s",
    "busy",
    "rx_total",
    "rx_awdl",
    "rx_to_us",
    "rx_self",
    "ba_duplicates",
    "ba_timeouts",
    "ba_reordered",
    "ba_resyncs",
    "ba_late",
    "reasm_ring_drops",
    "reasm_split_overwrites",
    "tid",
    "window",
    "amsdu",
    "psf",
    "mif",
    "last_dbm",
    "rx_data",
    "awdl_data",
    "awdl_data_to_us",
    "tx_sent",
    "tx_acked",
    "tx_done",
    "tx_failed",
    "tx_refused",
    "tx_retry_failed",
    "resent",
    "given_up",
    "missing_status",
    "packets_in",
    "packets_out",
    "ap_sent",
    "ap_acked",
    "ap_failed",
    "ap_held",
    "ap_dropped",
    "ap_rx",
    "bad_mic",
    "without_key",
    "replayed",
    "tap_writes",
    "tap_drops",
    "tap_failed",
    "tap_queue_max",
    "tap_write_avg_us",
    "tap_write_max_us",
    "ap_retries",
    "ap_rts_failed",
    "sta_ring_full",
    "sta_ring_queued",
    "sta_pause_drops",
    "sta_tx_wait_queued",
    "sta_tx_wait_dropped",
];

struct Point {
    at: u64,
    kind: &'static str,
    fields: Vec<(&'static str, i64)>,
}
impl Point {
    fn new(at: u64, kind: &'static str) -> Self {
        Self {
            at,
            kind,
            fields: Vec::new(),
        }
    }

    fn put(&mut self, key: &'static str, value: Option<i64>) {
        if let Some(n) = value {
            self.fields.push((key, n));
        }
    }

    fn value(&self, now: u64) -> Value {
        let mut v = json!({"unix_ms":self.at, "age_s":-(((now-self.at)/1000) as i64),
                           "kind": self.kind});
        for &(key, n) in &self.fields {
            v[key] = json!(n);
        }
        v
    }
}

// Only decimal tokens next to known labels. Never substitute zero for absent counters.
fn number(s: &str) -> Option<i64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}
fn before(s: &str, label: &str) -> Option<i64> {
    let (left, _) = s.split_once(label)?;
    number(left.rsplit([' ', '(', '[']).next()?)
}
fn after(s: &str, label: &str) -> Option<i64> {
    number(
        s.split_once(label)?
            .1
            .split([' ', ',', ';', ')', ']'])
            .next()?,
    )
}
fn channel(s: &str, label: &str) -> Option<i64> {
    after(s, label).filter(|n| (1..=233).contains(n))
}

pub fn recovery_kind(s: &str) -> Option<&'static str> {
    let (_, tail) = s.split_once("rx-stall stage-")?;
    if tail.starts_with("1: 0 frames for ") {
        Some("rx_rearm")
    } else if tail.starts_with("2: still 0 frames ") {
        Some("rx_reset")
    } else if tail.starts_with("2: recovered cleanly on ch ") {
        Some("rx_recovered")
    } else if tail.starts_with("2: recovery failed") {
        Some("rx_recovery_failed")
    } else {
        None
    }
}

fn tx(p: &mut Point, s: &str) {
    p.put(
        "tx_sent",
        before(s, " submitted").or_else(|| before(s, " sent,")),
    );
    p.put("tx_acked", before(s, " acked"));
    p.put("tx_done", before(s, " done"));
    p.put("tx_failed", before(s, " failed"));
    p.put("tx_refused", before(s, " refused"));
    p.put("resent", before(s, " resent"));
    p.put("given_up", before(s, " given up"));
    p.put("waiting", before(s, " waiting"));
    p.put("missing_status", before(s, " missing tx status"));
}

fn parse(at: u64, line: &str) -> Option<Point> {
    if line.contains("awdld: ") {
        return awdl(at, line);
    }
    if ![
        "rx: ",
        "tx: ",
        "wifi: ",
        "rx-stall stage-",
        "ready on channel ",
        "HW RX BA ",
    ]
    .iter()
    .any(|tag| line.contains(*tag))
    {
        return None;
    }
    // e.g. "radio: 08:14:33.100 mtkradio: ..." or "radio: [+5.00] ...".
    let tail = line.rsplit_once("radio: ").map_or(line, |(_, s)| s);
    let s = if tail.starts_with("[+") {
        tail.split_once("] ")?.1
    } else {
        tail
    };
    let lower = s.to_ascii_lowercase();
    let s = lower.as_str();
    if let Some(kind) = recovery_kind(s) {
        let mut p = Point::new(at, kind);
        if kind == "rx_rearm" || kind == "rx_reset" {
            p.put(
                "quiet_s",
                s.split_once("frames ")
                    .and_then(|(_, part)| before(part, "s "))
                    .filter(|n| *n <= 3600),
            );
        }
        if kind == "rx_rearm" {
            if s.contains("(busy ch ") {
                p.put("busy", Some(1));
            }
            if s.contains("(quiet ch ") {
                p.put("busy", Some(0));
            }
        }
        if kind == "rx_rearm" || kind == "rx_recovered" {
            p.put("channel", channel(s, " ch "));
        }
        return Some(p);
    }
    if s.starts_with("ready on channel ") {
        let mut p = Point::new(at, "ready");
        p.put("channel", Some(channel(s, "ready on channel ")?));
        return Some(p);
    }
    if let Some(ba) = s.strip_prefix("hw rx ba ") {
        let kind = match ba.split_once(' ')?.0 {
            "enabled" => "rx_ba_enabled",
            "disabled" => "rx_ba_disabled",
            _ => return None,
        };
        let mut p = Point::new(at, kind);
        p.put("tid", after(ba, " tid=").filter(|n| *n < 8));
        p.put("window", after(ba, " win=").filter(|n| *n <= 64));
        p.put("amsdu", after(ba, " amsdu=").filter(|n| *n <= 1));
        return Some(p);
    }
    if let Some(rx) = s.strip_prefix("rx: ") {
        let mut p = Point::new(at, "rx");
        p.put("rx_total", Some(number(rx.split_once(" frames")?.0)?));
        p.put("rx_awdl", before(rx, " awdl"));
        p.put("rx_to_us", before(rx, " addressed to us"));
        p.put(
            "rx_self",
            before(rx, " our own echoes").or_else(|| before(rx, " self,")),
        );
        if let Some((_, stats)) = rx.split_once(" our own echoes, ba=") {
            let mut words = stats.split([' ', ';']);
            let mut values = words.next()?.split('/');
            for key in ["ba_duplicates", "ba_timeouts", "ba_reordered", "ba_resyncs"] {
                p.put(key, values.next().and_then(number));
            }
            for word in words {
                if let Some(pair) = word.strip_prefix("reasm=").and_then(|s| s.split_once('/')) {
                    p.put("reasm_ring_drops", number(pair.0));
                    p.put("reasm_split_overwrites", number(pair.1));
                }
            }
            p.put("ba_late", after(stats, " late="));
        }
        p.put("psf", before(rx, " psf"));
        p.put("mif", before(rx, " mif;"));
        if let Some((_, rssi)) = rx.split_once("; last ") {
            p.put(
                "last_dbm",
                rssi.split_once(" dbm)")
                    .and_then(|(n, _)| n.parse::<i64>().ok())
                    .filter(|n| (-127..=0).contains(n)),
            );
        }
        p.put("rx_data", before(rx, " data"));
        p.put("awdl_data", before(rx, " awdl data ["));
        p.put(
            "awdl_data_to_us",
            rx.split_once(" awdl data [")
                .and_then(|(_, r)| before(r, " to us,")),
        );
        if let Some((_, stats)) = rx.split_once("; tx: ") {
            tx(&mut p, stats);
        } else if let Some((_, stats)) = rx.split_once("(tx ") {
            p.put("tx_sent", number(stats.split_once(' ')?.0));
            p.put("tx_done", after(stats, ", ok "));
            p.put("tx_retry_failed", after(stats, "retry_fail "));
        }
        return Some(p);
    }
    if let Some(stats) = s.strip_prefix("tx: ") {
        let mut p = Point::new(at, "tx");
        tx(&mut p, stats);
        return (!p.fields.is_empty()).then_some(p);
    }
    if let Some(sta) = s.strip_prefix("wifi: ") {
        let (counts, stats) = sta.split_once("; frames to the ap ")?;
        // Keep TX wait drops and TAP write failures out of the AP counters.
        let (ap, tap_stats) = stats.split_once("; tap writes ").unwrap_or((stats, ""));
        let mut p = Point::new(at, "sta");
        p.put("packets_in", Some(before(counts, " packets in")?));
        p.put("packets_out", before(counts, " out"));
        p.put("ap_sent", number(ap.split_once(' ')?.0));
        p.put(
            "ap_acked",
            before(ap, " acked").or_else(|| before(ap, " acknowledged")),
        );
        p.put(
            "ap_failed",
            before(ap, " failed").or_else(|| before(ap, " not (txba")),
        );
        p.put("ap_held", before(ap, " held"));
        p.put("ap_dropped", before(ap, " dropped"));
        p.put("ap_rx", after(ap, "from the ap "));
        p.put("bad_mic", before(ap, " bad mic"));
        p.put("without_key", before(ap, " without key"));
        p.put("replayed", before(ap, " replayed"));
        // Intel logs several independent sections with repeated labels such
        // as "max" and "queued". Never borrow a value from a later section.
        let mut sections = tap_stats.split("; ");
        if let Some(tap) = sections.next() {
            p.put("tap_writes", number(tap.split(',').next()?));
            p.put("tap_queue_max", after(tap, "queue max "));
            p.put("tap_drops", after(tap, "drops "));
            p.put("tap_failed", after(tap, "failed "));
            p.put("tap_write_avg_us", after(tap, "write avg "));
            p.put("tap_write_max_us", after(tap, " us, max "));
        }
        for section in sections {
            if section.starts_with("air ") {
                p.put("ap_retries", after(section, "retries "));
                p.put("ap_rts_failed", after(section, "rts fails "));
            } else if section.starts_with("ring full ") {
                p.put("sta_ring_full", after(section, "ring full "));
                p.put("sta_ring_queued", after(section, "queued "));
                p.put("sta_pause_drops", after(section, "paused drops "));
            } else if let Some(wait) = section.strip_prefix("tx wait ") {
                p.put("sta_tx_wait_queued", before(wait, " queued"));
                p.put("sta_tx_wait_dropped", before(wait, " dropped"));
            }
        }
        return Some(p);
    }
    None
}

fn awdl(at: u64, line: &str) -> Option<Point> {
    let (_, body) = line.split_once("awdld: ")?;
    if body.contains("add peer ") {
        return Some(Point::new(at, "awdl_add_peer"));
    }
    if body.contains("remove peer ") {
        return Some(Point::new(at, "awdl_remove_peer"));
    }
    let (left, rx) = body.split_once(" | rx action ")?;
    let mut p = Point::new(at, "awdl");
    p.put("peers", Some(after(left, "peers ")?));
    p.put("rx_action", number(rx.split(',').next()?));
    p.put("rx_data", after(rx, ", data "));
    p.put("joined", before(rx, " joined)"));
    if let Some((_, tx)) = rx.split_once("| tx action ") {
        p.put("tx_action", number(tx.split(',').next()?));
        p.put("tx_data", after(tx, ", data "));
    }
    p.put("unicast_rx", after(rx, "| unicast rx "));
    Some(p)
}

// Inspect only the error detail, not numbers in the receiver address.
// looking.rs appends "this PC refused..." for local PermissionDenied.
pub fn discover_kind(line: &str) -> Option<&'static str> {
    let (_, detail) = line.split_once("does not answer yet:")?;
    let detail = detail.to_ascii_lowercase();
    let code = |n: &str| {
        detail
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|x| x == n)
    };
    Some(
        if code("10013") || detail.contains("this pc refused the connection itself") {
            "discover_local_block"
        } else if code("10061") || detail.contains("connection refused") {
            "discover_refused"
        } else if code("10060") || detail.contains("timed out") {
            "discover_timeout"
        } else {
            "discover_unanswered"
        },
    )
}

fn discovery(at: u64, event: &str, data: &Value, line: &str) -> Option<Point> {
    let kind = match event {
        "protocol.started" => "airdrop_started",
        "protocol.stopped" => "airdrop_stopped",
        "protocol.failed" => "airdrop_start_failed",
        "protocol.event" => match data["event"].as_str()? {
            "peer" => "peer",
            "peer_gone" => "peer_gone",
            "unwilling" => "unwilling",
            "looking" => "looking",
            _ => return None,
        },
        "protocol.log" if line.contains("does not answer yet:") => discover_kind(line)?,
        "protocol.log" if line.contains("Bluetooth beacon re-pulsed") => {
            if line.contains("(no_answer)") {
                "beacon_no_answer"
            } else {
                "beacon_repulse"
            }
        }
        _ => return None,
    };
    let mut p = Point::new(at, kind);
    if kind == "looking" {
        for key in ["on", "beacon", "waiting"] {
            p.put(key, data[key].as_bool().map(i64::from));
        }
    } else if kind == "unwilling" {
        p.put(
            "count",
            data["count"].as_u64().and_then(|n| i64::try_from(n).ok()),
        );
    }
    Some(p)
}

// A flood of periodic counters cannot evict a recovery result, or vice versa.
#[derive(Default)]
struct Ring {
    rows: VecDeque<Point>,
    evicted: Option<u64>,
}
impl Ring {
    fn push(&mut self, point: Point, cap: usize) {
        let start = point.at.saturating_sub(HOUR);
        while self.rows.front().is_some_and(|p| p.at < start) {
            self.rows.pop_front();
        }
        if self.rows.len() >= cap {
            self.evicted = self.rows.pop_front().map(|p| p.at);
        }
        self.rows.push_back(point);
    }
}

#[derive(Default)]
pub struct Evidence {
    samples: Ring,
    transitions: Ring,
    discovery: Ring,
}

impl Evidence {
    pub fn service(&mut self, at: u64, line: &str) {
        if let Some(p) = parse(at, line) {
            if COUNTERS.contains(&p.kind) {
                self.samples.push(p, 4500);
            } else if p.kind.starts_with("awdl_") {
                self.discovery.push(p, 256);
            } else {
                self.transitions.push(p, 256);
            }
        }
    }

    pub fn airdrop(&mut self, at: u64, event: &str, data: &Value, line: &str) {
        if let Some(p) = discovery(at, event, data, line) {
            if p.kind.starts_with("airdrop_") {
                self.transitions.push(p, 256);
            } else {
                self.discovery.push(p, 256);
            }
        }
    }

    pub fn snapshot(&self, at: u64) -> Value {
        let range = at.saturating_sub(HOUR)..=at;
        let recent = |p: &&Point| range.contains(&p.at);
        let events: Vec<_> = self.transitions.rows.iter().filter(recent).collect();
        let discovery: Vec<_> = self.discovery.rows.iter().filter(recent).collect();
        let samples: Vec<_> = self.samples.rows.iter().filter(recent).collect();
        let truncated = [&self.transitions, &self.samples, &self.discovery]
            .iter()
            .any(|ring| ring.evicted.is_some_and(|t| range.contains(&t)));

        // Keep transitions, then both sides of recovery and finally the most recent
        // samples. Bound the encoded contribution to the 256 KiB diagnostic reply.
        let mut rows = Vec::new();
        let mut left = 60 * 1024usize;
        let mut add = |p: &Point| {
            let row = p.value(at);
            let size = row.to_string().len() + 2;
            if size > left {
                return false;
            }
            left -= size;
            rows.push(row);
            true
        };
        for p in events.iter().rev() {
            if !add(p) {
                break;
            }
        }
        let mut included_discovery = 0;
        for p in discovery.iter().rev().take(128) {
            if !add(p) {
                break;
            }
            included_discovery += 1;
        }
        // Periodic RX, TX and station snapshots are normally emitted together.
        let mut near = vec![false; samples.len()];
        for e in events.iter().chain(
            discovery
                .iter()
                .filter(|p| matches!(p.kind, "peer" | "peer_gone" | "awdl_remove_peer")),
        ) {
            let i = samples.partition_point(|p| p.at < e.at);
            let end = (i + 6).min(samples.len());
            near[i.saturating_sub(6)..end].fill(true);
        }
        let mut included = 0;
        let recent_start = near.len().saturating_sub(24);
        near[recent_start..].fill(true);
        for priority in [true, false] {
            for (p, _) in samples
                .iter()
                .zip(&near)
                .rev()
                .filter(|(_, n)| **n == priority)
            {
                if !add(p) {
                    break;
                }
                included += 1;
            }
        }
        rows.reverse();
        rows.sort_by_key(|p| p["unix_ms"].as_u64());
        json!({"requested_s":3600,"capacity_truncated":truncated,
               "samples_omitted":samples.len()-included,
               "transitions_omitted":events.len()-(rows.len()-included-included_discovery),
               "discovery_omitted":discovery.len()-included_discovery,
               "timeline":rows})
    }
}

// Report generation may also be called with a previously captured snapshot.
pub(crate) fn report_rows(data: &Value) -> Vec<Value> {
    data["timeline"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            let kind = p["kind"].as_str()?;
            if !COUNTERS.contains(&kind) && !TRANSITIONS.contains(&kind) {
                return None;
            }
            let at = p["unix_ms"].as_u64()?;
            let mut row = json!({"kind":kind,"unix_ms":at});
            for &key in FIELDS.iter().chain(["age_s"].iter()) {
                if let Some(n) = p[key].as_i64() {
                    row[key] = json!(n);
                }
            }
            Some(row)
        })
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connac2_rx_aggregation_has_counters_but_no_peer() {
        let mut r = Evidence::default();
        r.service(10, "radio: 10:00:00.000 mtkradio: HW RX BA enabled wcid=1 peer=private tid=0 ssn=123 win=64 amsdu=1");
        r.service(20, "radio: rx: 388 frames, 90 awdl, 28 addressed to us, 3 our own echoes, ba=1/2/3/4 reasm=5/6 rxv0=0x12345678 late=7; tx: 40 acked, 1 failed");
        r.service(
            30,
            "radio: HW RX BA disabled wcid=1 peer=private tid=0 ssn=0 win=0 amsdu=0",
        );
        let snap = r.snapshot(50);
        let rows = report_rows(&snap);
        assert_eq!(rows[0]["kind"], "rx_ba_enabled");
        assert_eq!(rows[0]["window"], 64);
        assert_eq!(rows[0]["amsdu"], 1);
        for (i, key) in [
            "ba_duplicates",
            "ba_timeouts",
            "ba_reordered",
            "ba_resyncs",
            "reasm_ring_drops",
            "reasm_split_overwrites",
            "ba_late",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(rows[1][*key], i + 1);
        }
        assert_eq!(rows[2]["kind"], "rx_ba_disabled");
        assert!(!snap.to_string().contains("private"));
        assert!(!snap.to_string().contains("12345678"));
    }

    #[test]
    fn mt7922_stages_survive_a_counter_flood() {
        let mut r = Evidence::default();
        let rx = "radio: 17:42:22.605 mtkradio: rx: 704 frames, 91 awdl, 12 addressed to us, 3 our own echoes, ba=1/0/0/0; tx: 45 acked, 7 failed";
        for (t, line) in [
            (900, "radio: ready on channel 149, waiting for a client"),
            (1000, rx),
            (11000, "radio: rx-stall stage-1: 0 frames for 10s (quiet ch 149); re-arming RX path"),
            (19000, "radio: rx-stall stage-2: still 0 frames 8s after re-arm; running in-process WFSYS recovery"),
            (19300, "radio: rx-stall stage-2: recovered cleanly on ch 149"),
            (19400, rx),
            (23000, "radio: rx-stall stage-2: recovery failed (private-file)"),
        ] {
            r.service(t, line);
        }
        for n in 0..720 {
            r.service(24000 + n * 4000, rx);
        }
        let snap = r.snapshot(3_000_000);
        assert!(snap.to_string().len() < 64 * 1024);
        assert!(snap["samples_omitted"].as_u64().unwrap() > 0);
        assert_eq!(snap["transitions_omitted"], 0);
        assert!(!snap.to_string().contains("private"));
        let rows = report_rows(&snap);
        assert_eq!(rows[0]["channel"], 149);
        assert_eq!(rows[1]["rx_total"], 704);
        assert_eq!(rows[1]["rx_self"], 3);
        assert_eq!(rows[1]["rx_awdl"], 91);
        assert_eq!(rows[1]["rx_to_us"], 12);
        assert_eq!(rows[1]["tx_acked"], 45);
        assert_eq!(rows[1]["tx_failed"], 7);
        assert_eq!(rows[2]["kind"], "rx_rearm");
        assert_eq!(rows[2]["quiet_s"], 10);
        assert_eq!(rows[2]["busy"], 0);
        assert_eq!(rows[3]["quiet_s"], 8);
        assert_eq!(rows[4]["kind"], "rx_recovered");
        assert_eq!(rows[5]["kind"], "rx");
        assert_eq!(rows[6]["kind"], "rx_recovery_failed");
        assert_eq!(rows.last().unwrap()["unix_ms"], 24000 + 719 * 4000);
        assert!(report_rows(&r.snapshot(7_000_000)).is_empty());
    }

    #[test]
    fn intel_qca_realtek_and_station_metrics_keep_distinct_units() {
        let row = |line| parse(0, line).unwrap().value(0);
        let r = row("radio: [+5.00] rx: 500 frames, 90 AWDL action frames (80 PSF, 10 MIF; last -50 dBm), 12 addressed to us, 0 data");
        assert_eq!(r["psf"], 80);
        assert_eq!(r["mif"], 10);
        assert_eq!(r["last_dbm"], -50);
        assert_eq!(r["rx_data"], 0);
        assert!(r.get("tx_acked").is_none());
        let r = row("radio: tx: 125 submitted, 122 done, 3 failed; unicast: 2 resent, 1 given up, 0 waiting");
        assert_eq!(r["tx_done"], 122);
        assert_eq!(r["given_up"], 1);
        let r = row("radio: rx: 500 frames, 12 addressed to us, 90 AWDL action frames");
        assert_eq!(r["rx_awdl"], 90);
        let r = row("radio: rx: 25 frames (1 self, 9 AWDL action, 6 data, 4 AWDL data [1 group, 3 to us, 3 AWDL hardware A1 matches]), 5 addressed to us (tx 11 [5 CH0 data], ok 10 [10 ACK requested, 0 no ACK], retry_fail 1, drop 0)");
        assert_eq!(r["awdl_data_to_us"], 3);
        assert_eq!(r["tx_retry_failed"], 1);
        let r = row("radio: wifi: connected, 8 packets in, 9 out; frames to the AP 9 submitted, 8 acknowledged, 1 not (txBA firmware, BAs 0); from the AP 8 data frames; TAP writes 7, queue max 2, drops 0, failed 1, write avg 4 us");
        assert_eq!(r["ap_acked"], 8);
        assert_eq!(r["ap_failed"], 1);
        assert_eq!(r["tap_failed"], 1);
        assert!(parse(1, "radio: rx: secret frames, 1 awdl").is_none());
        assert!(parse(1, "radio: test-rx: 440 frames").is_none());
    }

    #[test]
    fn station_latency_counters_stay_in_their_own_sections() {
        let mut evidence = Evidence::default();
        evidence.service(10, concat!(
            "radio: wifi: connected, 8 packets in, 9 out; frames to the AP 9 submitted, ",
            "8 acknowledged, 1 not (txBA off); from the AP 8 data frames; ",
            "TAP writes 7, queue max 2, drops 0, failed 1, write avg 12 us, max 64 us; ",
            "air 500 us, retries 3, RTS fails 4; ring full 5, queued 6, paused drops 7; ",
            "TAP reads 8, inbox high 9; loop 123 rounds, avg 11 us, max 999 us; ",
            "TX wait 10 queued, 11 dropped; last rate private"
        ));
        evidence.service(20, "radio: wifi: connected, 2 packets in, 3 out; frames to the AP 4 submitted; TAP writes 3, queue max private; loop 4 rounds, avg 8 us, max 9 us");
        let rows = report_rows(&evidence.snapshot(30));
        assert_eq!(rows.len(), 2);
        let r = &rows[0];
        for (field, value) in [
            ("tap_queue_max", 2), ("tap_write_avg_us", 12), ("tap_write_max_us", 64),
            ("ap_retries", 3), ("ap_rts_failed", 4), ("sta_ring_full", 5),
            ("sta_ring_queued", 6), ("sta_pause_drops", 7), ("sta_tx_wait_queued", 10),
            ("sta_tx_wait_dropped", 11), ("ap_failed", 1), ("tap_drops", 0),
        ] {
            assert_eq!(r[field], value, "{field}");
        }
        assert!(r.get("ap_dropped").is_none());
        assert!(rows[1].get("tap_queue_max").is_none());
        assert!(rows[1].get("tap_write_max_us").is_none());
        assert!(!serde_json::to_string(&rows).unwrap().contains("private"));
    }

    #[test]
    fn local_access_denial_is_not_remote_refusal() {
        for (detail, expected) in [
            ("access denied (os error 10013)", "discover_local_block"),
            (
                "denied; this PC refused the connection itself",
                "discover_local_block",
            ),
            ("connection refused (os error 10061)", "discover_refused"),
            ("timed out", "discover_timeout"),
            ("refused by an unknown component", "discover_unanswered"),
            ("code 100610", "discover_unanswered"),
        ] {
            let msg = format!("a receiver at private:10061 does not answer yet: {detail}");
            let p = discovery(12, "protocol.log", &Value::Null, &msg).unwrap();
            assert_eq!(p.kind, expected);
            assert!(!p.value(12).to_string().contains("private"));
        }
    }

    #[test]
    fn discovery_records_no_peer_identity_and_distinguishes_missing_samples() {
        let mut r = Evidence::default();
        r.airdrop(
            123,
            "protocol.event",
            &json!({"event":"looking","on":true,"beacon":false,"why":"private"}),
            "",
        );
        r.airdrop(
            124,
            "protocol.log",
            &Value::Null,
            "Bluetooth beacon re-pulsed (no_answer)",
        );
        r.service(125, "awdld: 19:25:37 INFO : remove peer private");
        r.airdrop(
            126,
            "protocol.event",
            &json!({"event":"peer_gone","id":"private"}),
            "",
        );
        let snap = r.snapshot(127);
        assert_eq!(snap["timeline"][0]["beacon"], 0);
        assert_eq!(snap["timeline"][1]["kind"], "beacon_no_answer");
        assert_eq!(snap["timeline"][2]["kind"], "awdl_remove_peer");
        assert_eq!(snap["timeline"][3]["kind"], "peer_gone");
        let text = crate::report::render(&json!({"radio_evidence":snap, "unix_ms":127}));
        assert!(text.contains("没有采集到无线计数"));
        assert!(!text.contains("private"));
    }

    #[test]
    fn bounded_ring_and_whitelisted_report() {
        let mut r = Evidence::default();
        for t in 1..=270 {
            r.airdrop(t, "protocol.stopped", &Value::Null, "");
        }
        let mut snap = r.snapshot(300);
        assert_eq!(snap["capacity_truncated"], true);
        snap["timeline"][0] =
            json!({"unix_ms":12,"kind":"rx","rx_total":"private","note":"private"});
        snap["timeline"][1] = json!({"unix_ms":13,"kind":"private"});
        let text = crate::report::render(&json!({"radio_evidence":snap,"unix_ms":300}));
        assert!(!text.contains("private"));
        assert!(text.contains("airdrop_stopped"));
        assert_eq!(r.snapshot(HOUR + 301)["capacity_truncated"], false);
    }
}
