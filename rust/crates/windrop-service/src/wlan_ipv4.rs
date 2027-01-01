// SPDX-License-Identifier: GPL-2.0-only
use crate::{station_dns, storage::*, tap_net::*};
use serde::{Deserialize, Serialize};
use std::{fs, net::Ipv4Addr, path::Path, process::Command, time::*};
use uuid::Uuid;
const FILE: &str = "wlan-ipv4.json";
#[derive(Default, Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Ipv4Setup {
    pub addresses: Vec<String>,
    pub masks: Vec<String>,
    pub gateways: Vec<String>,
    pub dns: Vec<String>,
}
pub fn key_path(id: Uuid) -> String {
    format!(
        r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces\{}",
        id.braced()
    )
}
pub fn usable_ipv4(s: &str) -> bool {
    s.parse::<Ipv4Addr>().is_ok_and(|v| !v.is_unspecified())
}
pub fn multi(s: &str) -> Vec<String> {
    s.split([',', ' ', '\0'])
        .filter(|s| usable_ipv4(s))
        .map(str::to_owned)
        .collect()
}
pub fn prefix_to_mask(p: u8) -> String {
    Ipv4Addr::from(u32::MAX.checked_shl(32 - p.min(32) as u32).unwrap_or(0)).to_string()
}
pub fn read_setup_from_values(dhcp: bool, ip: &str, mask: &str, gw: &str, dns: &str) -> Ipv4Setup {
    let mut x = Ipv4Setup {
        dns: multi(dns),
        ..Default::default()
    };
    if !dhcp {
        x.addresses = multi(ip);
        x.masks = multi(mask);
        x.addresses.truncate(x.masks.len());
        x.gateways = multi(gw)
    }
    x
}
fn read(id: Uuid) -> Option<Ipv4Setup> {
    let path = key_path(id);
    let get = |k| reg(&path, k).unwrap_or_default();
    let dhcp = reg(&path, "EnableDHCP")? != "0";
    let mut x = read_setup_from_values(
        dhcp,
        &get("IPAddress"),
        &get("SubnetMask"),
        &get("DefaultGateway"),
        &get("NameServer"),
    );
    if !dhcp && x.addresses.is_empty() {
        if let Some(a) = adapters().into_iter().find(|a| a.id == id && !a.dhcp) {
            for (ip, p) in a.addresses {
                if usable(ip) && (1..=32).contains(&p) {
                    x.addresses.push(ip.to_string());
                    x.masks.push(prefix_to_mask(p))
                }
            }
            x.gateways = a.gateways.iter().map(ToString::to_string).collect()
        }
    }
    Some(x)
}
pub fn save(dir: &Path, id: Uuid) -> std::io::Result<()> {
    let Some(x) = read(id) else { return Ok(()) };
    let p = dir.join(FILE);
    check(&p)?;
    if x.addresses.is_empty() && x.dns.is_empty() {
        if p.exists() {
            fs::remove_file(p)?
        }
        Ok(())
    } else {
        atomic(&p, &serde_json::to_vec(&x)?)
    }
}
fn load(dir: &Path) -> Option<Ipv4Setup> {
    let p = dir.join(FILE);
    check(&p).ok()?;
    let x: Ipv4Setup = serde_json::from_slice(&fs::read(p).ok()?).ok()?;
    (x.addresses.len() <= x.masks.len()
        && x.addresses
            .iter()
            .chain(&x.masks)
            .chain(&x.gateways)
            .chain(&x.dns)
            .all(|s| usable_ipv4(s)))
    .then_some(x)
}
pub fn netsh(args: Vec<String>) -> bool {
    let mut cmd = Command::new(
        std::path::PathBuf::from(
            std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()),
        )
        .join(r"System32\netsh.exe"),
    );
    cmd.args(["interface", "ipv4"]).args(args);
    run(cmd, 15).is_ok()
}
fn commands(name: &str, x: &Ipv4Setup) -> Vec<Vec<String>> {
    let mut cmds = vec![];
    for (i, ip) in x.addresses.iter().enumerate() {
        let mut args = vec![
            if i == 0 { "set" } else { "add" }.into(),
            "address".into(),
            format!("name={name}"),
        ];
        if i == 0 {
            args.push("source=static".into())
        }
        args.extend([format!("address={ip}"), format!("mask={}", x.masks[i])]);
        if i == 0 {
            if let Some(g) = x.gateways.first() {
                args.push(format!("gateway={g}"))
            }
        }
        cmds.push(args)
    }
    for (i, s) in x.dns.iter().enumerate() {
        let mut args = vec![
            if i == 0 { "set" } else { "add" }.into(),
            "dnsservers".into(),
            format!("name={name}"),
        ];
        if i == 0 {
            args.push("source=static".into())
        }
        args.extend([
            format!("address={s}"),
            if i == 0 {
                "register=primary".into()
            } else {
                format!("index={}", i + 1)
            },
            "validate=no".into(),
        ]);
        cmds.push(args)
    }
    cmds
}
pub fn set_dns(name: &str, dns: Vec<String>) -> bool {
    commands(
        name,
        &Ipv4Setup {
            dns,
            ..Default::default()
        },
    )
    .into_iter()
    .fold(true, |a, c| netsh(c) & a)
}
pub fn dhcp_args(name: &str, what: &str) -> Vec<String> {
    vec![
        "set".into(),
        what.into(),
        format!("name={name}"),
        "source=dhcp".into(),
    ]
}
fn matches(x: &Ipv4Setup, now: Option<Ipv4Setup>) -> bool {
    now.is_some_and(|n| {
        (x.addresses.is_empty() || (n.addresses == x.addresses && n.masks == x.masks
            && (x.gateways.is_empty() || n.gateways.first() == x.gateways.first())))
            && (x.dns.is_empty() || n.dns == x.dns)
    })
}
pub fn restore(dir: &Path, id: Uuid, cancel: &dyn Fn() -> bool) {
    let Some(x) = load(dir) else { return };
    if matches(&x, read(id)) {
        return;
    }
    for _ in 0..30 {
        if cancel() {
            break;
        }
        if let Some(a) = adapters().into_iter().find(|a| a.id == id) {
            for cmd in commands(&a.name, &x) {
                if cancel() {
                    return;
                }
                netsh(cmd);
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(500))
    }
}
pub fn apply_to_station(dir: &Path, id: Uuid) {
    if let Some(a) = station_tap_find(Some(id)) {
        apply(dir, id, &a.name, read(id), netsh)
    }
}
fn apply(
    dir: &Path,
    id: Uuid,
    name: &str,
    now: Option<Ipv4Setup>,
    mut execute: impl FnMut(Vec<String>) -> bool,
) {
    let marker = dir.join("wlan-ipv4.tap");
    if check(&marker).is_err() {
        return;
    }
    if let Some(mut x) = load(dir) {
        if x.addresses.is_empty() && x.dns == station_dns::parked(dir) {
            x.dns.clear()
        }
        if !matches(&x, now) {
            for cmd in commands(name, &x) {
                execute(cmd);
            }
        }
        let _ = atomic(&marker, id.to_string().as_bytes());
    } else if !dir.join(FILE).exists()
        && marker.exists()
        && execute(dhcp_args(name, "address")) & execute(dhcp_args(name, "dnsservers"))
    {
        let _ = fs::remove_file(marker);
        station_dns::forget(dir)
    }
}
#[cfg_attr(test, test)]
pub fn selftest() {
    for (p, m) in [
        (0, "0.0.0.0"),
        (20, "255.255.240.0"),
        (24, "255.255.255.0"),
        (32, "255.255.255.255"),
    ] {
        assert_eq!(prefix_to_mask(p), m)
    }
    let x = read_setup_from_values(
        false,
        "192.168.1.50 192.168.1.51",
        "255.255.255.0 255.255.255.0",
        "192.168.1.1",
        "223.5.5.5,8.8.8.8",
    );
    let mut changed = x.clone();
    changed.masks[0] = "255.255.0.0".to_owned();
    assert!(!matches(&x, Some(changed)));
    let mut changed = x.clone();
    changed.gateways.clear();
    assert!(!matches(&x, Some(changed)));
    assert_eq!(x.addresses.len(), 2);
    assert_eq!(x.gateways.len(), 1);
    assert_eq!(x.dns[1], "8.8.8.8");
    assert_eq!(
        read_setup_from_values(true, "0.0.0.0", "", "", ""),
        Ipv4Setup::default()
    );
    let y = read_setup_from_values(true, "1.2.3.4", "", "", "1.1.1.1 junk ::1");
    assert_eq!(y.dns, ["1.1.1.1"]);
    assert!(y.addresses.is_empty());
    let d = Scratch::new();
    let file = d.0.join(FILE);
    let id = Uuid::new_v4();
    let mut cmds = vec![];
    atomic(&file, &serde_json::to_vec(&x).unwrap()).unwrap();
    apply(&d.0, id, "tap", None, |c| {
        cmds.push(c);
        true
    });
    assert_eq!(cmds.len(), 4);
    atomic(&file, &serde_json::to_vec(&y).unwrap()).unwrap();
    atomic(&d.0.join("station-dns.json"), br#"["1.1.1.1"]"#).unwrap();
    apply(&d.0, id, "tap", None, |_| panic!());
    fs::remove_file(file).unwrap();
    apply(&d.0, id, "tap", None, |c| {
        cmds.push(c);
        true
    });
    assert_eq!(cmds.len(), 6);
    assert!(!d.0.join("wlan-ipv4.tap").exists());
    assert!(station_dns::parked(&d.0).is_empty())
}
