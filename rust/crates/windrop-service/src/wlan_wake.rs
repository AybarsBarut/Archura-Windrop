// SPDX-License-Identifier: GPL-2.0-only
use crate::storage::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::*,
};
pub const SETTINGS: [(&str, &str); 3] = [
    ("MSPower_DeviceEnable", "Enable"),
    ("MSPower_DeviceWakeEnable", "Enable"),
    (
        "MSNdis_DeviceWakeOnMagicPacketOnly",
        "EnableWakeOnMagicPacketOnly",
    ),
];
type Values = BTreeMap<String, bool>;
pub fn to_enable(saved: &Values, now: &Values) -> Vec<&'static str> {
    SETTINGS
        .iter()
        .map(|s| s.0)
        .filter(|s| saved.get(*s) == Some(&true) && now.get(*s) == Some(&false))
        .collect()
}
pub fn from_vendor_driver(v: &Values) -> bool {
    v.contains_key(SETTINGS[2].0)
}
pub fn parse_wake_json(json: &str) -> Option<Values> {
    let mut v: Values = serde_json::from_str(json.trim()).ok()?;
    v.retain(|k, _| SETTINGS.iter().any(|s| s.0 == k));
    Some(v)
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Saved {
    instance_id: String,
    values: Values,
}
pub trait Backend {
    fn read(&self, id: &str) -> Option<Values>;
    fn enable(&self, id: &str, classes: &[&str]) -> bool;
}
pub struct Cim;
fn cim(id: &str, enable: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    let script = r#"
$ErrorActionPreference='Stop'
$id=$env:WINDROP_WAKE_DEVICE
$want=$env:WINDROP_WAKE_ENABLE -split ','
$out=[ordered]@{}
foreach ($s in @(@('MSPower_DeviceEnable','Enable'),@('MSPower_DeviceWakeEnable','Enable'),@('MSNdis_DeviceWakeOnMagicPacketOnly','EnableWakeOnMagicPacketOnly'))) {
 if ($env:WINDROP_WAKE_ENABLE -and $want -notcontains $s[0]) {continue}
 $i=Get-CimInstance -Namespace root\wmi -ClassName $s[0] -ErrorAction SilentlyContinue | Where-Object { "$($_.InstanceName)".StartsWith($id,[StringComparison]::OrdinalIgnoreCase) } | Select-Object -First 1
 if ($env:WINDROP_WAKE_ENABLE) {
 if (!$i) {throw 'missing setting'}
 Set-CimInstance -InputObject $i -Property @{ $s[1]=$true }
 } elseif ($i) { $out[$s[0]]=[bool]$i.($s[1]) }
}
$out | ConvertTo-Json -Compress
"#;
    let mut cmd = Command::new(
        PathBuf::from(std::env::var_os("SystemRoot")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("WINDROP_WAKE_DEVICE", id)
        .env("WINDROP_WAKE_ENABLE", enable);
    run(cmd, 30).ok()
}
impl Backend for Cim {
    fn read(&self, id: &str) -> Option<Values> {
        parse_wake_json(&cim(id, "")?)
    }
    fn enable(&self, id: &str, c: &[&str]) -> bool {
        cim(id, &c.join(",")).is_some()
    }
}
const FILE: &str = "wlan-wake.json";
pub fn save(dir: &Path, id: &str, b: &dyn Backend) {
    let Some(values) = b.read(id).filter(from_vendor_driver) else {
        return;
    };
    let path = dir.join(FILE);
    if !values.values().any(|v| *v) {
        let _ = fs::remove_file(path);
        return;
    }
    let data = serde_json::to_vec(&Saved {
        instance_id: id.into(),
        values,
    })
    .unwrap();
    if check(&path).is_ok() && fs::read(&path).ok().as_ref() != Some(&data) {
        let _ = atomic(&path, &data);
    }
}
pub fn restore(dir: &Path, id: &str, b: &dyn Backend, cancel: &dyn Fn() -> bool) -> bool {
    let path = dir.join(FILE);
    let Some(saved) = check(&path)
        .ok()
        .and_then(|_| fs::read(path).ok())
        .and_then(|v| serde_json::from_slice::<Saved>(&v).ok())
    else {
        return true;
    };
    if !saved.instance_id.eq_ignore_ascii_case(id) {
        return true;
    }
    let start = Instant::now();
    while !cancel() {
        if let Some(now) = b.read(id).filter(from_vendor_driver) {
            let c = to_enable(&saved.values, &now);
            return c.is_empty() || !cancel() && b.enable(id, &c);
        }
        if start.elapsed().as_secs() >= 30 {
            break;
        }
        std::thread::sleep(Duration::from_secs(2))
    }
    false
}
pub fn sync(dir: &Path, id: &str, b: &dyn Backend, cancel: &dyn Fn() -> bool) {
    if restore(dir, id, b, cancel) && !cancel() {
        save(dir, id, b)
    }
}
#[cfg_attr(test, test)]
pub fn selftest() {
    let [a, b, c] = SETTINGS.map(|s| s.0);
    let on = Values::from([(a.into(), true), (b.into(), true), (c.into(), true)]);
    let mut reset = on.clone();
    reset.insert(b.into(), false);
    reset.insert(c.into(), false);
    assert_eq!(to_enable(&on, &reset), [b, c]);
    assert!(to_enable(&reset, &on).is_empty());
    assert!(to_enable(&on, &on).is_empty());
    assert_eq!(to_enable(&on, &Values::from([(b.into(), false)])), [b]);
    assert!(from_vendor_driver(&reset));
    assert!(!from_vendor_driver(&Values::from([
        (a.into(), false),
        (b.into(), false)
    ])));
    assert_eq!(
        parse_wake_json(r#"{"MSPower_DeviceWakeEnable":true,"Other":true}"#),
        Some(Values::from([(b.into(), true)]))
    );
    assert!(parse_wake_json("not json").is_none());
    assert_eq!(parse_wake_json("{}"), Some(Values::new()));
    struct Fake(Values);
    impl Backend for Fake {
        fn read(&self, _: &str) -> Option<Values> {
            Some(self.0.clone())
        }
        fn enable(&self, _: &str, c: &[&str]) -> bool {
            c == [SETTINGS[1].0, SETTINGS[2].0]
        }
    }
    let d = Scratch::new();
    save(&d.0, "card", &Fake(on));
    assert!(d.0.join(FILE).exists());
    assert!(restore(&d.0, "CARD", &Fake(reset), &|| false));
}
