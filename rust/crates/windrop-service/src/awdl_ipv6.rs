// SPDX-License-Identifier: GPL-2.0-only
//! Why Windows gives the AirDrop adapter (awdl0) no IPv6 interface, and the one cause the
//! service can mend (#504). AirDrop runs over IPv6 link-local addresses only: without the
//! interface awdld hears the iPhone but drops all its data.
use crate::storage::{reg, run};
use std::{path::PathBuf, process::Command};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ipv6 {
    /// Switched off for all adapters by the DisabledComponents registry value.
    Off(u32),
    /// It was unticked on awdl0 alone; now ticked.
    Repaired,
    /// Ticked on awdl0, and still no interface.
    Bound,
    /// The protocol is not there, or Windows did not say.
    Unknown,
}

/// awdld's last word after waiting for the interface.
pub fn is_missing(line: &str) -> bool {
    line.contains("cannot configure IPv6 on the adapter (error 1168)")
}
/// awdld's announcement that the Wintun host interface (awdl0) is up with IPv6.
pub fn is_ready(line: &str) -> bool {
    line.contains("host interface awdl0, index ")
}
/// Bit 4 turns IPv6 off on every adapter that is not a tunnel (0x10, 0x11, 0xff).
fn switched_off(components: u32) -> bool {
    components & 0x10 != 0
}
fn parse(output: Option<&str>) -> Ipv6 {
    match output.map(str::trim) {
        Some("repaired") => Ipv6::Repaired,
        Some("bound") => Ipv6::Bound,
        _ => Ipv6::Unknown,
    }
}
pub fn message(state: Ipv6) -> String {
    match state {
        Ipv6::Off(v) => format!(
            "AirDrop: IPv6 is turned off in Windows (Tcpip6\\Parameters, DisabledComponents = 0x{v:x}); \
             AirDrop needs it. Set the value to 0 and restart the PC"
        ),
        Ipv6::Repaired => {
            "AirDrop: IPv6 was turned off on the awdl0 adapter; turned it on, starting again".into()
        }
        Ipv6::Bound => "AirDrop: IPv6 is on for the awdl0 adapter, but Windows gives it no IPv6 \
                        interface; restart the PC"
            .into(),
        Ipv6::Unknown => {
            "AirDrop: Windows gives the awdl0 adapter no IPv6 interface; AirDrop needs IPv6".into()
        }
    }
}
/// Touches awdl0 only, windrop's own adapter.
pub fn repair() -> Ipv6 {
    let components = reg(
        r"SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters",
        "DisabledComponents",
    )
    .and_then(|v| v.parse().ok())
    .unwrap_or(0);
    if switched_off(components) {
        return Ipv6::Off(components);
    }
    let Some(root) = std::env::var_os("SystemRoot") else {
        return Ipv6::Unknown;
    };
    let mut cmd =
        Command::new(PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "$ErrorActionPreference='Stop'; \
         $b=Get-NetAdapterBinding -Name awdl0 -ComponentID ms_tcpip6; \
         if ($b.Enabled) { 'bound' } else { \
         Enable-NetAdapterBinding -Name awdl0 -ComponentID ms_tcpip6; 'repaired' }",
    ]);
    parse(run(cmd, 30).ok().as_deref())
}

#[cfg_attr(test, test)]
pub fn selftest() {
    assert!(is_missing(
        "20:28:54 WARN : no host interface, AWDL data will be dropped: cannot configure IPv6 on the adapter (error 1168)"
    ));
    assert!(!is_missing(
        "awdl0 IPv6 GetIpInterfaceEntry: waiting for interface (error 1168, LUID 0x1, ifIndex 83, elapsed 0 ms)"
    ));
    assert!(is_ready("14:03:04 INFO : host interface awdl0, index 47"));
    assert!(!is_ready(
        "20:28:54 WARN : no host interface, AWDL data will be dropped: cannot configure IPv6 on the adapter (error 1168)"
    ));
    for (value, off) in [
        (0, false),
        (0x01, false),
        (0x20, false),
        (0x10, true),
        (0x11, true),
        (0xff, true),
    ] {
        assert_eq!(switched_off(value), off);
    }
    assert_eq!(parse(Some("repaired\r\n")), Ipv6::Repaired);
    assert_eq!(parse(Some("bound\r\n")), Ipv6::Bound);
    assert_eq!(parse(None), Ipv6::Unknown);
    assert!(message(Ipv6::Off(0xff)).contains("0xff"));
}
