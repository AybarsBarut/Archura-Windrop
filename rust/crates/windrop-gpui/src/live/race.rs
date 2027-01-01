// SPDX-License-Identifier: GPL-2.0-only
//! Bridge between native transfer events and the sandboxed Race integration.
// Only the host touches user paths. No credentials or network calls here.
use super::*;
use windrop_transfer::{sample, tuning};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};
pub(crate) const WORKER: &str = "plugin:io.github.zheznanohana.race";
type Tx = mpsc::UnboundedSender<Value>;
type Result<T = ()> = std::result::Result<T, String>;
fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
fn data(d: &Desktop) -> PathBuf {
    d.core.paths().settings.with_file_name("race-v1")
}
fn sample_file(d: &Desktop) -> PathBuf {
    data(d).join("file.json")
}
fn snapshot(d: &Desktop, run: &str) -> Result<PathBuf> {
    if run.len() != 64 || !run.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("无效的比赛编号".into());
    }
    Ok(data(d).join(format!("{run}.nekotune")))
}
fn load(path: &Path) -> Value {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn save(path: &Path, value: &Value) -> Result {
    let parent = path.parent().ok_or("无效目录")?;
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(value.to_string().as_bytes())?;
        file.persist(path)?;
        Ok(())
    };
    write().map_err(|e| e.to_string())
}
fn post(d: &Desktop, mut m: Value) -> Result {
    m["do"] = json!("race");
    d.core
        .race_command(&m)
        .then_some(())
        .ok_or_else(|| "请检查竞速插件及联网权限".into())
}
fn path(s: &Snapshot) -> &str {
    text(&s.race["file"], "path")
}
fn label(s: &Snapshot) -> String {
    let raw = text(&s.wifi, "card").trim();
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || "() +._-".contains(*c))
        .take(64)
        .collect()
}
// QR ShareMe is a phone-to-PC receiver. The account-based Lyra engine is duplex.
pub(crate) fn can_arm(protocol: &str, dir: &Value) -> bool {
    tuning::PROTOCOLS.contains(&protocol)
        && (dir.as_u64() == Some(1) || (dir.as_u64() == Some(0) && protocol != "xiaomi"))
}
pub(crate) fn measured_mode(wifi: &Value) -> Value {
    match text(wifi, "effectiveMode") {
        "concurrent" | "dedicated" | "ondemand" => wifi["effectiveMode"].clone(),
        _ => Value::Null,
    }
}
fn tune(s: &Snapshot) -> Value {
    tuning::export(s.mcp.buffers.clone(), &s.wifi)
}
#[derive(Default)]
pub(super) struct Bridge {
    last_poll: Option<Instant>,
    start: Option<Instant>,
    transfer: String,
    protocol: String,
    peer: String,
    chain: String,
    seq: u64,
    trace: Vec<Value>,
    done: u64,
    epoch: u64,
    pending: Value,
    profile: Value,
    poster: Option<PathBuf>,
}
impl Bridge {
    pub fn matches_staged(&self, d: &Desktop, s: &Snapshot, m: &Value) -> bool {
        if m["files"].is_null() {
            d.staged.lock().unwrap().iter().any(|file| file == path(s))
        } else {
            m["files"]
                .as_array()
                .is_some_and(|files| files.iter().any(|f| f == path(s)))
        }
    }
    pub fn active(&self) -> bool {
        self.pending["run"].is_string()
    }
    pub fn mode_changed(&self, s: &Snapshot) -> bool {
        self.active()
            && self.pending["mode"].is_string()
            && (self.pending["mode"] != measured_mode(&s.wifi) || s.wifi["modeChanging"] == true)
    }
    fn clear(&mut self, d: &Desktop, s: &mut Snapshot) {
        if s.race["dir"] == 0 {
            d.staged.lock().unwrap().retain(|p| p != path(s))
        }
        self.epoch += 1;
        self.pending = Value::Null;
        self.start = None;
        self.transfer.clear();
        self.done = 0;
        self.profile = Value::Null;
        self.seq = 0;
        self.trace.clear();
        self.protocol.clear();
        self.chain.clear();
        if !s.race.is_null() {
            s.race["dir"] = Value::Null;
            s.race["page"] = Value::Null;
            s.race["busy"] = Value::Null
        }
    }
    pub fn stop(&mut self, d: &Desktop, s: &mut Snapshot) {
        self.clear(d, s);
        s.apps.remove(WORKER);
        s.race = Value::Null;
        self.poster = None;
    }
    pub fn fail(&mut self, d: &Desktop, s: &mut Snapshot, e: String) {
        if s.race.is_null() {
            return;
        }
        if self.active() || s.race["dir"].is_number() {
            let _ = post(d, json!({"op":"cancel"}));
        }
        self.clear(d, s);
        s.race["notice"] = json!(e);
        s.race["page"] = json!("race");
    }
    pub fn poll(&mut self, d: &Desktop, s: &Snapshot) {
        if s.race["view"]["code"].is_string()
            && self
                .last_poll
                .is_none_or(|t| t.elapsed() > Duration::from_secs(2))
        {
            self.last_poll = Some(Instant::now());
            let _ = post(d, json!({"op":"poll"}));
        }
    }
    pub fn action(&mut self, d: &Desktop, s: &mut Snapshot, mut m: Value, tx: &Tx) -> Result {
        if s.race.is_null() || m["epoch"].as_u64().is_some_and(|x| x != self.epoch) {
            return Ok(());
        }
        let op = text(&m, "op").to_string();
        if s.race["busy"].is_string() && m["epoch"].is_null() && op != "cancel" {
            return Ok(());
        }
        s.race["notice"] = Value::Null;
        match op.as_str() {
            "folder" if !self.active() => {
                let dir = PathBuf::from(text(&m, "folder"));
                if !dir.is_dir() {
                    return Err("请选择有效目录".into());
                }
                if s.race["file"]["folder"] != m["folder"] {
                    let file = json!({"folder":dir});
                    save(&sample_file(d), &file)?;
                    s.race["file"] = file;
                }
            }
            "generate" if !self.active() => {
                let folder = PathBuf::from(text(&s.race["file"], "folder"));
                let tx = tx.clone();
                self.epoch += 1;
                let epoch = self.epoch;
                s.race["busy"] = json!("正在生成 0%");
                tokio::task::spawn_blocking(move || {
                    let file = sample::create(&folder, |n| {
                        tx.send(json!({"op":"progress","epoch":epoch,"percent":n}))
                            .map_err(|_| std::io::ErrorKind::Interrupted.into())
                    });
                    let result = match file {
                        Ok((path, hash)) => {
                            json!({"op":"generated","file":{"folder":folder,"path":path,"hash":hash},"epoch":epoch})
                        }
                        Err(e) => json!({"op":"failed","error":e.to_string(),"epoch":epoch}),
                    };
                    let _ = tx.send(result);
                });
            }
            "progress" => s.race["busy"] = json!(format!("正在生成 {}%", m["percent"])),
            "generated" => {
                save(&sample_file(d), &m["file"])?;
                s.race["file"] = m["file"].clone();
                s.race["busy"] = Value::Null;
            }
            "failed" => return Err(text(&m, "error").into()),
            "protocol" if !self.active() => {
                if s.race["protocols"]
                    .as_array()
                    .is_some_and(|items| items.contains(&m["protocol"]))
                {
                    s.race["protocol"] = m["protocol"].clone();
                }
            }
            "arm" if !self.active() => {
                if !s.race["protocol"].is_string() {
                    return Err("先到设置启用传输协议".into());
                }
                if !can_arm(text(&s.race, "protocol"), &m["dir"]) {
                    return Err(
                        "该协议不支持此方向。小米扫码仅支持接收，发送请选小米 Lyra。".into(),
                    );
                }
                if s.wifi["modeChanging"] == true {
                    return Err("正在切换网络模式，请稍后再试".into());
                }
                m["mode"] = measured_mode(&s.wifi);
                m["protocol"] = s.race["protocol"].clone();
                m["card"] = json!(label(s));
                if path(s).is_empty() {
                    return Err("请先生成竞速文件".into());
                }
                if label(s).len() < 2 || !s.wifi["hardwareId"].is_string() {
                    return Err("尚未识别到无线网卡".into());
                }
                if m["dir"] == 0 && !d.staged.lock().unwrap().is_empty() {
                    return Err("请先处理主页待发送的文件".into());
                }
                self.epoch += 1;
                self.profile = tune(s);
                m["hash"] = s.race["file"]["hash"].clone();
                self.verify(s, PathBuf::from(path(s)), m, tx);
            }
            "verified" => {
                let next = m["next"].clone();
                if next["mode"].is_string()
                    && (next["mode"] != measured_mode(&s.wifi) || s.wifi["modeChanging"] == true)
                {
                    return Err("网络模式发生变化，请重跑".into());
                }
                if self.profile != tune(s)
                    || next["card"] != label(s)
                    || next["protocol"] != s.race["protocol"]
                {
                    return Err("网卡或配置发生变化，请重跑".into());
                }
                if next["op"] == "finish" {
                    save(&snapshot(d, text(&next, "run"))?, &self.profile)?;
                }
                s.race["busy"] = json!("正在核验…");
                post(d, next)?;
            }
            "cancel" | "logout" => {
                self.clear(d, s);
                post(d, json!({"op":op}))?;
            }
            "preview" => {
                s.race["preview"] = Value::Null;
                if m["share"] == true && m["run"] == s.race["view"]["record"]["proof"]["run"] {
                    let profile = load(&snapshot(d, text(&m, "run"))?);
                    let radio = json!({"hardwareId":profile["profile"]["card"],"supportedOptions":tuning::FLAGS});
                    if !tuning::validate(&profile, &radio) {
                        return Err("本轮配置不存在或校验失败".into());
                    }
                    s.race["preview"] = profile;
                }
            }
            "submit" | "share" | "withdraw" | "remove" | "poster" => {
                let run = text(&s.race["view"]["record"]["proof"], "run");
                if m["run"] != run {
                    return Err("成绩已切换".into());
                }
                let mut args = json!({"op":op,"run":run});
                if op == "share" || op == "submit" && m["share"] == true {
                    let profile = load(&snapshot(d, run)?);
                    if !profile.is_object() || profile != s.race["preview"] {
                        return Err("配置发生变化，请重新确认".into());
                    }
                    args["profile"] = profile;
                }
                if op == "poster" {
                    self.poster = Some(PathBuf::from(text(&m, "path")))
                }
                post(d, args)?;
                s.race["busy"] = json!("处理中…");
            }
            "login" => {
                post(d, json!({"op":op}))?;
                s.race["busy"] = json!("处理中…");
            }
            _ => {}
        }
        Ok(())
    }
    fn verify(&self, s: &mut Snapshot, path: PathBuf, next: Value, tx: &Tx) {
        let digest = text(&s.race["file"], "hash").to_owned();
        let tx = tx.clone();
        let epoch = self.epoch;
        s.race["busy"] = json!("校验竞速文件…");
        tokio::task::spawn_blocking(move || {
            let msg = match sample::verify(&path, &digest) {
                Ok(()) => json!({"op":"verified","next":next,"epoch":epoch}),
                Err(e) => json!({"op":"failed","error":e.to_string(),"epoch":epoch}),
            };
            let _ = tx.send(msg);
        });
    }
    pub fn view(&mut self, d: &Desktop, s: &mut Snapshot, v: &Value) -> Result {
        if !v.is_object() {
            return Ok(());
        }
        let ev = text(v, "event");
        if ev == "ready" {
            self.stop(d, s);
            let mut file = load(&sample_file(d));
            if let Some(path) = file["path"].as_str() {
                if !Path::new(path).is_file() {
                    file = json!({"folder":file["folder"]});
                }
            }
            if !file["folder"].is_string() {
                file = json!({"folder":d.core.settings().map_err(|e|e.to_string())?.effective_save_folder()});
            }
            s.race = json!({"file":file});
        }
        if s.race.is_null() {
            return Ok(());
        }
        let legacy = json!({"schema":"windroppage/1","route":"upgrade","icon":"speed","sections":[
          {"rows":[{"title":"更新竞速插件","hint":"从文件安装新版即可使用插件页面，已有成绩会保留。",
            "buttons":[{"id":"store","native":"store","label":"打开插件"}]}]}]});
        s.apps.mount(
            WORKER,
            &L::t("set.tab.race"),
            v.get("page").unwrap_or(&legacy),
            true,
        )?;
        s.race["preview"] = Value::Null;
        s.race["view"] = v.clone();
        s.race["busy"] = Value::Null;
        if ev != "cancel" {
            s.race["notice"] = v["notice"].clone();
        }
        match ev {
            "armed" => {
                let a = &v["active"];
                self.pending = a.clone();
                if self.profile != tune(s)
                    || a["hash"] != s.race["file"]["hash"]
                    || a["protocol"] != s.race["protocol"]
                    || a["card"] != label(s)
                    || !can_arm(text(a, "protocol"), &a["dir"])
                    || a["mode"].is_string() && a["mode"] != measured_mode(&s.wifi)
                    || s.wifi["modeChanging"] == true
                {
                    return Err("本轮已取消".into());
                }
                snapshot(d, text(a, "run"))?;
                self.protocol = text(a, "protocol").into();
                s.race["dir"] = a["dir"].clone();
                if a["dir"] == 0 {
                    let mut files = d.staged.lock().unwrap();
                    if !files.is_empty() {
                        return Err("请先处理主页待发送的文件".into());
                    }
                    files.push(path(s).into());
                }
                s.race["page"] = json!("home");
                self.log(d, s, "armed", 0);
            }
            "finish" => {
                self.clear(d, s);
                s.race["page"] = json!("race");
            }
            "logout" => {
                self.clear(d, s);
            }
            "error" => {
                self.clear(d, s);
                s.race["page"] = json!("race");
            }
            "poster" => {
                if let Some(target) = self.poster.take() {
                    let src = windrop_core::plugin_installer::ModuleCleanup::default_data_root()
                        .join("io.github.zheznanohana.race/card.png");
                    let png = fs::read(src).map_err(|e| e.to_string())?;
                    if png.len() > 2_000_000 || !png.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return Err("图片无效".into());
                    }
                    fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(target)
                        .and_then(|mut f| f.write_all(&png))
                        .map_err(|e| e.to_string())?;
                    s.race["notice"] = json!("分享卡片已保存");
                }
            }
            _ => {}
        }
        Ok(())
    }
    fn log(&mut self, d: &Desktop, s: &Snapshot, event: &str, us: u64) {
        self.seq += 1;
        let line = format!(
            "[RACE] run={} player={} dir={} protocol={} mode={} transfer={} seq={} event={} bytes={} elapsed_us={} prev={}\n",
            text(&self.pending, "run"),
            text(&s.race["view"], "player"),
            self.pending["dir"],
            self.protocol,
            text(&self.pending, "mode"),
            hash(&self.transfer),
            self.seq,
            event,
            self.done,
            us,
            self.chain
        );
        self.chain = hash(&line);
        self.trace.push(json!([event, self.done, us]));
        let file = data(d).join("race.log");
        if let Ok(mut f) = fs::OpenOptions::new().append(true).create(true).open(file) {
            let _ = f.write_all(line.as_bytes());
        }
    }
    pub fn observe(
        &mut self,
        d: &Desktop,
        s: &mut Snapshot,
        tr: &transfers::Transfers,
        v: &Value,
        tx: &Tx,
    ) -> Result {
        if s.race["busy"].is_string() {
            return Ok(());
        }
        let protocol = text(v, "protocol");
        if protocol != self.protocol || !tuning::PROTOCOLS.contains(&protocol) {
            return Ok(());
        }
        let m = &v["data"];
        let id = text(m, "id");
        if id.is_empty() {
            return Ok(());
        }
        let receiving = self.pending["dir"] == 1;
        let ev = text(m, "event");
        let state = if receiving {
            ev
        } else if ev == "send" {
            text(m, "state")
        } else {
            return Ok(());
        };
        if self.transfer.is_empty() {
            let peer = if receiving {
                if ev != "asked" {
                    return Ok(());
                }
                let Some([f]) = m["files"].as_array().map(Vec::as_slice) else {
                    return Ok(());
                };
                let name = f.as_str().unwrap_or_else(|| text(f, "name"));
                if Path::new(path(s)).file_name().and_then(|n| n.to_str()) != Some(name) {
                    return Ok(());
                }
                text(m, "sender")
            } else {
                let Some(peer) = tr.race_peer(protocol, id, path(s)) else {
                    return Ok(());
                };
                peer
            };
            self.transfer = id.into();
            self.protocol = protocol.into();
            self.peer = hash(&format!("{}:{peer}", text(&self.pending, "run")));
            self.log(d, s, "bound", 0);
        }
        if self.transfer != id || self.protocol != protocol {
            return Ok(());
        }
        if matches!(state, "declined" | "failed" | "cancelled" | "lost")
            || ev == "answered" && matches!(text(m, "how"), "declined" | "expired" | "left")
        {
            return Err("竞速传输未完成".into());
        }
        let progress =
            matches!(state, "sending" | "incoming") || state == "finishing" && self.start.is_some();
        let finish = if receiving {
            ev == "stored"
        } else {
            matches!(state, "sent" | "done")
        };
        if !progress && !finish {
            return Ok(());
        }
        let now = Instant::now();
        let n = m["done"]
            .as_u64()
            .or_else(|| m["sent"].as_u64())
            .unwrap_or(self.done);
        if n < self.done || n > sample::BYTES {
            return Err("传输计数不一致".into());
        }
        if progress && self.start.is_none() {
            if n > sample::BYTES / 20 {
                return Err("缺少起始计时事件".into());
            }
            self.start = Some(now);
            self.log(d, s, "start", 0);
        }
        let elapsed = now
            .duration_since(self.start.ok_or("缺少计时事件")?)
            .as_micros() as u64;
        let before = self.done;
        self.done = n;
        if !finish {
            if before / 100_000_000 < n / 100_000_000 {
                self.log(d, s, "progress", elapsed)
            }
            return Ok(());
        }
        if elapsed < 100000
            || m["allFilesSent"] == false
            || (!receiving && self.done != sample::BYTES)
        {
            return Err("传输长度或耗时不符合规则".into());
        }
        let target = if receiving {
            let Some([name]) = m["names"].as_array().map(Vec::as_slice) else {
                return Err("仅支持单文件".into());
            };
            let name = name.as_str().ok_or("缺少文件名")?;
            if Path::new(name).file_name().and_then(|n| n.to_str()) != Some(name) {
                return Err("文件名无效".into());
            }
            m["folder"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or(
                    d.core
                        .settings()
                        .map_err(|e| e.to_string())?
                        .effective_save_folder(),
                )
                .join(name)
        } else {
            PathBuf::from(path(s))
        };
        self.done = sample::BYTES;
        self.log(d, s, "done", elapsed);
        let mut msg = self.pending.clone();
        msg["op"] = json!("finish");
        msg["bytes"] = json!(self.done);
        msg["us"] = json!(elapsed);
        msg["card"] = json!(label(s));
        msg["protocol"] = json!(protocol);
        msg["transfer"] = json!(hash(&format!("{}:{}", id, self.peer)));
        msg["trace"] = json!(self.trace);
        msg["chain"] = json!(hash(
            &json!([msg["run"], msg["transfer"], msg["trace"]]).to_string()
        ));
        self.verify(s, target, msg, tx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn qr_receive_only_and_actual_mode() {
        assert!(!can_arm("xiaomi", &json!(0)));
        assert!(can_arm("xiaomi", &json!(1)));
        for dir in [0, 1] {
            assert!(can_arm("xiaomi-lyra", &json!(dir)));
        }
        let mut s = Snapshot::default();
        s.wifi = json!({"mode":"concurrent","effectiveMode":"ondemand"});
        assert_eq!(measured_mode(&s.wifi), "ondemand");
        assert!(measured_mode(&json!({"mode":"concurrent"})).is_null());
        let mut b = Bridge::default();
        b.pending = json!({"run":"test","mode":"ondemand"});
        assert!(!b.mode_changed(&s));
        s.wifi["effectiveMode"] = json!("concurrent");
        assert!(b.mode_changed(&s));
    }
    #[tokio::test]
    async fn race_only_tracks_the_selected_protocol_and_first_matching_transfer() {
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreRuntime::new(
            windrop_core::persistence::AppPaths::new(tmp.path(), tmp.path()),
            vec![],
        );
        let d = Desktop {
            core,
            plugin_ui: Mutex::default(),
            accounts: Default::default(),
            catalog: Mutex::default(),
            staged: Mutex::default(),
        };
        let tr = transfers::Transfers::default();
        let mut s = Snapshot::default();
        let mut b = Bridge::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let run = "a".repeat(64);
        s.race = json!({"view":{"player":"P1"},"file":{"path":"nekorace-test.bin"},"dir":1,"protocol":"localsend"});
        b.pending = json!({"run":run,"dir":1});
        b.protocol = "localsend".into();
        let offer = |protocol: &str, id: &str, name: &str| json!({"protocol":protocol,"data":{"id":id,"event":"asked","files":[{"name":name}],"sender":"private"}});
        b.observe(
            &d,
            &mut s,
            &tr,
            &offer("airdrop", "A", "nekorace-test.bin"),
            &tx,
        )
        .unwrap();
        b.observe(&d, &mut s, &tr, &offer("localsend", "B", "other.bin"), &tx)
            .unwrap();
        assert!(b.transfer.is_empty());
        b.observe(
            &d,
            &mut s,
            &tr,
            &offer("localsend", "C", "nekorace-test.bin"),
            &tx,
        )
        .unwrap();
        b.observe(
            &d,
            &mut s,
            &tr,
            &offer("localsend", "D", "nekorace-test.bin"),
            &tx,
        )
        .unwrap();
        assert_eq!(b.transfer, "C");
        let frame =
            |n| json!({"protocol":"localsend","data":{"id":"C","event":"incoming","done":n}});
        b.observe(&d, &mut s, &tr, &frame(0), &tx).unwrap();
        b.observe(&d, &mut s, &tr, &frame(100000000), &tx).unwrap();
        assert!(b.observe(&d, &mut s, &tr, &frame(42), &tx).is_err());
        b.start = Some(Instant::now() - Duration::from_secs(10));
        let stored = json!({"protocol":"localsend","data":{"id":"C","event":"stored","folder":tmp.path(),"names":["nekorace-test.bin"]}});
        b.observe(&d, &mut s, &tr, &stored, &tx).unwrap();
        b.observe(&d, &mut s, &tr, &stored, &tx).unwrap();
        assert_eq!(b.trace.iter().filter(|e| e[0] == "done").count(), 1);
        assert_eq!(rx.recv().await.unwrap()["op"], "failed"); // no file means no settlement
        assert!(rx.try_recv().is_err());
        b.stop(&d, &mut s);
        assert!(!b.active() && s.race.is_null());
    }
}
