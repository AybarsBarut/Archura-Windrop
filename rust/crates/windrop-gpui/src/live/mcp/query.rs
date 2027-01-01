// SPDX-License-Identifier: GPL-2.0-only
//! Query fixed, redacted fields only. Neither a path nor a raw log is an MCP input.
use super::*;
use windrop_core::history::TransferRecord;

fn category(text: &str) -> Option<&'static str> {
    let s = bounded(text).to_ascii_lowercase();
    classify(&s)
}

// iwxradio emits these cumulative counters together every five seconds, even
// when all are zero. Mask only the metric labels, not a whole line: a failed
// station state or an appended error is still useful diagnostic evidence.
fn service_category(text: &str) -> Option<&'static str> {
    fn mask_counter(s: &mut String, before: &str, after: &str) {
        let Some(start) = s.find(before) else { return };
        let value = &s[start + before.len()..];
        let digits = value.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && value[digits..].starts_with(after) {
            s.replace_range(start..start + before.len() + digits + after.len(), " ");
        }
    }

    let mut s = bounded(text).to_ascii_lowercase();
    if s.contains("reorder: ") {
        mask_counter(&mut s, " released (", " by timeout), ");
    } else if s.contains("tx: ") && s.contains(" submitted, ") {
        mask_counter(&mut s, " done, ", " failed; unicast: ");
    } else if s.contains("aggregate: ") && s.contains("; pauses ") {
        mask_counter(&mut s, ", errors ", "), gate holds ");
    } else if s.contains("frames to the ap ") && s.contains("; tap writes ") {
        mask_counter(&mut s, ", failed ", ", write avg ");
        s = s.replacen("(txba firmware, bas ", "(txba fw, bas ", 1);
    }
    classify(&s)
}

