// SPDX-License-Identifier: GPL-2.0-only
//! Rust SDK for Windrop NPP-User v3 plugins.
//!
//! The SDK owns the JSON-Lines bridge between a plugin process and the
//! Windrop host:
//!
//! * launch arguments passed on the command line ([`PluginLaunchOptions`]),
//! * thread-safe protocol writers and event emitters ([`PluginContext`]),
//! * host RPC calls correlated by sequence number,
//! * command dispatch and the stdin/stdout run loop ([`dispatch_message`],
//!   [`run_with_io`], [`run_stdio`]).
//!
//! Plugins implement [`WindropPlugin`] (usually only a subset of its hooks)
//! and call [`run_stdio`] from `main`.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use serde_json::{Map, Value};
use thiserror::Error;

/// Default timeout for `notify` and clipboard RPCs.
const RPC_TIMEOUT: Duration = Duration::from_secs(10);
/// Default timeout for `open_url`, which may involve launching a browser.
const OPEN_URL_TIMEOUT: Duration = Duration::from_secs(30);

/// Parsed command-line launch arguments passed by Windrop to a plugin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginLaunchOptions {
    pub address: String,
    pub prefix: u8,
    pub device_name: String,
    pub save_folder: String,
    pub data_folder: String,
    pub extra_args: Vec<String>,
}

impl Default for PluginLaunchOptions {
    fn default() -> Self {
        Self {
            address: String::new(),
            prefix: 24,
            device_name: String::new(),
            save_folder: String::new(),
            data_folder: String::new(),
            extra_args: Vec::new(),
        }
    }
}

impl PluginLaunchOptions {
    /// Parses `--address`, `--prefix`, `--name`, `--folder` and `--data`.
    ///
    /// Both `--flag value` and `--flag=value` are accepted. Unknown arguments
    /// are preserved, in order, in [`Self::extra_args`]. An invalid or
    /// out-of-range prefix leaves the current value (initially 24) unchanged.
    pub fn parse(args: &[String]) -> Self {
        let mut options = Self::default();
        let mut index = 0usize;

        while index < args.len() {
            let raw = args[index].as_str();
            let (flag, inline) = split_known_flag(raw);

            match flag {
                "--address" => {
                    if let Some(value) = take_value(args, &mut index, inline) {
                        options.address = value;
                    }
                }
                "--prefix" => {
                    if let Some(value) = take_value(args, &mut index, inline) {
                        if let Ok(prefix) = value.trim().parse::<i64>() {
                            if (0..=32).contains(&prefix) {
                                options.prefix = prefix as u8;
                            }
                        }
                    }
                }
                "--name" => {
                    if let Some(value) = take_value(args, &mut index, inline) {
                        options.device_name = value;
                    }
                }
                "--folder" => {
                    if let Some(value) = take_value(args, &mut index, inline) {
                        options.save_folder = value;
                    }
                }
                "--data" => {
                    if let Some(value) = take_value(args, &mut index, inline) {
                        options.data_folder = value;
                    }
                }
                _ => options.extra_args.push(raw.to_string()),
            }

            index += 1;
        }

        options
    }
}

fn split_known_flag(arg: &str) -> (&str, Option<&str>) {
    if let Some((flag, value)) = arg.split_once('=') {
        if matches!(
            flag,
            "--address" | "--prefix" | "--name" | "--folder" | "--data"
        ) {
            return (flag, Some(value));
        }
    }
    (arg, None)
}

fn take_value(args: &[String], index: &mut usize, inline: Option<&str>) -> Option<String> {
    if let Some(value) = inline {
        return Some(value.to_string());
    }
    if *index + 1 < args.len() {
        *index += 1;
        Some(args[*index].clone())
    } else {
        None
    }
}

/// Sanitized radio/service state pushed with the NPP-User v3
/// `service_state` command.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServiceStateSnapshot {
    pub radio: String,
    pub mode: String,
    pub effective_mode: String,
    pub mode_changing: bool,
    pub channel: i32,
    pub wifi: String,
    pub deaf: bool,
    pub station_tap_id: String,
    pub card: String,
    pub raw: Value,
}

impl ServiceStateSnapshot {
    /// Builds a snapshot from the raw `service_state` message.
    pub fn from_value(v: &Value) -> Self {
        Self {
            radio: string_field(v, "radio"),
            mode: string_field(v, "mode"),
            effective_mode: string_field(v, "effectiveMode"),
            mode_changing: bool_field(v, "modeChanging"),
            channel: i32_field(v, "channel"),
            wifi: string_field(v, "wifi"),
            deaf: bool_field(v, "deaf"),
            station_tap_id: string_field(v, "stationTapId"),
            card: string_field(v, "card"),
            raw: v.clone(),
        }
    }
}

fn string_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn bool_field(value: &Value, key: &str) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn i32_field(value: &Value, key: &str) -> i32 {
    value
        .get(key)
        .and_then(Value::as_i64)
        .and_then(|number| i32::try_from(number).ok())
        .unwrap_or(0)
}

/// Errors returned by host RPC calls.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RpcError {
    /// The host replied with `ok: false`; contains the host error text.
    #[error("rpc failed: {0}")]
    Failed(String),
    /// No reply arrived before the caller's timeout elapsed.
    #[error("rpc timed out")]
    Timeout,
    /// The call could not be written to the stdout bridge.
    #[error("rpc i/o error: {0}")]
    Io(String),
    /// The pending-reply channel was disconnected before a reply arrived.
    #[error("rpc disconnected")]
    Disconnected,
}

