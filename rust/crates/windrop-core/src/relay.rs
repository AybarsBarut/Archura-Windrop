// SPDX-License-Identifier: GPL-2.0-only
//! Cross-ecosystem automatic relay rules (`app/client/Relay.cs`).

use crate::device_roster::PeerDevice;
use crate::history::TransferHistory;
use crate::l10n::L;
use crate::settings::{RelayRuleData, Settings};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// One endpoint of a relay rule (by protocol and identity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayEnd {
    pub protocol: String,
    pub key: String,
    pub name: String,
}

impl RelayEnd {
    pub const AIRDROP: &'static str = "airdrop";
    pub const MTA: &'static str = "mta2";
    pub const LOCAL_SEND: &'static str = "localsend";
    pub const XIAOMI: &'static str = "xiaomi";
    pub const XIAOMI_LYRA: &'static str = "xiaomi-lyra";

    pub fn new(
        protocol: impl Into<String>,
        key: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            protocol: protocol.into(),
            key: key.into(),
            name: name.into(),
        }
    }

    pub fn serialize(&self) -> String {
        format!("{}\n{}\n{}", self.protocol, self.key, self.name)
    }

    pub fn supports(protocol: &str) -> bool {
        matches!(
            protocol,
            Self::AIRDROP | Self::MTA | Self::LOCAL_SEND | Self::XIAOMI | Self::XIAOMI_LYRA
        )
    }

    pub fn parse(s: Option<&str>) -> Option<Self> {
        let s = s?;
        if s.trim().is_empty() {
            return None;
        }
        let mut parts = s.split('\n');
        let proto = parts.next()?;
        let key = parts.next()?;
        let name = parts.next()?;
        if parts.next().is_some() || key.is_empty() {
            return None;
        }
        if !matches!(
            proto,
            Self::AIRDROP | Self::MTA | Self::LOCAL_SEND | Self::XIAOMI
        ) {
            return None;
        }
        Some(Self {
            protocol: proto.to_string(),
            key: key.to_string(),
            name: if name.is_empty() {
                key.to_string()
            } else {
                name.to_string()
            },
        })
    }

    pub fn from_device(d: &PeerDevice) -> Self {
        let proto = if d.protocol == Self::XIAOMI_LYRA {
            Self::XIAOMI
        } else {
            d.protocol.as_str()
        };
        let key = if proto == Self::LOCAL_SEND {
            &d.id
        } else {
            &d.name
        };
        Self {
            protocol: proto.to_string(),
            key: key.to_string(),
            name: d.name.clone(),
        }
    }

    pub fn same(&self, other: &Self) -> bool {
        self.protocol == other.protocol
            && if self.protocol == Self::LOCAL_SEND {
                self.key == other.key
            } else {
                self.key.eq_ignore_ascii_case(&other.key)
            }
    }

    /// A discovered device matching this relay endpoint.
    pub fn is_device(&self, d: &PeerDevice) -> bool {
        !d.for_ask && self.same(&Self::from_device(d))
    }

    /// A sender of an incoming request matching this relay endpoint.
    pub fn is_sender(&self, protocol: &str, peer_id: Option<&str>, sender: &str) -> bool {
        if self.protocol != protocol {
            return false;
        }
        if self.protocol == Self::LOCAL_SEND {
            peer_id == Some(self.key.as_str())
        } else {
            sender.trim().eq_ignore_ascii_case(self.key.trim())
        }
    }

    pub fn label(&self) -> String {
        format!("{} · {}", self.name, Self::protocol_label(&self.protocol))
    }

    pub fn protocol_label(protocol: &str) -> String {
        match protocol {
            Self::MTA => L::t("mta.tag"),
            Self::LOCAL_SEND => "LocalSend".to_string(),
            Self::XIAOMI => L::t("mx.tag"),
            _ => "AirDrop".to_string(),
        }
    }
}

/// "Files from `from` go on to `to`."
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayRule {
    pub from: RelayEnd,
    pub to: RelayEnd,
}

impl RelayRule {
    pub fn to_data(&self) -> RelayRuleData {
        RelayRuleData {
            from: self.from.serialize(),
            to: self.to.serialize(),
        }
    }

