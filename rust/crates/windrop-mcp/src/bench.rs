// SPDX-License-Identifier: GPL-2.0-only
//! Markers belong to the client that requested the experiment. Both ends use
//! their own clocks. Local success is not a remote acknowledgment.
use serde_json::{json, Value};
use std::cell::RefCell;

thread_local! {static MARKER:RefCell<Option<Value>>=const{RefCell::new(None)};}
fn identity(v: &Value) -> Value {
    let r = &v["radio"];
    json!([
        v["version"],
        r["card"],
        r["effectiveMode"],
        r["pinChannel"],
        r["highThroughput"],
        r["dataPlaneAccel"],
        r["coexPlan"],
        r["stationWifi6"],
        r["fastUnlock"],
        v["buffers"],
        r["radioTrial"]
    ])
}
pub fn begin(mode: &str, v: &Value) -> Result<Value, &'static str> {
    if !matches!(mode, "peer" | "phone") {
        return Err("Expected peer or phone");
    }
    let marker = json!({"mode":mode,"since":v["unix_ms"],"lost_windows":v["lost_windows"],"profile":identity(v)});
    MARKER.with(|m| m.replace(Some(marker.clone())));
    Ok(
        json!({"session":marker,"next":if mode=="peer"{"Start peer mode at the other end. Send the same sample in both directions. Compare sender and receiver stages, size and SHA-256."}else{"Ask the user to send a sample on the phone or terminal, then call test_results and ask them to open the returned file."}}),
    )
}
pub fn results(v: &Value) -> Result<Value, &'static str> {
    let marker = MARKER
        .with(|m| m.borrow().clone())
        .ok_or("Call test_begin first")?;
    let since = marker["since"].as_u64().ok_or("Bad marker")?;
    if v["lost_windows"] != marker["lost_windows"]
        || v["unix_ms"].as_u64().unwrap_or(0) < since
        || identity(v) != marker["profile"]
    {
        return Err("Changed profile, clock or missing events: repeat this run");
    }
    let rows = |key: &str, field: &str| -> Result<Vec<Value>, &'static str> {
        let data = v[key].as_array().ok_or("No trace")?;
        let list = data
            .iter()
            .filter(|e| {
                if field.is_empty() {
                    e[0].as_u64().unwrap_or(0) > since
                } else {
                    e[field].as_u64().unwrap_or(0) > since
                }
            })
            .cloned()
            .collect::<Vec<_>>();
        if list.len() >= 32 {
            return Err("Window full: repeat with fewer transfers");
        }
        Ok(list)
    };
    let trace = rows("trace", "")?;
    let samples = rows("samples", "timestamp")?;
    let local = if trace.iter().any(|e| {
        matches!(
            e[2].as_str(),
            Some("failed" | "cancelled" | "declined" | "lost")
        )
    }) {
        "failure_observed"
    } else if trace
        .iter()
        .any(|e| matches!(e[2].as_str(), Some("stored" | "sent")))
    {
        "completion_observed"
    } else {
        "pending"
    };
    Ok(
        json!({"session":marker,"trace":trace,"samples":samples,"local":local,"remote":if marker["mode"]=="phone"{"await_user_confirmation"}else{"compare_peer_result"},"profile":v["radio"]}),
    )
}
fn median(values: &Value) -> Result<f64, &'static str> {
    let mut v = values
        .as_array()
        .ok_or("Expected samples")?
        .iter()
        .filter_map(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.)
        .collect::<Vec<_>>();
    if !(3..=32).contains(&v.len()) || v.len() != values.as_array().unwrap().len() {
        return Err("Use 3 to 32 positive samples per profile");
    }
    v.sort_by(f64::total_cmp);
    Ok(v[(v.len() - 1) / 2] / 2. + v[v.len() / 2] / 2.)
}
pub fn compare(args: &Value) -> Result<Value, &'static str> {
    let base = median(&args["baseline"])?;
    let candidate = median(&args["candidate"])?;
    let delta = (candidate / base - 1.) * 100.;
    if !delta.is_finite() {
        return Err("Invalid range");
    }
    Ok(
        json!({"baseline_median":base,"candidate_median":candidate,"gain_percent":delta,"faster":if delta>0.{"candidate"}else{"baseline"}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_results() {
        let mut v =
            json!({"trace":[[1,"mta","sent",9,9]],"samples":[],"unix_ms":2,"lost_windows":0});
        for mode in ["peer", "phone"] {
            begin(mode, &v).unwrap();
            assert_eq!(results(&v).unwrap()["local"], "pending");
            v["trace"] = json!([[3, "localsend", "stored", 9, 9]]);
            let result = results(&v).unwrap();
            assert_eq!(result["local"], "completion_observed");
            assert_ne!(result["remote"], "verified");
            v["trace"] = json!([]);
        }
        v["lost_windows"] = json!(1);
        assert!(results(&v).is_err());
    }
    #[test]
    fn matching_samples() {
        let v = compare(&json!({"baseline":[1,2,3],"candidate":[3,4,50]})).unwrap();
        assert_eq!(v["gain_percent"], 100.);
        assert!(compare(&json!({"baseline":[0],"candidate":[1]})).is_err());
    }
}
