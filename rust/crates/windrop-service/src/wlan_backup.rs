// SPDX-License-Identifier: GPL-2.0-only
use crate::{card, known_networks::dpapi, storage::*, wlan::*, wlan_user_data::*};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    time::*,
};
use uuid::Uuid;
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
struct Index {
    interface: Uuid,
    profiles: Vec<String>,
    instance_id: Option<String>,
    ids: Option<HashMap<String, Uuid>>,
}
fn load(d: &Path) -> Option<Index> {
    let p = d.join("index.json");
    check(&p).ok()?;
    serde_json::from_slice(&fs::read(p).ok()?).ok()
}
fn file_for(d: &Path, n: &str) -> PathBuf {
    d.join(format!("{}.xml", hex::encode_upper(n.as_bytes())))
}
fn was(id: Uuid, instance: &str) -> bool {
    reg(&format!(r"SYSTEM\CurrentControlSet\Control\Network\{{4d36e972-e325-11ce-bfc1-08002be10318}}\{}\Connection",id.braced()),"PnpInstanceID").is_some_and(|s|s.eq_ignore_ascii_case(instance))
}
fn xmls(d: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(d)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")) && check(p).is_ok()
        })
}
fn directory(base: &Path, instance: &str, id: Uuid) -> io::Result<PathBuf> {
    let root = base.join("wlan-backup");
    check(&root)?;
    if load(&root).map_or_else(
        || !root.join("index.json").exists() && xmls(&root).next().is_none(),
        |old| {
            old.instance_id.map_or_else(
                || old.interface == id || was(old.interface, instance),
                |s| s.eq_ignore_ascii_case(instance),
            )
        },
    ) {
        return Ok(root);
    }
    let p = root.join(hex::encode_upper(Sha256::digest(
        instance.to_uppercase().as_bytes(),
    )));
    check(&p)?;
    Ok(p)
}
fn store() -> PathBuf {
    PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into()))
        .join(r"Microsoft\Wlansvc\Profiles\Interfaces")
}
fn read_xml(p: &Path) -> io::Result<String> {
    check(p)?;
    Ok(fs::read_to_string(p)?
        .trim_start_matches('\u{feff}')
        .to_owned())
}
fn enterprise_ids(id: Uuid) -> HashMap<String, Uuid> {
    xmls(&store().join(id.braced().to_string()))
        .filter_map(|p| {
            let xml = read_xml(&p).ok()?;
            if !is_enterprise_profile(&xml) {
                return None;
            }
            Some((value(&xml, "name")?, p.file_stem()?.to_str()?.parse().ok()?))
        })
        .collect()
}
fn snapshot(
    dir: &Path,
    id: Uuid,
    instance: &str,
    current: Vec<(String, String)>,
    mut ids: HashMap<String, Uuid>,
) -> io::Result<usize> {
    let mut names = vec![];
    for (n, xml) in current {
        atomic(&file_for(dir, &n), xml.as_bytes())?;
        names.push(n)
    }
    if let Some(old) = load(dir).filter(|v| v.interface != id) {
        for n in old.profiles {
            if !names.contains(&n) && file_for(dir, &n).is_file() {
                if let Some(i) = old.ids.as_ref().and_then(|v| v.get(&n)) {
                    ids.entry(n.clone()).or_insert(*i);
                }
                names.push(n)
            }
        }
    }
    let idx = Index {
        interface: id,
        profiles: names,
        instance_id: Some(instance.into()),
        ids: Some(ids),
    };
    atomic(&dir.join("index.json"), &serde_json::to_vec(&idx)?)?;
    for p in xmls(dir) {
        if !idx.profiles.iter().any(|n| file_for(dir, n) == p) {
            fs::remove_file(p)?
        }
    }
    Ok(idx.profiles.len())
}
fn os(e: u32) -> io::Error {
    io::Error::from_raw_os_error(e as i32)
}
pub fn save(base: &Path, id: Uuid, instance: &str) -> io::Result<usize> {
    if !interfaces().iter().any(|v| v.0 == id) {
        return Err(io::ErrorKind::NotConnected.into());
    }
    let mut current = vec![];
    for (n, flags) in profile_list(id).map_err(os)? {
        if flags & 3 == 0 {
            let xml = get_profile(id, &n, false).map_err(os)?;
            current.push((n, xml))
        }
    }
    let dir = directory(base, instance, id)?;
    secure_dir(&base.join("wlan-backup"))?;
    secure_dir(&dir)?;
    snapshot(&dir, id, instance, current, enterprise_ids(id))
}
pub fn unprotected_profile_xml(xml: &str) -> Option<String> {
    let key = element(xml, "sharedKey")?;
    let flag = element(key, "protected")?;
    let material = element(key, "keyMaterial")?;
    if !flag.trim().eq_ignore_ascii_case("true") {
        return None;
    }
    let bytes = dpapi(&hex::decode(material.trim()).ok()?, false).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?.trim_end_matches('\0');
    if text.is_empty() {
        return None;
    }
    let mut out = xml.to_owned();
    let mut changes = [(flag, "false".into()), (material, escape(text))];
    changes.sort_by_key(|(s, _)| std::cmp::Reverse(s.as_ptr()));
    for (s, v) in changes {
        let start = s.as_ptr() as usize - xml.as_ptr() as usize;
        out.replace_range(start..start + s.len(), &v)
    }
    Some(out)
}
fn install(xml: &str, mut set: impl FnMut(&str) -> Result<(), u32>) -> Result<(), u32> {
    match set(xml) {
        Err(e) if !matches!(e, 5023 | 183) => {
            if let Some(clear) = unprotected_profile_xml(xml) {
                set(&clear)
            } else {
                Err(e)
            }
        }
        r => r,
    }
}
// After a removed MT7925/RZ717 loses its registry mapping, Windows'
// association log can still identify the old interface by station MAC.
// Only consider an exact SSID match, never an arbitrary absent adapter.
fn historical_profile(
    mac: &str,
    ssid: &str,
    present: &[(Uuid, u32)],
    done: &HashSet<Uuid>,
) -> Option<(Uuid, String, String)> {
    let mac = crate::tap_mac::format_colon_mac(mac)?;
    if ssid.is_empty() || has_line_break_or_null(ssid) {
        return None;
    }
    let script = r#"
$ErrorActionPreference='Stop'
$filter=@{ LogName='Microsoft-Windows-WLAN-AutoConfig/Operational'; Id=11005 }
Get-WinEvent -FilterHashtable $filter -MaxEvents 128 | ForEach-Object {
 $fields=@{}
 ([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $fields[$_.Name]=$_.'#text' }
 if ($fields.Adapter -match 'MT7925|RZ717' -and ($fields.LocalMac -replace '-',':') -eq $env:WINDROP_HISTORY_MAC -and $fields.SSID -ceq $env:WINDROP_HISTORY_SSID) { $fields.DeviceGuid }
}
"#;
    let mut cmd = std::process::Command::new(
        PathBuf::from(std::env::var_os("SystemRoot")?)
            .join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("WINDROP_HISTORY_MAC", mac)
        .env("WINDROP_HISTORY_SSID", ssid);
    let mut seen = done.clone();
    seen.extend(present.iter().map(|v| v.0));
    for old in run(cmd, 8)
        .ok()?
        .lines()
        .filter_map(|s| s.trim().parse::<Uuid>().ok())
    {
        if !seen.insert(old) {
            continue;
        }
        let dir = store().join(old.braced().to_string());
        if check(&dir).is_err() {
            continue;
        }
        for file in xmls(&dir) {
            let Ok(xml) = read_xml(&file) else { continue };
            if element(&xml, "SSID")
                .and_then(|s| value(s, "name"))
                .as_deref()
                == Some(ssid)
            {
                if let Some(n) = value(&xml, "name") {
                    return Some((old, n, xml));
                }
            }
        }
    }
    None
}
pub fn restore(
    base: &Path,
    id: Uuid,
    instance: &str,
    history: Option<(&str, &str)>,
    cancel: &dyn Fn() -> bool,
) -> io::Result<()> {
    let mut have: HashSet<_> = profile_list(id)
        .map_err(os)?
        .into_iter()
        .map(|p| p.0)
        .collect();
    let dir = directory(base, instance, id)?;
    let mut index = load(&dir).filter(|v| v.interface != id);
    let mut candidates = vec![];
    let mut ids = HashMap::new();
    if let Some(idx) = index.as_ref() {
        ids = idx.ids.clone().unwrap_or_default();
        for n in &idx.profiles {
            if let Ok(xml) = read_xml(&file_for(&dir, n)) {
                candidates.push((n.clone(), xml));
            }
        }
    }
    let marker = dir.join("imported-interfaces.txt");
    check(&marker)?;
    let mut done: HashSet<Uuid> = fs::read_to_string(&marker)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect();
    let present = interfaces();
    if !present.iter().any(|a| a.0 == id) {
        return Err(io::ErrorKind::NotConnected.into());
    }
    for folder in fs::read_dir(store()).into_iter().flatten().flatten() {
        let Ok(old) = folder.file_name().to_string_lossy().parse::<Uuid>() else {
            continue;
        };
        if present.iter().any(|a| a.0 == old) || done.contains(&old) || !was(old, instance) {
            continue;
        }
        check(&folder.path())?;
        for f in xmls(&folder.path()) {
            let Ok(xml) = read_xml(&f) else {
                continue;
            };
            if let Some(n) = value(&xml, "name") {
                if is_enterprise_profile(&xml) {
                    if let Some(g) = f.file_stem().and_then(|s| s.to_str()?.parse().ok()) {
                        ids.entry(n.clone()).or_insert(g);
                    }
                }
                candidates.push((n, xml))
            }
        }
        done.insert(old);
    }
    if have.is_empty() && candidates.is_empty() && !cancel() {
        if let Some((old, name, xml)) =
            history.and_then(|(mac, ssid)| historical_profile(mac, ssid, &present, &done))
        {
            done.insert(old);
            candidates.push((name, xml));
        }
    }
    let start = Instant::now();
    let mut failed = false;
    loop {
        let mut retry = vec![];
        for (n, xml) in candidates {
            if cancel() {
                return Ok(());
            }
            if !have.contains(&n) {
                match install(&xml, |x| set_profile(id, x)) {
                    Ok(()) | Err(183) => {
                        have.insert(n.clone());
                    }
                    Err(5023) => {
                        retry.push((n, xml));
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!("WLAN restore error {e}");
                        failed = true;
                        continue;
                    }
                }
            }
            if let Some(from) = ids.remove(&n) {
                for _ in 0..10 {
                    if let Some(&to) = enterprise_ids(id).get(&n) {
                        if from != to {
                            move_user_data(from, to);
                        }
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50))
                }
            }
        }
        if retry.is_empty() {
            break;
        }
        if start.elapsed().as_secs() >= 30 {
            return Err(io::ErrorKind::TimedOut.into());
        }
        std::thread::sleep(Duration::from_secs(2));
        candidates = retry
    }
    if !failed && !cancel() {
        secure_dir(&base.join("wlan-backup"))?;
        secure_dir(&dir)?;
        if let Some(idx) = index.as_mut() {
            idx.interface = id;
            idx.instance_id = Some(instance.into());
            idx.ids = Some(enterprise_ids(id));
            atomic(&dir.join("index.json"), &serde_json::to_vec(idx)?)?
        }
        atomic(
            &marker,
            done.iter()
                .map(|i| format!("{i}\n"))
                .collect::<String>()
                .as_bytes(),
        )?
    }
    Ok(())
}
pub fn restore_and_connect(
    base: &Path,
    instance: &str,
    preferred: &str,
    hardware_mac: &str,
    radio: Option<bool>,
    reconnect: bool,
    cancel: &dyn Fn() -> bool,
) -> bool {
    let start = Instant::now();
    let mut restored = None;
    while !cancel() && start.elapsed().as_secs() < 60 {
        if let Some(id) = card::network_interface_id(instance) {
            if restored != Some(id) {
                crate::recovery::restore_settings(base, instance, id, cancel);
                restored = Some(id)
            }
            if interfaces().iter().any(|a| a.0 == id) {
                let mut radio_ok = true;
                if let Some(on) = radio {
                    radio_ok = false;
                    for _ in 0..60 {
                        if cancel() {
                            return false;
                        }
                        if try_restore_software_radio(id, on) {
                            radio_ok = true;
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(250))
                    }
                }
                if let Err(e) = restore(base, id, instance, Some((hardware_mac, preferred)), cancel)
                {
                    tracing::warn!("WLAN restore: {e}")
                }
                if cancel() {
                    return false;
                }
                if !radio_ok
                    || !reconnect
                    || ipv4_ready(id)
                    || radio == Some(false)
                    || software_radio_enabled(id) == Some(false)
                {
                    return true;
                }
                // Also with a cable in: Windows was on this Wi-Fi before (#779). The PC is
                // online either way then, so a failure does not fail the hand-back.
                return (is_connected(id) || connect_default(id, preferred, cancel))
                    && wait_for_ipv4(id, Duration::from_secs(10), cancel)
                    || !cancel() && wired_up();
            }
        }
        std::thread::sleep(Duration::from_secs(1))
    }
    false
}
#[cfg_attr(test, test)]
pub fn selftest() {
    let tmp = Scratch::new();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let d = directory(&tmp.0, "A", a).unwrap();
    fs::create_dir(&d).unwrap();
    let n = "../家&";
    let save = |id| {
        snapshot(
            &d,
            id,
            "A",
            vec![(n.into(), "xml".into())],
            HashMap::from([(n.into(), a)]),
        )
        .unwrap()
    };
    assert_eq!(save(a), 1);
    assert_eq!(load(&d).unwrap().profiles, [n]);
    assert_eq!(directory(&tmp.0, "a", b).unwrap(), d);
    let other = directory(&tmp.0, "B", a).unwrap();
    assert_eq!(other.parent(), Some(d.as_path()));
    assert_eq!(other.file_name().unwrap().len(), 64);
    assert_eq!(file_for(&d, n), d.join("2E2E2FE5AEB626.xml"));
    assert_eq!(snapshot(&d, b, "A", vec![], HashMap::new()).unwrap(), 1);
    assert_eq!(load(&d).unwrap().ids.unwrap()[n], a);
    assert_eq!(snapshot(&d, b, "A", vec![], HashMap::new()).unwrap(), 0);
    assert!(!file_for(&d, n).exists());
    let xml = format!(
        "<sharedKey><protected>true</protected><keyMaterial>{}</keyMaterial></sharedKey>",
        hex::encode(dpapi(b"hello<&\0", true).unwrap())
    );
    let clear = unprotected_profile_xml(&xml).unwrap();
    assert_eq!(value(&clear, "keyMaterial").unwrap(), "hello<&");
    assert!(unprotected_profile_xml(&clear).is_none());
    assert!(install(&xml, |x| if x == xml { Err(87) } else { Ok(()) }).is_ok());
    for e in [183, 5023] {
        assert_eq!(
            install(&xml, |x| {
                assert_eq!(x, xml);
                Err(e)
            }),
            Err(e)
        )
    }
}
