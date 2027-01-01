// SPDX-License-Identifier: GPL-2.0-only
//! The desktop actor owns the permission gate. Each connection carries one
//! request, never a permission; revocation drops queued calls with the receiver.
use super::{Desktop, Snapshot, TransferTrace};
use windrop_mcp::{LIMIT, check_peer, endpoint};
use serde_json::{Value, json};
use std::{
    io,
    os::windows::io::AsRawHandle,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
    sync::{mpsc, oneshot},
    time::timeout,
};

mod buffers;
mod controls;
pub(super) use controls::Pending;
mod query;
mod system;
mod test_events;
pub(crate) fn feedback_system() -> Value {
    system::capture()
}
pub(super) type Call = (Value, oneshot::Sender<Value>);
#[derive(Default)]
pub(super) struct Access {
    listener: Option<(
        tokio::task::JoinHandle<io::Result<()>>,
        mpsc::Receiver<Call>,
    )>,
    until: Option<Instant>,
    generation: u64,
    active_io: Option<oneshot::Receiver<()>>,
    undo: Option<(bool, bool)>,
    dropped: u64,
    audit: std::collections::VecDeque<Value>,
    logs: std::collections::VecDeque<query::Log>,
    radio_evidence: windrop_mcp::radio::Evidence,
    log_start: Option<u64>,
    evicted: Option<u64>,
    samples: std::collections::VecDeque<Value>,
    test_events: Option<test_events::Journal>,
    trial_requested: bool,
    pub(super) buffers: buffers::Buffers,
}
#[derive(Clone, Default)]
pub struct Status {
    pub enabled: bool,
    pub write: bool,
    pub tune: bool,
    pub failed: bool,
    pub saved: bool,
    pub buffers: Value,
    pub trial: bool,
    pub duration: usize,
    pub calls: u64,
    pub changes: u64,
}
fn open() -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .create(endpoint()?)
}
async fn serve(mut pipe: NamedPipeServer, tx: mpsc::Sender<Call>) -> io::Result<()> {
    loop {
        pipe.connect().await?;
        let incoming = timeout(Duration::from_secs(4), async {
            check_peer(pipe.as_raw_handle(), true)?;
            let len = pipe.read_u32_le().await?;
            if u64::from(len) > LIMIT {
                return Err(io::ErrorKind::InvalidData.into());
            }
            let mut payload = vec![0; len as usize];
            pipe.read_exact(&mut payload).await?;
            let mut call: Value = serde_json::from_slice(&payload)?;
            if matches!(call["name"].as_str(), Some("diagnostics" | "save_report")) {
                // Collect off the desktop actor. Replace, never accept, caller-supplied evidence.
                call["windows_evidence"] = tokio::task::spawn_blocking(system::capture)
                    .await.map_err(io::Error::other)?;
            }
            let controlled = call["name"].as_str().and_then(windrop_mcp::controls::find).is_some();
            Ok::<_, io::Error>((call, controlled))
        }).await;
        let Ok(Ok((call, controlled))) = incoming else { pipe.disconnect()?; continue; };
        let _ = timeout(Duration::from_secs(if controlled {120} else {4}), async {
            // The desktop evaluates the current switches once per request.
            // If the client leaves, drop the receiver so queued work is cancelled.
            let (reply, rx) = oneshot::channel();
            let value = tokio::select! {
                biased;
                _ = pipe.read_u8() => return Err(io::ErrorKind::BrokenPipe.into()),
                result = async {
                    tx.send((call, reply)).await.map_err(|_| io::ErrorKind::BrokenPipe)?;
                    rx.await.map_err(|_| io::ErrorKind::BrokenPipe)
                } => result?,
            };
            let mut data = serde_json::to_vec(&value)?;
            if controlled && data.len() as u64 > LIMIT {
                data=serde_json::to_vec(&json!({"error":"result_too_large"}))?;
            }
            pipe.write_u32_le(data.len() as u32).await?;
            pipe.write_all(&data).await?;
            // Windows discards unread bytes at DisconnectNamedPipe.
            let _ = pipe.read_u8().await;
            Ok::<_, io::Error>(())
        })
        .await;
        pipe.disconnect()?;
    }
}
impl Drop for Access {
    fn drop(&mut self) {
        if let Some((t, _)) = self.listener.take() {
            t.abort();
        }
    }
}
impl Access {
    pub(super) fn restore(&mut self, d: &Desktop) {
        self.buffers.cancel(d);
        if self.trial_requested
            && d.core.service_link().is_some_and(|l| {
                l.is_connected() && l.try_send_command(json!({"do":"radio-trial","stop":true}))
            })
        {
            self.trial_requested = false;
        }
    }
    pub(super) fn gap(&mut self, d: &Desktop) {
        self.dropped += 1;
        self.test_events = None;
        self.samples.clear();
        self.restore(d);
    }
    pub(super) fn sample(&mut self, line: &str, frame: &Value) {
        let Some((direction, rate)) = (if line.contains("AirDrop TX bytes=") {
            Some(("tx", "total_MiB_s"))
        } else if line.contains("AirDrop RX bytes=") {
            Some(("rx", "receive_MiB_s"))
        } else {
            None
        }) else {
            return;
        };
        let field = |name: &str| {
            line.split_ascii_whitespace()
                .find_map(|v| v.split_once('=').filter(|p| p.0 == name).map(|p| p.1))
        };
        let Some(bytes) = field("bytes").and_then(|n| n.parse::<u64>().ok()) else {
            return;
        };
        let Some(speed) = field(rate)
            .and_then(|n| n.parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s > 0.)
        else {
            return;
        };
        if self.samples.len() == 32 {
            self.samples.pop_front();
        }
        self.samples.push_back(json!({"timestamp":now(),"bytes":bytes,"direction":direction,"MiB_s":speed,"upload_ms":field("upload_ms").and_then(|s|s.parse::<u64>().ok()),"ack_ms":field("ack_ms").and_then(|s|s.parse::<u64>().ok()),"receive_ms":field("receive_ms").and_then(|s|s.parse::<u64>().ok()),"trial":frame["radioTrial"]}));
    }
    pub(super) async fn next(&mut self) -> Option<Call> {
        match &mut self.listener {
            Some((_, rx)) => rx.recv().await,
            None => std::future::pending().await,
        }
    }
    pub(super) fn configure(&mut self, state: &mut Status, on: bool, write: bool) {
        self.active_io.take();
        self.generation = self.generation.wrapping_add(1);
        if !on {
            self.test_events = None;
            if let Some((t, _)) = self.listener.take() {
                t.abort();
            }
            self.until = None;
            self.samples.clear();
            self.audit.clear();
            self.logs.clear();
            self.radio_evidence = Default::default();
            self.evicted = None;
            self.log_start = None;
            self.undo = None;
            *state = Status {
                saved: self.buffers.saved(),
                ..Default::default()
            };
            return;
        }
        if self.listener.is_none() {
            if !windrop_mcp::plugin().is_ok_and(|p| p.is_file()) {
                state.failed = true;
                return;
            }
            let Ok(pipe) = open() else {
                state.failed = true;
                return;
            };
            let (tx, rx) = mpsc::channel(1);
            self.log_start = Some(now());
            self.listener = Some((tokio::spawn(serve(pipe, tx)), rx));
        }
        state.duration = 0;
        self.until = (state.enabled && write).then(|| Instant::now() + Duration::from_secs(1800));
        state.enabled = true;
        state.failed = false;
        state.write = self.until.is_some();
        if !state.write {
            state.tune = false;
        }
    }
    pub(super) fn expire(&mut self, s: &mut Status) -> bool {
        if self.until.is_some_and(|end| Instant::now() >= end) {
            self.active_io.take();
            self.until = None;
            s.write = false;
            s.tune = false;
            true
        } else {
            false
        }
    }
    pub(super) fn answer(
        &mut self,
        call: Call,
        s: &mut Snapshot,
        d: &Desktop,
        trace: &TransferTrace,
        busy: bool,
        events: &tokio::sync::broadcast::Receiver<Value>,
    ) {
        let (req, reply) = call;
        if reply.is_closed() {
            return;
        }
        self.expire(&mut s.mcp);
        s.mcp.calls += 1;
        if matches!(req["name"].as_str(), Some("buffer_status" | "buffer_trial")) {
            let result = self.buffer_call(d, &mut s.mcp, &req, busy, reply, events.resubscribe());
            if req["name"] == "buffer_trial" {
                if self.audit.len() == 32 {
                    self.audit.pop_front();
                }
                self.audit.push_back(json!({"unix_ms":now(),"operation":"buffer_trial","outcome":result.err().unwrap_or("requested")}));
            }
            return;
        }
        let result = match self.route(&req, s, d, trace, busy) {
            Ok(result) => result,
            Err(reason) => json!({"error":reason}),
        };
        if let Some(
            op @ ("set_speed_display" | "undo" | "trial_start" | "channel_trial" | "trial_stop"
            | "repair_discovery" | "save_report" | "theme_apply" | "theme_select"),
        ) = req["name"].as_str()
        {
            if self.audit.len() == 32 {
                self.audit.pop_front();
            }
            let outcome = result["error"]
                .as_str()
                .unwrap_or(if result["verified"] == true {
                    "verified"
                } else {
                    "requested"
                });
            self.audit
                .push_back(json!({"unix_ms":now(),"operation":op,"outcome":outcome}));
        }
        let _ = reply.send(result);
    }
    fn route(
        &mut self,
        req: &Value,
        s: &mut Snapshot,
        d: &Desktop,
        trace: &TransferTrace,
        busy: bool,
    ) -> Result<Value, &'static str> {
        let action = req["name"].as_str().ok_or("invalid_request")?;
        let args = &req["arguments"];
        let write = s.mcp.write && self.until.is_none_or(|t| Instant::now() < t);
        authorize(action, s.mcp.enabled, write)?;
        if action == "test_events" {
            return self.read_test_events(args, busy);
        }
        let settings = d.core.settings().map_err(|_| "settings_unavailable")?;
        match action {
            "audit" => Ok(json!(self.audit)),
            "history_query" => query::history(&s.history, args),
            "log_query" => self.query_logs(args),
            "profile_export" => Ok(windrop_transfer::tuning::export(
                self.buffers.summary(),
                &s.wifi,
            )),
            "access" => Ok(json!({"write":write})),
            "theme_list" | "theme_get" | "theme_check" | "theme_apply" | "theme_select" => {
                let done = d.theme_tool(action, args)?;
                if matches!(action, "theme_apply" | "theme_select") {
                    s.mcp.changes += 1;
                }
                Ok(done)
            }
            "overview" | "diagnostics" | "save_report" => {
                if !args.as_object().is_some_and(|a| a.is_empty()) {
                    return Err("invalid_request");
                }
                let mut data = json!({"version":windrop_core::APP_VERSION,"online":s.online,
                "active_protocols":s.protocols.iter().filter(|p|matches!(p.as_str(),"airdrop"|"mta"|"mtav1"|"xiaomi"|"xiaomi-lyra"|"huaweishare"|"quickshare"|"localsend")).collect::<Vec<_>>(),
                "device_count":s.devices.len(),"service_connected":d.core.service_link().is_some_and(|l|l.is_connected()),
                "error_present":!s.error.is_empty(),"radio":radio(&s.wifi),
                "show_transfer_speed":settings.show_transfer_speed,"write":write,
                "unix_ms":now(),"lost_windows":self.dropped,"buffers":self.buffers.summary(),"trial_allowed":s.mcp.tune,"samples":self.samples,"busy":busy,
                "trace":trace.entries.iter().rev().take(32).collect::<Vec<_>>() });
                if action == "overview" {
                    return Ok(data);
                }
                data["windows_evidence"] = req["windows_evidence"].clone();
                data["protocols"] = d.core.protocol_evidence(&["airdrop","localsend","quickshare","mta","mtav1","xiaomi","xiaomi-lyra","huaweishare"], &settings);
                let runtime = d.core.status();
                data["runtime"] = json!({"settingsLoaded":runtime["settingsLoaded"],
                    "plugins":runtime["plugins"],"brokenPlugins":runtime["brokenPlugins"],
                    "serviceConnected":runtime["serviceConnected"],"previewUpdates":s.update_preview,
                    "modules":s.available.as_ref(),"relayOn":settings.relay_on});
                self.diagnostic_window(&mut data);
                query::compact_buffers(&mut data);
                data["recent_failures"] = query::history(&s.history, &json!({"status":"failed","limit":12}))?["entries"].clone();
                data["actions"] = json!(self.audit.iter().rev().take(32).collect::<Vec<_>>());
                if action == "diagnostics" {
                    return Ok(data);
                }
                let folder = d.core.paths().settings.with_file_name("reports");
                let name = format!("windrop-report-{}.md", now());
                let text = windrop_mcp::report::render(&data);
                save_text(&folder, &name, &text).map_err(|_| "report_save_failed")?;
                s.mcp.changes += 1;
                Ok(json!({"verified":true, "report":text,
                    "path":format!(r"%LOCALAPPDATA%\windrop\reports\{name}"),
                    "open_with":format!(r#"notepad.exe "%LOCALAPPDATA%\windrop\reports\{name}""#),
                    "next":"复制 open_with 整行，按 Win+R，粘贴后回车。记事本打开后按 Ctrl+A、Ctrl+C 复制报告。"}))
            }
            "repair_discovery" => {
                if busy || s.wifi["modeChanging"] == true {
                    return Err("busy");
                }
                if !d.core.service_link().is_some_and(|l| {
                    l.is_connected()
                        && l.try_send_command(json!({"do":"wake","retry":true,"fromBle":false}))
                }) {
                    return Err("offline");
                }
                s.mcp.changes += 1;
                Ok(
                    json!({"requested":"wake","verify":"Recheck radio, device_count and test transfer"}),
                )
            }
            "trial_start" | "channel_trial" | "trial_stop" => {
                if action == "trial_stop" {
                    self.restore(d);
                    return Ok(json!({"requested":true,"verify":"overview.radio.radioTrial"}));
                }
                if !s.mcp.tune {
                    return Err("trial_permission");
                }
                if busy
                    || s.wifi["modeChanging"] == true
                    || s.wifi["deaf"] == true
                    || !s.wifi["radioTrial"].is_null()
                {
                    return Err("busy");
                }
                if args["lost_windows"].as_u64() != Some(self.dropped) {
                    return Err("gap");
                }
                let cmd = if action == "channel_trial" {
                    if !matches!(args["channel"].as_u64(), Some(0 | 6 | 44 | 149))
                        || s.wifi["pinChannel"] != args["baseline"]
                        || !args["baseline"].is_u64()
                        || args["channel"] == args["baseline"]
                    {
                        return Err("configuration_changed");
                    }
                    json!({"do":"radio-trial","key":"pinChannel","on":args["channel"]})
                } else {
                    let key = args["key"]
                        .as_str()
                        .filter(|k| {
                            matches!(
                                *k,
                                "highThroughput"
                                    | "coexPlan"
                                    | "dataPlaneAccel"
                                    | "fastUnlock"
                                    | "stationWifi6"
                            )
                        })
                        .ok_or("invalid_key")?;
                    if !s.wifi["supportedOptions"]
                        .as_array()
                        .is_some_and(|v| v.iter().any(|v| v == key))
                    {
                        return Err("unsupported");
                    }
                    let old = s.wifi[key].as_bool().ok_or("unknown_baseline")?;
                    if args["baseline"] != old {
                        return Err("configuration_changed");
                    }
                    json!({"do":"radio-trial","key":key,"on":!old})
                };
                if !d
                    .core
                    .service_link()
                    .is_some_and(|l| l.is_connected() && l.try_send_command(cmd.clone()))
                {
                    return Err("offline");
                }
                self.trial_requested = true;
                s.mcp.changes += 1;
                Ok(
                    json!({"requested":cmd,"verify":"Wait for overview.radio.radioTrial to match and radio to be on before testing","seconds":120}),
                )
            }
            "set_speed_display" | "undo" => {
                let old = settings.show_transfer_speed;
                let new = if action == "undo" {
                    let (before, after) = self.undo.ok_or("nothing_to_undo")?;
                    if old != after {
                        return Err("configuration_changed");
                    }
                    before
                } else {
                    args["enabled"].as_bool().ok_or("invalid_enabled")?
                };
                if old != new {
                    d.core
                        .update_settings(&json!({"ShowTransferSpeed":new}))
                        .map_err(|_| "save_failed")?;
                    self.undo = if action == "undo" {
                        None
                    } else {
                        Some((old, new))
                    };
                    s.mcp.changes += 1;
                }
                let current = d
                    .core
                    .settings()
                    .map_err(|_| "verify_failed")?
                    .show_transfer_speed;
                if new != current {
                    return Err("verify_failed");
                }
                Ok(json!({"previous":old,"show_transfer_speed":current,"verified":true}))
            }
            _ => Err("unknown_action"),
        }
    }
}
fn save_text(dir: &std::path::Path, name: &str, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(dir)?;
    let path = dir.join(name);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file().sync_all()?;
    file.persist_noclobber(&path)?;
    if std::fs::read_to_string(path)? != text {
        return Err(std::io::Error::other("report mismatch"));
    }
    Ok(())
}
fn authorize(name: &str, on: bool, write: bool) -> Result<(), &'static str> {
    if !on {
        return Err("disabled");
    }
    if let Some(tool) = windrop_mcp::controls::find(name) {
        // A fresh installation only exposes non-personal data. The existing
        // write grant also covers personal data, never a per-call dialog.
        return if tool.access != windrop_mcp::controls::Access::Public && !write {
            Err("read_only")
        } else { Ok(()) };
    }
    match name {
        "overview" | "diagnostics" | "access" | "audit" | "history_query" | "log_query" | "buffer_status"
        | "test_events" | "profile_export" | "theme_list" | "theme_get" | "theme_check" => Ok(()),
        "channel_trial" | "buffer_trial" | "repair_discovery" | "set_speed_display" | "undo"
        | "trial_start" | "trial_stop" | "save_report" | "theme_apply" | "theme_select"
            if write =>
        {
            Ok(())
        }
        "channel_trial" | "buffer_trial" | "repair_discovery" | "set_speed_display" | "undo"
        | "trial_start" | "trial_stop" | "save_report" | "theme_apply" | "theme_select" => Err("read_only"),
        _ => Err("unknown_action"),
    }
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn radio(raw: &Value) -> Value {
    let mut v = json!({});
    if raw.is_object() {
        v["concurrentFallback"] = json!(
            raw["concurrentFallback"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
        );
        v["supportedOptions"] = json!(
            [
                "highThroughput",
                "dataPlaneAccel",
                "coexPlan",
                "fastUnlock",
                "stationWifi6"
            ]
            .into_iter()
            .filter(|k| raw["supportedOptions"]
                .as_array()
                .is_some_and(|a| a.iter().any(|x| x == *k)))
            .collect::<Vec<_>>()
        );
        let trial = &raw["radioTrial"];
        if matches!(
            trial["key"].as_str(),
            Some("highThroughput" | "dataPlaneAccel" | "coexPlan" | "fastUnlock" | "stationWifi6")
        ) && trial["on"].is_boolean()
            || trial["key"] == "pinChannel"
                && matches!(trial["on"].as_u64(), Some(0 | 6 | 44 | 149))
        {
            v["radioTrial"] = json!({"key":trial["key"],"on":trial["on"]});
        }
    }
    if let Some(id) = raw["hardwareId"].as_str().and_then(system::model_id) {
        v["hardwareId"] = json!(id);
    }
    for k in [
        "coexPlan",
        "stationRetained",
        "radioSaved",
        "quickReleaseOnDemand",
        "wifi",
        "scanning",
        "radio",
        "mode",
        "effectiveMode",
        "channel",
        "pinChannel",
        "channelWidth",
        "idleSeconds",
        "card",
        "deaf",
        "highThroughput",
        "dataPlaneAccel",
        "stationWifi6",
        "modeChanging",
        "fastUnlock",
    ] {
        if let Some(item) = raw.get(k).filter(|a| {
            a.is_boolean() || a.is_number() || a.as_str().is_some_and(|t| t.len() <= 96)
        }) {
            v[k] = item.clone();
        }
    }
    v
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn report_is_readable_and_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        save_text(dir.path(), "report.md", "报告").unwrap();
        assert!(save_text(dir.path(), "report.md", "other").is_err());
        assert_eq!(std::fs::read_to_string(dir.path().join("report.md")).unwrap(),"报告");
    }
    #[test]
    fn expired_write_grant_keeps_only_public_reads() {
        let mut access = Access::default();
        let mut status = Status { enabled: true, write: true, tune: true, ..Default::default() };
        access.until = Some(Instant::now());
        assert!(access.expire(&mut status));
        assert!(status.enabled && !status.write && !status.tune);
        assert!(authorize("overview", status.enabled, status.write).is_ok());
        for name in ["devices_list", "clipboard_text", "stage_clear", "adapter_set"] {
            assert!(authorize(name, status.enabled, status.write).is_err());
        }
    }

    #[test]
    fn closed_and_readonly_are_enforced() {
        assert!(authorize("test_events", false, true).is_err());
        assert!(authorize("test_events", true, false).is_ok());
        assert!(authorize("overview", false, true).is_err());
        assert!(authorize("overview", true, false).is_ok());
        for k in [
            "set_speed_display",
            "repair_discovery",
            "save_report",
            "buffer_trial",
            "channel_trial",
            "trial_start",
            "trial_stop",
            "undo",
        ] {
            assert!(authorize(k, true, false).is_err());
            assert!(authorize(k, true, true).is_ok());
        }
        for tool in windrop_mcp::controls::TOOLS {
            assert!(authorize(tool.name,false,true).is_err());
            assert_eq!(authorize(tool.name,true,false).is_ok(), tool.access == windrop_mcp::controls::Access::Public);
            assert!(authorize(tool.name, true, true).is_ok());
        }
        for k in ["McpEnabled", "settings_patch", "write", "enable", "shell"] {
            assert!(authorize(k, true, true).is_err());
        }
    }
    #[test]
    fn privacy() {
        assert_eq!(
            radio(
                &json!({"ssid":"secret","card":"AX210","known":["psk"],"detail":"C:/private","networks":[],"deaf":false})
            ),
            json!({"card":"AX210","deaf":false,"concurrentFallback":false,"supportedOptions":[]})
        );
    }
}

