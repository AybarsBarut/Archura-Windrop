// SPDX-License-Identifier: GPL-2.0-only
//! One-shot recovery for interrupted Wi-Fi handoffs. No discovery by model:
//! two adapters can have identical PCI or USB hardware IDs.
use crate::{card, storage, wlan_backup, wlan_ipv4, wlan_wake, SERVICE_NAME};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};
#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;
#[cfg(windows)]
use windows_service::{
    service::{ServiceAccess, ServiceState},
    service_manager::{ServiceManager, ServiceManagerAccess},
};

#[derive(Serialize, Deserialize)]
struct Owner {
    instance: String,
    hardware: String,
    vendor: String,
}

fn folder(base: &Path, instance: &str) -> PathBuf {
    let key = Sha256::digest(instance.to_ascii_uppercase().as_bytes());
    base.join(format!("handoff-{key:x}"))
}

fn matches_owner(o: &Owner, c: &card::CardInfo) -> bool {
    !o.instance.is_empty() && !o.hardware.is_empty()
        && o.instance.eq_ignore_ascii_case(&c.instance_id)
        && o.hardware.eq_ignore_ascii_case(&c.hardware_id)
}

fn read_owner(dir: &Path) -> io::Result<Owner> {
    storage::check(dir)?;
    let path = dir.join("owner.json");
    storage::check(&path)?;
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn vendor_path(name: &str, windows: &Path) -> Option<PathBuf> {
    let name = name.to_ascii_lowercase();
    if name.len() <= 4 || !name.ends_with(".inf")
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
        || name.contains("..") || name.starts_with('.') {
        return None;
    }
    Some(windows.join("INF").join(name))
}

fn properties(dir: &Path, instance: &str, save: bool) -> io::Result<String> {
    let path = dir.join("advanced.json");
    storage::check(&path)?;
    if !save && !path.is_file() { return Ok(String::new()); }
    let windows = std::env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    let mut cmd = Command::new(PathBuf::from(windows).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", include_str!("adapter_properties.ps1")])
        .env("ND_PNP", instance)
        .env("ND_RESTORE", if save { "" } else { "1" })
        .env("ND_PROPERTIES", &path);
    let out = storage::run(cmd, 15)?;
    if save {
        let rows: Vec<serde_json::Value> = serde_json::from_str(out.trim())?;
        storage::atomic(&path, &serde_json::to_vec(&rows)?)?;
    }
    Ok(out)
}

// Write the marker last, before exposing the card to the proxy. The legacy
// wlan-ipv4.json is for the current TAP; it must never select a physical NIC.
pub fn prepare(base: &Path, c: &card::CardInfo) -> io::Result<()> {
    if card::bound_to_proxy(c) { return Ok(()); }
    storage::check(base)?;
    let dir = folder(base, &c.instance_id);
    storage::secure_dir(&dir)?;
    let vendor = Path::new(&c.inf_path).file_name().and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidData)?.to_owned();
    if vendor_path(&vendor, Path::new("")).is_none() || c.instance_id.is_empty() || c.hardware_id.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for f in ["owner.json", "advanced.json", "wlan-ipv4.json"] {
        let p = dir.join(f);
        storage::check(&p)?;
        if p.exists() { fs::remove_file(p)?; }
    }
    if let Some(id) = c.network_interface_id {
        wlan_ipv4::save(&dir, id)?;
        if let Err(e) = properties(&dir, &c.instance_id, true) {
            tracing::warn!("could not snapshot advanced Wi-Fi settings: {e}");
        }
    }
    let owner = Owner { instance: c.instance_id.clone(), hardware: c.hardware_id.clone(), vendor };
    storage::atomic(&dir.join("owner.json"), &serde_json::to_vec(&owner)?)
}

pub fn vendor_for(base: &Path, c: &card::CardInfo) -> Option<PathBuf> {
    let o = read_owner(&folder(base, &c.instance_id)).ok()?;
    if !matches_owner(&o, c) { return None; }
    vendor_path(&o.vendor, Path::new(&std::env::var_os("SystemRoot")?))
}

pub fn restore_settings(base: &Path, instance: &str, id: uuid::Uuid, cancel: &dyn Fn() -> bool) {
    let dir = folder(base, instance);
    let Ok(o) = read_owner(&dir) else { return };
    if cancel() || !o.instance.eq_ignore_ascii_case(instance) { return; }
    let Some(c) = card::find(Some(instance)) else { return };
    if !matches_owner(&o, &c) || c.network_interface_id != Some(id) || card::bound_to_proxy(&c) {
        return;
    }
    if let Err(e) = properties(&dir, instance, false) {
        tracing::warn!("could not restore advanced Wi-Fi settings: {e}");
    }
    if !cancel() { wlan_ipv4::restore(&dir, id, cancel); }
}

pub fn complete(base: &Path, instance: &str) {
    let dir = folder(base, instance);
    if read_owner(&dir).is_ok_and(|o| o.instance.eq_ignore_ascii_case(instance)) {
        let _ = fs::remove_file(dir.join("owner.json"));
    }
}

// A handle opened without sharing dies with the process, including on power
// loss. SCM can start between the status check and the bind: the service loop
// must take the same lease before it can touch any device.
#[cfg(not(windows))]
pub fn lease(_: &Path, _: Duration) -> io::Result<()> { Ok(()) }

#[cfg(windows)]
pub fn lease(base: &Path, wait: Duration) -> io::Result<fs::File> {
    storage::secure_dir(base)?;
    let p = base.join("radio-owner.lock");
    storage::check(&p)?;
    let start = Instant::now();
    loop {
        match fs::OpenOptions::new().create(true).truncate(false).write(true).share_mode(0).open(&p) {
            Err(e) if e.raw_os_error() == Some(32) && start.elapsed() < wait =>
                thread::sleep(Duration::from_millis(250)),
            result => return result,
        }
    }
}

#[cfg(not(windows))]
fn stopped() -> bool { false }

#[cfg(windows)]
fn stopped() -> bool {
    ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .and_then(|m| m.open_service(SERVICE_NAME, ServiceAccess::QUERY_STATUS))
        .and_then(|s| s.query_status())
        .is_ok_and(|s| s.current_state == ServiceState::Stopped)
}

fn eligible(owner: &Owner, c: &card::CardInfo, service_stopped: bool) -> bool {
    // WUDFRd and WinUSB are shared by unrelated drivers. A service
    // name alone is not proof of ownership for unattended recovery.
    service_stopped && matches_owner(owner, c)
        && !c.provider.is_empty()
        && c.provider.eq_ignore_ascii_case(&c.profile.proxy_provider)
        && card::bound_to_our_proxy(c)
}

pub fn boot(base: &Path) -> io::Result<()> {
    if !stopped() { return Ok(()); }
    let _guard = lease(base, Duration::ZERO)?;
    let log = crate::service_log::ServiceLog::open(base.to_owned());
    let mut failures = 0;
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("handoff-") || !entry.file_type()?.is_dir() {
            continue;
        }
        let Ok(o) = read_owner(&entry.path()) else { continue };
        if entry.path() != folder(base, &o.instance) { continue; }
        let Some(c) = card::find(Some(&o.instance)) else { continue };
        if !eligible(&o, &c, stopped()) { continue; }
        let Some(path) = vendor_for(base, &c) else { continue };
        if storage::check(&path).is_err() || !path.is_file() {
            log.line("boot recovery: original vendor INF unavailable");
            failures += 1;
            continue;
        }
        let inf = path.to_string_lossy();
        let raw = fs::read(&path)?;
        let text = String::from_utf8_lossy(&raw).replace('\0', "").to_ascii_lowercase();
        if text.contains(&c.profile.proxy_inf_stem().to_ascii_lowercase()) {
            log.line("boot recovery: refusing proxy as vendor INF");
            failures += 1;
            continue;
        }
        if !stopped() { break; }
        // SetupAPI builds a compatible driver list against this exact devnode.
        if card::bind_instance(&o.instance, &inf, None).is_err() {
            log.line("boot recovery: device-specific driver bind failed");
            failures += 1;
            continue;
        }
        let start = Instant::now();
        let cancel = || start.elapsed() >= Duration::from_secs(65);
        let mut restarted = false;
        loop {
            let current = card::find(Some(&o.instance));
            if card::vendor_driver_started(current.as_ref(), &o.instance, &inf) { break; }
            if !restarted && current.as_ref().is_some_and(|a| a.problem == 10 && !card::bound_to_proxy(a)) {
                restarted = true;
                let _ = card::restart(&o.instance);
            }
            if start.elapsed() >= Duration::from_secs(15) { break; }
            thread::sleep(Duration::from_millis(250));
        }
        if card::vendor_driver_started(card::find(Some(&o.instance)).as_ref(), &o.instance, &inf)
            && wlan_backup::restore_and_connect(base, &o.instance, "", "", None, false, &cancel) {
            wlan_wake::restore(base, &o.instance, &wlan_wake::Cim, &cancel);
            complete(base, &o.instance);
            log.line("boot recovery: returned the recorded adapter to Windows");
        } else {
            log.line("boot recovery: could not confirm Wi-Fi handback");
            failures += 1;
        }
    }
    if failures > 0 { return Err(io::Error::other("incomplete Wi-Fi recovery")); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_recovery_requires_matching_proxy_and_stopped_service() {
        let hw = r"PCI\VEN_8086&DEV_7E40";
        let profile = crate::card_catalog::match_active(hw).unwrap();
        let o = Owner { instance: format!(r"{hw}\1"), hardware: hw.into(), vendor: "oem12.inf".into() };
        let mut c = card::CardInfo {
            instance_id: o.instance.clone(), hardware_id: hw.into(), service: String::new(),
            provider: profile.proxy_provider.clone(), profile, problem: 0, inf_path: "oem72.inf".into(),
            started: false, network_interface_id: None,
        };
        assert!(!eligible(&o, &c, false));
        assert!(eligible(&o, &c, true));
        c.instance_id = format!(r"{hw}\2");
        assert!(!eligible(&o, &c, true));
        c.instance_id = o.instance.to_ascii_lowercase();
        c.service = "WUDFRd".into();
        c.provider = "Intel".into();
        assert!(!eligible(&o, &c, true));
        assert_eq!(folder(Path::new("."), &c.instance_id), folder(Path::new("."), &o.instance));
        for bad in [r"..\oem1.inf", r"C:\outside.inf", "oem.inf:stream", "foo.txt"] {
            assert!(vendor_path(bad, Path::new("C:/Windows")).is_none());
        }
    }

    #[test]
    #[cfg(windows)]
    fn exclusive_lease_is_released_on_close() {
        let d = storage::Scratch::new();
        let first = lease(&d.0, Duration::ZERO).unwrap();
        assert!(lease(&d.0, Duration::ZERO).is_err());
        drop(first);
        assert!(lease(&d.0, Duration::ZERO).is_ok());
    }
}
