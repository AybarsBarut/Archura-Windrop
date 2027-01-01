// SPDX-License-Identifier: GPL-2.0-only
//! Windows Firewall COM (`INetFwPolicy2` / `INetFwRule3`) rules for AppContainer plugins,
//! matching `app/Windrop.Core/Modules/ModuleFirewall.cs` and `PluginInstaller.cs`.
//!
//! Display names match C# byte-for-byte so existing scripts and PowerShell checks
//! (`Get-NetFirewallRule -DisplayName "windrop plugin $id *"`) match identically:
//! - Inbound port allow rules: `"windrop plugin <id> <protocol> <ports>"`
//! - Outbound LAN-only block rule: `"windrop plugin <id> local network only"`

use windrop_contracts::plugin_manifest::{permissions, PluginManifest};
use windrop_core::plugin_installer::PluginInstaller;
use windrop_core::sandbox::derive_container_sid;
use std::net::Ipv4Addr;
use std::path::Path;

const OUTSIDE_V4: &[(&str, &str)] = &[
    ("1.0.0.0", "9.255.255.255"),
    ("11.0.0.0", "126.255.255.255"),
    ("128.0.0.0", "169.253.255.255"),
    ("169.255.0.0", "172.15.255.255"),
    ("172.32.0.0", "192.167.255.255"),
    ("192.169.0.0", "223.255.255.255"),
];
const OUTSIDE_V6: &[&str] = &["2000::/3", "64:ff9b::/96"];

fn inbound_rule_name(id: &str, protocol: &str, ports: &str) -> String {
    format!("windrop plugin {id} {protocol} {ports}")
}

fn lan_only_rule_name(id: &str) -> String {
    format!("windrop plugin {id} local network only")
}

/// True when `address` is a public IPv4 address outside RFC 1918, loopback, link-local,
/// multicast, and broadcast (`ModuleFirewall.IsOutside`).
pub fn is_outside(address: &str) -> bool {
    let Ok(ip) = address.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    let v = u32::from(ip);
    OUTSIDE_V4.iter().any(|(from, to)| {
        let a = u32::from(from.parse::<Ipv4Addr>().unwrap());
        let b = u32::from(to.parse::<Ipv4Addr>().unwrap());
        v >= a && v <= b
    })
}

