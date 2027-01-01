// SPDX-License-Identifier: GPL-2.0-only
//! Trust only a secured access point observed at handoff or approved by an
//! administrator. Never infer Private from a network name or an IP range.
use crate::{known_networks::KnownNetworkEntry, wlan::WlanNetwork};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use windows::Win32::{Networking::NetworkListManager::*, System::Com::*};

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preference {
    // None = Auto, Some("") = always Public, otherwise an approved BSSID.
    explicit: Option<String>,
    windows_private: Option<String>,
}

pub fn secured(n: &WlanNetwork) -> bool {
    !n.open
        && matches!(n.security.as_str(), "WPA2-Personal" | "WPA3" | "wpa2-psk" | "wpa2/3-psk" | "wpa3-sae")
        && !n.ssid.is_empty() && !n.ssid.contains('\u{fffd}')
        && (n.passphrase.as_deref().is_some_and(|v| !v.is_empty())
            || n.psk_hex.as_deref().is_some_and(|v| !v.is_empty()))
        && n.bssid.len() == 17
        && n.bssid.split(':').all(|v| v.len() == 2 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        && n.bssid != "00:00:00:00:00:00"
        && u8::from_str_radix(&n.bssid[..2], 16).is_ok_and(|b| b & 1 == 0)
}

impl Preference {
    pub fn empty(&self) -> bool { self == &Self::default() }
    pub fn revoke_private(&mut self) {
        self.windows_private = None;
        if self.explicit.as_deref() != Some("") { self.explicit = None; }
    }
    pub fn learn(&mut self, net: &WlanNetwork, private: bool) {
        self.windows_private = (private && secured(net)).then(|| net.bssid.to_ascii_lowercase());
    }
    pub fn choose(&mut self, net: &WlanNetwork, mode: &str) -> bool {
        self.explicit = match mode {
            "auto" => None,
            "public" => Some(String::new()),
            "private" if secured(net) => Some(net.bssid.to_ascii_lowercase()),
            _ => return false,
        };
        true
    }
    pub fn mode(&self, net: &WlanNetwork) -> &'static str {
        match self.explicit.as_deref() {
            None => "auto",
            Some(b) if secured(net) && net.bssid.eq_ignore_ascii_case(b) => "private",
            _ => "public",
        }
    }
    pub fn private(&self, net: &WlanNetwork) -> bool {
        secured(net) && self.explicit.as_ref().or(self.windows_private.as_ref())
            .is_some_and(|b| net.bssid.eq_ignore_ascii_case(b))
    }
}
pub fn matches_saved(k: &KnownNetworkEntry, n: &WlanNetwork) -> bool {
    k.ssid == n.ssid && k.open == n.open && k.passphrase == n.passphrase && k.psk_hex == n.psk_hex
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category { Public, Private, Confirming, Managed, Unavailable }
impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Self::Private => "private", Self::Public => "public",
            Self::Confirming => "pending",
            Self::Managed => "managed", Self::Unavailable => "unavailable",
        }
    }
}

// COM objects are confined to the supervisor worker and dropped before
// CoUninitialize. No registry writes, shell commands or SSID-based lookup.
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) { unsafe { CoUninitialize() } }
}

fn read(network: &INetwork) -> Category {
    match unsafe { network.GetCategory() } {
        Ok(NLM_NETWORK_CATEGORY_PRIVATE) => Category::Private,
        Ok(NLM_NETWORK_CATEGORY_PUBLIC) => Category::Public,
        Ok(NLM_NETWORK_CATEGORY_DOMAIN_AUTHENTICATED) => Category::Managed,
        _ => Category::Unavailable,
    }
}
fn exclusive(id: Uuid) -> Option<INetwork> {
    // SAFETY: callers initialize COM and consume the enumerators on this thread.
    unsafe {
        let manager: INetworkListManager = CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
        let list = manager.GetNetworkConnections().ok()?;
        let mut fetched = 0;
        let mut found = None;
        loop {
            let mut next = [None];
            list.Next(&mut next, Some(&mut fetched)).ok()?;
            let Some(conn) = next[0].take() else { break };
            if conn.GetAdapterId().ok()?.to_u128() == id.as_u128() {
                if found.is_some() { return None; }
                found = Some(conn.GetNetwork().ok()?);
            }
        }
        let network = found?;
        // SetCategory affects the network, not just this connection.
        let members = network.GetNetworkConnections().ok()?;
        let mut first = [None];
        members.Next(&mut first, Some(&mut fetched)).ok()?;
        if first[0].take()?.GetAdapterId().ok()?.to_u128() != id.as_u128() { return None; }
        members.Next(&mut first, Some(&mut fetched)).ok()?;
        first[0].is_none().then_some(network)
    }
}
/// Read Windows' existing captive-portal observation for this TAP only.
/// Do not fetch or pass an access point's redirect URL to a privileged process.
pub fn captive_portal(id: Uuid) -> bool {
    use windows::{core::Interface, Win32::System::{Com::StructuredStorage::IPropertyBag, Variant::VARIANT}};
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return false;
    }
    let _com = Apartment;
    let Some(network) = exclusive(id) else { return false };
    let Ok(bag) = network.cast::<IPropertyBag>() else { return false };
    [NA_InternetConnectivityV4, NA_InternetConnectivityV6].into_iter().any(|name| {
        let mut value = VARIANT::default();
        // SAFETY: the bag and its output variant stay on this COM apartment.
        unsafe { bag.Read(name, &mut value, None::<&IErrorLog>) }.is_ok()
            && u32::try_from(&value).is_ok_and(|bits|
                bits & NLM_INTERNET_CONNECTIVITY_WEBHIJACK.0 as u32 != 0)
    })
}

