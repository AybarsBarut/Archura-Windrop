// SPDX-License-Identifier: GPL-2.0-only OR GPL-3.0-only
//! V1 transfer knobs. Sizes are KiB; lane counts are integers. Each native protocol runs in a separate
//! process. Capture sizes once per connection/file, never in the hot loop.
use serde_json::{json, Value};
use std::sync::Mutex;

pub const PROTOCOLS: [&str; 7] = [
    "airdrop",
    "localsend",
    "quickshare",
    "mta",
    "xiaomi",
    "xiaomi-lyra",
    "huaweishare",
];
// Key, default, minimum, maximum. Framing limits and codec block sizes are fixed.
pub fn catalog(protocol: &str) -> &'static [(&'static str, u64, u64, u64)] {
    match protocol {
        "airdrop" => &[
            ("tcpSend", 4096, 128, 8192),
            ("tcpReceive", 4096, 128, 8192),
            ("httpRead", 256, 16, 512),
            ("fileRead", 512, 16, 2048),
            ("flushThreshold", 64, 8, 512),
            ("diskWrite", 1024, 32, 2048),
            ("dvzipRead", 256, 16, 1024),
            ("zipRead", 256, 16, 1024),
        ],
        "localsend" => &[("fileRead", 128, 8, 1024), ("receiveCopy", 128, 8, 1024)],
        "quickshare" => &[
            ("lanChunk", 64, 4, 64),
            ("bluetoothChunk", 16, 1, 16),
            ("relaySend", 16, 4, 256),
            ("relayReceive", 16, 4, 256),
        ],
        "mta" => &[("archiveCopy", 128, 8, 1024), ("download", 128, 8, 1024)],
        "xiaomi" => &[("download", 128, 8, 1024)],
        "xiaomi-lyra" => &[
            ("sendLanes", 32, 1, 32),
            ("receiveLanes", 8, 1, 8),
            ("hashRead", 256, 8, 1024),
            ("fileRead", 64, 4, 64),
        ],
        "huaweishare" => &[
            ("fileRead", 1024, 16, 2048),
            ("streamRead", 64, 8, 512),
            ("streamWrite", 64, 8, 512),
            ("controlRead", 64, 8, 512),
        ],
        _ => &[],
    }
}
pub fn unit(key: &str) -> &'static str {
    if matches!(key, "sendLanes" | "receiveLanes") {
        "count"
    } else {
        "KiB"
    }
}
pub fn field(key: &str) -> Option<(&str, &str)> {
    let (p, k) = key.split_once('.')?;
    catalog(p)
        .iter()
        .any(|entry| entry.0 == k)
        .then_some((p, k))
}
pub fn limits(protocol: &str) -> Value {
    let mut v = json!({});
    for &(key, default, min, max) in catalog(protocol) {
        v[key] = json!({"default":default,"min":min,"max":max,"unit":unit(key)});
    }
    v
}
pub fn valid(protocol: &str, settings: &Value) -> bool {
    let Some(map) = settings.as_object() else {
        return false;
    };
    let options = catalog(protocol);
    !options.is_empty()
        && map.iter().all(|(k, v)| {
            options.iter().any(|(name, _, min, max)| {
                k == name && v.as_u64().is_some_and(|x| (*min..=*max).contains(&x))
            })
        })
}
pub fn resolved(protocol: &str, settings: &Value) -> Value {
    let mut v = json!({});
    for &(key, default, min, max) in catalog(protocol) {
        v[key] = json!(settings[key]
            .as_u64()
            .filter(|n| (min..=max).contains(n))
            .unwrap_or(default));
    }
    v
}
static ACTIVE: Mutex<Value> = Mutex::new(Value::Null);
static SOCKET: Mutex<Option<(usize, usize)>> = Mutex::new(None);
pub fn size(protocol: &str, key: &str) -> usize {
    value(protocol, key) * if unit(key) == "KiB" { 1024 } else { 1 }
}
pub fn value(protocol: &str, key: &str) -> usize {
    let opts = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let &(_, default, min, max) = catalog(protocol)
        .iter()
        .find(|v| v.0 == key)
        .expect("registered buffer");
    opts[key]
        .as_u64()
        .filter(|x| (min..=max).contains(x))
        .unwrap_or(default) as usize
}
pub fn socket_observed(tx: usize, rx: usize) {
    *SOCKET.lock().unwrap_or_else(|e| e.into_inner()) = Some((tx, rx));
}
pub fn command(protocol: &str, cmd: &Value) -> Value {
    let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(data) = cmd.get("values") {
        if !valid(protocol, data) {
            return json!({"event":"buffer-status","error":"invalid_settings"});
        }
        *active = data.clone();
        *SOCKET.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    let socket = SOCKET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .map(|(tx, rx)| json!({"tcpSend":tx,"tcpReceive":rx}));
    json!({"event":"buffer-status","request":cmd["request"],"settings":resolved(protocol,&active),"socketBytes":socket})
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_bounds_and_reset() {
        for p in PROTOCOLS {
            for &(key, d, lo, hi) in catalog(p) {
                assert_eq!(value(p, key), d as usize);
                for value in [
                    json!(-1),
                    json!(false),
                    json!(1.5),
                    json!(hi + 1),
                    json!(lo - 1),
                ] {
                    assert!(!valid(p, &json!({key:value})))
                }
                for value in [lo, lo + 1, hi] {
                    let result = command(p, &json!({"values":{key:value}}));
                    assert_eq!(result["settings"][key], value);
                    assert_eq!(self::value(p, key), value as usize);
                }
                command(p, &json!({"values":{}}));
                assert_eq!(value(p, key), d as usize);
            }
        }
        assert!(!valid("localsend", &json!({"tcpSend":1024})));
        assert!(!valid("airdrop", &json!({"dir":"C:"})));
    }
}

/// Portable settings, never permissions or executable instructions.
pub const FLAGS: [&str; 5] = [
    "highThroughput",
    "dataPlaneAccel",
    "coexPlan",
    "stationWifi6",
    "fastUnlock",
];

fn digest(body: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut canonical = body.clone();
    canonical.sort_all_objects();
    hex::encode(Sha256::digest(serde_json::to_vec(&canonical).unwrap()))
}
pub fn export(buffers: Value, radio: &Value) -> Value {
    let mut options = json!({});
    for key in FLAGS {
        if radio["supportedOptions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == key))
            && radio[key].is_boolean()
        {
            options[key] = if radio["radioTrial"]["key"] == key {
                radio["radioTrial"]["on"].clone()
            } else {
                radio[key].clone()
            };
        }
    }
    if radio["hardwareId"].is_string()
        && matches!(radio["pinChannel"].as_u64(), Some(0 | 6 | 44 | 149))
    {
        options["pinChannel"] = if radio["radioTrial"]["key"] == "pinChannel" {
            radio["radioTrial"]["on"].clone()
        } else {
            radio["pinChannel"].clone()
        };
    }
    let body = json!({"schema":"nekotune/1","card":radio["hardwareId"].as_str().or_else(||radio["card"].as_str()).unwrap_or(""),"transfer":buffers,"radio":options});
    json!({"sha256":digest(&body),"profile":body})
}
pub fn validate(file: &Value, radio: &Value) -> bool {
    let v = &file["profile"];
    if file.as_object().is_none_or(|m| m.len() != 2)
        || v.as_object().is_none_or(|m| m.len() != 4)
        || v["schema"] != "nekotune/1"
        || !v["card"].is_string()
        || file["sha256"] != digest(v)
        || v["transfer"]
            .as_object()
            .is_none_or(|m| m.len() != PROTOCOLS.len())
        || !PROTOCOLS.iter().all(|p| {
            valid(p, &v["transfer"][*p])
                && v["transfer"][*p].as_object().unwrap().len() == catalog(p).len()
        })
    {
        return false;
    }
    v["radio"].as_object().is_some_and(|opts| {
        opts.is_empty()
            || (v["card"].as_str()
                == radio["hardwareId"]
                    .as_str()
                    .or_else(|| radio["card"].as_str())
                && v["card"] != ""
                && opts.iter().all(|(key, value)| {
                    if key == "pinChannel" {
                        matches!(value.as_u64(), Some(0 | 6 | 44 | 149))
                    } else {
                        FLAGS.contains(&key.as_str())
                            && value.is_boolean()
                            && radio["supportedOptions"]
                                .as_array()
                                .is_some_and(|a| a.iter().any(|i| i == key))
                    }
                }))
    })
}
#[cfg(test)]
#[test]
fn profile_contract() {
    let radio = json!({"card":"demo","supportedOptions":["fastUnlock"],"fastUnlock":false});
    let mut file = export(
        Value::Object(
            PROTOCOLS
                .iter()
                .map(|p| (p.to_string(), resolved(p, &Value::Null)))
                .collect(),
        ),
        &radio,
    );
    assert!(validate(&file, &radio));
    assert!(!validate(&file, &Value::Null));
    file["profile"]["transfer"]["localsend"]["fileRead"] = json!(512);
    assert!(!validate(&file, &radio));
    file["sha256"] = json!(digest(&file["profile"]));
    assert!(validate(&file, &radio));
    file["profile"]["transfer"]["airdrop"]["tcpSend"] = json!(999999);
    file["sha256"] = json!(digest(&file["profile"]));
    assert!(!validate(&file, &radio));
    file["profile"]["radio"]["write"] = json!(true);
    file["sha256"] = json!(digest(&file["profile"]));
    assert!(!validate(&file, &radio));
}
