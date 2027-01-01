// SPDX-License-Identifier: GPL-2.0-only
//! Async bidirectional client link to `WinDropService` over `\\.\pipe\windrop`
//! with server SID trust verification, matching `ServiceLink.cs`.

use windrop_contracts::{pipe_trust, service_protocol};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, mpsc, watch, Notify};

enum Command {
    Request(Value),
    Activity(watch::Receiver<bool>, Value),
}

impl Command {
    fn current(self) -> Option<Value> {
        match self {
            Self::Request(value) => Some(value),
            // A disconnect followed by a reconnect also changes the watch
            // version. Never replay a lease or hand-back on the new pipe.
            Self::Activity(pipe, value) => (!pipe.has_changed().unwrap_or(true)).then_some(value),
        }
    }
}

fn watch_connection(source: &watch::Receiver<bool>) -> watch::Receiver<bool> {
    let mut pipe = source.clone();
    pipe.borrow_and_update();
    pipe
}

// Activity shares the command FIFO, but may only be queued for a live pipe.
// The UI will retry with its current state if the queue is full.
fn try_activity(tx: &mpsc::Sender<Command>, mut pipe: watch::Receiver<bool>, cmd: Value) -> bool {
    if !*pipe.borrow_and_update() {
        return false;
    }
    tx.try_send(Command::Activity(pipe, cmd)).is_ok()
}

pub struct ServiceLink {
    cmd_tx: mpsc::Sender<Command>,
    hold_tx: watch::Sender<bool>,
    state_rx: watch::Receiver<Option<Value>>,
    connected_rx: watch::Receiver<bool>,
    events_tx: broadcast::Sender<Value>,
    stop_tx: watch::Sender<bool>,
    quitting: Arc<AtomicBool>,
    quit_acked: Arc<AtomicBool>,
    quit_notify: Arc<Notify>,
    reconnect_notify: Arc<Notify>,
    task: Option<tokio::task::JoinHandle<()>>,
}

fn hold_message(on: bool) -> Value {
    json!({"do": service_protocol::commands::HOLD_RADIO, "on": on})
}

impl ServiceLink {
    pub fn connect_default() -> Self {
        Self::connect(service_protocol::CONTROL_PIPE_PATH)
    }

    pub fn connect(pipe_path: impl Into<String>) -> Self {
        Self::start(pipe_path.into(), true)
    }

    /// Observe snapshots without resuming a service paused by the desktop user.
    pub fn observe_default() -> Self {
        Self::start(service_protocol::CONTROL_PIPE_PATH.to_owned(), false)
    }