    pub fn from_data(d: &RelayRuleData) -> Option<Self> {
        Some(Self {
            from: RelayEnd::parse(Some(&d.from))?,
            to: RelayEnd::parse(Some(&d.to))?,
        })
    }
}

/// Relay forwarding and rule evaluation helpers.
pub struct Relay;

fn is_text_attachment(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
}

impl Relay {
    /// Link actions on a received text file must not replace the attachment with its URL.
    pub fn items_to_send(url: &str, files: Vec<String>) -> Vec<String> {
        if !url.is_empty() && !files.iter().any(|p| is_text_attachment(Path::new(p))) {
            vec![url.to_owned()]
        } else {
            files
        }
    }

    /// Computes files to pass on and temp files to remove if not keeping a local copy.
    /// Excludes URL files and substitutes converted JPGs for HEIC sources.
    pub fn files_to_forward(
        folder: &Path,
        names: &[String],
        converted_heic: &HashMap<String, String>,
    ) -> (Vec<String>, Vec<String>) {
        let mut seen = HashSet::new();
        let mut received = Vec::new();
        for name in names {
            let full = folder.join(name);
            let s = full.to_string_lossy().to_string();
            let key = s.to_ascii_lowercase();
            if seen.insert(key)
                && (is_text_attachment(&full) || TransferHistory::try_read_url_file(&full).is_empty())
            {
                received.push(s);
            }
        }

        let files: Vec<String> = received
            .iter()
            .map(|p| {
                converted_heic
                    .get(p)
                    .or_else(|| {
                        let lower = p.to_ascii_lowercase();
                        converted_heic
                            .iter()
                            .find(|(k, _)| k.to_ascii_lowercase() == lower)
                            .map(|(_, v)| v)
                    })
                    .cloned()
                    .unwrap_or_else(|| p.clone())
            })
            .collect();

        let mut temp_seen = HashSet::new();
        let mut temp = Vec::new();
        for p in files.iter().chain(received.iter()) {
            if temp_seen.insert(p.to_ascii_lowercase()) {
                temp.push(p.clone());
            }
        }
        (files, temp)
    }

