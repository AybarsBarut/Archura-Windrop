// SPDX-License-Identifier: GPL-2.0-only
//! Display associations only. Never pass a group to authentication, relay or receive policy.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Book {
    pub groups: Vec<Group>,
    pub mute_suggestions: bool,
    #[serde(skip)]
    pub revision: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// Priority is the order in this vector, including offline slots.
    pub entries: Vec<Entry>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub protocol: String,
    pub label: String,
    pub name: String,
    pub model: String,
    pub stable: String,
    #[serde(skip)]
    pub session: String,
}
fn field<'a>(p: &'a Value, k: &str) -> &'a str {
    p[k].as_str().unwrap_or_default()
}
pub fn discoverable(p: &Value) -> bool {
    !field(p, "generation").is_empty() && p["forAsk"] != true && p["stale"] != true
}
pub fn available(p: &Value) -> bool {
    discoverable(p)
        && p["busy"] != true
        && p["unsupported"] != true
        && p["presence"] != "offline"
        && p["ask"].is_null()
}
impl Entry {
    pub fn capture(p: &Value) -> Self {
        Self {
            protocol: field(p, "protocol").into(),
            label: field(p, "protocolLabel").into(),
            name: field(p, "name").into(),
            model: field(p, "model").into(),
            stable: field(p, "stableKey").into(),
            session: field(p, "generation").into(),
        }
    }
    pub fn matches(&self, p: &Value) -> bool {
        discoverable(p)
            && p["protocol"] == self.protocol
            && if self.stable.is_empty() {
                !self.session.is_empty() && p["generation"] == self.session
            } else {
                p["stableKey"] == self.stable
            }
    }
    pub fn resolve<'a>(&self, peers: &'a [Value]) -> Option<&'a Value> {
        let mut hits = peers.iter().filter(|p| self.matches(p));
        let hit = hits.next()?;
        hits.next().is_none().then_some(hit)
    }
    pub fn suggests(&self, p: &Value) -> bool {
        self.stable.is_empty()
            && discoverable(p)
            && self.protocol == field(p, "protocol")
            && !self.name.trim().is_empty()
            && self
                .name
                .trim()
                .eq_ignore_ascii_case(field(p, "name").trim())
            && self.model == field(p, "model")
    }
}
impl Group {
    pub fn new(name: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            entries: vec![],
        }
    }
    pub fn recommended(&self, peers: &[Value]) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.resolve(peers)
                .is_some_and(|p| available(p) && p["presence"] != "unknown")
        })
    }
}
impl Book {
    pub fn load(v: &Value) -> Option<Self> {
        if v.is_null() {
            return Some(Self::default());
        }
        if v["version"] != 1 {
            return None;
        }
        let b: Self = serde_json::from_value(v["book"].clone()).ok()?;
        b.valid().then_some(b)
    }
    pub fn save(&self) -> Value {
        serde_json::json!({"version":1,"book":self})
    }
    pub fn valid(&self) -> bool {
        let mut ids = HashSet::new();
        let mut keys = HashSet::new();
        self.groups.iter().all(|g| {
            Uuid::parse_str(&g.id).is_ok()
                && ids.insert(&g.id)
                && !g.name.trim().is_empty()
                && !g.name.chars().any(char::is_control)
                && g.entries.len() >= 2
                && g.entries.iter().all(|e| {
                    let k = if e.stable.is_empty() {
                        &e.session
                    } else {
                        &e.stable
                    };
                    !e.protocol.is_empty() && (k.is_empty() || keys.insert((&e.protocol, k)))
                })
        })
    }
    /// Defaults use the LocalSend peer ID, but other protocols resolve by name.
    /// A collision only blocks automatic dispatch to that particular target.
    pub fn overlaps_default(&self, target: &crate::default_target::DefaultTarget) -> bool {
        self.groups.iter().flat_map(|g| &g.entries).any(|e| {
            if e.protocol != target.protocol {
                return false;
            }
            if target.protocol == crate::default_target::DefaultTarget::LOCAL_SEND
                && !e.stable.is_empty()
            {
                return e.stable.eq_ignore_ascii_case(&target.key);
            }
            e.name.trim().eq_ignore_ascii_case(target.name.trim())
                || e.name.trim().eq_ignore_ascii_case(target.key.trim())
        })
    }

