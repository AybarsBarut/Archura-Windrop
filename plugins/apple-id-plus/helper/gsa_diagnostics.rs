// SPDX-License-Identifier: GPL-2.0-only
//! Pure, bounded diagnostics; never serializes the source plist or error text.
//! hsc is not the HTTP status. Neither field alone establishes a failure cause.
use plist::{Dictionary, Value};
use serde_json::{Value as Json, json};

const FLAGS: [&str; 4] = [
    "isAnisetteResyncRequired",
    "isAnisetteReprovisionRequired",
    "isURLSwitchingRequired",
    "isSecondaryActionRequired",
];

fn scope(dictionary: Option<&Dictionary>, shape: &'static str) -> Json {
    // Never infer ec from em: error prose can mention unrelated codes.
    let ec = match dictionary.and_then(|d| d.get("ec")) {
        None => "missing",
        Some(value) => match value.as_signed_integer() {
            Some(0) => "0",
            Some(-22410) => "-22410",
            Some(-27952) => "-27952",
            Some(-21669) => "-21669",
            Some(-20101) => "-20101",
            Some(-20209) => "-20209",
            Some(_) => "other",
            None => "invalid",
        },
    };
    let hsc = dictionary.and_then(|d| d.get("hsc"));
    // Restrict output to HTTP-style codes; no strings, reals, booleans or arbitrary IDs.
    // Presence/type remains observable when the server returns a different format.
    let code = hsc
        .and_then(Value::as_signed_integer)
        .filter(|n| (100..=599).contains(n));
    let hsc_state = match hsc {
        None => "missing",
        Some(_) if code.is_some() => "valid",
        _ => "invalid",
    };
    let mut flags = serde_json::Map::new();
    for name in FLAGS {
        let state = match dictionary.and_then(|d| d.get(name)) {
            None => "missing",
            Some(Value::Boolean(true)) => "true",
            Some(Value::Boolean(false)) => "false",
            _ => "present-invalid",
        };
        flags.insert(name.into(), state.into());
    }
    json!({"shape": shape, "ec": ec, "hsc_state": hsc_state, "hsc": code, "flags": flags})
}

/// Summarize two scopes separately; never search recursively or resolve conflicts.
/// Call before the existing check(), without modifying its return/error behavior.
pub(crate) fn summarize(response: &Dictionary, http: u16) -> Json {
    let status = match response.get("Status") {
        Some(Value::Dictionary(d)) => scope(Some(d), "dictionary"),
        None => scope(None, "missing"),
        _ => scope(None, "invalid"),
    };
    json!({
        "ev": "gsa_diagnostic",
        "http": (100..=599).contains(&http).then_some(http),
        "response": scope(Some(response), "dictionary"),
        "status": status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_protocol_error_from_http_and_prose() {
        for (value, expected) in [
            (Value::from(-22410_i64), "-22410"),
            (Value::from(-27952_i64), "-27952"),
            (Value::from(0_i64), "0"),
            (Value::from(123456789_i64), "other"),
            (Value::from("-22410"), "invalid"),
        ] {
            let mut status = Dictionary::new();
            status.insert("ec".into(), value);
            status.insert("em".into(), "SECRET mentions -22410".into());
            status.insert("hsc".into(), 200_i64.into());
            let mut response = Dictionary::new();
            response.insert("Status".into(), Value::Dictionary(status));
            let out = summarize(&response, 200);
            assert_eq!(out["status"]["ec"], expected);
            assert_eq!(out["response"]["ec"], "missing");
            assert_eq!(out["status"]["hsc"], 200);
            assert!(!out.to_string().contains("SECRET"));
            assert!(!out.to_string().contains("123456789"));
        }
    }

    #[test]
    fn records_hsc_without_inventing_flags() {
        for hsc in [409_i64, 433, 434, 435] {
            let mut status = Dictionary::new();
            status.insert("hsc".into(), hsc.into());
            let mut response = Dictionary::new();
            response.insert("Status".into(), Value::Dictionary(status));
            let snapshot = response.clone();
            let out = summarize(&response, 200);
            assert_eq!(out["http"], 200);
            assert_eq!(out["status"]["hsc"], hsc);
            assert_eq!(out["status"]["hsc_state"], "valid");
            assert_eq!(out["response"]["hsc_state"], "missing");
            assert_eq!(out["status"]["flags"][FLAGS[0]], "missing");
            assert_eq!(response, snapshot);
        }
    }

    #[test]
    fn preserves_conflicting_scopes_and_boolean_states() {
        let mut status = Dictionary::new();
        status.insert("hsc".into(), 434_i64.into());
        status.insert(FLAGS[0].into(), false.into());
        let mut response = Dictionary::new();
        response.insert("hsc".into(), 433_i64.into());
        response.insert(FLAGS[0].into(), true.into());
        response.insert("Status".into(), Value::Dictionary(status));
        let out = summarize(&response, 401);
        assert_eq!(out["response"]["hsc"], 433);
        assert_eq!(out["status"]["hsc"], 434);
        assert_eq!(out["response"]["flags"][FLAGS[0]], "true");
        assert_eq!(out["status"]["flags"][FLAGS[0]], "false");
    }

    #[test]
    fn handles_missing_and_invalid_status() {
        let mut response = Dictionary::new();
        assert_eq!(summarize(&response, 200)["status"]["shape"], "missing");
        response.insert("Status".into(), "synthetic-secret".into());
        assert_eq!(summarize(&response, 200)["status"]["shape"], "invalid");
    }

    #[test]
    fn rejects_noninteger_or_unbounded_hsc() {
        for invalid in [
            Value::from("434"),
            Value::from(true),
            Value::Real(434.0),
            Value::from(-22410_i64),
            Value::from(99_i64),
            Value::from(600_i64),
            Value::from(u64::MAX),
            Value::Array(vec![]),
        ] {
            let mut response = Dictionary::new();
            response.insert("hsc".into(), invalid.clone());
            response.insert("Status".into(), Value::Dictionary(response.clone()));
            let out = summarize(&response, 200);
            for key in ["response", "status"] {
                assert_eq!(out[key]["hsc_state"], "invalid");
                assert!(out[key]["hsc"].is_null());
            }
        }
    }

    #[test]
    fn never_serializes_secrets_or_unrecognized_fields() {
        let secret = "SYNTHETIC-SECRET-do-not-output";
        let mut status = Dictionary::new();
        for key in [
            "em",
            "token",
            "anisetteResyncData",
            "urlSwitchingData",
            "hsc",
            FLAGS[0],
        ] {
            status.insert(key.into(), secret.repeat(1000).into());
        }
        let mut response = status.clone();
        response.insert("Status".into(), Value::Dictionary(status));
        let out = summarize(&response, 999);
        let text = out.to_string();
        assert!(!text.contains(secret));
        assert!(!text.contains("anisetteResyncData"));
        assert!(text.len() < 1024);
        assert!(out["http"].is_null());
        assert_eq!(out["status"]["flags"][FLAGS[0]], "present-invalid");
    }
}
