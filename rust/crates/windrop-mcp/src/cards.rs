// SPDX-License-Identifier: GPL-2.0-only
//! Read-only lab: never install a driver, execute repository scripts or upload a report.
use serde_json::{json, Value};
use std::sync::OnceLock;

const INVALID: &str = "Expected a full PCI or USB hardware ID (not the instance path)";
fn index() -> &'static Value {
    static INDEX: OnceLock<Value> = OnceLock::new();
    INDEX.get_or_init(|| {
        serde_json::from_str(include_str!("../../../../sdk/radio/catalog.json"))
            .expect("checked radio index")
    })
}

fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn assess(id: &str, plan: bool) -> Result<Value, &'static str> {
    if id.len() > 96 {
        return Err(INVALID);
    }
    let id = id.trim().to_ascii_uppercase();
    let (bus, rest, device) = if let Some(s) = id.strip_prefix(r"PCI\VEN_") {
        ("PCI", s, "DEV_")
    } else {
        ("USB", id.strip_prefix(r"USB\VID_").ok_or(INVALID)?, "PID_")
    };
    let mut parts = rest.split('&');
    let vid = parts.next().ok_or(INVALID)?;
    let pid = parts
        .next()
        .and_then(|s| s.strip_prefix(device))
        .ok_or(INVALID)?;
    if !hex(vid, 4) || !hex(pid, 4) {
        return Err(INVALID);
    }
    let mut board = "";
    let mut rev = "";
    for field in parts {
        let (tag, val) = field.split_once('_').ok_or(INVALID)?;
        match (bus, tag) {
            ("PCI", "SUBSYS") if board.is_empty() && hex(val, 8) => board = val,
            ("USB", "MI") if board.is_empty() && hex(val, 2) => board = val,
            (_, "REV") if rev.is_empty() && hex(val, if bus == "PCI" { 2 } else { 4 }) => rev = val,
            _ => return Err(INVALID),
        }
    }
    let key = format!("{bus}:{vid}:{pid}");
    let db = index();
    let row = &db["bindings"][&key];
    let routes = &db["routes"];
    let mut result = if let Some(mi) = row["mi"].as_str().filter(|mi| *mi != board) {
        json!({"level":"interface-mismatch","next":format!("Select Wi-Fi MI_{mi} only. Do not bind this interface.")})
    } else if let Some(verified) = row["verifiedBoards"].as_object() {
        if board.is_empty() {
            json!({"level":"need-board","next":"Provide the full PCI SUBSYS. Automatic takeover is restricted to verified board(s)."})
        } else if let Some(family) = verified.get(board) {
            json!({"level":"listed","backend":row["backend"],"family":family,"next":"Verify service profile and firmware. A listed ID is not a hardware test."})
        } else {
            json!({"level":"unsupported-board","next":format!("Unverified OEM board ({board}). Keep the native driver in place; automatic takeover is restricted to verified board(s).")})
        }
    } else if row["boards"].is_object() && board.is_empty() {
        json!({"level":"need-board","next":"Provide the full PCI SUBSYS for this shared device ID."})
    } else if row.is_object() {
        let family = row["boards"].get(board).unwrap_or(&row["family"]);
        json!({"level":"listed","backend":row["backend"],"family":family,"next":"Verify service profile and firmware. A listed ID is not a hardware test."})
    } else {
        routes.get(format!("{key}:{board}")).or_else(||routes.get(&key)).cloned()
            .unwrap_or_else(||json!({"level":"research","next":"Collect bus, RF, firmware and upstream evidence. No confirmed backend."}))
    };
    result["key"] = json!(key);
    result["board_or_mi"] = json!(board);
    result["revision"] = json!(rev);
    if plan {
        result["offline"] = json!([r".\dev.ps1 doctor", r".\dev.ps1 check", r".\dev.ps1 test"]);
        if let Some(backend) = result["backend"].as_str() {
            let mut files = db["files"]["common"].clone();
            if let Some(paths) = files.as_array_mut() {
                paths.push(db["files"][bus].clone());
                paths.push(if backend == "devourer" {
                    json!("scripts/build-radio-rtl.ps1")
                } else {
                    json!(format!("{backend}/radio.json"))
                });
            }
            let build = db["builds"][backend]
                .as_str()
                .ok_or("Missing build target")?;
            result["build"] = json!(format!(r".\dev.ps1 build {build}"));
            result["inspect"] = files;
        }
    }
    Ok(result)
}