fn classify(s: &str) -> Option<&'static str> {
    match subsystem(s) {
        Some("tls_handshake_fail") => return Some("certificate"),
        Some(
            "awdl_tx_stall"
            | "radio_rx_stall"
            | "rx_rearm" | "rx_reset" | "rx_recovered" | "rx_recovery_failed"
            | "awdl_yield_bursts"
            | "tx_ba_fallback"
            | "rx_ba_restore_failed"
            | "fw_nvm_or_boot_failed",
        ) => return Some("radio"),
        Some("mdns_host_unreachable" | "discover_local_block" | "discover_refused" | "discover_unanswered") => return Some("connection"),
        Some("ble_beacon_timeout" | "sta_dhcp_timeout" | "pipe_timeout" | "discover_timeout") => return Some("timeout"),
        _ => {}
    }
    // Periodic "tx: N acked, M failed" is a cumulative metric, not M new failures.
    if (s.contains("tx: ") || s.contains("frames to the ap "))
        && s.contains(" acked, ")
        && s.contains(" failed")
        && !s.contains("error")
        && !s.contains("timeout")
        && !s.contains("failed:")
    {
        return None;
    }
    [
        (
            "certificate",
            &["certificate", "badsignature", "tls", "证书"][..],
        ),
        ("timeout", &["timeout", "timed out", "10060", "超时"]),
        ("peer_changed", &["receiver_changed", "peer changed"]),
        (
            "permission",
            &["access denied", "permission denied", "拒绝访问"],
        ),
        ("storage", &["disk full", "no space", "空间不足"]),
        (
            "connection",
            &["connection", "unreachable", "reset by peer", "连接失败"],
        ),
        ("radio", &["deaf", "stall", "firmware", "固件"]),
        (
            "authentication",
            &["unauthorized", "authentication", "signing in", "登录失败"],
        ),
        ("failure", &["error", "failed", "fatal", "失败", "错误"]),
        ("warning", &["warn", "警告"]),
    ]
    .into_iter()
    .find_map(|(tag, words)| words.iter().any(|w| s.contains(w)).then_some(tag))
}
fn bounded(text: &str) -> &str {
    let mut n = text.len().min(2048);
    while !text.is_char_boundary(n) {
        n -= 1;
    }
    &text[..n]
}
fn subsystem(s: &str) -> Option<&'static str> {
    if let Some(kind) = windrop_mcp::radio::discover_kind(s) {
        return Some(kind);
    }
    if s.contains("mdns:") && s.contains("[winerror 10065]") {
        return Some("mdns_host_unreachable");
    }
    if s.contains("rx-stall stage-") {
        return windrop_mcp::radio::recovery_kind(s).or(Some("radio_rx_stall"));
    }
    // Match events only. Periodic snapshots include both "0 Block Acks" and DELBA counts.
    if s.contains("reading the nvm failed") || s.contains("firmware stopped during startup") {
        return Some("fw_nvm_or_boot_failed");
    }
    if s.contains("falling back to delba") || s.contains("rx baid restore failed") {
        return Some("rx_ba_restore_failed");
    }
    if s.contains("falling back to single-frame queue")
        || s.contains("retiring stalled tlc peer station")
        || s.contains("could not retire stalled tlc peer station")
    {
        return Some("tx_ba_fallback");
    }
    if s.contains("windows is sending; short awdl bursts")
        || s.contains("windows is sending; be201 1500 ms awdl bursts")
    {
        return Some("awdl_yield_bursts");
    }
    let token = |term: &str| {
        s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == term)
    };
    let timed = ["timeout", "timed out", "超时"]
        .iter()
        .any(|w| s.contains(w));
    if timed && token("ble") && s.contains("beacon") {
        Some("ble_beacon_timeout")
    } else if timed
        && s.contains("dhcp")
        && s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "sta")
    {
        Some("sta_dhcp_timeout")
    } else if timed
        && s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "pipe")
    {
        Some("pipe_timeout")
    } else if token("awdl") && token("tx") && token("stall") {
        Some("awdl_tx_stall")
    } else if s.contains("tls")
        && s.contains("handshake")
        && (s.contains("fail") || s.contains("error"))
    {
        Some("tls_handshake_fail")
    } else if s.contains("bring-up failed:") {
        Some("fw_nvm_or_boot_failed")
    } else {
        None
    }
}
// Copy exact recognized tokens, never surrounding free text.
fn signal(text: &str) -> Option<&'static str> {
    let text = bounded(text);
    if let Some(tag) = subsystem(&text.to_ascii_lowercase()) {
        return Some(tag);
    }
    [
        "BadSignature",
        "InvalidCertificate",
        "UnknownIssuer",
        "ConnectionReset",
        "ConnectionRefused",
        "TimedOut",
        "BrokenPipe",
        "AccessDenied",
        "receiver_changed",
        "10060",
        "10061",
        "10054",
        "0x80070005",
        "0x80070070",
    ]
    .into_iter()
    .find(|term| {
        text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|s| s == *term)
    })
}
fn window(args: &Value, max_offset: u64) -> Result<(usize, usize), &'static str> {
    let n = |k: &str, default: u64| args.get(k).map_or(Some(default), Value::as_u64);
    match (n("offset", 0), n("limit", 20)) {
        (Some(o), Some(l @ 1..=50)) if o <= max_offset => Ok((o as usize, l as usize)),
        _ => Err("invalid_window"),
    }
}
fn page(
    rows: impl Iterator<Item = Value>,
    args: &Value,
    max_offset: u64,
) -> Result<Value, &'static str> {
    let (offset, limit) = window(args, max_offset)?;
    let mut items = rows.skip(offset).take(limit + 1).collect::<Vec<_>>();
    let more = items.len() > limit;
    items.truncate(limit);
    Ok(json!({"entries":items,"next_offset":more.then_some(offset+limit)}))
}
fn filter<'a>(args: &'a Value, key: &str) -> Result<&'a str, &'static str> {
    match args.get(key) {
        None => Ok("all"),
        Some(v) => v.as_str().ok_or("invalid_filter"),
    }
}
fn stamp(text: &str) -> Option<&str> {
    let time = text.get(..19)?;
    time.bytes()
        .enumerate()
        .all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            _ => b.is_ascii_digit(),
        })
        .then_some(time)
}
pub(super) fn history(rows: &[TransferRecord], args: &Value) -> Result<Value, &'static str> {
    let status = filter(args, "status")?;
    let direction = filter(args, "direction")?;
    let date = filter(args, "date")?;
    if !matches!(status, "all" | "done" | "cancelled" | "failed" | "declined")
        || !matches!(direction, "all" | "received" | "sent")
        || date != "all" && (date.len() != 10 || stamp(&format!("{date}T00:00:00")).is_none())
    {
        return Err("invalid_filter");
    }
    page(rows.iter().filter_map(|r|{
        if !matches!(r.status.as_str(),"done"|"failed"|"cancelled"|"declined")|| !(r.is_received()||r.is_sent())
            ||status!="all"&&status!=r.status||direction!="all"&&direction!=r.direction
            ||date!="all"&&!r.when.starts_with(date){return None}
        Some(json!({"time":stamp(&r.when),"direction":r.direction,"status":r.status,"bytes":r.bytes,
            "kind":if r.is_link(){"link"}else{"file"},"category":category(&r.error),"signal":signal(&r.error)}))
    }),args,512)
}