    fn start(pipe_path: String, announce: bool) -> Self {
        let (cmd_tx, mut cmd_rx) = mpsc::channel::<Command>(64);
        let (state_tx, state_rx) = watch::channel::<Option<Value>>(None);
        let (conn_tx, connected_rx) = watch::channel::<bool>(false);
        let (events_tx, _) = broadcast::channel::<Value>(256);
        // Desired state, not an edge-triggered command: each pipe reconnect
        // creates a new service-side owner and drops the previous hold.
        let (hold_tx, mut hold_rx) = watch::channel(false);
        let (stop_tx, mut stop_rx) = watch::channel::<bool>(false);
        let quitting = Arc::new(AtomicBool::new(false));
        let quit_acked = Arc::new(AtomicBool::new(false));
        let quit_notify = Arc::new(Notify::new());
        let reconnect_notify = Arc::new(Notify::new());

        #[cfg(windows)]
        let task = {
            let events_tx = events_tx.clone();
            let quitting = quitting.clone();
            let quit_acked = quit_acked.clone();
            let quit_notify = quit_notify.clone();
            let reconnect_notify = reconnect_notify.clone();
            Some(tokio::spawn(async move {
                use std::os::windows::io::AsRawHandle;
                use tokio::net::windows::named_pipe::ClientOptions;

                while !*stop_rx.borrow() {
                    match ClientOptions::new().read(true).write(true).open(&pipe_path) {
                        Ok(pipe) => {
                            if !pipe_trust::is_trusted_pipe_server_handle(pipe.as_raw_handle()) {
                                let _ = conn_tx.send(false);
                                tokio::select! {
                                    _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                                    _ = reconnect_notify.notified() => {},
                                    _ = stop_rx.changed() => break,
                                }
                                continue;
                            }

                            let _ = conn_tx.send(true);
                            let (rd, mut wr) = tokio::io::split(pipe);
                            if quitting.load(Ordering::Acquire) {
                                let cmd = json!({"do": service_protocol::commands::CLIENT_QUIT});
                                if wr.write_all(format!("{cmd}\n").as_bytes()).await.is_err() {
                                    let _ = conn_tx.send(false);
                                    continue;
                                }
                            } else if announce {
                                let cmd = json!({"do": service_protocol::commands::CLIENT_OPEN});
                                if wr.write_all(format!("{cmd}\n").as_bytes()).await.is_err() {
                                    let _ = conn_tx.send(false);
                                    continue;
                                }
                            }

                            if announce && !quitting.load(Ordering::Acquire) && *hold_rx.borrow_and_update() {
                                let cmd = hold_message(true);
                                if wr.write_all(format!("{cmd}\n").as_bytes()).await.is_err() {
                                    let _ = conn_tx.send(false);
                                    continue;
                                }
                            }
                            let mut lines = BufReader::new(rd).lines();
                            loop {
                                tokio::select! {
                                    res = lines.next_line() => {
                                        match res {
                                            Ok(None) | Err(_) => break,
                                            Ok(Some(line)) => {
                                                if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                                                    match v.get("event").and_then(|e| e.as_str()) {
                                                        Some(service_protocol::events::STATE) => {
                                                            let _ = state_tx.send(Some(v));
                                                        }
                                                        Some(service_protocol::events::CLIENT_QUIT) => {
                                                            quit_acked.store(true, Ordering::Release);
                                                            quit_notify.notify_waiters();
                                                            let _ = events_tx.send(v);
                                                        }
                                                        Some(_) => {
                                                            let _ = events_tx.send(v);
                                                        }
                                                        None => {}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    changed = hold_rx.changed(), if announce => {
                                        if changed.is_err() { return; }
                                        let cmd = hold_message(*hold_rx.borrow_and_update());
                                        if wr.write_all(format!("{cmd}\n").as_bytes()).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(cmd) = cmd_rx.recv() => {
                                        let Some(cmd) = cmd.current() else { continue };
                                        let bytes = format!("{cmd}\n");
                                        if wr.write_all(bytes.as_bytes()).await.is_err() {
                                            break;
                                        }
                                    }
                                    _ = stop_rx.changed() => return,
                                }
                            }
                            let _ = state_tx.send(None);
                            let _ = conn_tx.send(false);
                        }
                        Err(_) => {
                            let _ = conn_tx.send(false);
                        }
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(800)) => {},
                        _ = reconnect_notify.notified() => {},
                        _ = stop_rx.changed() => break,
                    }
                }
            }))
        };

        #[cfg(not(windows))]
        let task = {
            let _ = (pipe_path, cmd_rx, state_tx, conn_tx, stop_rx, hold_rx, announce);
            None
        };

        Self {
            cmd_tx,
            hold_tx,
            state_rx,
            connected_rx,
            events_tx,
            stop_tx,
            quitting,
            quit_acked,
            quit_notify,
            reconnect_notify,
            task,
        }
    }

    pub fn last_state(&self) -> Option<Value> {
        self.state_rx.borrow().clone()
    }

    pub fn is_connected(&self) -> bool {
        *self.connected_rx.borrow()
    }

    pub fn subscribe_connection(&self) -> watch::Receiver<bool> {
        watch_connection(&self.connected_rx)
    }

    pub fn subscribe_state(&self) -> watch::Receiver<Option<Value>> {
        self.state_rx.clone()
    }

    /// Subscribes to non-`state` pipe events (`cards`, `card-manual`, `wifi-connect`, `client-quit`, `log`).
    pub fn subscribe_events(&self) -> broadcast::Receiver<Value> {
        self.events_tx.subscribe()
    }

    pub async fn send_command(&self, cmd: Value) -> bool {
        if self.quitting.load(Ordering::Acquire) {
            return false;
        }
        self.cmd_tx.send(Command::Request(cmd)).await.is_ok()
    }

    pub fn try_send_command(&self, cmd: Value) -> bool {
        if self.quitting.load(Ordering::Acquire) {
            return false;
        }
        self.cmd_tx.try_send(Command::Request(cmd)).is_ok()
    }

    pub async fn client_open(&self) -> bool {
        self.send_command(json!({"do": service_protocol::commands::CLIENT_OPEN}))
            .await
    }

    /// Requests the service to queue hand-back of the radio and awaits `client-quit` ACK
    /// up to `timeout` (default 3 s in C# `QuitAsync`).
    pub async fn client_quit(&self, timeout: Duration) -> bool {
        self.quitting.store(true, Ordering::Release);
        self.reconnect_notify.notify_one();
        let _ = self
            .cmd_tx
            .send(Command::Request(
                json!({"do": service_protocol::commands::CLIENT_QUIT}),
            ))
            .await;
        if self.quit_acked.load(Ordering::Acquire) {
            return true;
        }
        let _ = tokio::time::timeout(timeout, self.quit_notify.notified()).await;
        self.quit_acked.load(Ordering::Acquire)
    }

    pub async fn wake(&self) -> bool {
        self.wake_with(false, false).await
    }

    pub async fn wake_from_ble(&self, from_ble: bool) -> bool {
        self.wake_with(false, from_ble).await
    }

    pub async fn wake_with(&self, retry: bool, from_ble: bool) -> bool {
        self.send_command(json!({
            "do": service_protocol::commands::WAKE,
            "retry": retry,
            "fromBle": from_ble,
        }))
        .await
    }

    pub async fn set_panel_visible(&self, visible: bool) -> bool {
        self.send_command(json!({
            "do": service_protocol::commands::PANEL_VISIBLE,
            "on": visible,
        }))
        .await
    }

    fn queue_activity(&self, cmd: Value) -> bool {
        !self.quitting.load(Ordering::Acquire)
            && try_activity(&self.cmd_tx, self.connected_rx.clone(), cmd)
    }

    pub async fn touch(&self) -> bool {
        self.queue_activity(json!({"do": service_protocol::commands::TOUCH}))
    }

    /// An AirDrop offer or transfer needs a stable channel. Older services
    /// ignore the optional flag and still refresh their idle timer.
    pub async fn touch_airdrop(&self, active: bool) -> bool {
        self.queue_activity(json!({
            "do": service_protocol::commands::TOUCH,
            "airActive": active,
        }))
    }

    /// Keep the radio while connecting, but allow recovery on a dead channel.
    /// Services without this qualifier keep the previous, stricter lease.
    pub async fn touch_airdrop_connecting(&self) -> bool {
        self.queue_activity(json!({
            "do": service_protocol::commands::TOUCH,
            "airActive": true,
            "airConnecting": true,
        }))
    }

    pub async fn transfer_done(&self) -> bool {
        self.queue_activity(json!({"do": service_protocol::commands::TRANSFER_DONE}))
    }

    pub fn hold_radio(&self, on: bool) -> bool {
        !self.quitting.load(Ordering::Acquire) && self.hold_tx.send(on).is_ok()
    }

    pub async fn request_status(&self) -> bool {
        self.send_command(json!({"do": service_protocol::commands::STATUS}))
            .await
    }

    pub async fn set_mode(&self, mode: &str) -> bool {
        self.send_command(json!({"do": service_protocol::commands::MODE, "mode": mode}))
            .await
    }

    pub async fn cards(&self) -> bool {
        self.send_command(json!({"do": service_protocol::commands::CARDS}))
            .await
    }

    pub async fn card_manual(&self, hardware_id: &str, model: &str) -> bool {
        self.send_command(json!({
            "do": service_protocol::commands::CARD_MANUAL,
            "hw": hardware_id,
            "model": model,
        }))
        .await
    }

    pub async fn wifi_scan(&self) -> bool {
        self.send_command(json!({"do": service_protocol::commands::WIFI_SCAN}))
            .await
    }

    pub async fn wifi_connect(
        &self,
        ssid: &str,
        password: Option<&str>,
        hidden: bool,
    ) -> bool {
        let mut cmd = json!({
            "do": service_protocol::commands::WIFI_CONNECT,
            "ssid": ssid,
            "hidden": hidden,
        });
        if let Some(pw) = password {
            cmd["password"] = json!(pw);
        }
        self.send_command(cmd).await
    }

    pub async fn wifi_disconnect(&self) -> bool {
        self.send_command(json!({"do": service_protocol::commands::WIFI_DISCONNECT}))
            .await
    }

    pub async fn wifi_forget(&self, ssid: &str) -> bool {
        self.send_command(json!({
            "do": service_protocol::commands::WIFI_FORGET,
            "ssid": ssid,
        }))
        .await
    }

    pub async fn wifi_auto(&self, ssid: &str, auto: bool) -> bool {
        self.send_command(json!({
            "do": service_protocol::commands::WIFI_AUTO,
            "ssid": ssid,
            "on": auto,
        }))
        .await
    }

    pub async fn set_fast_unlock(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::FAST_UNLOCK, "on": on}))
            .await
    }

    pub async fn set_coex_plan(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::COEX_PLAN, "on": on}))
            .await
    }

    pub async fn set_pin_channel(&self, channel: i32) -> bool {
        self.send_command(json!({"do": service_protocol::commands::PIN_CHANNEL, "channel": channel}))
            .await
    }

    pub async fn set_high_throughput(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::HIGH_THROUGHPUT, "on": on}))
            .await
    }

    pub async fn set_data_plane_accel(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::DATA_PLANE_ACCEL, "on": on}))
            .await
    }

    pub async fn set_station_wifi6(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::STATION_WIFI6, "on": on}))
            .await
    }

    pub async fn set_keep_windows_mac(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::KEEP_WINDOWS_MAC, "on": on}))
            .await
    }

    pub async fn set_quick_release_ondemand(&self, on: bool) -> bool {
        self.send_command(json!({"do": service_protocol::commands::QUICK_RELEASE_ONDEMAND, "on": on}))
            .await
    }

    pub async fn set_idle_seconds(&self, seconds: i32) -> bool {
        self.send_command(json!({"do": service_protocol::commands::IDLE_SECONDS, "seconds": seconds}))
            .await
    }

    pub async fn shutdown(&mut self) {
        self.stop();
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
    }

    pub fn stop(&self) {
        let _ = self.stop_tx.send(true);
    }
}

