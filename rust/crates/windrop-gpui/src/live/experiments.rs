// SPDX-License-Identifier: GPL-2.0-only
//! Per-user declarations. Only the hardware form translates bindings to commands.
use super::*;
use windrop_core::store::StoreCatalog;
use std::{
    collections::HashSet,
    io::{Read, Write},
};
const MAX: usize = 32768;
fn label(v: &Value, max: usize) -> bool {
    v.as_str().is_some_and(|s| {
        !s.trim().is_empty()
            && s.chars().count() <= max
            && !s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    })
}
fn id(v: &Value) -> bool {
    label(v, 48)
        && v.as_str()
            .unwrap()
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}
fn hardware(v: &Value) -> bool {
    let s = v.as_str().unwrap_or_default();
    let Some((vid, pid)) = s
        .strip_prefix("PCI\\VEN_")
        .and_then(|s| s.split_once("&DEV_"))
        .or_else(|| {
            s.strip_prefix("USB\\VID_")
                .and_then(|s| s.split_once("&PID_"))
        })
    else {
        return false;
    };
    [vid, pid]
        .iter()
        .all(|x| x.len() == 4 && x.bytes().all(|b| b.is_ascii_hexdigit()))
}
fn binding(k: &str, v: &Value) -> bool {
    if let Some((p, key)) = windrop_transfer::tuning::field(k) {
        return windrop_transfer::tuning::valid(p, &json!({key:v}));
    }
    if k == "pinChannel" {
        matches!(v.as_u64(), Some(0 | 6 | 44 | 149))
    } else {
        windrop_transfer::tuning::FLAGS.contains(&k) && v.is_boolean()
    }
}
fn valid(v: &Value) -> bool {
    let mut seen = HashSet::new();
    v.as_object().is_some_and(|m| m.len() == 7)
        && v["schema"] == "nekoexp/1"
        && id(&v["id"])
        && label(&v["name"], 28)
        && label(&v["author"], 40)
        && label(&v["version"], 16)
        && v["hardware"]
            .as_array()
            .is_some_and(|ids| (1..=64).contains(&ids.len()) && ids.iter().all(hardware))
        && v["features"].as_array().is_some_and(|a| {
            (1..=16).contains(&a.len())
                && a.iter().all(|f| {
                    let (Some(on), Some(off)) = (f["on"].as_object(), f["off"].as_object()) else {
                        return false;
                    };
                    f.as_object().unwrap().len() == 5
                        && id(&f["id"])
                        && seen.insert(f["id"].as_str().unwrap())
                        && label(&f["name"], 26)
                        && label(&f["hint"], 140)
                        && !on.is_empty()
                        && on.len() == off.len()
                        && on.iter().all(|(k, v)| {
                            binding(k, v) && binding(k, &f["off"][k]) && v != &f["off"][k]
                        })
                })
        })
}
impl Desktop {
    fn experiment_path(&self) -> std::path::PathBuf {
        self.core
            .paths()
            .settings
            .with_file_name("experiments-v1.json")
    }
    pub(super) fn experiments(&self) -> Vec<Value> {
        let Ok(file) = std::fs::File::open(self.experiment_path()) else {
            return vec![];
        };
        let Ok(mut packs) = serde_json::from_reader::<_, Vec<Value>>(file.take(2 * 1024 * 1024))
        else {
            return vec![];
        };
        packs.truncate(32);
        packs.retain(valid);
        packs
    }
    pub(super) async fn experiment_action(&self, name: &str, a: &Value) -> Reply {
        let invalid = || L::t("mcp.invalid");
        let new = match name {
            "experiment_install" => {
                let entry = a.clone();
                if !self.catalog.lock().unwrap().experiments.contains(&entry) {
                    return Err(invalid());
                }
                let bytes = StoreCatalog::download_experiment(&entry)
                    .await
                    .ok_or_else(invalid)?;
                let v: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
                if ["id", "version", "author", "name", "hardware"]
                    .iter()
                    .any(|k| entry[*k] != v[*k])
                {
                    return Err(invalid());
                }
                Some(v)
            }
            "experiment_file" => {
                let mut bytes = Vec::new();
                let path = a["path"].as_str().ok_or_else(invalid)?;
                std::fs::File::open(path)
                    .map_err(err)?
                    .take(MAX as u64 + 1)
                    .read_to_end(&mut bytes)
                    .map_err(err)?;
                if bytes.len() > MAX {
                    return Err(invalid());
                }
                Some(serde_json::from_slice(&bytes).map_err(|_| invalid())?)
            }
            "experiment_remove" => None,
            _ => return Err(invalid()),
        };
        let mut packs = self.experiments();
        if let Some(v) = new {
            if !valid(&v) || packs.len() >= 32 || packs.iter().any(|x| x["id"] == v["id"]) {
                return Err(invalid());
            }
            packs.push(v);
        } else {
            packs.retain(|p| p["id"] != a["id"]);
        }
        let path = self.experiment_path();
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?).map_err(err)?;
        temp.write_all(&serde_json::to_vec(&packs).map_err(err)?)
            .map_err(err)?;
        temp.as_file().sync_all().map_err(err)?;
        temp.persist(path).map_err(err)?;
        Ok(json!(L::t("mcp.done")))
    }
}
#[cfg(test)]
pub(super) fn test_pack() -> Value {
    json!({
        "schema": "nekoexp/1", "id": "test-only", "version": "1.0.0",
        "name": "Fixture", "author": "Test", "hardware": [r"USB\VID_FFFF&PID_FFFF"],
        "features": [{
            "id": "test", "name": "Test", "hint": "Test",
            "on": {"pinChannel": 6}, "off": {"pinChannel": 0}
        }]
    })
}

#[cfg(test)]
#[test]
fn package_contract() {
    let pkg = test_pack();
    assert!(valid(&pkg));
    let mut perf = pkg.clone();
    perf["features"][0]["on"] = json!({"airdrop.fileRead":384,"xiaomi-lyra.receiveLanes":4});
    perf["features"][0]["off"] = json!({"airdrop.fileRead":512,"xiaomi-lyra.receiveLanes":8});
    assert!(valid(&perf));
    perf["features"][0]["on"]["xiaomi-lyra.receiveLanes"] = json!(9);
    assert!(!valid(&perf));
    let data = serde_json::to_vec(&pkg).unwrap();
    let mut entry = pkg.clone();
    entry.as_object_mut().unwrap().remove("features");
    entry["download"] = json!("https://example.invalid/test-only.nekoexp");
    entry["sha256"] = json!(windrop_contracts::service_protocol::sha256_hex(&data));
    let mut entries = Vec::new();
    StoreCatalog::experiment_entries(
        &json!({"experiments": [entry]}).to_string(),
        "test",
        &mut entries,
    );
    assert_eq!(entries.len(), 1);
    let hash = entries[0]["sha256"].as_str().unwrap();
    assert!(StoreCatalog::verify_bytes_sha256(&data, hash));
    assert!(!StoreCatalog::verify_bytes_sha256(b"modified", hash));
    for (path, v) in [
        ("/hardware/0", json!("*")),
        ("/features/0/on", json!({"run":"cmd"})),
        ("/features/0/on/pinChannel", json!("true")),
        ("/features/0/off", json!({})),
        ("/schema", json!("nekoexp/2")),
    ] {
        let mut bad = pkg.clone();
        *bad.pointer_mut(path).unwrap() = v;
        assert!(!valid(&bad));
    }
    let mut bad = pkg.clone();
    bad["exe"] = json!("a");
    assert!(!valid(&bad));
}
