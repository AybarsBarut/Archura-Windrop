// SPDX-License-Identifier: GPL-2.0-only
//! Watches `\\.\pipe\windrop` for `state` snapshots and resolves active station TAP adapters.

use windrop_contracts::{pipe_trust, service_protocol, station_tap};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::Notify;
use uuid::Uuid;

#[derive(Debug, Default, Clone)]
struct MonitorState {
    known: bool,
    connected_tap: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct TapReading {
    pub known: bool,
    pub id: Option<Uuid>,
    pub alias: Option<String>,
}

pub struct StationMonitor {
    pipe_path: String,
    state: Arc<Mutex<MonitorState>>,
    changed: Arc<Notify>,
}

impl StationMonitor {
    pub fn new() -> Self {
        Self::with_pipe(service_protocol::CONTROL_PIPE_PATH)
    }

    pub fn with_pipe(pipe_path: impl Into<String>) -> Self {
        Self {
            pipe_path: pipe_path.into(),
            state: Arc::new(Mutex::new(MonitorState::default())),
            changed: Arc::new(Notify::new()),
        }
    }

    pub fn parse_state_line(line: &str) -> Option<Option<Uuid>> {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        if v.get("event").and_then(|e| e.as_str()) != Some(service_protocol::events::STATE) {
            return None;
        }
        let wifi_ok = v.get("wifi").and_then(|w| w.as_str()) == Some("connected");
        let id = if wifi_ok {
            v.get("stationTapId")
                .and_then(|t| t.as_str())
                .and_then(|s| Uuid::parse_str(s.trim_matches(&['{', '}'][..])).ok())
        } else {
            None
        };
        Some(id)
    }

    fn update(&self, id: Option<Uuid>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.known && st.connected_tap == id {
            return;
        }
        st.known = true;
        st.connected_tap = id;
        drop(st);
        self.changed.notify_one();
    }

    pub fn read(&self) -> TapReading {
        let (known, id) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (st.known, st.connected_tap)
        };
        if let Some(guid) = id {
            if let Some(nic) = station_tap::find_with_ipv4_gateway(guid) {
                return TapReading {
                    known: true,
                    id: Some(guid),
                    alias: Some(nic.friendly_name),
                };
            }
        }
        TapReading {
            known,
            id: None,
            alias: None,
        }
    }

    pub async fn wait_change(&self) {
        let _ = tokio::time::timeout(Duration::from_secs(15), self.changed.notified()).await;
    }

    #[cfg(windows)]
    pub async fn read_states(&self, mut stop: tokio::sync::watch::Receiver<bool>) {
        use std::os::windows::io::AsRawHandle;
        use tokio::net::windows::named_pipe::ClientOptions;

        while !*stop.borrow() {
            if let Ok(pipe) = ClientOptions::new().read(true).write(false).open(&self.pipe_path) {
                if !pipe_trust::is_trusted_pipe_server_handle(pipe.as_raw_handle()) {
                    self.update(None);
                    tokio::select! {
                        _ = tokio::time::sleep(Duration::from_millis(800)) => {},
                        _ = stop.changed() => break,
                    }
                    continue;
                }
                let mut reader = BufReader::new(pipe);
                let mut line = String::new();
                loop {
                    line.clear();
                    tokio::select! {
                        res = reader.read_line(&mut line) => {
                            match res {
                                Ok(0) | Err(_) => break,
                                Ok(_) => {
                                    if let Some(tap) = Self::parse_state_line(&line) {
                                        self.update(tap);
                                    }
                                }
                            }
                        }
                        _ = stop.changed() => return,
                    }
                }
            }
            self.update(None);
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(800)) => {},
                _ = stop.changed() => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_connected_station_tap_guid() {
        let line = r#"{"event":"state","wifi":"connected","stationTapId":"c40e6ffe-d73f-4b4d-8546-6af1f320b990"}"#;
        let parsed = StationMonitor::parse_state_line(line).unwrap();
        assert_eq!(
            parsed,
            Some(Uuid::parse_str("c40e6ffe-d73f-4b4d-8546-6af1f320b990").unwrap())
        );

        let disconnected = r#"{"event":"state","wifi":"idle","stationTapId":"c40e6ffe-d73f-4b4d-8546-6af1f320b990"}"#;
        assert_eq!(StationMonitor::parse_state_line(disconnected), Some(None));
        assert_eq!(StationMonitor::parse_state_line(r#"{"event":"log"}"#), None);
    }
}