const HOUR: u64 = 3_600_000;
const CAP: usize = 8192;

// Only static vocabulary and numeric values live in the ring.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    source: &'static str,
    event: &'static str,
    category: &'static str,
    code: Option<i64>,
    signal: Option<&'static str>,
}
#[derive(Clone, Copy)]
pub(super) struct Log {
    at: u64,
    key: Key,
}
impl Log {
    fn value(&self) -> Value {
        let k = self.key;
        json!({"unix_ms":self.at,"source":k.source,"event":k.event,"category":k.category,"code":k.code,"signal":k.signal})
    }
}

pub(super) fn compact_buffers(data: &mut Value) {
    use windrop_transfer::tuning::{resolved, PROTOCOLS};
    let mut skipped = Vec::new();
    for p in PROTOCOLS {
        let state = &data["protocols"][p];
        if state["registered"] == false
            && state["enabled"] != true
            && state["online"] != true
            && data["buffers"][p] == resolved(p, &Value::Null)
        {
            if let Some(b) = data["buffers"].as_object_mut() {
                b.remove(p);
            }
            skipped.push(p);
        }
    }
    data["inactive_defaults_omitted"] = json!(skipped);
}
impl Access {
    pub(in crate::live) fn observe(&mut self, v: &Value) {
        // Capture periodic counters before service_category discards non-errors.
        // Never feed these samples into the error counts.
        let at = now();
        let name = v["event"].as_str().unwrap_or_default();
        let data = &v["data"];
        let text = bounded(data["line"].as_str().unwrap_or_default());
        if name == "service.log" {
            self.radio_evidence.service(at, text);
        } else if v["protocol"] == "airdrop" {
            self.radio_evidence.airdrop(at, name, data, text);
        }
        let Some(event) = [
            "service.log",
            "protocol.log",
            "protocol.failed",
            "protocol.stopped",
            "protocol.event",
        ]
        .into_iter()
        .find(|e| v["event"] == *e) else {
            return;
        };
        let source = match event {
            "service.log" => "service",
            "protocol.log" | "protocol.failed" | "protocol.stopped" | "protocol.event" => {
                let Some(p) = v["protocol"].as_str().and_then(|id| {
                    if id == "mtav1" { return Some("mtav1"); }
                    windrop_transfer::tuning::PROTOCOLS
                        .into_iter()
                        .find(|p| *p == id)
                }) else {
                    return;
                };
                p
            }
            _ => return,
        };
        let code = match event {
            "protocol.stopped" => Some("stopped"),
            "protocol.failed" => Some("start_failed"),
            "protocol.event"
                if data["state"] == "failed"
                    || data["event"] == "lost"
                    || data["event"] == "error" =>
            {
                category(data["reason"].as_str().unwrap_or_default()).or(Some("failure"))
            }
            "protocol.event" => None,
            "service.log" => service_category(data["line"].as_str().unwrap_or_default()),
            _ => category(data["line"].as_str().unwrap_or_default()),
        };
        if let Some(code) = code {
            let line = data["line"]
                .as_str()
                .or_else(|| data["reason"].as_str())
                .unwrap_or("");
            let numeric = data["code"]
                .as_i64()
                .filter(|n| (i32::MIN as i64..=u32::MAX as i64).contains(n));
            self.record(Log {
                at,
                key: Key {
                    source,
                    event,
                    category: code,
                    code: numeric,
                    signal: signal(line),
                },
            });
        }
    }
    fn record(&mut self, e: Log) {
        self.log_start.get_or_insert(e.at);
        while self
            .logs
            .front()
            .is_some_and(|old| old.at < e.at.saturating_sub(HOUR))
        {
            self.logs.pop_front();
        }
        if self.logs.len() >= CAP {
            self.evicted = self.logs.pop_front().map(|l| l.at);
        }
        self.logs.push_back(e);
    }
    fn coverage(&self, at: u64) -> Value {
        let requested = at.saturating_sub(HOUR);
        let start = self.log_start.unwrap_or(at).max(requested);
        let dropped = self.evicted.filter(|t| *t >= start);
        let since = dropped.map_or(start, |t| t.max(start));
        let mut rows = self
            .logs
            .iter()
            .filter(|e| (requested..=at).contains(&e.at));
        let first = rows.next().map(|e| e.at);
        let last = rows.next_back().map(|e| e.at).or(first);
        json!({"requested_s":3600,"from_ms":since,"until_ms":at,"covered_s":at.saturating_sub(since)/1000,
               "oldest_ms":first,"newest_ms":last,"capacity_truncated":dropped.is_some(),"started_late":start>requested})
    }
    pub(super) fn diagnostic_window(&self, data: &mut Value) {
        let at = data["unix_ms"].as_u64().unwrap_or_else(now);
        let trace = data["trace"][0][0].as_u64();
        let mut groups = Vec::<Value>::new();
        let mut seen = std::collections::HashMap::new();
        let (mut total, mut recent) = (0, 0);
        for e in self
            .logs
            .iter()
            .rev()
            .filter(|e| (at.saturating_sub(HOUR)..=at).contains(&e.at))
        {
            total += 1;
            if at - e.at <= 600_000 {
                recent += 1;
            }
            let i = *seen.entry(e.key).or_insert_with(|| {
                let mut row = e.value();
                row["last_ms"] = json!(e.at);
                row["count"] = json!(0);
                groups.push(row);
                groups.len() - 1
            });
            let row = &mut groups[i];
            row["first_ms"] = json!(e.at);
            row["count"] = json!(row["count"].as_u64().unwrap_or(0) + 1);
            if data["trace"][0][1] == e.key.source
                && trace.is_some_and(|t| t.abs_diff(e.at) <= 10_000)
            {
                row["near_trace_ms"] = json!(e.at);
            }
        }
        let mut window = self.coverage(at);
        window["events"] = json!(total);
        window["events_10m"] = json!(recent);
        window["groups_omitted"] = json!(groups.len().saturating_sub(32));
        groups.truncate(32);
        // Preserve the actual order of recent classified events too. A group count
        // across the hour is neither a sequence nor a count of separate incidents.
        let rows: Vec<_> = self.logs.iter().rev()
            .filter(|e| (at.saturating_sub(HOUR)..=at).contains(&e.at))
            .take(96).map(Log::value).collect();
        window["detail_omitted"] = json!(total as usize - rows.len());
        data["recent_events"] = Value::Array(rows);
        data["radio_evidence"] = self.radio_evidence.snapshot(at);
        data["log_window"] = window;
        data["recent_diagnostics"] = Value::Array(groups);
    }
    pub(in crate::live) fn note_feedback_gap(&mut self) {
        self.dropped += 1;
    }
    pub(in crate::live) fn feedback_snapshot(&self, s: &Snapshot, trace: &TransferTrace) -> Value {
        let at = now();
        let mut data = json!({
            "schema":1, "version":windrop_core::APP_VERSION, "unix_ms":at,
            "radio":radio(&s.wifi), "online":s.online, "device_count":s.devices.len(),
            "error_present":!s.error.is_empty(), "lost_windows":self.dropped,
            "preview_updates":s.update_preview, "samples":self.samples,
            "active_protocols":s.protocols.iter().filter(|p| p.as_str()=="mtav1" || windrop_transfer::tuning::PROTOCOLS.contains(&p.as_str())).collect::<Vec<_>>(),
            "trace":trace.entries.iter().rev().collect::<Vec<_>>(),
            "log_entries":self.logs.iter().rev().filter(|x|at.saturating_sub(x.at)<=HOUR)
                .take(512).map(Log::value).collect::<Vec<_>>()
        });
        self.diagnostic_window(&mut data);
        data["recent_failures"] = history(&s.history, &json!({"status":"failed","limit":50}))
            .unwrap_or_default()["entries"].clone();
        data["log_entries_omitted"] = json!(data["log_window"]["events"].as_u64().unwrap_or(0).saturating_sub(512));
        data
    }
    pub(super) fn query_logs(&self, args: &Value) -> Result<Value, &'static str> {
        let source = filter(args, "source")?;
        let code = filter(args, "category")?;
        let bound = |k: &str, default: u64| {
            args.get(k)
                .map_or(Some(default), Value::as_u64)
                .ok_or("invalid_filter")
        };
        let at = now();
        let start = bound("since_ms", 0)?;
        let end = bound("until_ms", u64::MAX)?;
        if start > end {
            return Err("invalid_filter");
        }
        let range = start.max(at.saturating_sub(HOUR))..=end.min(at);
        let mut result = page(
            self.logs
                .iter()
                .rev()
                .filter(|e| {
                    range.contains(&e.at)
                        && (source == "all" || e.key.source == source)
                        && (code == "all" || e.key.category == code)
                })
                .map(Log::value),
            args,
            CAP as u64,
        )?;
        result["window"] = self.coverage(at);
        Ok(result)
    }
}
#[test]
fn radio_counters_and_recovery_are_independent_of_the_rollup() {
    let mut a = Access::default();
    for line in [
        "radio: 19:25:31.000 mtkradio: rx: 978 frames, 861 awdl, 102 addressed to us, 0 our own echoes, ba=0/0/3/1; tx: 1669 acked, 1 failed",
        "awdld: 19:25:31 INFO : peers 1 | rx action 861, data 182 (73 joined) | tx action 2379, data 417 | unicast rx 178 | sync tree private",
    ] {
        a.observe(&json!({"event":"service.log","data":{"line":line}}));
    }
    assert!(a.logs.is_empty());
    for line in [
        "radio: rx-stall stage-1: 0 frames for 10s (quiet ch 149); re-arming RX path",
        "radio: rx-stall stage-2: still 0 frames 8s after re-arm; running in-process WFSYS recovery",
        "radio: rx-stall stage-2: recovered cleanly on ch 149",
        "radio: rx-stall stage-2: recovery failed (private)",
    ] {
        a.observe(&json!({"event":"service.log","data":{"line":line}}));
    }
    for event in ["peer", "peer_gone"] {
        a.observe(&json!({"event":"protocol.event","protocol":"airdrop",
            "data":{"event":event,"name":"private","id":"private"}}));
    }
    for _ in 0..120 {
        a.observe(&json!({"event":"protocol.log","protocol":"airdrop",
            "data":{"line":"a receiver at private does not answer yet: timed out"}}));
    }
    let mut s = json!({"unix_ms":now()});
    a.diagnostic_window(&mut s);
    assert_eq!(s["log_window"]["events"],124);
    assert_eq!(s["log_window"]["detail_omitted"],28);
    assert_eq!(s["recent_diagnostics"].as_array().unwrap().len(),5);
    assert_eq!(s["recent_diagnostics"][0]["count"],120);
    assert_eq!(s["recent_events"][0]["signal"],"discover_timeout");
    let rows = s["radio_evidence"]["timeline"].as_array().unwrap();
    assert!(rows.iter().any(|p| p["rx_awdl"] == 861 && p["tx_failed"] == 1));
    assert!(rows.iter().any(|p| p["unicast_rx"] == 178 && p["peers"] == 1));
    assert!(!s.to_string().contains("private"));
    let text = windrop_mcp::report::render(&s);
    for label in ["rx_rearm","rx_reset","rx_recovered","rx_recovery_failed","peer_gone","unicast_rx","discover_timeout"] {
        assert!(text.contains(label), "{label}");
    }
    assert!(!text.contains("private"));
    a.configure(&mut Status::default(),false,false);
    a.diagnostic_window(&mut s);
    assert_eq!(s["radio_evidence"]["timeline"],json!([]));
}
#[test]
fn hour_and_bursts() {
    let mut a = Access::default();
    let at = now();
    let make = |t, category| Log {
        at: t,
        key: Key {
            source: "airdrop",
            event: "protocol.log",
            code: None,
            category,
            signal: None,
        },
    };
    for n in 0..=3601 {
        a.record(make(
            at - (3601 - n) * 1000,
            if n % 4 == 0 { "timeout" } else { "failure" },
        ));
    }
    let mut s = json!({"unix_ms":at,"trace":[[at-300000,"airdrop","failed"]]});
    a.diagnostic_window(&mut s);
    assert_eq!(s["log_window"]["events"], 3601);
    assert_eq!(s["log_window"]["events_10m"], 601);
    assert_eq!(s["recent_diagnostics"].as_array().unwrap().len(), 2);
    assert_eq!(s["recent_diagnostics"][1]["count"], 900);
    assert!(s["recent_diagnostics"][1]["near_trace_ms"].is_number());
    assert_eq!(
        a.query_logs(&json!({"since_ms":at-11000,"until_ms":at-10000}))
            .unwrap()["entries"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(a.query_logs(&json!({"since_ms":2,"until_ms":1})).is_err());
    assert_eq!(
        a.query_logs(&json!({"offset":2800})).unwrap()["entries"]
            .as_array()
            .unwrap()
            .len(),
        20
    );
    for _ in 0..=CAP {
        a.record(make(at, "failure"));
    }
    assert_eq!(a.logs.len(), CAP);
    assert_eq!(a.coverage(at)["capacity_truncated"], true);
    assert_eq!(a.coverage(at + HOUR + 1)["oldest_ms"], Value::Null);
}
#[test]
fn subsystem_signals() {
    for (line, label) in [
        ("BLE beacon timeout secret", "ble_beacon_timeout"),
        ("STA DHCP timed out", "sta_dhcp_timeout"),
        ("pipe timeout", "pipe_timeout"),
        ("bring-up failed: pipe timed out", "pipe_timeout"),
        (
            "bring-up failed: TLS handshake failed",
            "tls_handshake_fail",
        ),
        ("AWDL TX stall", "awdl_tx_stall"),
        ("TLS handshake failed", "tls_handshake_fail"),
    ] {
        assert_eq!(signal(line), Some(label));
        assert!(category(line).is_some());
    }
    let denied = "a receiver at private does not answer yet: (os error 10013); this PC refused the connection itself";
    assert_eq!(signal(denied), Some("discover_local_block"));
    assert_eq!(category(denied), Some("connection"));
    assert_eq!(category("source file: access denied"), Some("permission"));
    assert_eq!(signal("timeout secret"), None);
    assert_eq!(category("mtkradio: tx: 2805 acked, 11 failed"), None);
    assert_eq!(
        signal("mdns: query failed: [WinError 10065] private"),
        Some("mdns_host_unreachable")
    );
    assert_eq!(signal("available beacon timeout"), None);
    assert_eq!(
        signal(&format!("{}中 BadSignature", "a".repeat(2047))),
        None
    );
}
#[test]
fn radio_events_keep_only_static_signals() {
    let mut a = Access::default();
    for (line, expected) in [
        (
            "station: Windows is sending; BE201 1500 ms AWDL bursts / 100 ms Wi-Fi visits",
            "awdl_yield_bursts",
        ),
        (
            "station: Windows is sending; short AWDL bursts after BA warmup",
            "awdl_yield_bursts",
        ),
        (
            "aggregate: stopped (the peer refused Block Ack; falling back to single-frame queue)",
            "tx_ba_fallback",
        ),
        (
            "aggregate: retiring stalled TLC peer station 3",
            "tx_ba_fallback",
        ),
        (
            "aggregate: could not retire stalled TLC peer station 3",
            "tx_ba_fallback",
        ),
        (
            "aggregate: missing RX reorder session on station 3, tid 0, falling back to DELBA",
            "rx_ba_restore_failed",
        ),
        (
            "aggregate: RX station 3 restore failed (1), falling back to DELBA",
            "rx_ba_restore_failed",
        ),
        (
            "aggregate: RX BAID restore failed (1), station 3, tid 0, falling back to DELBA",
            "rx_ba_restore_failed",
        ),
        ("reading the NVM failed (1)", "fw_nvm_or_boot_failed"),
        (
            "The Wi-Fi firmware stopped during startup. Select Retry to try again.",
            "fw_nvm_or_boot_failed",
        ),
        (
            "bring-up failed: out of DMA memory",
            "fw_nvm_or_boot_failed",
        ),
    ] {
        a.observe(&json!({"event":"service.log","data":{"line":format!("radio: {line} private")}}));
        let row = a.logs.pop_back().unwrap().value();
        assert_eq!(row["category"], "radio");
        assert_eq!(row["signal"], expected);
        assert!(!row.to_string().contains("private"));
    }
}

#[test]
fn intel_radio_snapshots_are_not_new_service_failures() {
    let mut a = Access::default();
    let lines = [
        "reorder: 32 in order, 4 held, 4 released (0 by timeout), 0 old dropped, 3 release notifications",
        "tx: 125 submitted, 122 done, 3 failed; unicast: 2 resent, 1 given up, 0 waiting",
        "aggregate: idle; queue 0, waiting 0; 0 frames, 0 Block Acks (0 sent, 0 acked, largest 0, rate 0x00000000), 0 singles; asks 0, agreed 0, refused 0, DELBA 0; pauses 0 (forced 0, errors 0), gate holds 0; schedule none, 0/16 entries here, 0 sync frames",
        "wifi: connected, 8 packets in, 9 out; frames to the AP 9 submitted, 9 acknowledged, 0 not (txBA firmware, BAs 0, txRate 0x0); from the AP 8 data frames, 0 TAP; TAP writes 8, queue max 2, drops 0, failed 0, write avg 4 us, max 8 us",
        "coex plan: active; 12 sync frames rewritten, 1 held in router entries, 0 out of step, 0 without a peer schedule; router 5 pkt/s, 44 B avg",
        "rx: 500 frames, 90 AWDL action frames (80 PSF, 10 MIF; last -50 dBm), 12 addressed to us, 5 data",
        "aggregate: restored RX Block Ack on peer station 3 (tids 0x00000001)",
        "aggregate: retiring previous TLC peer station 3 before configuring station 4",
        "aggregate: no ADDBA answer after 3 asks, probing direct TID=0 QoS TX",
    ];
    for _ in 0..2 {
        for line in lines {
            assert_eq!(signal(line), None, "{line}");
            a.observe(&json!({"event":"service.log","data":{"line":format!("radio: [+5.00] {line}")}}));
        }
    }
    assert!(a.logs.is_empty());
    for (line, expected) in [
        (format!("{}; pipe timeout", lines[0]), "timeout"),
        (format!("{}; reset failed", lines[1]), "failure"),
        (format!("{}; firmware stall", lines[2]), "radio"),
        (lines[3].replace("connected", "failed"), "failure"),
        ("radio: start failed: device unavailable".into(), "failure"),
    ] {
        a.observe(&json!({"event":"service.log","data":{"line":line}}));
        assert_eq!(a.logs.back().unwrap().key.category, expected);
    }
    assert_eq!(a.logs.len(), 5);
    assert_eq!(a.logs[0].key.signal, Some("pipe_timeout"));
    assert_eq!(category(lines[0]), Some("timeout"));
}

#[test]
fn filters_and_privacy() {
    let mut a = Access::default();
    for _ in 0..300 {
        a.observe(&json!({"event":"protocol.log","protocol":"airdrop","data":{"line":"BadSignature secret"}}))
    }
    a.observe(&json!({"event":"service.log","data":{"line":"radio stall secret"}}));
    assert_eq!(a.logs.len(), 301);
    let raw = a
        .query_logs(&json!({"source":"airdrop","limit":1}))
        .unwrap();
    assert_eq!(raw["entries"][0]["signal"], "BadSignature");
    assert!(!raw.to_string().contains("secret"));
    let log = a.query_logs(&json!({"source":"service"})).unwrap();
    assert_eq!(log["entries"][0]["category"], "radio");
    assert!(!log.to_string().contains("secret"));
    assert!(a.query_logs(&json!({"limit":51})).is_err());
    let rows = vec![
        TransferRecord {
            status: "failed".into(),
            when: "2026-11-01T12:00:00Zsecret".into(),
            peer: "secret".into(),
            name: "secret".into(),
            error: "timeout secret".into(),
            ..Default::default()
        };
        3
    ];
    let v = history(
        &rows,
        &json!({"status":"failed","date":"2026-11-01","offset":1,"limit":1}),
    )
    .unwrap();
    assert_eq!(v["entries"][0]["category"], "timeout");
    assert_eq!(v["next_offset"], 2);
    assert!(!v.to_string().contains("secret"));
    assert!(
        history(&rows, &json!({"direction":"sent"})).unwrap()["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn inactive_overrides_survive() {
    use windrop_transfer::tuning::resolved;
    let mut s = json!({"protocols":{"xiaomi":{"registered":false},"mta":{"registered":true},"localsend":{"registered":false}},
        "buffers":{"xiaomi":resolved("xiaomi",&Value::Null),"mta":resolved("mta",&Value::Null),"localsend":{"fileRead":256}}});
    compact_buffers(&mut s);
    assert_eq!(s["inactive_defaults_omitted"], json!(["xiaomi"]));
    assert!(s["buffers"]["mta"].is_object());
    assert_eq!(s["buffers"]["localsend"]["fileRead"], 256);
}
#[test]
fn group_before_display_limit() {
    let mut a = Access::default();
    for code in 0..40 {
        a.observe(&json!({"event":"service.log","data":{"line":"timeout","code":code}}));
    }
    for _ in 0..100 {
        a.observe(&json!({"event":"service.log","data":{"line":"timeout","code":39}}));
    }
    let mut s = json!({"unix_ms":now()});
    a.diagnostic_window(&mut s);
    assert_eq!(s["log_window"]["groups_omitted"], 8);
    assert_eq!(s["recent_diagnostics"][0]["count"], 101);
    assert_eq!(s["recent_diagnostics"][31]["code"], 8);
}
