// SPDX-License-Identifier: GPL-2.0-only
//! Multi-protocol routing host (`ProtocolHost`) matching `app/Windrop.Core/Protocols/Protocols.cs`.

use crate::settings::Settings;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readiness {
    pub ready: bool,
    pub reason: String,
}

impl Readiness {
    pub fn yes() -> Self {
        Self {
            ready: true,
            reason: String::new(),
        }
    }
    pub fn no(reason: impl Into<String>) -> Self {
        Self {
            ready: false,
            reason: reason.into(),
        }
    }
}

pub trait ShareProtocol: Send + Sync {
    fn apply(&self, settings: &Settings);
    fn look(&self, on: bool);
    fn answer(&self, id: &str, accept: bool);
    fn cancel(&self, id: &str);
    fn stop(&self) {}
    fn submit(&self, _command: &Value) -> Result<(), String> {
        Err("protocol does not support RPC commands".into())
    }
    fn online(&self) -> bool { true }
    fn send_files(&self, id: &str, peer: &str, files: &[String]);
    fn send_urls(&self, _id: &str, _peer: &str, _urls: &[String]) {}
    fn set_radio_yield(&self, _on: bool) {}
    fn notify_service_state(&self, _state: &Value) {}
}

pub struct ProtocolSpec {
    pub name: String,
    pub enabled: Box<dyn Fn(&Settings) -> bool + Send + Sync>,
    pub owns_peer: Box<dyn Fn(&str) -> bool + Send + Sync>,
    pub owns_request: Box<dyn Fn(&str) -> bool + Send + Sync>,
    pub detect: Box<dyn Fn() -> Readiness + Send + Sync>,
    pub create: Box<dyn Fn() -> Arc<dyn ShareProtocol> + Send + Sync>,
    pub sends_urls: bool,
    pub untrusted_names: bool,
    pub resident: bool,
}

pub struct ProtocolHost {
    specs: Vec<ProtocolSpec>,
    live: HashMap<String, Arc<dyn ShareProtocol>>,
    readiness: HashMap<String, Readiness>,
    radio_yield: HashMap<String, bool>,
    last_service_state: Option<Value>,
    looking: bool,
}

impl ProtocolHost {
    pub fn new(specs: Vec<ProtocolSpec>) -> Self {
        Self {
            specs,
            live: HashMap::new(),
            readiness: HashMap::new(),
            radio_yield: HashMap::new(),
            last_service_state: None,
            looking: false,
        }
    }

    pub fn add(&mut self, spec: ProtocolSpec) -> Result<(), String> {
        if self.specs.iter().any(|s| s.name == spec.name) {
            return Err(format!("protocol listed twice: {}", spec.name));
        }
        self.specs.push(spec);
        Ok(())
    }

    pub fn contains(&self,name:&str)->bool {self.specs.iter().any(|s|s.name==name)}
    pub fn supports_urls(&self,name:&str)->bool {self.specs.iter().any(|s|s.name==name && s.sends_urls)}
    pub fn remove(&mut self, name: &str) {
        if let Some(engine) = self.live.remove(name) { engine.stop(); }
        self.specs.retain(|spec| spec.name != name);
        self.readiness.remove(name);
        self.radio_yield.remove(name);
    }

    pub fn spec_for_peer(&self, id: &str) -> Option<&ProtocolSpec> {
        self.specs.iter().find(|s| (s.owns_peer)(id))
    }

    pub fn spec_for_request(&self, id: &str) -> Option<&ProtocolSpec> {
        self.specs.iter().find(|s| (s.owns_request)(id))
    }

    pub fn is_airdrop_peer(&self, id: &str) -> bool {
        self.spec_for_peer(id).is_none()
    }