fn outside_addresses() -> String {
    let mut parts: Vec<String> = OUTSIDE_V4
        .iter()
        .map(|(from, to)| format!("{from}-{to}"))
        .collect();
    parts.extend(OUTSIDE_V6.iter().map(|s| (*s).to_string()));
    parts.join(",")
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::core::{Interface, BSTR, VARIANT};
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, VARIANT_FALSE, VARIANT_TRUE};
    use windows::Win32::NetworkManagement::WindowsFirewall::{
        INetFwPolicy2, INetFwRule, INetFwRule3, NetFwPolicy2, NetFwRule, NET_FW_ACTION_ALLOW,
        NET_FW_ACTION_BLOCK, NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE,
        NET_FW_PROFILE2_PUBLIC, NET_FW_RULE_DIR_IN, NET_FW_RULE_DIR_OUT,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Ole::IEnumVARIANT;

    struct ComGuard(bool);

    impl ComGuard {
        fn init() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if hr.is_ok() {
                Ok(Self(true))
            } else if hr == RPC_E_CHANGED_MODE {
                Ok(Self(false))
            } else {
                Err(format!("COM initialization failed: {hr:?}"))
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    fn create_policy() -> Result<INetFwPolicy2, String> {
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("Windows Firewall is not available: {e}"))
    }

    fn create_rule() -> Result<INetFwRule3, String> {
        let rule: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("Windows Firewall rule unavailable: {e}"))?;
        rule.cast::<INetFwRule3>()
            .map_err(|e| format!("INetFwRule3 unavailable: {e}"))
    }

    pub fn add_plugin_rules(manifest: &PluginManifest, folder: &Path) -> Result<(), String> {
        if manifest.firewall.is_empty() || !manifest.has_permission(permissions::LAN) {
            return Ok(());
        }
        let _com = ComGuard::init()?;
        let policy = create_policy()?;
        let rules =
            unsafe { policy.Rules() }.map_err(|e| format!("could not read firewall rules: {e}"))?;
        let container_sid = derive_container_sid(&manifest.id)?;
        let program = folder.join(&manifest.entry);
        let program_str = program.to_string_lossy();

        for fw in &manifest.firewall {
            let rule = create_rule()?;
            let name = inbound_rule_name(&manifest.id, &fw.protocol, &fw.ports);
            let proto = if fw.protocol == "tcp" { 6 } else { 17 };
            unsafe {
                rule.SetName(&BSTR::from(name))
                    .map_err(|e| format!("firewall SetName: {e}"))?;
                rule.SetDescription(&BSTR::from(PluginInstaller::FIREWALL_GROUP))
                    .map_err(|e| format!("firewall SetDescription: {e}"))?;
                rule.SetProtocol(proto)
                    .map_err(|e| format!("firewall SetProtocol: {e}"))?;
                rule.SetLocalPorts(&BSTR::from(&fw.ports))
                    .map_err(|e| format!("firewall SetLocalPorts: {e}"))?;
                rule.SetRemoteAddresses(&BSTR::from("LocalSubnet"))
                    .map_err(|e| format!("firewall SetRemoteAddresses: {e}"))?;
                rule.SetDirection(NET_FW_RULE_DIR_IN)
                    .map_err(|e| format!("firewall SetDirection: {e}"))?;
                rule.SetAction(NET_FW_ACTION_ALLOW)
                    .map_err(|e| format!("firewall SetAction: {e}"))?;
                rule.SetApplicationName(&BSTR::from(program_str.as_ref()))
                    .map_err(|e| format!("firewall SetApplicationName: {e}"))?;
                rule.SetLocalAppPackageId(&BSTR::from(&container_sid))
                    .map_err(|e| format!("firewall SetLocalAppPackageId: {e}"))?;
                rule.SetProfiles(0x7FFF_FFFF)
                    .map_err(|e| format!("firewall SetProfiles: {e}"))?;
                rule.SetEnabled(VARIANT_TRUE)
                    .map_err(|e| format!("firewall SetEnabled: {e}"))?;
                rules
                    .Add(&rule)
                    .map_err(|e| format!("could not add the firewall rules: {e}"))?;
            }
        }
        Ok(())
    }

    pub fn keep_to_lan(manifest: &PluginManifest) -> Result<(), String> {
        let lan = manifest.has_permission(permissions::LAN)
            || manifest.has_permission(permissions::SEND_FILES)
            || manifest.has_permission(permissions::SEND_URLS)
            || manifest.has_permission(permissions::RECEIVE_FILES);
        if !lan || manifest.has_permission(permissions::INTERNET) {
            return Ok(());
        }
        let _com = ComGuard::init()?;
        let policy = create_policy()?;
        let rules =
            unsafe { policy.Rules() }.map_err(|e| format!("could not read firewall rules: {e}"))?;
        let container_sid = derive_container_sid(&manifest.id)?;
        let rule = create_rule()?;
        let name = lan_only_rule_name(&manifest.id);
        let remote = outside_addresses();

        unsafe {
            rule.SetName(&BSTR::from(name))
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetDescription(&BSTR::from(PluginInstaller::FIREWALL_GROUP))
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetProtocol(256) // any
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetRemoteAddresses(&BSTR::from(remote))
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetDirection(NET_FW_RULE_DIR_OUT)
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetAction(NET_FW_ACTION_BLOCK)
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetLocalAppPackageId(&BSTR::from(&container_sid))
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetProfiles(0x7FFF_FFFF)
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rule.SetEnabled(VARIANT_TRUE)
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
            rules
                .Add(&rule)
                .map_err(|e| format!("could not add the firewall rule: {e}"))?;
        }
        Ok(())
    }

    pub fn keeps_to_lan(module_id: &str) -> bool {
        let Ok(_com) = ComGuard::init() else {
            return false;
        };
        let Ok(policy) = create_policy() else {
            return false;
        };
        let Ok(sid) = derive_container_sid(module_id) else {
            return false;
        };
        let Ok(rules) = (unsafe { policy.Rules() }) else {
            return false;
        };
        let Ok(rule) = (unsafe { rules.Item(&BSTR::from(lan_only_rule_name(module_id))) }) else {
            return false;
        };
        let Ok(rule3) = rule.cast::<INetFwRule3>() else {
            return false;
        };

        unsafe {
            if rule.Enabled().ok() == Some(VARIANT_FALSE) || rule.Enabled().is_err() {
                return false;
            }
            if rule.Direction().ok() != Some(NET_FW_RULE_DIR_OUT) {
                return false;
            }
            if rule.Action().ok() != Some(NET_FW_ACTION_BLOCK) {
                return false;
            }
            let pkg_id = match rule3.LocalAppPackageId() {
                Ok(b) => b.to_string(),
                Err(_) => return false,
            };
            if !pkg_id.eq_ignore_ascii_case(&sid) {
                return false;
            }
            for profile in [
                NET_FW_PROFILE2_DOMAIN,
                NET_FW_PROFILE2_PRIVATE,
                NET_FW_PROFILE2_PUBLIC,
            ] {
                match policy.get_FirewallEnabled(profile) {
                    Ok(v) if v != VARIANT_FALSE => {}
                    _ => return false,
                }
            }
        }
        true
    }

    pub fn remove_plugin_rules(module_id: &str) {
        let Ok(_com) = ComGuard::init() else {
            return;
        };
        let Ok(policy) = create_policy() else {
            return;
        };
        let Ok(rules) = (unsafe { policy.Rules() }) else {
            return;
        };
        let prefix = format!("windrop plugin {module_id} ");
        let mut to_remove = Vec::new();

        if let Ok(unk) = unsafe { rules._NewEnum() } {
            if let Ok(enum_var) = unk.cast::<IEnumVARIANT>() {
                loop {
                    let mut batch: [VARIANT; 1] = [VARIANT::default()];
                    let mut fetched = 0u32;
                    let hr = unsafe { enum_var.Next(&mut batch, &mut fetched) };
                    if hr.is_err() || fetched == 0 {
                        break;
                    }
                    // INetFwRules returns VT_DISPATCH on Windows. IUnknown::try_from
                    // only accepts VT_UNKNOWN, which left inbound rules on upgrades.
                    let rule = windows::Win32::System::Com::IDispatch::try_from(&batch[0])
                        .and_then(|v| v.cast::<INetFwRule>())
                        .or_else(|_| {
                            windows::core::IUnknown::try_from(&batch[0])
                                .and_then(|v| v.cast::<INetFwRule>())
                        });
                    if let Ok(name) = rule.and_then(|v| unsafe { v.Name() }) {
                        let name = name.to_string();
                        if name.starts_with(&prefix) {
                            to_remove.push(name);
                        }
                    }
                }
            }
        }

        for name in to_remove {
            let _ = unsafe { rules.Remove(&BSTR::from(&name)) };
        }
        // Fallback direct removal for the LAN-only rule in case enumeration skipped it.
        let lan_name = lan_only_rule_name(module_id);
        for _ in 0..8 {
            if unsafe { rules.Item(&BSTR::from(&lan_name)) }.is_err() {
                break;
            }
            if unsafe { rules.Remove(&BSTR::from(&lan_name)) }.is_err() {
                break;
            }
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn add_plugin_rules(_manifest: &PluginManifest, _folder: &Path) -> Result<(), String> {
        Ok(())
    }
    pub fn keep_to_lan(_manifest: &PluginManifest) -> Result<(), String> {
        Ok(())
    }
    pub fn keeps_to_lan(_module_id: &str) -> bool {
        false
    }
    pub fn remove_plugin_rules(_module_id: &str) {}
}

/// Adds inbound `LocalSubnet` firewall rules for `manifest.firewall` bound to the plugin's
/// AppContainer SID (`windrop plugin <id> <protocol> <ports>`).
pub fn add_plugin_rules(manifest: &PluginManifest, folder: &Path) -> Result<(), String> {
    win::add_plugin_rules(manifest, folder)
}

/// Adds an outbound block rule (`windrop plugin <id> local network only`) for LAN-only
/// plugins without the `internet` permission.
pub fn keep_to_lan(manifest: &PluginManifest) -> Result<(), String> {
    win::keep_to_lan(manifest)
}

/// Returns `true` iff the plugin's outbound LAN-only block rule exists, is enabled, targets
/// its AppContainer SID, and Windows Firewall is enabled on Domain, Private, and Public profiles.
pub fn keeps_to_lan(module_id: &str) -> bool {
    win::keeps_to_lan(module_id)
}

/// Removes all Windows Firewall rules matching `"windrop plugin <id> *"`.
pub fn remove_plugin_rules(module_id: &str) {
    win::remove_plugin_rules(module_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_address_classification_matches_csharp() {
        assert!(is_outside("8.8.8.8"));
        assert!(is_outside("100.64.0.1"));
        assert!(is_outside("172.32.0.1"));
        assert!(is_outside("1.0.0.0"));

        assert!(!is_outside("10.1.2.3"));
        assert!(!is_outside("172.16.0.1"));
        assert!(!is_outside("172.31.255.255"));
        assert!(!is_outside("192.168.0.1"));
        assert!(!is_outside("169.254.1.1"));
        assert!(!is_outside("224.0.0.251"));
        assert!(!is_outside("255.255.255.255"));
        assert!(!is_outside("127.0.0.1"));
    }

    #[test]
    fn rule_names_match_csharp_format() {
        assert_eq!(
            inbound_rule_name("org.example.demo", "tcp", "49152-49160"),
            "windrop plugin org.example.demo tcp 49152-49160"
        );
        assert_eq!(
            lan_only_rule_name("org.example.demo"),
            "windrop plugin org.example.demo local network only"
        );
    }

    #[cfg(windows)]
    #[test]
    fn com_policy_query_never_installed_is_false() {
        assert!(!keeps_to_lan("org.example.never-installed-fw-test"));
        // Removing a non-existent plugin's rules is safe and idempotent.
        remove_plugin_rules("org.example.never-installed-fw-test");
    }
}
