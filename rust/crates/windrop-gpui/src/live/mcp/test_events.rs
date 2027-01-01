// SPDX-License-Identifier: GPL-2.0-only
//! A cursor belongs to one uninterrupted desktop/worker lifetime. Readers
//! keep their own position, so starting a test never resets another reader.
use super::{Access, now};
use serde_json::{Value, json};
use std::collections::VecDeque;
use uuid::Uuid;

const CAPACITY: usize = 512;
const PAGE: usize = 64;

pub(super) struct Journal {
    epoch: Uuid,
    tail: u64,
    evicted_through: u64,
    rows: VecDeque<Value>,
}

impl Access {
    pub(in crate::live) fn record_test_event(&mut self, frame: &Value) {
        let Some(journal) = &mut self.test_events else { return };
        if frame["protocol"] != "airdrop" {
            return;
        }
        match frame["event"].as_str() {
            // The worker numbers requests from r1 again after a restart.
            Some("protocol.started" | "protocol.stopped") => self.test_events = None,
            Some("protocol.event") => {
                let Some(mut row) = project(&frame["data"]) else { return };
                // A sample supersedes only earlier progress for this request.
                // Append with a fresh sequence so even readers that already saw
                // the previous progress can observe the update. Preserve order
                // across interleaved requests and never rewrite terminal events.
                if row["event"] == "incoming" {
                    if let Some(i) = journal.rows.iter().rposition(|old| {
                        old["event"] == "incoming" && old["request"] == row["request"]
                    }) {
                        journal.rows.remove(i);
                    }
                }
                journal.tail += 1;
                row["seq"] = json!(journal.tail);
                row["unix_ms"] = json!(now());
                if journal.rows.len() == CAPACITY {
                    let old = journal.rows.pop_front().unwrap();
                    journal.evicted_through = old["seq"].as_u64().unwrap();
                }
                journal.rows.push_back(row);
            }
            _ => {}
        }
    }

    pub(super) fn read_test_events(&mut self, args: &Value, busy: bool) -> Result<Value, &'static str> {
        let cursor = args["cursor"].as_str().filter(|s| s.len() <= 57)
            .ok_or("invalid_test_cursor")?;
        let gap = || json!({"schema":1, "gap":true, "busy":busy, "cursor":null, "more":false, "events":[]});
        let (journal, after) = if cursor.is_empty() {
            // Do not collect until the first reader explicitly marks a start.
            let j = self.test_events.get_or_insert_with(|| Journal {
                epoch: Uuid::new_v4(), tail: 0, evicted_through: 0, rows: VecDeque::new(),
            });
            (&*j, j.tail)
        } else {
            let (epoch, seq) = cursor.split_once(':').ok_or("invalid_test_cursor")?;
            let epoch = Uuid::parse_str(epoch).map_err(|_| "invalid_test_cursor")?;
            let seq = seq.parse::<u64>().map_err(|_| "invalid_test_cursor")?;
            let Some(j) = &self.test_events else { return Ok(gap()) };
            if epoch != j.epoch || seq > j.tail || seq < j.evicted_through {
                return Ok(gap());
            }
            (j, seq)
        };
        // Sequence numbers are ordered but may be sparse after coalescing.
        let offset = journal.rows.partition_point(|row| row["seq"].as_u64().unwrap() <= after);
        let rows: Vec<_> = journal.rows.iter().skip(offset).take(PAGE).collect();
        let next = rows.last().map_or(after, |row| row["seq"].as_u64().unwrap());
        Ok(json!({"schema":1, "gap":false, "busy":busy, "events":rows,
                  "cursor":format!("{}:{next}", journal.epoch), "more":next < journal.tail}))
    }
}

