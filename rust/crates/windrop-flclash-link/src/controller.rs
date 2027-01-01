// SPDX-License-Identifier: GPL-2.0-only
//! Clash / Mihomo loopback HTTP controller client and lease-safe egress reconciler.

use crate::discovery::ProxyEndpoint;
use crate::link_store::{Lease, LinkStore};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use uuid::Uuid;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(4);

#[derive(Debug, Error)]
pub enum ControllerError {
    #[error("invalid controller secret")]
    InvalidSecret,
    #[error("controller HTTP error {0}")]
    HttpStatus(u16),
    #[error("controller response missing interface-name")]
    UnsupportedController,
    #[error("controller did not confirm interface change")]
    UnconfirmedChange,
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Abstract Clash controller surface so `EgressReconciler` can be exhaustively unit tested offline.
pub trait ControllerApi {
    fn get_interface(
        &mut self,
    ) -> impl std::future::Future<Output = Result<String, ControllerError>> + Send;
    fn set_interface(
        &mut self,
        name: &str,
    ) -> impl std::future::Future<Output = Result<(), ControllerError>> + Send;
    fn core_path(&self) -> Option<&str> {
        None
    }
}

/// Minimal HTTP/1.1 loopback-only Clash controller client (no proxy, no redirects, bearer auth).
pub struct LoopbackController {
    port: u16,
    secret: String,
    core_path: Option<String>,
}

impl LoopbackController {
    pub fn new(port: u16, secret: impl Into<String>, core_path: Option<String>) -> Result<Self, ControllerError> {
        let secret = secret.into();
        if secret.trim().is_empty() || secret.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(ControllerError::InvalidSecret);
        }
        Ok(Self {
            port,
            secret,
            core_path,
        })
    }

    async fn request(&self, method: &str, path: &str, body: Option<&str>) -> Result<(u16, String), ControllerError> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port);
        let mut stream = tokio::time::timeout(REQUEST_TIMEOUT, TcpStream::connect(addr))
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "controller connect timed out"))??;
        let payload = body.unwrap_or("");
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n",
            self.port, self.secret
        );
        if body.is_some() {
            req.push_str("Content-Type: application/json\r\n");
            req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(payload);
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            stream.write_all(req.as_bytes()).await?;
            stream.flush().await?;
            let mut resp = Vec::with_capacity(4096);
            stream.take(1024 * 1024).read_to_end(&mut resp).await?;
            Ok::<Vec<u8>, io::Error>(resp)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "controller HTTP request timed out"))?
        .map_err(ControllerError::Io)
        .and_then(|resp| parse_http_response(&resp))
    }
}

fn parse_http_response(resp: &[u8]) -> Result<(u16, String), ControllerError> {
    let text = String::from_utf8_lossy(resp);
    let (head, body_part) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "malformed HTTP response"))?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing HTTP status"))?;
    Ok((status, body_part.to_string()))
}

/// HTTP/1.1 over a local Windows named pipe (`\\.\pipe\<name>`), used by Clash Verge Rev / Mihomo.
pub struct NamedPipeController {
    pipe_name: String,
    core_path: Option<String>,
}

impl NamedPipeController {
    pub fn new(pipe_name: impl Into<String>, core_path: Option<String>) -> Self {
        Self {
            pipe_name: pipe_name.into(),
            core_path,
        }
    }

    #[cfg(windows)]
    async fn request(&self, method: &str, path: &str, body: Option<&str>) -> Result<(u16, String), ControllerError> {
        use tokio::net::windows::named_pipe::ClientOptions;

        let full_path = format!(r"\\.\pipe\{}", self.pipe_name);
        let mut pipe = ClientOptions::new().read(true).write(true).open(&full_path)?;
        let payload = body.unwrap_or("");
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n"
        );
        if body.is_some() {
            req.push_str("Content-Type: application/json\r\n");
            req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
        }
        req.push_str("\r\n");
        req.push_str(payload);

