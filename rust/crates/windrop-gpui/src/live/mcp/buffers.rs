// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use windrop_transfer::tuning::{self, PROTOCOLS};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(in crate::live) fn store(file: &Path, value: &Value) -> io::Result<()> {
    let mut tmp =
        tempfile::NamedTempFile::new_in(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    tmp.write_all(&serde_json::to_vec(value)?)?;
    tmp.as_file().sync_all()?;
    tmp.persist(file)?;
    Ok(())
}
fn load(file: &Path) -> Option<Value> {
    if fs::metadata(file).ok()?.len() > 4096 {
        return None;
    }
    serde_json::from_slice(&fs::read(file).ok()?).ok()
}
fn access_file(d: &Desktop) -> PathBuf {
    d.core.paths().settings.with_file_name("mcp-access-v1.json")
}
// A missing preference means first use. A malformed preference never grants access.
// Legacy records stored only an explicit permanent-write grant.
fn startup(file: &Path) -> (bool, bool) {
    if matches!(file.try_exists(), Ok(false)) {
        return (true, false);
    }
    match load(file) {
        Some(v) if v == json!({"permanent":true}) => (true, true),
        Some(v) if v == json!({"permanent":false}) => (true, false),
        _ => (false, false),
    }
}
#[test]
fn mcp_defaults_and_saved_choices() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("mcp-access-v1.json");
    assert_eq!(startup(&file), (true, false));
    for (record,expected) in [
        (json!({"enabled":false,"permanent":false}), (false,false)),
        (json!({"permanent":false}), (true,false)),
        (json!({"permanent":true}), (true,true)),
        (json!({"enabled":false,"permanent":true}), (false,false)),
    ] {
        store(&file, &record).unwrap();
        assert_eq!(startup(&file), expected);
    }
    fs::write(&file, b"{").unwrap();
    assert_eq!(startup(&file), (false,false));
}
fn tuning_file(d: &Desktop) -> PathBuf {
    d.core
        .paths()
        .settings
        .with_file_name("mcp-buffers-v1.json")
}