type WriterHandle = Arc<Mutex<Box<dyn Write + Send>>>;
type PendingMap = Arc<Mutex<HashMap<i64, mpsc::Sender<Value>>>>;

/// Shared plugin runtime context.
///
/// Cloning a [`PluginContext`] is cheap and shares the same writers, sequence
/// counter and pending-RPC map, so worker threads may emit events and perform
/// host RPCs while the main thread keeps reading stdin.
#[derive(Clone)]
pub struct PluginContext {
    stdout: WriterHandle,
    stderr: WriterHandle,
    next_seq: Arc<AtomicI64>,
    pending: PendingMap,
}

impl PluginContext {
    /// Creates a context writing protocol lines to `stdout` and logs to
    /// `stderr`.
    pub fn new<O, E>(stdout: O, stderr: E) -> Self
    where
        O: Write + Send + 'static,
        E: Write + Send + 'static,
    {
        Self {
            stdout: Arc::new(Mutex::new(Box::new(stdout))),
            stderr: Arc::new(Mutex::new(Box::new(stderr))),
            next_seq: Arc::new(AtomicI64::new(0)),
            pending: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Writes one compact JSON value followed by a newline and flushes stdout.
    pub fn send_json(&self, val: &Value) -> io::Result<()> {
        let mut line = serde_json::to_string(val)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        line.push('\n');

        let mut stdout = self.stdout.lock().unwrap_or_else(|e| e.into_inner());
        stdout.write_all(line.as_bytes())?;
        stdout.flush()
    }

    /// Publish a native application page or pass Value::Null to unmount it.
    /// Non-blocking: this is safe in on_config and on_host_event.
    /// Buttons and rows may include a localized ariaLabel (1–120 characters).
    /// Publish checked, disabled and percent changes with the same control IDs.
    pub fn set_page(&self, page: &Value) -> io::Result<()> {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.send_json(&serde_json::json!({"call":"set_page","seq":seq,"page":page}))
    }

    /// Writes a single log line to stderr and flushes it. Logging failures are
    /// intentionally ignored; logging must never break the plugin loop.
    pub fn log(&self, msg: &str) {
        let mut stderr = self.stderr.lock().unwrap_or_else(|e| e.into_inner());
        let _ = stderr.write_all(msg.as_bytes());
        let _ = stderr.write_all(b"\n");
        let _ = stderr.flush();
    }

    // ------------------------------------------------------ Protocol events

    /// Emits `{"event":"peer",...}`.
    pub fn emit_peer(&self, id: &str, name: &str, model: Option<&str>) {
        self.emit_peer_status(id, name, model, None, None);
    }

    /// Emit a complete peer snapshot again when availability changes.
    /// None means unknown. Supply the SHA-256 hex digest of the local account
    /// or node ID only when the peer ID is stable within that scope.
    pub fn emit_peer_status(
        &self,
        id: &str,
        name: &str,
        model: Option<&str>,
        online: Option<bool>,
        stable_scope: Option<&str>,
    ) {
        let mut msg = serde_json::json!({
            "event": "peer",
            "id": id,
            "name": name,
        });
        if let Some(online) = online {
            msg["presence"] = Value::from(if online { "online" } else { "offline" });
        }
        if let Some(scope) = stable_scope.filter(|s| {
            s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            msg["stableScope"] = Value::String(scope.to_ascii_lowercase());
        }
        if let Some(model) = model {
            if !model.is_empty() {
                msg["model"] = Value::String(model.to_string());
            }
        }
        let _ = self.send_json(&msg);
    }

    /// Emits `{"event":"peer_gone","id":...}`.
    pub fn emit_peer_gone(&self, id: &str) {
        let msg = serde_json::json!({
            "event": "peer_gone",
            "id": id,
        });
        let _ = self.send_json(&msg);
    }

    /// Emits `{"event":"asked",...}`.
    pub fn emit_asked(
        &self,
        id: &str,
        sender: &str,
        files: Option<&[&str]>,
        total_bytes: Option<u64>,
    ) {
        let mut msg = serde_json::json!({
            "event": "asked",
            "id": id,
            "sender": sender,
        });
        if let Some(files) = files {
            msg["files"] = Value::Array(
                files
                    .iter()
                    .map(|file| Value::String((*file).to_string()))
                    .collect(),
            );
        }
        if let Some(total_bytes) = total_bytes {
            msg["bytes"] = Value::from(total_bytes);
        }
        let _ = self.send_json(&msg);
    }

    /// Emits `{"event":"incoming",...}`.
    pub fn emit_incoming(&self, id: &str, received: u64, total: u64) {
        let msg = serde_json::json!({
            "event": "incoming",
            "id": id,
            "received": received,
            "total": total,
        });
        let _ = self.send_json(&msg);
    }

    /// Emits `{"event":"stored",...}`.
    pub fn emit_stored(&self, id: &str, files: &[&str]) {
        let msg = serde_json::json!({
            "event": "stored",
            "id": id,
            "files": files,
        });
        let _ = self.send_json(&msg);
    }

    /// Emits `{"event":"lost",...}`.
    pub fn emit_lost(&self, id: &str, reason: &str) {
        let msg = serde_json::json!({
            "event": "lost",
            "id": id,
            "reason": reason,
        });
        let _ = self.send_json(&msg);
    }

    /// Emits `{"event":"send",...}`.
    pub fn emit_send(
        &self,
        id: &str,
        state: &str,
        sent: Option<u64>,
        total: Option<u64>,
        reason: Option<&str>,
    ) {
        let mut msg = serde_json::json!({
            "event": "send",
            "id": id,
            "state": state,
        });
        if let Some(sent) = sent {
            msg["sent"] = Value::from(sent);
        }
        if let Some(total) = total {
            msg["total"] = Value::from(total);
        }
        if let Some(reason) = reason {
            if !reason.is_empty() {
                msg["reason"] = Value::String(reason.to_string());
            }
        }
        let _ = self.send_json(&msg);
    }

    // ----------------------------------------------------------- Host RPCs

    /// Sends a host RPC call and waits for the matching `reply` message.
    ///
    /// This blocks the calling thread, so it should normally be invoked from a
    /// worker thread while [`run_with_io`] continues reading replies.
    pub fn call(
        &self,
        name: &str,
        mut args: Map<String, Value>,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let seq = self.next_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let (sender, receiver) = mpsc::channel();

        {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.insert(seq, sender);
        }

        args.insert("call".to_string(), Value::String(name.to_string()));
        args.insert("seq".to_string(), Value::from(seq));

        if let Err(err) = self.send_json(&Value::Object(args)) {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.remove(&seq);
            return Err(RpcError::Io(err.to_string()));
        }

        match receiver.recv_timeout(timeout) {
            Ok(reply) => {
                if reply.get("ok").and_then(Value::as_bool) != Some(true) {
                    let error = reply
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("rpc failed")
                        .to_string();
                    return Err(RpcError::Failed(error));
                }
                Ok(reply)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                pending.remove(&seq);
                Err(RpcError::Timeout)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
                pending.remove(&seq);
                Err(RpcError::Disconnected)
            }
        }
    }

    /// Delivers a host reply to the waiting [`Self::call`], if any.
    pub fn resolve_reply(&self, seq: i64, reply: Value) {
        let sender = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            pending.remove(&seq)
        };
        if let Some(sender) = sender {
            let _ = sender.send(reply);
        }
    }

    /// Convenience wrapper for the `notify` RPC.
    pub fn notify(&self, title: &str, text: &str) -> Result<Value, RpcError> {
        self.notify_with_timeout(title, text, RPC_TIMEOUT)
    }

    /// [`Self::notify`] with an explicit timeout.
    pub fn notify_with_timeout(
        &self,
        title: &str,
        text: &str,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let mut args = Map::new();
        args.insert("title".to_string(), Value::String(title.to_string()));
        args.insert("text".to_string(), Value::String(text.to_string()));
        self.call("notify", args, timeout)
    }

    /// Convenience wrapper for the `open_url` RPC.
    pub fn open_url(&self, url: &str) -> Result<Value, RpcError> {
        self.open_url_with_timeout(url, OPEN_URL_TIMEOUT)
    }

    /// [`Self::open_url`] with an explicit timeout.
    pub fn open_url_with_timeout(
        &self,
        url: &str,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let mut args = Map::new();
        args.insert("url".to_string(), Value::String(url.to_string()));
        self.call("open_url", args, timeout)
    }

    /// Convenience wrapper for the `clipboard` RPC.
    pub fn set_clipboard(&self, text: &str) -> Result<Value, RpcError> {
        self.set_clipboard_with_timeout(text, RPC_TIMEOUT)
    }

    /// [`Self::set_clipboard`] with an explicit timeout.
    pub fn set_clipboard_with_timeout(
        &self,
        text: &str,
        timeout: Duration,
    ) -> Result<Value, RpcError> {
        let mut args = Map::new();
        args.insert("text".to_string(), Value::String(text.to_string()));
        self.call("clipboard", args, timeout)
    }

    /// Convenience wrapper for the `read_clipboard` RPC.
    pub fn read_clipboard(&self) -> Result<String, RpcError> {
        self.read_clipboard_with_timeout(RPC_TIMEOUT)
    }

    /// [`Self::read_clipboard`] with an explicit timeout.
    pub fn read_clipboard_with_timeout(&self, timeout: Duration) -> Result<String, RpcError> {
        let reply = self.call("read_clipboard", Map::new(), timeout)?;
        Ok(reply
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    }
}

/// Hooks implemented by an NPP-User v3 plugin.
///
/// All hooks have no-op defaults except [`Self::on_send`] and
/// [`Self::on_send_urls`], which report a failed send unless overridden.
pub trait WindropPlugin {
    fn on_config(&mut self, _ctx: &PluginContext, _values: &Value) {}

    fn on_look(&mut self, _ctx: &PluginContext, _on: bool) {}

    fn on_send(&mut self, ctx: &PluginContext, id: &str, peer: &str, files: &[String]) {
        let _ = (peer, files);
        ctx.emit_send(id, "failed", None, None, Some("send not implemented"));
    }

    fn on_send_urls(&mut self, ctx: &PluginContext, id: &str, peer: &str, urls: &[String]) {
        let _ = (peer, urls);
        ctx.emit_send(id, "failed", None, None, Some("send_urls not implemented"));
    }

    fn on_answer(&mut self, _ctx: &PluginContext, _id: &str, _accept: bool) {}

    fn on_cancel(&mut self, _ctx: &PluginContext, _id: &str) {}

    fn on_network(&mut self, _ctx: &PluginContext, _address: &str, _prefix: u8) {}

    fn on_radio_yield(&mut self, _ctx: &PluginContext, _on: bool) {}

    fn on_service_state(&mut self, _ctx: &PluginContext, _state: &ServiceStateSnapshot) {}

    fn on_host_event(&mut self, _ctx: &PluginContext, _message: &Value) {}

    fn on_quit(&mut self, _ctx: &PluginContext) {}
}

/// Dispatches one NPP-User v3 message.
///
/// Returns `false` when the message was `quit` (or `{"do":"quit"}`), telling
/// the caller to stop reading stdin.
pub fn dispatch_message<P: WindropPlugin>(
    plugin: &mut P,
    ctx: &PluginContext,
    msg: &Value,
) -> bool {
    match msg.get("do").and_then(Value::as_str) {
        Some("reply") => {
            if let Some(seq) = msg.get("seq").and_then(Value::as_i64) {
                ctx.resolve_reply(seq, msg.clone());
            }
            true
        }
        Some("config") => {
            let values = match msg.get("values") {
                Some(Value::Object(values)) => Value::Object(values.clone()),
                _ => Value::Object(Map::new()),
            };
            plugin.on_config(ctx, &values);
            true
        }
        Some("look") => {
            plugin.on_look(ctx, bool_field(msg, "on"));
            true
        }
        Some("send") => {
            let id = string_field(msg, "id");
            let peer = string_field(msg, "peer");
            let files = string_array(msg.get("files"));
            plugin.on_send(ctx, &id, &peer, &files);
            true
        }
        Some("send_urls") => {
            let id = string_field(msg, "id");
            let peer = string_field(msg, "peer");
            let urls = string_array(msg.get("urls"));
            plugin.on_send_urls(ctx, &id, &peer, &urls);
            true
        }
        Some("answer") => {
            let id = string_field(msg, "id");
            plugin.on_answer(ctx, &id, bool_field(msg, "accept"));
            true
        }
        Some("cancel") => {
            let id = string_field(msg, "id");
            plugin.on_cancel(ctx, &id);
            true
        }
        Some("network") => {
            let address = string_field(msg, "address");
            let prefix = msg
                .get("prefix")
                .and_then(Value::as_u64)
                .filter(|prefix| *prefix <= u8::MAX as u64)
                .unwrap_or(0) as u8;
            plugin.on_network(ctx, &address, prefix);
            true
        }
        Some("radio_yield") => {
            plugin.on_radio_yield(ctx, bool_field(msg, "on"));
            true
        }
        Some("service_state") => {
            let state = ServiceStateSnapshot::from_value(msg);
            plugin.on_service_state(ctx, &state);
            true
        }
        Some("quit") => {
            plugin.on_quit(ctx);
            false
        }
        _ => {
            plugin.on_host_event(ctx, msg);
            true
        }
    }
}

fn string_array(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Reads JSON-Lines from `reader`, dispatching each message until `quit` or
/// EOF. Blank lines, malformed JSON and non-object JSON values are ignored.
pub fn run_with_io<P: WindropPlugin, R: BufRead>(
    plugin: &mut P,
    ctx: &PluginContext,
    reader: R,
) -> io::Result<()> {
    let mut reader = reader;
    let mut line = String::new();

    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 {
            break;
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let msg = match serde_json::from_str::<Value>(trimmed) {
            Ok(msg) => msg,
            Err(_) => continue,
        };
        if !msg.is_object() {
            continue;
        }

        if !dispatch_message(plugin, ctx, &msg) {
            break;
        }
    }

    Ok(())
}

/// Runs a plugin over process stdin/stdout/stderr using the NPP-User v3
/// JSON-Lines protocol.
pub fn run_stdio<P: WindropPlugin>(plugin: &mut P) -> io::Result<()> {
    let ctx = PluginContext::new(io::stdout(), io::stderr());
    let stdin = io::stdin();
    let reader = stdin.lock();
    run_with_io(plugin, &ctx, reader)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{self, Cursor, Write};
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

    #[derive(Clone, Default)]
    struct SharedWriter(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl SharedWriter {
        fn contents(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).expect("utf-8 output")
        }

        fn values(&self) -> Vec<Value> {
            self.contents()
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| serde_json::from_str(line).expect("valid JSON line"))
                .collect()
        }

        fn clear(&self) {
            self.0.lock().unwrap().clear();
        }
    }

    fn make_ctx() -> (PluginContext, SharedWriter, SharedWriter) {
        let stdout = SharedWriter::default();
        let stderr = SharedWriter::default();
        let ctx = PluginContext::new(stdout.clone(), stderr.clone());
        (ctx, stdout, stderr)
    }

    fn wait_for_call(writer: &SharedWriter, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(call) = writer
                .values()
                .into_iter()
                .find(|value| value.get("call").is_some())
            {
                return call;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the RPC call to be written"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn spawn_single_reply(
        ctx: PluginContext,
        writer: SharedWriter,
        reply: Value,
    ) -> thread::JoinHandle<Value> {
        thread::spawn(move || {
            let call = wait_for_call(&writer, Duration::from_secs(3));
            let seq = call["seq"].as_i64().expect("sequence number");
            ctx.resolve_reply(seq, reply);
            call
        })
    }

    #[derive(Default)]
    struct TestPlugin {
        configs: Vec<Value>,
        looks: Vec<bool>,
        sends: Vec<(String, String, Vec<String>)>,
        send_urls: Vec<(String, String, Vec<String>)>,
        answers: Vec<(String, bool)>,
        cancels: Vec<String>,
        networks: Vec<(String, u8)>,
        radio_yields: Vec<bool>,
        service_states: Vec<ServiceStateSnapshot>,
        host_events: Vec<Value>,
        quits: usize,
    }

    impl WindropPlugin for TestPlugin {
        fn on_config(&mut self, _ctx: &PluginContext, values: &Value) {
            self.configs.push(values.clone());
        }

        fn on_look(&mut self, _ctx: &PluginContext, on: bool) {
            self.looks.push(on);
        }

        fn on_send(&mut self, _ctx: &PluginContext, id: &str, peer: &str, files: &[String]) {
            self.sends
                .push((id.to_string(), peer.to_string(), files.to_vec()));
        }

        fn on_send_urls(&mut self, _ctx: &PluginContext, id: &str, peer: &str, urls: &[String]) {
            self.send_urls
                .push((id.to_string(), peer.to_string(), urls.to_vec()));
        }

        fn on_answer(&mut self, _ctx: &PluginContext, id: &str, accept: bool) {
            self.answers.push((id.to_string(), accept));
        }

        fn on_cancel(&mut self, _ctx: &PluginContext, id: &str) {
            self.cancels.push(id.to_string());
        }

        fn on_network(&mut self, _ctx: &PluginContext, address: &str, prefix: u8) {
            self.networks.push((address.to_string(), prefix));
        }

        fn on_radio_yield(&mut self, _ctx: &PluginContext, on: bool) {
            self.radio_yields.push(on);
        }

        fn on_service_state(&mut self, _ctx: &PluginContext, state: &ServiceStateSnapshot) {
            self.service_states.push(state.clone());
        }

        fn on_host_event(&mut self, _ctx: &PluginContext, message: &Value) {
            self.host_events.push(message.clone());
        }

        fn on_quit(&mut self, _ctx: &PluginContext) {
            self.quits += 1;
        }
    }

    #[test]
    fn launch_options_defaults() {
        let options = PluginLaunchOptions::parse(&[]);
        assert_eq!(options, PluginLaunchOptions::default());
        assert_eq!(options.prefix, 24);
        assert!(options.address.is_empty());
        assert!(options.device_name.is_empty());
        assert!(options.save_folder.is_empty());
        assert!(options.data_folder.is_empty());
        assert!(options.extra_args.is_empty());
    }

    #[test]
    fn launch_options_parses_all_flags_and_extras() {
        let args = [
            "--address",
            "192.168.1.20",
            "--prefix",
            "30",
            "--name",
            "Desk",
            "--folder",
            "C:\\Windrop\\save",
            "--data",
            "C:\\Windrop\\data",
            "--verbose",
            "extra",
        ]
        .map(String::from)
        .to_vec();

        let options = PluginLaunchOptions::parse(&args);
        assert_eq!(options.address, "192.168.1.20");
        assert_eq!(options.prefix, 30);
        assert_eq!(options.device_name, "Desk");
        assert_eq!(options.save_folder, "C:\\Windrop\\save");
        assert_eq!(options.data_folder, "C:\\Windrop\\data");
        assert_eq!(
            options.extra_args,
            vec!["--verbose".to_string(), "extra".to_string()]
        );
    }

    #[test]
    fn launch_options_supports_equals_form() {
        let args = [
            "--address=10.0.0.2",
            "--prefix=28",
            "--name=Phone",
            "--folder=/tmp/save",
            "--data=/tmp/data",
        ]
        .map(String::from)
        .to_vec();

        let options = PluginLaunchOptions::parse(&args);
        assert_eq!(options.address, "10.0.0.2");
        assert_eq!(options.prefix, 28);
        assert_eq!(options.device_name, "Phone");
        assert_eq!(options.save_folder, "/tmp/save");
        assert_eq!(options.data_folder, "/tmp/data");
        assert!(options.extra_args.is_empty());
    }

    #[test]
    fn launch_options_validates_prefix_and_handles_missing_values() {
        let invalid = ["--prefix", "33", "--address"].map(String::from).to_vec();
        let options = PluginLaunchOptions::parse(&invalid);
        assert_eq!(options.prefix, 24);
        assert!(options.address.is_empty());

        let negative = ["--prefix", "-1"].map(String::from).to_vec();
        assert_eq!(PluginLaunchOptions::parse(&negative).prefix, 24);

        let garbage = ["--prefix", "abc"].map(String::from).to_vec();
        assert_eq!(PluginLaunchOptions::parse(&garbage).prefix, 24);

        let zero = ["--prefix", "0"].map(String::from).to_vec();
        assert_eq!(PluginLaunchOptions::parse(&zero).prefix, 0);

        let max = ["--prefix", "32"].map(String::from).to_vec();
        assert_eq!(PluginLaunchOptions::parse(&max).prefix, 32);

        let missing_name = ["--name"].map(String::from).to_vec();
        assert!(PluginLaunchOptions::parse(&missing_name).device_name.is_empty());
    }

    #[test]
    fn service_state_from_value_reads_all_fields() {
        let raw = json!({
            "do": "service_state",
            "radio": "wifi",
            "mode": "auto",
            "effectiveMode": "awdl",
            "modeChanging": true,
            "channel": 44,
            "wifi": "connected",
            "deaf": true,
            "stationTapId": "tap-1",
            "card": "bcm4387",
            "ignored": 7
        });

        let state = ServiceStateSnapshot::from_value(&raw);
        assert_eq!(state.radio, "wifi");
        assert_eq!(state.mode, "auto");
        assert_eq!(state.effective_mode, "awdl");
        assert!(state.mode_changing);
        assert_eq!(state.channel, 44);
        assert_eq!(state.wifi, "connected");
        assert!(state.deaf);
        assert_eq!(state.station_tap_id, "tap-1");
        assert_eq!(state.card, "bcm4387");
        assert_eq!(state.raw, raw);
    }

    #[test]
    fn service_state_from_value_defaults_for_missing_or_non_object() {
        let empty = ServiceStateSnapshot::from_value(&json!({}));
        assert_eq!(
            empty,
            ServiceStateSnapshot {
                raw: json!({}),
                ..ServiceStateSnapshot::default()
            }
        );

        let non_object = ServiceStateSnapshot::from_value(&json!("unexpected"));
        assert_eq!(non_object.radio, "");
        assert!(!non_object.mode_changing);
        assert_eq!(non_object.channel, 0);
        assert_eq!(non_object.raw, json!("unexpected"));

        let wrong_types = ServiceStateSnapshot::from_value(&json!({
            "radio": 5,
            "modeChanging": "yes",
            "channel": "44"
        }));
        assert!(wrong_types.radio.is_empty());
        assert!(!wrong_types.mode_changing);
        assert_eq!(wrong_types.channel, 0);
    }

    #[test]
    fn send_json_and_log_write_line_oriented_output() {
        let (ctx, stdout, stderr) = make_ctx();

        ctx.send_json(&json!({"do": "hello"})).unwrap();
        ctx.send_json(&json!([1, 2, 3])).unwrap();
        ctx.log("first");
        ctx.log("second line");

        assert_eq!(stdout.contents(), "{\"do\":\"hello\"}\n[1,2,3]\n");
        assert_eq!(stderr.contents(), "first\nsecond line\n");
    }

    #[test]
    fn peer_metadata_is_optional() {
        let (ctx, out, _) = make_ctx();
        let scope = "A".repeat(64);
        ctx.emit_peer("one", "Phone", None);
        ctx.emit_peer_status("one", "Phone", None, Some(false), Some(&scope));
        ctx.emit_peer_status("one", "Phone", None, None, Some("invalid"));
        ctx.emit_peer_status("one", "Phone", Some("Tablet"), Some(true), None);
        let events = out.values();
        assert_eq!(events[0], json!({"event":"peer", "id":"one", "name":"Phone"}));
        assert_eq!(events[2], events[0]);
        assert_eq!(events[1]["stableScope"], scope.to_ascii_lowercase());
        assert_eq!(events[1]["presence"], "offline");
        assert_eq!(events[3]["presence"], "online");
        assert_eq!(events[3]["model"], "Tablet");
        assert!(events[3].get("stableScope").is_none());
    }

    #[test]
    fn emitters_produce_expected_protocol_messages() {
        let (ctx, stdout, stderr) = make_ctx();

        ctx.emit_peer("peer-1", "Alice", Some("MacBookPro"));
        ctx.emit_peer("peer-2", "Bob", None);
        ctx.emit_peer("peer-3", "Carol", Some(""));
        ctx.emit_peer_gone("peer-2");
        ctx.emit_asked("req-1", "peer-1", Some(&["a.txt", "b.txt"]), Some(4096));
        ctx.emit_asked("req-2", "peer-2", None, None);
        ctx.emit_incoming("req-1", 1024, 4096);
        ctx.emit_stored("req-1", &["a.txt", "b.txt"]);
        ctx.emit_lost("req-2", "cancelled");
        ctx.emit_send("send-1", "progress", Some(10), Some(20), Some("sending"));
        ctx.emit_send("send-2", "failed", None, None, None);
        ctx.emit_send("send-3", "failed", None, None, Some(""));

        assert_eq!(
            stdout.values(),
            vec![
                json!({"event": "peer", "id": "peer-1", "name": "Alice", "model": "MacBookPro"}),
                json!({"event": "peer", "id": "peer-2", "name": "Bob"}),
                json!({"event": "peer", "id": "peer-3", "name": "Carol"}),
                json!({"event": "peer_gone", "id": "peer-2"}),
                json!({
                    "event": "asked",
                    "id": "req-1",
                    "sender": "peer-1",
                    "files": ["a.txt", "b.txt"],
                    "bytes": 4096
                }),
                json!({"event": "asked", "id": "req-2", "sender": "peer-2"}),
                json!({
                    "event": "incoming",
                    "id": "req-1",
                    "received": 1024,
                    "total": 4096
                }),
                json!({
                    "event": "stored",
                    "id": "req-1",
                    "files": ["a.txt", "b.txt"]
                }),
                json!({"event": "lost", "id": "req-2", "reason": "cancelled"}),
                json!({
                    "event": "send",
                    "id": "send-1",
                    "state": "progress",
                    "sent": 10,
                    "total": 20,
                    "reason": "sending"
                }),
                json!({"event": "send", "id": "send-2", "state": "failed"}),
                json!({"event": "send", "id": "send-3", "state": "failed"}),
            ]
        );
        assert!(stderr.contents().is_empty());
    }

    #[test]
    fn dispatch_handles_every_command() {
        let (ctx, stdout, _) = make_ctx();
        let mut plugin = TestPlugin::default();

        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "config", "values": {"theme": "dark", "n": 1}})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "look", "on": true})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "network", "address": "10.1.2.3", "prefix": 30})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "radio_yield", "on": true})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({
                "do": "service_state",
                "radio": "wifi",
                "mode": "auto",
                "effectiveMode": "awdl",
                "modeChanging": false,
                "channel": 149,
                "wifi": "on",
                "deaf": false,
                "stationTapId": "tap",
                "card": "card"
            })
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "send", "id": "s-1", "peer": "peer", "files": ["a", "b"]})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "send_urls", "id": "u-1", "peer": "peer", "urls": ["https://a", "https://b"]})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "answer", "id": "a-1", "accept": true})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "cancel", "id": "c-1"})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "ble_gatt", "value": 1})
        ));
        assert!(dispatch_message(&mut plugin, &ctx, &json!({"value": 2})));
        assert!(!dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "quit"})
        ));

        assert_eq!(
            plugin.configs,
            vec![json!({"theme": "dark", "n": 1})]
        );
        assert_eq!(plugin.looks, vec![true]);
        assert_eq!(plugin.networks, vec![("10.1.2.3".to_string(), 30)]);
        assert_eq!(plugin.radio_yields, vec![true]);
        assert_eq!(plugin.service_states.len(), 1);
        assert_eq!(plugin.service_states[0].radio, "wifi");
        assert_eq!(plugin.service_states[0].effective_mode, "awdl");
        assert_eq!(plugin.service_states[0].channel, 149);
        assert_eq!(
            plugin.sends,
            vec![(
                "s-1".to_string(),
                "peer".to_string(),
                vec!["a".to_string(), "b".to_string()]
            )]
        );
        assert_eq!(
            plugin.send_urls,
            vec![(
                "u-1".to_string(),
                "peer".to_string(),
                vec!["https://a".to_string(), "https://b".to_string()]
            )]
        );
        assert_eq!(plugin.answers, vec![("a-1".to_string(), true)]);
        assert_eq!(plugin.cancels, vec!["c-1".to_string()]);
        assert_eq!(
            plugin.host_events,
            vec![json!({"do": "ble_gatt", "value": 1}), json!({"value": 2})]
        );
        assert_eq!(plugin.quits, 1);
        assert!(stdout.values().is_empty());
    }

    #[test]
    fn dispatch_normalizes_missing_config_values() {
        let (ctx, _, _) = make_ctx();
        let mut plugin = TestPlugin::default();

        assert!(dispatch_message(&mut plugin, &ctx, &json!({"do": "config"})));
        assert_eq!(plugin.configs, vec![json!({})]);

        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "config", "values": [1, 2]})
        ));
        assert_eq!(plugin.configs, vec![json!({}), json!({})]);
    }

    #[test]
    fn default_send_hooks_emit_failures() {
        struct MinimalPlugin;
        impl WindropPlugin for MinimalPlugin {}

        let (ctx, stdout, _) = make_ctx();
        let mut plugin = MinimalPlugin;

        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "send", "id": "s-1", "peer": "p", "files": ["a"]})
        ));
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "send_urls", "id": "u-1", "peer": "p", "urls": ["https://a"]})
        ));

        assert_eq!(
            stdout.values(),
            vec![
                json!({
                    "event": "send",
                    "id": "s-1",
                    "state": "failed",
                    "reason": "send not implemented"
                }),
                json!({
                    "event": "send",
                    "id": "u-1",
                    "state": "failed",
                    "reason": "send_urls not implemented"
                }),
            ]
        );
    }

    #[test]
    fn threaded_call_is_resolved_by_dispatch_reply() {
        let (ctx, stdout, _) = make_ctx();
        let caller_ctx = ctx.clone();

        let handle = thread::spawn(move || {
            let mut args = Map::new();
            args.insert("value".to_string(), json!(7));
            caller_ctx.call("echo", args, Duration::from_secs(3))
        });

        let call = wait_for_call(&stdout, Duration::from_secs(3));
        assert_eq!(call["call"], "echo");
        assert_eq!(call["value"].as_i64(), Some(7));
        let seq = call["seq"].as_i64().expect("sequence number");
        assert!(seq >= 1);

        let mut plugin = TestPlugin::default();
        assert!(dispatch_message(
            &mut plugin,
            &ctx,
            &json!({"do": "reply", "seq": seq, "ok": true, "value": 42})
        ));

        let reply = handle.join().unwrap().expect("rpc reply");
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["value"].as_i64(), Some(42));
    }

    #[test]
    fn rpc_failure_maps_to_rpc_error_failed() {
        let (ctx, stdout, _) = make_ctx();
        let caller_ctx = ctx.clone();

        let handle = thread::spawn(move || {
            caller_ctx.call("explode", Map::new(), Duration::from_secs(3))
        });

        let call = wait_for_call(&stdout, Duration::from_secs(3));
        let seq = call["seq"].as_i64().expect("sequence number");
        ctx.resolve_reply(seq, json!({"ok": false, "error": "boom"}));

        let error = handle.join().unwrap().expect_err("rpc must fail");
        assert_eq!(error, RpcError::Failed("boom".to_string()));
        assert_eq!(error.to_string(), "rpc failed: boom");
    }

    #[test]
    fn rpc_failure_without_error_text_uses_default_message() {
        let (ctx, stdout, _) = make_ctx();
        let caller_ctx = ctx.clone();

        let handle = thread::spawn(move || {
            caller_ctx.call("explode", Map::new(), Duration::from_secs(3))
        });

        let call = wait_for_call(&stdout, Duration::from_secs(3));
        let seq = call["seq"].as_i64().expect("sequence number");
        ctx.resolve_reply(seq, json!({"ok": false}));

        let error = handle.join().unwrap().expect_err("rpc must fail");
        assert_eq!(error, RpcError::Failed("rpc failed".to_string()));
    }

    #[test]
    fn rpc_timeout_is_reported_and_late_reply_is_ignored() {
        let (ctx, stdout, _) = make_ctx();

        let error = ctx
            .call("never", Map::new(), Duration::from_millis(20))
            .expect_err("rpc must time out");
        assert_eq!(error, RpcError::Timeout);

        let call = wait_for_call(&stdout, Duration::from_secs(1));
        let seq = call["seq"].as_i64().expect("sequence number");
        // The waiter is gone; a late reply must be ignored without panicking.
        ctx.resolve_reply(seq, json!({"ok": true}));
    }

    #[test]
    fn rpc_write_failure_is_reported_as_io() {
        struct FailingWriter;

        impl Write for FailingWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }

            fn flush(&mut self) -> io::Result<()> {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "closed"))
            }
        }

        let ctx = PluginContext::new(FailingWriter, SharedWriter::default());
        let error = ctx
            .call("anything", Map::new(), Duration::from_millis(20))
            .expect_err("rpc write must fail");
        assert!(matches!(error, RpcError::Io(_)));
    }

    #[test]
    fn convenience_rpc_helpers_use_expected_methods_and_arguments() {
        let (ctx, stdout, _) = make_ctx();

        let handle = spawn_single_reply(ctx.clone(), stdout.clone(), json!({"ok": true}));
        ctx.notify("Title", "Body").unwrap();
        let call = handle.join().unwrap();
        assert_eq!(call["call"], "notify");
        assert_eq!(call["title"], "Title");
        assert_eq!(call["text"], "Body");

        stdout.clear();
        let handle = spawn_single_reply(ctx.clone(), stdout.clone(), json!({"ok": true}));
        ctx.open_url("https://example.com").unwrap();
        let call = handle.join().unwrap();
        assert_eq!(call["call"], "open_url");
        assert_eq!(call["url"], "https://example.com");

        stdout.clear();
        let handle = spawn_single_reply(ctx.clone(), stdout.clone(), json!({"ok": true}));
        ctx.set_clipboard("copied").unwrap();
        let call = handle.join().unwrap();
        assert_eq!(call["call"], "clipboard");
        assert_eq!(call["text"], "copied");

        stdout.clear();
        let handle = spawn_single_reply(
            ctx.clone(),
            stdout.clone(),
            json!({"ok": true, "text": "pasted"}),
        );
        assert_eq!(ctx.read_clipboard().unwrap(), "pasted");
        let call = handle.join().unwrap();
        assert_eq!(call["call"], "read_clipboard");
        assert!(call.get("text").is_none());
    }

    #[test]
    fn run_with_io_dispatches_until_quit_and_skips_bad_lines() {
        let (ctx, stdout, _) = make_ctx();
        let mut plugin = TestPlugin::default();
        let input = concat!(
            "{\"do\":\"look\",\"on\":true}\r\n",
            "\n",
            "not json\n",
            "[1,2]\n",
            "{\"do\":\"config\",\"values\":{\"k\":\"v\"}}\n",
            "{\"do\":\"service_state\",\"radio\":\"wifi\"}\n",
            "{\"do\":\"quit\"}\n",
            "{\"do\":\"look\",\"on\":false}\n",
        );

        run_with_io(&mut plugin, &ctx, Cursor::new(input)).unwrap();

        assert_eq!(plugin.looks, vec![true]);
        assert_eq!(plugin.configs, vec![json!({"k": "v"})]);
        assert_eq!(plugin.service_states.len(), 1);
        assert_eq!(plugin.service_states[0].radio, "wifi");
        assert_eq!(plugin.quits, 1);
        assert!(stdout.values().is_empty());
    }

    #[test]
    fn run_with_io_stops_at_eof() {
        let (ctx, _, _) = make_ctx();
        let mut plugin = TestPlugin::default();

        run_with_io(
            &mut plugin,
            &ctx,
            Cursor::new("{\"do\":\"look\",\"on\":false}\n"),
        )
        .unwrap();

        assert_eq!(plugin.looks, vec![false]);
        assert_eq!(plugin.quits, 0);
    }

    #[test]
    fn plugin_context_clone_shares_pending_map() {
        let (ctx, stdout, _) = make_ctx();
        let shared = ctx.clone();
        let caller_ctx = ctx.clone();

        let handle = thread::spawn(move || {
            caller_ctx.call("ping", Map::new(), Duration::from_secs(3))
        });

        let call = wait_for_call(&stdout, Duration::from_secs(3));
        let seq = call["seq"].as_i64().expect("sequence number");
        shared.resolve_reply(seq, json!({"ok": true, "pong": true}));

        let reply = handle.join().unwrap().expect("rpc reply");
        assert_eq!(reply["pong"], true);
    }
}