    pub fn is_airdrop_request(&self, id: &str) -> bool {
        self.spec_for_request(id).is_none()
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn ShareProtocol>> {
        self.live.get(name)
    }

    pub(crate) fn evidence(&self, names: &[&str], settings: &Settings) -> Value {
        let mut rows = json!({});
        for &name in names {
            let spec = self.specs.iter().find(|p| p.name == name);
            let engine = self.live.get(name);
            rows[name] = json!({
                "registered":spec.is_some(),
                "enabled":spec.map(|p| (p.enabled)(settings)),
                "resident":spec.map(|p| p.resident),
                "ready":self.readiness.get(name).map(|r| r.ready),
                "created":engine.is_some(),
                "online":engine.is_some_and(|e| e.online()),
                "radio_yield":self.radio_yield.get(name),
            });
        }
        rows
    }

    pub fn live_names(&self) -> Vec<&str> {
        self.live.keys().map(String::as_str).collect()
    }

    pub fn detect(&mut self, again: bool) {
        for spec in &self.specs {
            if again || !self.readiness.contains_key(&spec.name) {
                self.readiness.insert(spec.name.clone(), (spec.detect)());
            }
        }
    }

    pub fn apply(&mut self, settings: &Settings) {
        self.detect(false);
        for spec in &self.specs {
            let ready = self
                .readiness
                .get(&spec.name)
                .map(|r| r.ready)
                .unwrap_or(false);
            let want = if spec.resident {
                ready
            } else {
                (spec.enabled)(settings) && ready
            };

            if let Some(engine) = self.live.get(&spec.name).cloned() {
                engine.apply(settings);
                if !want {
                    self.live.remove(&spec.name);
                    engine.stop();
                }
                continue;
            }

            if !want {
                continue;
            }

            let engine = (spec.create)();
            engine.apply(settings);
            if *self.radio_yield.get(&spec.name).unwrap_or(&false) {
                engine.set_radio_yield(true);
            }
            if let Some(st) = &self.last_service_state {
                engine.notify_service_state(st);
            }
            if self.looking {
                engine.look(true);
            }
            self.live.insert(spec.name.clone(), engine);
        }
    }

    pub fn shutdown(&mut self) {
        for (_, engine) in self.live.drain() {
            engine.stop();
        }
        self.looking = false;
        self.last_service_state = None;
        self.radio_yield.clear();
    }

    pub fn look(&mut self, on: bool) {
        self.looking = on;
        for eng in self.live.values() {
            eng.look(on);
        }
    }

    pub fn set_radio_yield(&mut self, name: &str, on: bool) {
        self.radio_yield.insert(name.to_string(), on);
        if let Some(eng) = self.live.get(name) {
            eng.set_radio_yield(on);
        }
    }

    pub fn notify_service_state(&mut self, state: Value) {
        self.last_service_state = Some(state.clone());
        for eng in self.live.values() {
            eng.notify_service_state(&state);
        }
    }

    pub fn answer(&self, id: &str, accept: bool) -> bool {
        let Some(spec) = self.spec_for_request(id) else {
            return false;
        };
        if let Some(eng) = self.live.get(&spec.name) {
            eng.answer(id, accept);
        }
        true
    }

    pub fn send(&self, id: &str, peer: &str, payload: &[String], urls: bool) -> Result<bool, Value> {
        let Some(spec) = self.spec_for_peer(peer) else {
            return Ok(false);
        };
        let Some(eng) = self.live.get(&spec.name) else {
            return Err(json!({
                "event": "send",
                "id": id,
                "state": "failed",
                "reason": format!("{} is off", spec.name),
            }));
        };
        if urls && spec.sends_urls {
            eng.send_urls(id, peer, payload);
        } else {
            eng.send_files(id, peer, payload);
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeProto {
        calls: Mutex<Vec<String>>,
    }

    impl FakeProto {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
            })
        }
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ShareProtocol for FakeProto {
        fn apply(&self, _: &Settings) {
            self.calls.lock().unwrap().push("apply".into());
        }
        fn look(&self, on: bool) {
            self.calls.lock().unwrap().push(format!("look:{on}"));
        }
        fn answer(&self, id: &str, accept: bool) {
            self.calls.lock().unwrap().push(format!("answer:{id}:{accept}"));
        }
        fn cancel(&self, id: &str) {
            self.calls.lock().unwrap().push(format!("cancel:{id}"));
        }
        fn send_files(&self, _: &str, peer: &str, _: &[String]) {
            self.calls.lock().unwrap().push(format!("files:{peer}"));
        }
        fn send_urls(&self, _: &str, peer: &str, _: &[String]) {
            self.calls.lock().unwrap().push(format!("urls:{peer}"));
        }
        fn set_radio_yield(&self, on: bool) {
            self.calls.lock().unwrap().push(format!("yield:{on}"));
        }
        fn notify_service_state(&self, st: &Value) {
            let r = st.get("radio").and_then(Value::as_str).unwrap_or("");
            self.calls.lock().unwrap().push(format!("state:{r}"));
        }
    }

    #[test]
    fn lazy_lifecycle_cached_state_and_routing() {
        let proto_a = FakeProto::new();
        let a_clone = proto_a.clone();
        let mut host = ProtocolHost::new(vec![ProtocolSpec {
            name: "a".into(),
            enabled: Box::new(|s| s.local_send_on),
            owns_peer: Box::new(|id| id.starts_with("a:")),
            owns_request: Box::new(|id| id.starts_with("ar:")),
            detect: Box::new(Readiness::yes),
            create: Box::new(move || a_clone.clone()),
            sends_urls: true,
            untrusted_names: false,
            resident: false,
        }]);

        let mut settings = Settings {
            local_send_on: false,
            ..Settings::default()
        };
        host.look(true);
        host.set_radio_yield("a", true);
        host.notify_service_state(json!({"radio": "on"}));
        host.apply(&settings);
        assert!(host.get("a").is_none());

        settings.local_send_on = true;
        host.apply(&settings);
        assert!(host.get("a").is_some());
        assert_eq!(
            proto_a.calls(),
            vec!["apply", "yield:true", "state:on", "look:true"]
        );

        assert_eq!(
            host.send("tx1", "a:peer1", &["https://example.org".into()], true),
            Ok(true)
        );
        assert_eq!(proto_a.calls().last().unwrap(), "urls:a:peer1");
        assert!(host.is_airdrop_peer("iphone"));
        assert!(!host.is_airdrop_peer("a:peer1"));
    }
}