pub fn profile(id: Uuid, desired: Option<bool>) -> Category {
    if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
        return Category::Unavailable;
    }
    let _com = Apartment;
    let Some(network) = exclusive(id) else { return Category::Unavailable };
    let current = read(&network);
    let Some(private) = desired else { return current };
    let target = match (current, private) {
        (Category::Private, false) => NLM_NETWORK_CATEGORY_PUBLIC,
        (Category::Public, true) => NLM_NETWORK_CATEGORY_PRIVATE,
        _ => return current,
    };
    // SAFETY: the caller verified the station TAP and the single connection
    // above belongs to that exact adapter. Never write a domain profile.
    if unsafe { network.SetCategory(target) }.is_err() { return Category::Unavailable; }
    // NLA can replace the initial profile just after a TUN route change.
    // A successful write is provisional until a fresh enumeration agrees.
    match read(&network) {
        Category::Private if private => Category::Confirming,
        category => category,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::known_networks::{dpapi, KnownNetworks};

    fn home() -> WlanNetwork {
        WlanNetwork {
            ssid: "Home".into(),
            bssid: "02:aa:bb:cc:dd:01".into(),
            passphrase: Some("test-password".into()),
            security: "WPA2-Personal".into(),
            ..Default::default()
        }
    }

    #[test]
    fn category_auto_and_overrides() {
        let net = home();
        let mut p = Preference::default();
        assert!(!p.private(&net));
        p.learn(&net, true);
        assert!(p.private(&net));
        assert!(p.choose(&net, "public"));
        p.learn(&net, true);
        assert!(!p.private(&net));
        assert!(p.choose(&net, "auto"));
        assert!(p.private(&net));
        p.learn(&net, false);
        assert!(!p.private(&net));
        assert!(p.choose(&net, "private"));
        assert!(!p.choose(&net, "domain"));
        assert!(p.private(&net));
        let mut other = home();
        other.bssid = "02:aa:bb:cc:dd:02".into();
        assert!(!p.private(&other));
        other.bssid = net.bssid.to_uppercase();
        assert!(p.private(&other));
        other.open = true;
        assert!(!p.private(&other));
        assert!(!p.choose(&other, "private"));
        for bssid in ["", "bad", "00:00:00:00:00:00", "ff:ff:ff:ff:ff:ff"] {
            other = home();
            other.bssid = bssid.into();
            assert!(!p.choose(&other, "private"));
        }
    }

    #[test]
    fn category_is_saved_per_network_and_revoked_on_key_change() {
        let dir = tempfile::tempdir().unwrap();
        let net = home();
        let mut k = KnownNetworks::load(dir.path(), dpapi);
        k.remember("Home", net.passphrase.clone(), None, false, None, true, None);
        k.remember("Away", net.passphrase.clone(), None, false, None, true, None);
        let mut p = Preference::default();
        p.learn(&net, true);
        assert!(p.choose(&net, "private"));
        assert!(k.set_category("Home", p));
        let mut k = KnownNetworks::load(dir.path(), dpapi);
        assert!(k.find("Home").unwrap().category.private(&net));
        assert!(k.find("Away").unwrap().category.empty());
        k.remember("Home", Some("password2".into()), None, false, None, true, None);
        let e = k.find("Home").unwrap();
        assert!(e.category.empty());
        assert!(!matches_saved(e, &net));
        assert!(k.forget("Home"));
        assert!(KnownNetworks::load(dir.path(), dpapi).find("Home").is_none());
    }

    #[test]
    fn category_write_failure_does_not_restore_stale_auto_trust() {
        let dir = tempfile::tempdir().unwrap();
        let net = home();
        let mut k = KnownNetworks::load(dir.path(), dpapi);
        k.remember("Home", net.passphrase.clone(), None, false, None, true, None);
        assert!(k.learn_windows_category(&net, true));
        assert!(k.find("Home").unwrap().category.private(&net));
        // Read normally, then simulate an encryption failure on the next save.
        let mut k = KnownNetworks::load(dir.path(), |data, protect| {
            if protect { Err(std::io::Error::other("write failed")) } else { dpapi(data, false) }
        });
        assert!(!k.learn_windows_category(&net, false));
        assert!(!k.find("Home").unwrap().category.private(&net));
        let mut manual = Preference::default();
        assert!(manual.choose(&net, "private"));
        assert!(!k.set_category("Home", manual));
        assert!(!k.find("Home").unwrap().category.private(&net));
    }

    #[test]
    #[ignore = "requires a connected Windows network, read only"]
    fn category_read_only() {
        let mut seen = false;
        for a in crate::tap_net::adapters().into_iter().filter(|a| a.up && a.pair().is_some()) {
            let actual = profile(a.id, None);
            let station = crate::tap_net::station_tap_find(Some(a.id)).is_some();
            let wlan = crate::wlan::is_connected(a.id);
            println!("native Wi-Fi = {wlan}, station TAP = {station}, observed {actual:?}");
            if wlan || station {
                assert_ne!(actual, Category::Unavailable);
            }
            seen |= actual != Category::Unavailable;
        }
        assert!(seen);
    }
}