    /// Maps a request or peer id to its relay protocol identifier.
    pub fn protocol_of(id: &str) -> &'static str {
        if id.starts_with("mr:") || id.starts_with("mta:") || id.starts_with("mta2:") {
            RelayEnd::MTA
        } else if id.starts_with("lsr:") || id.starts_with("ls:") {
            RelayEnd::LOCAL_SEND
        } else if id.starts_with("mx:") || id.starts_with("xlyra:") || id.starts_with("mlx:") {
            RelayEnd::XIAOMI
        } else {
            RelayEnd::AIRDROP
        }
    }

    pub fn load(data: &[RelayRuleData]) -> Vec<RelayRule> {
        data.iter().filter_map(RelayRule::from_data).collect()
    }

    pub fn save(rules: &[RelayRule]) -> Vec<RelayRuleData> {
        rules.iter().map(RelayRule::to_data).collect()
    }

    /// Adds a rule. Returns `None` if `from == to`, `Some(true)` if an existing rule
    /// for `from` was replaced, or `Some(false)` if appended.
    pub fn add(rules: &mut Vec<RelayRule>, rule: RelayRule) -> Option<bool> {
        if rule.from.same(&rule.to) {
            return None;
        }
        if let Some(slot) = rules.iter_mut().find(|r| r.from.same(&rule.from)) {
            *slot = rule;
            Some(true)
        } else {
            rules.push(rule);
            Some(false)
        }
    }

    /// Reason why a rule cannot operate with the current settings (`""` when ready).
    pub fn blocker(rule: &RelayRule, s: &Settings) -> String {
        if rule.from.same(&rule.to) {
            return L::t("relay.samePair");
        }
        if rule.from.protocol == RelayEnd::LOCAL_SEND {
            return L::t("relay.localSendSource");
        }
        for end in [&rule.from, &rule.to] {
            if end.protocol == RelayEnd::MTA && !s.mta_on {
                return L::f("relay.needMta", &[&end.name]);
            }
            if end.protocol == RelayEnd::LOCAL_SEND && !s.local_send_on {
                return L::f("relay.needLocalSend", &[&end.name]);
            }
            if end.protocol == RelayEnd::XIAOMI && !s.xiaomi_share_on {
                let label = RelayEnd::protocol_label(&end.protocol);
                return L::f("def.protoOff", &[&end.name, &label]);
            }
            if end.protocol == RelayEnd::AIRDROP && !s.discoverable {
                return L::f("relay.needAirDrop", &[&end.name]);
            }
        }
        String::new()
    }

    pub fn working(rules: &[RelayRule], s: &Settings) -> Vec<RelayRule> {
        rules
            .iter()
            .filter(|r| Self::blocker(r, s).is_empty())
            .cloned()
            .collect()
    }

    /// Destination for an incoming transfer from `sender`, if a rule matches.
    pub fn target_for<'a>(
        rules: &'a [RelayRule],
        protocol: &str,
        peer_id: Option<&str>,
        sender: &str,
    ) -> Option<&'a RelayEnd> {
        rules
            .iter()
            .find(|r| !r.from.same(&r.to) && r.from.is_sender(protocol, peer_id, sender))
            .map(|r| &r.to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn relay_rule_add_replace_and_blocker() {
        let mut rules = vec![];
        let a = RelayEnd::new("airdrop", "iPhone", "iPhone");
        let b = RelayEnd::new("mta2", "OPPO", "OPPO");
        let c = RelayEnd::new("localsend", "ls:1", "Mac");

        assert_eq!(
            Relay::add(
                &mut rules,
                RelayRule {
                    from: a.clone(),
                    to: a.clone()
                }
            ),
            None
        );
        assert_eq!(
            Relay::add(
                &mut rules,
                RelayRule {
                    from: a.clone(),
                    to: b.clone()
                }
            ),
            Some(false)
        );
        assert_eq!(
            Relay::add(
                &mut rules,
                RelayRule {
                    from: a.clone(),
                    to: c.clone()
                }
            ),
            Some(true)
        );
        assert_eq!(rules.len(), 1);
        assert_eq!(
            Relay::target_for(&rules, "airdrop", None, "iphone"),
            Some(&c)
        );

        let s = Settings {
            discoverable: false,
            local_send_on: true,
            ..Settings::default()
        };
        assert!(!Relay::blocker(&rules[0], &s).is_empty());
    }

    #[test]
    fn relay_preserves_text_even_when_the_ui_offers_link_actions() {
        let url = "https://example.org/abc";
        assert_eq!(Relay::items_to_send(url, vec!["link.TXT".into()]), ["link.TXT"]);
        assert_eq!(Relay::items_to_send(url, vec!["link.url".into()]), [url]);
        assert_eq!(Relay::items_to_send(url, vec![]), [url]);
        assert_eq!(Relay::items_to_send("", vec!["a.txt".into(), "b.jpg".into()]), ["a.txt", "b.jpg"]);
    }

    #[test]
    fn relay_files_to_forward_skips_url_and_maps_heic() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("relay-fwd-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let heic = dir.join("IMG_1.HEIC");
        let jpg = dir.join("IMG_1.jpg");
        let txt = dir.join("share.TXT");
        fs::write(&txt, "https://example.com/").unwrap();
        let url = dir.join("link.url");
        fs::write(&heic, b"heic").unwrap();
        fs::write(&jpg, b"jpg").unwrap();
        fs::write(&url, "[InternetShortcut]\nURL=https://example.com\n").unwrap();

        let mut converted = HashMap::new();
        converted.insert(
            heic.to_string_lossy().to_string(),
            jpg.to_string_lossy().to_string(),
        );

        let names = vec![
            "IMG_1.HEIC".into(),
            "IMG_1.HEIC".into(),
            "link.url".into(),
            "share.TXT".into(),
        ];
        let (files, temp) = Relay::files_to_forward(&dir, &names, &converted);
        assert_eq!(files, vec![jpg.to_string_lossy().to_string(), txt.to_string_lossy().to_string()]);
        assert_eq!(temp.len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }
}