        let resp = tokio::time::timeout(REQUEST_TIMEOUT, async {
            pipe.write_all(req.as_bytes()).await?;
            pipe.flush().await?;
            let mut buf = Vec::with_capacity(4096);
            pipe.take(1024 * 1024).read_to_end(&mut buf).await?;
            Ok::<Vec<u8>, io::Error>(buf)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "named pipe HTTP timed out"))??;
        parse_http_response(&resp)
    }

    #[cfg(not(windows))]
    async fn request(&self, _method: &str, _path: &str, _body: Option<&str>) -> Result<(u16, String), ControllerError> {
        Err(ControllerError::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "named pipe controller requires Windows",
        )))
    }
}

impl ControllerApi for NamedPipeController {
    async fn get_interface(&mut self) -> Result<String, ControllerError> {
        let (status, body) = self.request("GET", "/configs", None).await?;
        if !(200..300).contains(&status) {
            return Err(ControllerError::HttpStatus(status));
        }
        let val: serde_json::Value = serde_json::from_str(&body)?;
        val.get("interface-name")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or(ControllerError::UnsupportedController)
    }

    async fn set_interface(&mut self, name: &str) -> Result<(), ControllerError> {
        let body = serde_json::json!({ "interface-name": name }).to_string();
        let (status, _) = self.request("PATCH", "/configs", Some(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(ControllerError::HttpStatus(status));
        }
        Ok(())
    }

    fn core_path(&self) -> Option<&str> {
        self.core_path.as_deref()
    }
}

/// Unified controller over either IPv4 loopback TCP or local Windows named pipe.
pub enum DynamicController {
    Tcp(LoopbackController),
    Pipe(NamedPipeController),
}

impl DynamicController {
    pub fn from_endpoint(endpoint: &ProxyEndpoint) -> Result<Self, ControllerError> {
        match endpoint {
            ProxyEndpoint::Tcp {
                port,
                secret,
                core_path,
            } => Ok(Self::Tcp(LoopbackController::new(
                *port,
                secret.clone(),
                core_path.clone(),
            )?)),
            ProxyEndpoint::Pipe {
                pipe_name,
                core_path,
            } => Ok(Self::Pipe(NamedPipeController::new(
                pipe_name.clone(),
                core_path.clone(),
            ))),
        }
    }
}

impl ControllerApi for DynamicController {
    async fn get_interface(&mut self) -> Result<String, ControllerError> {
        match self {
            Self::Tcp(c) => c.get_interface().await,
            Self::Pipe(c) => c.get_interface().await,
        }
    }

    async fn set_interface(&mut self, name: &str) -> Result<(), ControllerError> {
        match self {
            Self::Tcp(c) => c.set_interface(name).await,
            Self::Pipe(c) => c.set_interface(name).await,
        }
    }

    fn core_path(&self) -> Option<&str> {
        match self {
            Self::Tcp(c) => c.core_path(),
            Self::Pipe(c) => c.core_path(),
        }
    }
}

impl ControllerApi for LoopbackController {
    async fn get_interface(&mut self) -> Result<String, ControllerError> {
        let (status, body) = self.request("GET", "/configs", None).await?;
        if !(200..300).contains(&status) {
            return Err(ControllerError::HttpStatus(status));
        }
        let val: serde_json::Value = serde_json::from_str(&body)?;
        val.get("interface-name")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or(ControllerError::UnsupportedController)
    }

    async fn set_interface(&mut self, name: &str) -> Result<(), ControllerError> {
        let body = serde_json::json!({ "interface-name": name }).to_string();
        let (status, _) = self.request("PATCH", "/configs", Some(&body)).await?;
        if !(200..300).contains(&status) {
            return Err(ControllerError::HttpStatus(status));
        }
        Ok(())
    }

    fn core_path(&self) -> Option<&str> {
        self.core_path.as_deref()
    }
}

/// Crash-safe lease reconciler: records `previous` before switching `interface-name`,
/// and restores `previous` only if the user hasn't manually chosen another interface.
pub struct EgressReconciler {
    store: LinkStore,
    restored: bool,
}

impl EgressReconciler {
    pub fn new(store: LinkStore) -> Self {
        Self {
            store,
            restored: false,
        }
    }

    pub fn has_lease(&self) -> bool {
        self.store.read_lease().ok().flatten().is_some()
    }