impl Drop for ServiceLink {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

#[test]
fn subscription_starts_at_the_current_connection_even_for_an_unread_clone() {
    let (tx, source) = watch::channel(false);
    tx.send(true).unwrap();
    let mut pipe = watch_connection(&source);
    assert!(*pipe.borrow());
    assert!(!pipe.has_changed().unwrap());
    tx.send(false).unwrap();
    tx.send(true).unwrap();
    assert!(pipe.borrow_and_update().has_changed());
    assert!(!pipe.has_changed().unwrap());
}

#[test]
fn activity_never_waits_for_queue_space_or_survives_a_pipe_change() {
    let (tx, mut rx) = mpsc::channel(2);
    let (conn, pipe) = watch::channel(false);
    let touch = json!({"do": "touch", "airActive": true});
    let done = json!({"do": "transfer-done"});
    assert!(!try_activity(&tx, pipe.clone(), touch.clone()));
    assert!(rx.try_recv().is_err());
    conn.send(true).unwrap();
    assert!(try_activity(&tx, pipe.clone(), touch.clone()));
    assert!(tx.try_send(Command::Request(json!({"do": "status"}))).is_ok());
    assert!(!try_activity(&tx, pipe.clone(), done.clone()));
    assert_eq!(rx.try_recv().unwrap().current(), Some(touch.clone()));
    assert!(try_activity(&tx, pipe.clone(), done));
    conn.send(false).unwrap();
    conn.send(true).unwrap();
    assert_eq!(
        rx.try_recv().unwrap().current(),
        Some(json!({"do": "status"}))
    );
    assert_eq!(rx.try_recv().unwrap().current(), None);
    assert!(try_activity(&tx, pipe, touch.clone()));
    assert_eq!(rx.try_recv().unwrap().current(), Some(touch));
}

/// Fetches a single one-shot state snapshot directly from `\\.\pipe\windrop` (for CLI `status`).
#[cfg(windows)]
pub async fn fetch_one_shot_state(pipe_path: &str, timeout: Duration) -> std::io::Result<Value> {
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::ClientOptions;

    tokio::time::timeout(timeout, async {
        let pipe = ClientOptions::new().read(true).write(false).open(pipe_path)?;
        if !pipe_trust::is_trusted_pipe_server_handle(pipe.as_raw_handle()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "untrusted pipe server owner",
            ));
        }
        let mut reader = BufReader::new(pipe);
        let mut line = String::new();
        reader.read_line(&mut line).await?;
        serde_json::from_str(line.trim())
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "service pipe timeout"))?
}