// Project only locally generated request numbers, fixed labels and typed
// scalars. Never copy an event object, error text, paths or peer metadata.
fn project(data: &Value) -> Option<Value> {
    let request = data["id"].as_str()?.strip_prefix('r')?.parse::<u64>().ok()?;
    let kind = match data["event"].as_str()? {
        "asked" => "asked",
        "answered" => match data["how"].as_str()? {
            "accepted" => "accepted",
            "declined" => "declined",
            "left" => "left",
            "expired" => "expired",
            _ => return None,
        },
        "incoming" => "incoming",
        "stored" => "stored",
        "lost" => match data["reason"].as_str() {
            Some("cancelled") => "cancelled",
            Some("nothing arrived") => "timeout",
            Some(reason) if reason.contains("request body read timed out") => "timeout",
            _ => "lost",
        },
        _ => return None,
    };
    let mut row = json!({"request":request,"event":kind});
    match kind {
        "asked" => {
            row["total"] = json!(data["total"].as_u64());
            row["files"] = json!(data["files"].as_array().map(Vec::len));
            row["links"] = json!(data["links"].as_u64());
        }
        "incoming" => {
            row["done"] = json!(data["done"].as_u64());
            row["total"] = json!(data["total"].as_u64());
        }
        "stored" => {
            row["bytes"] = json!(data["bytes"].as_u64());
            row["receive_ms"] = json!(data["receive_ms"].as_u64());
            row["ack_sent"] = json!(data["ack_sent"].as_bool());
        }
        _ => {}
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(access: &mut Access, cursor: &Value) -> Value {
        access.read_test_events(&json!({"cursor":cursor}), false).unwrap()
    }

    fn emit(access: &mut Access, data: Value) {
        access.record_test_event(&json!({"protocol":"airdrop","event":"protocol.event","data":data}));
    }

    #[test]
    fn readers_are_independent_and_terminals_keep_their_request() {
        let mut a = Access::default();
        emit(&mut a, json!({"event":"asked","id":"r1"}));
        assert!(a.test_events.is_none());
        let start = read(&mut a, &json!(""));
        emit(&mut a, json!({"event":"asked","id":"r2","total":10,"files":[{"name":"private"}]}));
        let second = read(&mut a, &json!(""));
        emit(&mut a, json!({"event":"answered","id":"r2","how":"accepted"}));
        emit(&mut a, json!({"event":"asked","id":"r3","sender":"private"}));
        emit(&mut a, json!({"event":"lost","id":"r3","reason":"private"}));
        emit(&mut a, json!({"event":"stored","id":"r2","bytes":10,"receive_ms":9,"ack_sent":false,
                            "names":["private"],"peer":"private","address":"private"}));
        let page = read(&mut a, &start["cursor"]);
        assert_eq!(page, read(&mut a, &start["cursor"]));
        assert_eq!(page["events"][0]["files"], 1);
        assert_eq!(page["events"][3]["request"], 3);
        assert_eq!(page["events"][3]["event"], "lost");
        let saved = &page["events"][4];
        assert_eq!(saved["request"], 2);
        assert_eq!(saved["bytes"], 10);
        assert_eq!(saved["receive_ms"], 9);
        assert_eq!(saved["ack_sent"], false);
        assert!(!page.to_string().contains("private"));
        assert_eq!(read(&mut a, &second["cursor"])["events"][0]["seq"], 2);
        assert_eq!(read(&mut a, &page["cursor"])["events"], json!([]));
    }

    #[test]
    fn long_interleaved_uploads_keep_terminals_and_refresh_progress_for_live_readers() {
        let mut a = Access::default();
        let start = read(&mut a, &json!(""));
        emit(&mut a, json!({"event":"asked","id":"r1"}));
        emit(&mut a, json!({"event":"asked","id":"r2"}));
        emit(&mut a, json!({"event":"incoming","id":"r1","done":0}));
        let live = read(&mut a, &start["cursor"]);
        for n in 1..=1024 {
            emit(&mut a, json!({"event":"incoming","id":"r1","done":n}));
            emit(&mut a, json!({"event":"incoming","id":"r2","done":n+1}));
        }
        let updates = read(&mut a, &live["cursor"]);
        assert_eq!(updates["events"].as_array().unwrap().len(), 2);
        assert_eq!(updates["events"][0]["done"], 1024);
        assert_eq!(updates["events"][1]["done"], 1025);
        emit(&mut a, json!({"event":"stored","id":"r1","bytes":1024,"ack_sent":true}));
        emit(&mut a, json!({"event":"lost","id":"r2"}));
        let all = read(&mut a, &start["cursor"]);
        assert_eq!(all["gap"], false);
        assert_eq!(all["events"].as_array().unwrap().len(), 6);
        assert_eq!(all["events"][0]["event"], "asked");
        let end = read(&mut a, &updates["cursor"]);
        assert_eq!(end["events"][0]["ack_sent"], true);
        assert_eq!(end["events"][1]["event"], "lost");
        assert_eq!(end["cursor"], all["cursor"]);
    }

    #[test]
    fn pages_and_gaps_are_explicit() {
        let mut a = Access::default();
        let start = read(&mut a, &json!(""));
        for n in 1..=CAPACITY {
            emit(&mut a, json!({"event":"lost","id":format!("r{n}")}));
        }
        let first = read(&mut a, &start["cursor"]);
        assert_eq!(first["more"], true);
        assert_eq!(first["events"].as_array().unwrap().len(), PAGE);
        emit(&mut a, json!({"event":"stored","id":"r999"}));
        let stale = read(&mut a, &start["cursor"]);
        assert_eq!(stale["gap"], true);
        assert!(stale["cursor"].is_null());
        let mut page = first;
        let mut seen = PAGE;
        while page["more"] == true {
            page = read(&mut a, &page["cursor"]);
            for row in page["events"].as_array().unwrap() {
                seen += 1;
                assert_eq!(row["seq"], seen as u64);
            }
        }
        assert_eq!(seen, CAPACITY + 1);
        assert_eq!(page["events"][0]["event"], "stored");
        assert!(page["events"][0]["receive_ms"].is_null());
        assert!((page.to_string().len() as u64) < windrop_mcp::LIMIT);
    }

    #[test]
    fn reject_bad_cursors_and_invalidate_on_restart_and_revoke() {
        let mut a = Access::default();
        for cursor in [json!(null), json!(42), json!("bad"), json!("x".repeat(58))] {
            assert!(a.read_test_events(&json!({"cursor":cursor}), false).is_err());
        }
        let start = read(&mut a, &json!(""));
        a.record_test_event(&json!({"protocol":"localsend","event":"protocol.started"}));
        assert_eq!(read(&mut a, &start["cursor"])["gap"], false);
        a.record_test_event(&json!({"protocol":"airdrop","event":"protocol.stopped"}));
        let new = read(&mut a, &json!(""));
        assert_eq!(read(&mut a, &start["cursor"])["gap"], true);
        a.configure(&mut Default::default(), false, false);
        assert_eq!(read(&mut a, &new["cursor"])["gap"], true);
    }

    #[test]
    fn reject_untrusted_fields() {
        assert!(project(&json!({"event":"stored","id":"private"})).is_none());
        assert!(project(&json!({"event":"answered","id":"r1","how":"private"})).is_none());
        let row = project(&json!({"event":"stored","id":"r1","bytes":"private","ack_sent":"private"})).unwrap();
        assert!(!row.to_string().contains("private"));
        assert_eq!(project(&json!({"event":"lost","id":"r2","reason":"cancelled"})).unwrap()["event"], "cancelled");
        assert_eq!(project(&json!({"event":"lost","id":"r2","reason":"request body read timed out"})).unwrap()["event"], "timeout");
    }
}