    pub fn mark_idle_if_needed(&mut self) {
        if !self.restored {
            self.store.status("idle", None, None, None);
        }
    }

    pub fn mark_waiting(&mut self, detail: impl Into<String>) {
        self.store.status("waiting", None, None, Some(detail.into()));
    }

    pub async fn reconcile<C: ControllerApi>(
        &mut self,
        controller: &mut C,
        station_id: Option<Uuid>,
        target: Option<&str>,
    ) -> Result<(), ControllerError> {
        let mut lease = self.store.read_lease()?;
        if target.is_none() && lease.is_none() {
            if !self.restored {
                self.store.status("idle", None, None, None);
            }
            return Ok(());
        }

        let mut actual = controller.get_interface().await?;
        if let (Some(l), Some(cp)) = (&lease, controller.core_path()) {
            if l.core_path.as_deref().map(|s| !s.eq_ignore_ascii_case(cp)).unwrap_or(false) {
                lease = None;
            }
        }

        let Some(target_if) = target else {
            if let Some(l) = &lease {
                if actual == l.applied {
                    actual = Self::apply(controller, &l.previous).await?;
                }
            }
            self.store.save_lease(None)?;
            self.store.status("restored", Some(actual), None, None);
            self.restored = true;
            return Ok(());
        };

        self.restored = false;
        if actual != target_if {
            let previous = match &lease {
                Some(l) if actual == l.applied => l.previous.clone(),
                _ => actual.clone(),
            };
            let next = Lease {
                previous,
                applied: target_if.to_string(),
                core_path: controller.core_path().map(str::to_string),
            };
            if lease.as_ref() != Some(&next) {
                self.store.save_lease(Some(&next))?;
            }
            actual = Self::apply(controller, target_if).await?;
        }
        self.store.status("station", Some(actual), station_id, None);
        Ok(())
    }

    async fn apply<C: ControllerApi>(controller: &mut C, value: &str) -> Result<String, ControllerError> {
        controller.set_interface(value).await?;
        if controller.get_interface().await? != value {
            return Err(ControllerError::UnconfirmedChange);
        }
        Ok(value.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeController {
        iface: String,
    }

    impl ControllerApi for FakeController {
        async fn get_interface(&mut self) -> Result<String, ControllerError> {
            Ok(self.iface.clone())
        }
        async fn set_interface(&mut self, name: &str) -> Result<(), ControllerError> {
            self.iface = name.to_string();
            Ok(())
        }
    }

    #[tokio::test]
    async fn switches_to_station_and_restores_previous() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let _ = std::fs::create_dir_all(&base);
        let tmp = tempfile::Builder::new().prefix("ctrl1-").tempdir_in(&base).unwrap();
        let store = LinkStore::new(tmp.path(), "lease.json", "status.json");
        let mut rec = EgressReconciler::new(store);
        let mut ctrl = FakeController {
            iface: "Wi-Fi".into(),
        };

        let id = Uuid::new_v4();
        rec.reconcile(&mut ctrl, Some(id), Some("windrop"))
            .await
            .unwrap();
        assert_eq!(ctrl.iface, "windrop");

        // Disconnect restores original interface
        rec.reconcile(&mut ctrl, None, None).await.unwrap();
        assert_eq!(ctrl.iface, "Wi-Fi");
    }

    #[tokio::test]
    async fn respects_manual_user_override_on_restore() {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let _ = std::fs::create_dir_all(&base);
        let tmp = tempfile::Builder::new().prefix("ctrl2-").tempdir_in(&base).unwrap();
        let store = LinkStore::new(tmp.path(), "lease.json", "status.json");
        let mut rec = EgressReconciler::new(store);
        let mut ctrl = FakeController {
            iface: "Wi-Fi".into(),
        };

        rec.reconcile(&mut ctrl, Some(Uuid::new_v4()), Some("windrop"))
            .await
            .unwrap();
        // User manually changes Clash egress to Ethernet
        ctrl.iface = "Ethernet".into();
        rec.reconcile(&mut ctrl, None, None).await.unwrap();
        assert_eq!(ctrl.iface, "Ethernet");
    }
}