pub fn identify(s: &Value) -> Result<Value, &'static str> {
    let win = &s["windows_evidence"];
    let devices = &win["net_devices"];
    let rows = devices["rows"]
        .as_array()
        .ok_or("No adapter inventory; use dev.ps1 card on the test PC")?;
    let found:Vec<_>=rows.iter().filter_map(|r|{
        let id=r["hardwareId"].as_str()?;
        let advice=assess(id,false).ok()?;
        Some(json!({"hardwareId":id,"name":r["DeviceDesc"],"driver":r["DriverVersion"],"assessment":advice}))
    }).collect();
    Ok(
        json!({"windows_build":win["windows"]["CurrentBuildNumber"],"network_adapters":found,"omitted":devices["omitted"],"next":"Select the Wi-Fi adapter by full ID. Wired devices can also appear."}),
    )
}

pub fn status(s: &Value, window: Option<&Value>) -> Value {
    let radio = &s["radio"];
    let seen = |event: &str| {
        window
            .and_then(|w| w["trace"].as_array())
            .map(|rows| rows.iter().any(|e| e[1] == "airdrop" && e[2] == event))
    };
    let stage = if s["service_connected"] == false {
        "service_offline"
    } else if radio["deaf"] == true {
        "rx_stalled"
    } else if radio["radio"] != "on" {
        "check_radio_state"
    } else if window.is_none() {
        "start_or_repeat_test_window"
    } else if seen("sent") != Some(true) {
        "await_local_airdrop_send"
    } else if seen("stored") != Some(true) {
        "await_local_airdrop_receive"
    } else {
        "confirm_peer_and_restore"
    };
    json!({"stage":stage,"service_connected":s["service_connected"],"hardwareId":radio["hardwareId"],
        "radio":radio["radio"],"channel":radio["channel"],"mode":radio["effectiveMode"],
        "window":window.map(|w|&w["session"]),"local_airdrop_sent":seen("sent"),"local_airdrop_stored":seen("stored"),
        "manual":["Verify firmware and AWDL RX in one run log","Confirm peer receipt and open files","Stop AirDrop; confirm Windows Wi-Fi returns","Retest after sleep",
            "multi_peer_switch (if available) — Test A -> B -> A across Apple devices without restarting",
            "concurrent_channel_relation — Record AP and AWDL channels (same/cross-channel) and Windows background traffic (idle/busy)"]})
}

pub fn handoff(id: &str) -> Result<Value, &'static str> {
    let mut result = assess(id, true)?;
    result["evidence"] = json!({"commit_and_build_hash":null,"windows_and_driver":null,"peer_and_os":null,
        "radio_ready_channel":null,"awdl_rx":null,"peer_observed_tx":null,"sent":null,"received":null,
        "multi_peer_switch":null,"concurrent_channel_relation":null,
        "wifi_restored":null,"resume":null,"first_failure":null,"next_owner":null});
    result["instructions"]=json!("Fill only observed evidence for this ID, redact logs, keep unknowns null. No upload. Use prepare_feedback before sharing.");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hardware_boundaries() {
        let tests: Value =
            serde_json::from_str(include_str!("../../../../sdk/radio/cases.json")).unwrap();
        for t in tests.as_array().unwrap() {
            let id = t[0].as_str().unwrap();
            let a = assess(id, true);
            if t[1] == "invalid" {
                assert!(a.is_err(), "{id}");
                continue;
            }
            let a = a.unwrap();
            assert_eq!(a["level"], t[1], "{id}");
            if !t[2].is_null() {
                assert_eq!(a["family"], t[2], "{id}")
            }
        }
        let evidence = &handoff(r"PCI\VEN_8086&DEV_A370").unwrap()["evidence"];
        assert_eq!(evidence.get("sent"), Some(&Value::Null));
        let checklist = status(&json!({}), None);
        for key in ["multi_peer_switch", "concurrent_channel_relation"] {
            assert_eq!(evidence.get(key), Some(&Value::Null));
            assert!(checklist["manual"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item.as_str().unwrap().starts_with(key)));
        }
    }
    #[test]
    fn local_evidence_is_not_peer_verification() {
        let s = json!({"radio":{"radio":"on","channel":149}});
        assert!(status(&s, None)["local_airdrop_sent"].is_null());
        let w = json!({"trace":[[1,"localsend","sent"],[2,"airdrop","stored"]]});
        assert_eq!(status(&s, Some(&w))["stage"], "await_local_airdrop_send");
        assert_eq!(status(&s, Some(&w))["local_airdrop_stored"], true);
        let s = json!({"windows_evidence":{"net_devices":{"rows":[{"hardwareId":"PCI\\VEN_8086&DEV_A370","secret":"hidden"}]}}});
        let inventory = identify(&s).unwrap();
        assert_eq!(inventory["network_adapters"][0]["assessment"]["backend"], "iwmradio");
        assert!(!inventory.to_string().contains("hidden"));
    }
}