#[cfg(test)]
pub(super) async fn exercise(
    tx: &mpsc::UnboundedSender<super::Action>,
    out: &std::sync::Mutex<Snapshot>,
    ready: oneshot::Sender<()>,
    done: oneshot::Receiver<()>,
) {
    use std::io::{BufRead, Write};
    use std::process::{Command, Stdio};
    let native = async |name: &'static str, args: Value| {
        let (send, recv) = oneshot::channel();
        tx.send(super::Action::Request(name, args, send)).unwrap();
        recv.await.unwrap()
    };
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("test-only.nekoexp");
    let pack = super::experiments::test_pack();
    std::fs::write(&path, serde_json::to_vec(&pack).unwrap()).unwrap();
    native("experiment_file", json!({"path":path}))
        .await
        .unwrap();
    assert!(
        native("experiment_file", json!({"path":path}))
            .await
            .is_err()
    );
    let installed = native("installed", json!({})).await.unwrap();
    assert_eq!(installed["experiments"][0], pack);
    native("experiment_remove", json!({"id":pack["id"]}))
        .await
        .unwrap();
    assert_eq!(
        native("installed", json!({})).await.unwrap()["experiments"],
        json!([])
    );
    println!("MCP QA: local experiment import, duplicate rejection and removal verified");
    let mut child = Command::new(windrop_mcp::plugin().unwrap())
        .arg("--stdio")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut reader = io::BufReader::new(child.stdout.take().unwrap());
    let mut call = |name: &str, arguments: Value| {
        tokio::task::block_in_place(|| {
            let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":arguments}});
            writeln!(child.stdin.as_mut().unwrap(), "{req}").unwrap();
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let reply: Value = serde_json::from_str(&line).unwrap();
            println!("MCP {name}: {reply}");
            reply["result"].clone()
        })
    };
    let set = async |on, write| {
        tx.send(super::Action::Mcp(on, write)).unwrap();
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_millis(20)).await;
            let s = out.lock().unwrap();
            if s.mcp.enabled == on && s.mcp.write == write {
                return;
            }
        }
        panic!("permission change timed out")
    };
    // Fresh installation starts read-only. Explicit disable and re-enable still work.
    let initial = call("test_events", json!({"cursor":""}));
    assert_eq!(initial["isError"], false);
    let initial: Value = serde_json::from_str(initial["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(initial["gap"], false);
    assert_eq!(initial["events"], json!([]));
    assert_eq!(call("overview", json!({}))["isError"], false);
    assert_eq!(call("save_report", json!({}))["isError"], true);
    for tool in ["preferences_get","adapter_options","plugins_list","account_status","update_status"] {
        assert_eq!(call(tool, json!({}))["isError"],false, "{tool}");
    }
    assert_eq!(call("preference_set",json!({"key":"Discoverable","value":true}))["isError"],true);
    assert_eq!(call("receive_answer",json!({"request":"absent","accept":true}))["isError"],true);
    set(false, false).await;
    assert_eq!(call("overview", json!({}))["isError"], true);
    assert_eq!(call("test_events", json!({"cursor":""}))["isError"], true);
    set(true, false).await;
    let stale = call("test_events", json!({"cursor":initial["cursor"]}));
    let stale: Value = serde_json::from_str(stale["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(stale["gap"], true);
    assert_eq!(call("save_report", json!({}))["isError"], true);
    assert_eq!(call("save_report", json!({"path":"C:"}))["isError"], true);
    let view = call("overview", json!({}));
    assert_eq!(view["isError"], false);
    let old = serde_json::from_str::<Value>(view["content"][0]["text"].as_str().unwrap()).unwrap()
        ["show_transfer_speed"]
        .as_bool()
        .unwrap();
    assert_eq!(
        call("set_speed_display", json!({"enabled":!old}))["isError"],
        true
    );
    assert_eq!(
        call("wiki_search", json!({"query":"iPhone"}))["isError"],
        false
    );
    assert_eq!(call("devices_list", json!({}))["isError"], true);
    set(true, true).await;
    for tool in ["devices_list", "staged_list", "devices_list"] {
        let result = call(tool, json!({}));
        assert_eq!(result["isError"], false, "{tool}: {result}");
        assert!(!result.to_string().contains("_consent"));
    }
    assert_eq!(call("stage_clear", json!({}))["isError"], false);
    assert_eq!(call("adapter_set",json!({"key":"channel","value":44}))["isError"],true);
    assert_eq!(
        call("set_speed_display", json!({"enabled":!old}))["isError"],
        false
    );
    assert_eq!(call("undo", json!({}))["isError"], false);
    let parse = |v: Value| -> Value {
        assert_eq!(v["isError"], false, "{v}");
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    let pending = parse(call("prepare_feedback",json!({"kind":"group"})));
    assert_eq!(pending["kind"],"report");
    assert!(pending["question"].is_string());
    let brief = parse(call("prepare_feedback",json!({"kind":"group","github_answer":"no"})));
    let file = parse(call("save_report",json!({})));
    assert!(file["path"].as_str().unwrap().starts_with(r"%LOCALAPPDATA%\windrop\reports\"));
    assert!(file["path"].as_str().unwrap().ends_with(".md"));
    let report = file["report"].as_str().unwrap();
    assert!(report.contains("CurrentBuildNumber") && report.contains("本次会话的操作和结果"));
    assert!(report.contains("localsend") && report.contains("GetIfTable2"));
    assert!(!report.contains("初步判断") && !report.contains("NetCfgInstanceId"));
    assert!(brief["next"].as_str().unwrap().contains("1137780084"));
    assert!(parse(call("diagnose",json!({})))["initial_analysis"]["check"].is_string());
    let params = json!({"protocol":"localsend"});
    let patch = json!({"protocol":"localsend","values":{"fileRead":87,"receiveCopy":43}});
    assert_eq!(call("buffer_trial", patch.clone())["isError"], true);
    tx.send(super::Action::McpDuration(3)).unwrap();
    tx.send(super::Action::McpTune(true)).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(out.lock().unwrap().mcp.duration, 3);
    let base = parse(call("buffer_status", params.clone()));
    assert_eq!(base["current"]["fileRead"], 128);
    assert_eq!(
        parse(call("buffer_trial", patch.clone()))["current"]["fileRead"],
        87
    );
    assert_eq!(
        call(
            "buffer_trial",
            json!({"protocol":"localsend","values":{"fileRead":8193}})
        )["isError"],
        true
    );
    let export = parse(call("profile_export", json!({})));
    assert!(windrop_transfer::tuning::validate(&export, &Value::Null));
    assert_eq!(
        export["profile"]["transfer"]["localsend"]["receiveCopy"],
        43
    );
    tx.send(super::Action::McpSave(false)).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        parse(call("buffer_status", params.clone()))["saved"]["fileRead"],
        87
    );
    tx.send(super::Action::McpSave(true)).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        parse(call("buffer_status", params.clone()))["current"]["fileRead"],
        128
    );
    tx.send(super::Action::McpImport(export)).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        parse(call("buffer_status", params.clone()))["current"]["receiveCopy"],
        43
    );
    assert_eq!(
        parse(call(
            "buffer_trial",
            json!({"protocol":"localsend","values":{"fileRead":321}})
        ))["current"]["fileRead"],
        321
    );
    set(true, false).await;
    assert_eq!(
        parse(call("buffer_status", params.clone()))["current"]["fileRead"],
        87
    );
    assert_eq!(call("devices_list", json!({}))["isError"], true);
    assert_eq!(call("stage_clear", json!({}))["isError"], true);
    assert_eq!(call("buffer_trial", patch)["isError"], true);
    assert_eq!(call("test_begin", json!({"mode":"peer"}))["isError"], false);
    set(true, false).await;
    assert_eq!(call("undo", json!({}))["isError"], true);
    let audit = call("audit", json!({}));
    assert!(
        audit["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("verified")
    );
    assert_eq!(
        call("prepare_feedback", json!({"kind":"issue","github_answer":"yes"}))["isError"],
        false
    );
    let _ = ready.send(());
    done.await.unwrap();
    let history = parse(call("history_query", json!({"status":"done","limit":5})));
    assert!(history["entries"].as_array().unwrap().len() >= 2);
    assert!(!history.to_string().contains("payload.bin"));
    assert_eq!(call("log_query", json!({}))["isError"], false);
    assert_eq!(call("history_query", json!({"path":"C:"}))["isError"], true);
    let result = call("test_results", json!({}));
    assert_eq!(result["isError"], false);
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("stored") && text.contains("sent") && !text.contains("payload.bin"),
        "{text}"
    );
    set(false, false).await;
    assert_eq!(call("overview", json!({}))["isError"], true);
    child.stdin.take();
    assert!(child.wait().unwrap().success());
}