    pub fn owner(&self, p: &Value) -> Option<&Group> {
        self.groups
            .iter()
            .find(|g| g.entries.iter().any(|e| e.matches(p)))
    }
    pub fn suggestions(&self, p: &Value, peers: &[Value]) -> Vec<(usize, usize)> {
        let mut out = vec![];
        if !self.mute_suggestions && self.owner(p).is_none() {
            for (i, g) in self.groups.iter().enumerate() {
                for (j, e) in g.entries.iter().enumerate() {
                    if e.suggests(p) && e.resolve(peers).is_none() {
                        out.push((i, j))
                    }
                }
            }
        }
        out
    }
    pub fn remove(&mut self, i: usize, j: usize) {
        self.groups[i].entries.remove(j);
        if self.groups[i].entries.len() < 2 {
            self.groups.remove(i);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn peers() -> Vec<Value> {
        ["airdrop","localsend","plugin:sample","quickshare"].into_iter().enumerate().map(|(i,protocol)|json!({"name":"Phone","model":"A","protocol":protocol,
        "generation":format!("run{i}"),"stableKey":if i==1||i==2{format!("key{i}")}else{String::new()}})).collect()
    }
    fn book(p: &[Value]) -> Book {
        let mut g = Group::new("Mine".into());
        g.entries = p.iter().map(Entry::capture).collect();
        Book {
            groups: vec![g],
            ..Default::default()
        }
    }
    #[test]
    fn linked_defaults_only_skip_colliding_targets() {
        use crate::default_target::DefaultTarget;
        let b = book(&peers());
        let overlaps = |protocol, key, name| b.overlaps_default(&DefaultTarget::new(protocol, key, name));
        assert!(overlaps("airdrop", "phone", "Phone"));
        assert!(!overlaps("airdrop", "Other", "Other"));
        assert!(overlaps("localsend", "key1", "Renamed"));
        assert!(!overlaps("localsend", "key2", "Phone"));
    }

    #[test]
    fn linked_restart_identity_and_suggestions() {
        let mut p = peers();
        let b = book(&p);
        assert!(b.valid());
        assert_eq!(b.groups[0].recommended(&p), Some(0));
        let raw = b.save();
        assert!(!raw.to_string().contains("run0"));
        let mut b = Book::load(&raw).unwrap();
        assert_eq!(b.groups[0].recommended(&p), Some(1));
        assert_eq!(b.suggestions(&p[0], &p), vec![(0, 0)]);
        assert!(b.owner(&p[0]).is_none());
        b.mute_suggestions = true;
        assert!(b.suggestions(&p[0], &p).is_empty());
        p[1]["stableKey"] = json!("replacement");
        assert!(b.owner(&p[1]).is_none());
        assert_eq!(b.groups[0].recommended(&p), Some(2));
        p[2]["presence"] = json!("offline");
        assert_eq!(b.groups[0].recommended(&p), None);
    }
    #[test]
    fn linked_same_name_and_reorder() {
        let mut p = peers();
        let mut b = book(&p);
        let mut other = p[0].clone();
        other["generation"] = json!("different");
        assert!(b.owner(&other).is_none());
        assert!(b.suggestions(&other, &p).is_empty());
        p[0]["stale"] = json!(true);
        assert_eq!(b.suggestions(&other, &p), vec![(0, 0)]);
        b.groups[0].entries.swap(0, 2);
        assert_eq!(b.groups[0].recommended(&p), Some(0));
        b.remove(0, 2);
        assert!(b.suggestions(&other, &p).is_empty());
        b.remove(0, 0);
        b.remove(0, 0);
        assert!(b.groups.is_empty());
    }
    #[test]
    fn linked_duplicates_and_ambiguous_identity() {
        let mut p = peers();
        let mut b = book(&p);
        b.groups[0].entries.push(Entry::capture(&p[1]));
        assert!(!b.valid());
        p.push(p[1].clone());
        assert!(b.groups[0].entries[1].resolve(&p).is_none());
        assert!(Book::load(&json!({"version":2})).is_none());
    }
}