#[derive(Default)]
pub(in crate::live) struct Buffers {
    base: Value,
    temporary: Value,
    until: Option<Instant>,
    pending: Vec<&'static str>,
}
impl Buffers {
    pub(in crate::live) fn current(&self, p: &str) -> Value {
        if self.temporary[p].is_object() {
            self.temporary[p].clone()
        } else if self.base[p].is_object() {
            self.base[p].clone()
        } else {
            json!({})
        }
    }
    pub(in crate::live) fn summary(&self) -> Value {
        let mut v = json!({});
        for p in PROTOCOLS {
            v[p] = tuning::resolved(p, &self.current(p));
        }
        v
    }
    fn apply(&mut self, p: &'static str, d: &Desktop) {
        self.pending.retain(|item| *item != p);
        if send(d, p, Some(&self.current(p)), 0) == Err("worker_busy") {
            self.pending.push(p);
        }
    }
    pub(in crate::live) fn sync(&mut self, d: &Desktop) {
        for p in std::mem::take(&mut self.pending) {
            self.apply(p, d);
        }
    }
    pub(in crate::live) fn started(&mut self, p: &str, d: &Desktop) {
        if let Some(p) = PROTOCOLS.into_iter().find(|k| *k == p) {
            if self.base[p].is_object() || self.temporary[p].is_object() {
                self.apply(p, d)
            }
        }
    }
    pub(in crate::live) fn cancel(&mut self, d: &Desktop) {
        self.until = None;
        let old = self.temporary.take();
        for p in PROTOCOLS {
            if old[p].is_object() {
                self.apply(p, d);
            }
        }
    }
    pub(in crate::live) fn tick(&mut self, d: &Desktop, allow: bool) {
        if self
            .until
            .is_some_and(|end| !allow || Instant::now() >= end)
        {
            self.cancel(d);
        }
        if !self.pending.is_empty() {
            self.sync(d);
        }
    }
    pub(in crate::live) fn commit(&mut self, d: &Desktop, reset: bool) -> io::Result<()> {
        let mut next = if reset { json!({}) } else { self.base.clone() };
        if !reset {
            for p in PROTOCOLS {
                if self.temporary[p].is_object() {
                    next[p] = self.temporary[p].clone();
                }
            }
        }
        store(&tuning_file(d), &next)?;
        self.install(d, next);
        Ok(())
    }
    fn install(&mut self, d: &Desktop, next: Value) {
        self.base = next;
        self.temporary = Value::Null;
        self.until = None;
        for p in PROTOCOLS {
            self.apply(p, d)
        }
    }
    pub(in crate::live) fn active(&self) -> bool {
        self.until.is_some()
    }
    pub(in crate::live) fn saved(&self) -> bool {
        PROTOCOLS.iter().any(|p| self.base[*p].is_object())
    }
}
fn send(
    d: &Desktop,
    protocol: &str,
    values: Option<&Value>,
    request: u64,
) -> Result<(), &'static str> {
    let mut msg = json!({"protocol":protocol,"request":request});
    if let Some(v) = values {
        msg["values"] = v.clone();
    }
    d.core
        .protocol("protocol.buffers", &msg)
        .map(|_| ())
        .map_err(|e| {
            if e.contains("busy") {
                "worker_busy"
            } else {
                "worker_offline"
            }
        })
}
impl Access {
    pub(in crate::live) fn profile(
        &mut self,
        d: &Desktop,
        s: &Snapshot,
        import: Option<Value>,
        reset: bool,
        busy: bool,
    ) -> Result<(), ()> {
        if busy {
            return Err(());
        }
        let radio = &s.wifi;
        let trial = !radio["radioTrial"].is_null();
        let mut cmd = json!({"do":"radio-profile","reset":reset});
        let mut send = trial || reset && radio["radioSaved"] == true;
        let old = self.buffers.base.clone();
        if let Some(file) = import {
            if trial || self.buffers.active() || !tuning::validate(&file, radio) {
                return Err(());
            }
            let body = &file["profile"];
            cmd["card"] = body["card"].clone();
            cmd["options"] = body["radio"].clone();
            send = body["radio"]
                .as_object()
                .unwrap()
                .iter()
                .any(|(k, v)| radio[k] != *v);
            let next = body["transfer"].clone();
            store(&tuning_file(d), &next).map_err(|_| ())?;
            self.buffers.install(d, next);
        } else {
            if !reset
                && !(self.buffers.active()
                    || trial && self.trial_requested && radio["radio"] == "on")
            {
                return Err(());
            }
            self.buffers.commit(d, reset).map_err(|_| ())?;
        }
        if send
            && !d
                .core
                .service_link()
                .is_some_and(|l| l.is_connected() && l.try_send_command(cmd))
        {
            if store(&tuning_file(d), &old).is_ok() {
                self.buffers.install(d, old);
            }
            return Err(());
        }
        Ok(())
    }
    pub(in crate::live) fn experiment(
        &mut self,
        d: &Desktop,
        frame: &Value,
        msg: &Value,
        busy: bool,
    ) -> Result<(), ()> {
        if busy
            || self.buffers.active()
            || !frame["radioTrial"].is_null()
            || !frame["hardwareId"].is_string()
            || msg["hardwareId"] != frame["hardwareId"]
        {
            return Err(());
        }
        let mut next = self.buffers.base.clone();
        for (p, patch) in msg["values"].as_object().ok_or(())? {
            if !tuning::valid(p, patch) {
                return Err(());
            }
            for (k, v) in patch.as_object().unwrap() {
                next[p][k] = v.clone();
            }
        }
        store(&tuning_file(d), &next).map_err(|_| ())?;
        self.buffers.install(d, next);
        Ok(())
    }
    pub(in crate::live) fn init(&mut self, d: &Desktop, s: &mut Status) {
        self.buffers.base = json!({});
        if let Some(v) = load(&tuning_file(d)) {
            for p in PROTOCOLS {
                if tuning::valid(p, &v[p]) {
                    self.buffers.base[p] = v[p].clone();
                    self.buffers.apply(p, d);
                }
            }
        }
        let (enabled, permanent) = startup(&access_file(d));
        if crate::mcp::installed() && enabled {
            self.configure(s, true, false);
            if s.enabled && permanent {
                s.duration = 3;
                s.write = true;
            }
        }
        s.saved = self.buffers.saved();
    }
    pub(in crate::live) fn set_access(&mut self, d: &Desktop, s: &mut Status, on: bool, write: bool) {
        let changed = s.enabled != on;
        if !on || !write {
            self.revoke(d, s);
        }
        self.configure(s, on, write);
        if changed && s.enabled == on {
            let preference = if on {json!({"permanent":false})} else {json!({"enabled":false,"permanent":false})};
            if store(&access_file(d), &preference).is_err() {
                s.failed = true;
            }
        }
    }
    pub(in crate::live) fn grant(&mut self, d: &Desktop, s: &mut Status, duration: usize) {
        if !s.enabled || !s.write || duration > 3 {
            return;
        }
        if (duration == 3 || s.duration == 3)
            && store(&access_file(d), &json!({"permanent":duration==3})).is_err()
        {
            s.failed = true;
            return;
        }
        s.failed = false;
        s.duration = duration;
        self.until = match duration {
            0 => Some(Instant::now() + Duration::from_secs(1800)),
            1 => Some(Instant::now() + Duration::from_secs(3600)),
            _ => None,
        };
    }
    pub(in crate::live) fn revoke(&mut self, d: &Desktop, s: &mut Status) {
        self.active_io.take();
        if s.duration == 3 {
            let file = access_file(d);
            s.failed = store(&file, &json!({"permanent":false})).is_err()
                && fs::remove_file(file).is_err();
        }
        s.duration = 0;
        self.restore(d);
    }
    pub(in crate::live) fn buffer_call(
        &mut self,
        d: &Desktop,
        s: &mut Status,
        req: &Value,
        busy: bool,
        reply: oneshot::Sender<Value>,
        events: tokio::sync::broadcast::Receiver<Value>,
    ) -> Result<(), &'static str> {
        let args = &req["arguments"];
        let name = req["name"].as_str().unwrap_or("");
        let id = s.calls;
        let result = (|| {
            authorize(
                name,
                s.enabled,
                s.write && self.until.is_none_or(|t| Instant::now() < t),
            )?;
            let p = PROTOCOLS
                .into_iter()
                .find(|p| args["protocol"] == *p)
                .ok_or("unknown_protocol")?;
            let mut values = None;
            if name == "buffer_trial" {
                if !s.tune {
                    return Err("trial_permission");
                }
                if busy {
                    return Err("busy");
                }
                let patch = &args["values"];
                if !tuning::valid(p, patch) || patch.as_object().is_none_or(|m| m.is_empty()) {
                    return Err("invalid_buffer");
                }
                let mut merged = self.buffers.current(p);
                for (key, val) in patch.as_object().unwrap() {
                    merged[key] = val.clone();
                }
                values = Some(merged);
            }
            send(d, p, values.as_ref(), id)?;
            if let Some(v) = values {
                self.buffers.temporary[p] = v;
                self.buffers.until = Some(Instant::now() + Duration::from_secs(120));
                self.buffers.pending.retain(|q| *q != p);
                s.changes += 1;
            }
            Ok((events, p))
        })();
        match result {
            Err(e) => {
                let _ = reply.send(json!({"error":e}));
                Err(e)
            }
            Ok((mut events, p)) => {
                let base = tuning::resolved(p, &self.buffers.base[p]);
                tokio::spawn(async move {
                    let response=timeout(Duration::from_secs(2),async{
                        while let Ok(event)=events.recv().await{
                            let data=&event["data"];
                            if event["event"]=="protocol.event" && event["protocol"]==p && data["event"]=="buffer-status"&&data["request"]==id&&tuning::valid(p,&data["settings"]){
                                return json!({"schema":1,"protocol":p,"limits":tuning::limits(p),"saved":base,"current":data["settings"],"socketBytes":data["socketBytes"]});
                            }
                        }
                        json!({"error":"worker_timeout"})
                    }).await.unwrap_or_else(|_|json!({"error":"worker_timeout"}));
                    let _ = reply.send(response);
                });
                Ok(())
            }
        }
    }
}
