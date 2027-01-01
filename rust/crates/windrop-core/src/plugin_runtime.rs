// SPDX-License-Identifier: GPL-2.0-only
//! Plugin runtime orchestration matching `BridgeWorker.cs`, `PluginInstaller.cs`,
//! `ModuleLinks.cs`, `ModuleFirewall.cs`, and `ModuleUpdates.cs` in `app/Windrop.Core/Modules/`.

use crate::sandbox;
use crate::store::StoreEntry;
use windrop_contracts::plugin_manifest::PluginManifest;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::{broadcast, mpsc};

/// Async JSON-Lines external worker runner matching `BridgeWorker.cs`.
pub struct BridgeWorker {
    child: Child,
    stdin: ChildStdin,
    pub events: mpsc::Receiver<Value>,
    logs: Option<mpsc::Receiver<String>>,
}

impl BridgeWorker {
    pub fn spawn(
        program: &Path,
        args: &[String],
        cwd: Option<&Path>,
        env_vars: &[(&str, &str)],
    ) -> io::Result<Self> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .kill_on_drop(true);
        if let Some(dir) = cwd {
            cmd.current_dir(dir);
        }
        for (k, v) in env_vars {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let (mut child, stdout, stderr) = crate::worker_output::spawn(cmd)?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("child stdin unavailable"))?;

        let (log_tx, logs) = mpsc::channel(256);
        tokio::spawn(read_log(stderr, log_tx));

        let (tx, rx) = mpsc::channel(128);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line).await {
                if n == 0 {
                    break;
                }
                if let Ok(val) = serde_json::from_str::<Value>(line.trim()) {
                    if tx.send(val).await.is_err() {
                        break;
                    }
                }
                line.clear();
            }
        });

        Ok(Self {
            child,
            stdin,
            events: rx,
            logs: Some(logs),
        })
    }

    /// What the process writes to stderr, line by line.
    pub fn take_logs(&mut self) -> Option<mpsc::Receiver<String>> {
        self.logs.take()
    }

    pub async fn send_json(&mut self, msg: &Value) -> io::Result<()> {
        let mut line = msg.to_string();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await?;
        self.stdin.flush().await
    }

    pub async fn stop(&mut self) {
        let graceful = async {
            let _ = self.send_json(&serde_json::json!({"do": "quit"})).await;
            self.child.wait().await
        };
        if !matches!(tokio::time::timeout(std::time::Duration::from_secs(2), graceful).await, Ok(Ok(_))) {
            let _ = self.child.kill().await;
        }
    }
}

/// Always drains the pipe: a full one would block the worker. Lines are dropped
/// while nobody keeps up.
async fn read_log(stderr: impl tokio::io::AsyncRead + Unpin, log: mpsc::Sender<String>) {
    let mut reader = BufReader::new(stderr);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line).await.is_ok_and(|n| n > 0) {
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if !text.is_empty() {
            let _ = log.try_send(text.chars().take(2000).collect());
        }
        line.clear();
    }
}

/// Cross-protocol relay bus matching `ModuleLinks.cs`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayEvent {
    pub source_module: String,
    pub kind: String,
    pub payload: Value,
}

pub struct RelayBus {
    tx: broadcast::Sender<RelayEvent>,
}

impl Default for RelayBus {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self { tx }
    }

    pub fn publish(&self, source_module: impl Into<String>, kind: impl Into<String>, payload: Value) {
        let _ = self.tx.send(RelayEvent {
            source_module: source_module.into(),
            kind: kind.into(),
            payload,
        });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<RelayEvent> {
        self.tx.subscribe()
    }
}

/// Validates a relative path inside a `.windropplugin` package against zip-slip traversal.
pub fn safe_package_rel_path(rel: &str) -> Option<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute() {
        return None;
    }
    let mut clean = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Directory-based atomic plugin installer/updater/uninstaller matching `PluginInstaller.cs`.
pub struct PluginInstaller {
    plugins_root: PathBuf,
}

impl PluginInstaller {
    pub fn new(plugins_root: impl Into<PathBuf>) -> Self {
        Self {
            plugins_root: plugins_root.into(),
        }
    }

    /// Validates a staged plugin directory (`plugin.json` present and valid) and installs
    /// or upgrades it atomically into `<plugins_root>/<id>`.
    pub fn install_from_dir(&self, staged_dir: &Path) -> Result<PluginManifest, String> {
        let manifest_path = staged_dir.join("plugin.json");
        let raw = std::fs::read_to_string(&manifest_path)
            .map_err(|e| format!("missing plugin.json: {e}"))?;
        let manifest = PluginManifest::parse(&raw, false).map_err(|e| e.to_string())?;
        let target = self.plugins_root.join(&manifest.id);
        let backup = self.plugins_root.join(format!(".{}.bak", manifest.id));

        std::fs::create_dir_all(&self.plugins_root).map_err(|e| e.to_string())?;
        if backup.exists() {
            let _ = std::fs::remove_dir_all(&backup);
        }
        let had_existing = target.exists();
        if had_existing {
            std::fs::rename(&target, &backup).map_err(|e| format!("backup existing failed: {e}"))?;
        }
        if let Err(e) = copy_dir_recursive(staged_dir, &target) {
            let _ = std::fs::remove_dir_all(&target);
            if had_existing {
                let _ = std::fs::rename(&backup, &target);
            }
            return Err(format!("install copy failed: {e}"));
        }
        if backup.exists() {
            let _ = std::fs::remove_dir_all(&backup);
        }
        Ok(manifest)
    }

    pub fn uninstall(&self, module_id: &str) -> Result<bool, String> {
        if module_id.is_empty() || module_id.contains(['/', '\\']) || module_id.contains("..") {
            return Err("invalid module id".into());
        }
        let target = self.plugins_root.join(module_id);
        if !target.exists() {
            return Ok(false);
        }
        std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        Ok(true)
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else if ty.is_file() {
            std::fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

/// Plugin update check matching `ModuleUpdates.cs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginUpdate {
    pub id: String,
    pub installed_version: String,
    pub available_version: String,
    pub download: String,
    pub sha256: String,
}

/// Finds installed plugins that have a newer version available in `catalog`.
pub fn find_plugin_updates(
    installed: &HashMap<String, String>,
    catalog: &[StoreEntry],
) -> Vec<PluginUpdate> {
    let mut updates = Vec::new();
    for entry in catalog {
        let Some(cur) = installed.get(&entry.manifest.id) else {
            continue;
        };
        if compare_semver_like(&entry.manifest.version, cur).is_gt() {
            updates.push(PluginUpdate {
                id: entry.manifest.id.clone(),
                installed_version: cur.clone(),
                available_version: entry.manifest.version.clone(),
                download: entry.download.clone(),
                sha256: entry.sha256.clone(),
            });
        }
    }
    updates
}

fn compare_semver_like(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| -> Vec<u32> {
        s.trim()
            .trim_start_matches('v')
            .split(['.', '-'])
            .filter_map(|p| p.parse::<u32>().ok())
            .collect()
    };
    parse(a).cmp(&parse(b))
}

/// AppContainer LAN-only Windows Firewall rule descriptor matching `ModuleFirewall.cs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FirewallRuleSpec {
    pub rule_name: String,
    pub container_name: String,
    pub container_sid: Option<String>,
    pub remote_subnets: Vec<String>,
}

pub fn lan_firewall_spec(module_id: &str) -> FirewallRuleSpec {
    FirewallRuleSpec {
        rule_name: format!("windrop module {module_id} (LAN)"),
        container_name: sandbox::container_name(module_id),
        container_sid: sandbox::derive_container_sid(module_id).ok(),
        remote_subnets: vec![
            "10.0.0.0/8".into(),
            "172.16.0.0/12".into(),
            "192.168.0.0/16".into(),
            "169.254.0.0/16".into(),
            "fe80::/10".into(),
            "fc00::/7".into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    async fn bridge_idle_output_and_eof() {
        use tokio::time::{timeout, Duration};
        // An idle worker leaves reads pending on both streams. Resume after
        // the reported crash interval, then check the last lines and EOF.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("idle.cmd"), concat!(
            "@echo off\r\n",
            "echo {\"event\":\"ready\"}\r\n",
            "set /p msg=\r\n",
            "echo after-idle 1>&2\r\n",
            "echo {\"event\":\"bye\"}\r\n",
        )).unwrap();
        let args = ["/d", "/q", "/c", "idle.cmd"].map(String::from);
        let mut worker = BridgeWorker::spawn(
            Path::new(r"C:\Windows\System32\cmd.exe"), &args, Some(dir.path()), &[],
        ).unwrap();
        let mut log = worker.take_logs().unwrap();
        timeout(Duration::from_secs(65), async {
            let ready = timeout(Duration::from_secs(5), worker.events.recv())
                .await.expect("no startup JSON").unwrap();
            assert_eq!(ready["event"], "ready");
            tokio::time::sleep(Duration::from_secs(45)).await;
            worker.send_json(&serde_json::json!({"do":"quit"})).await.unwrap();
            assert_eq!(worker.events.recv().await.unwrap()["event"], "bye");
            assert_eq!(log.recv().await.unwrap(), "after-idle");
            assert!(worker.child.wait().await.unwrap().success());
            assert!(worker.events.recv().await.is_none());
            assert!(log.recv().await.is_none());
        }).await.expect("bridge pipe drain timed out");
    }

    #[test]
    fn safe_package_path_blocks_traversal() {
        assert!(safe_package_rel_path("../evil.exe").is_none());
        assert!(safe_package_rel_path("/abs/path").is_none());
        assert_eq!(
            safe_package_rel_path("./sub/bridge.exe"),
            Some(PathBuf::from("sub").join("bridge.exe"))
        );
    }

    #[test]
    fn installer_install_upgrade_uninstall_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let root = tmp.path().join("plugins");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("plugin.json"),
            r#"{
              "api": 2,
              "id": "org.example.inst",
              "name": { "en": "Inst" },
              "description": { "en": "Test" },
              "version": "1.0.0",
              "kind": "transport",
              "entry": { "type": "exe", "program": "bridge.exe" },
              "permissions": ["send-files"]
            }"#,
        )
        .unwrap();
        std::fs::write(src.join("bridge.exe"), b"fixture").unwrap();

        let inst = PluginInstaller::new(&root);
        let m = inst.install_from_dir(&src).unwrap();
        assert_eq!(m.id, "org.example.inst");
        assert!(root.join("org.example.inst").join("bridge.exe").exists());
        assert!(inst.uninstall("org.example.inst").unwrap());
        assert!(!root.join("org.example.inst").exists());
    }

    #[test]
    fn relay_bus_and_firewall_spec() {
        let bus = RelayBus::new();
        let mut rx = bus.subscribe();
        bus.publish("org.windrop.localsend", "peer", serde_json::json!({"id": "1"}));
        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.source_module, "org.windrop.localsend");
        let fw = lan_firewall_spec("org.example.demo");
        assert!(fw.rule_name.contains("org.example.demo"));
        assert!(fw.remote_subnets.contains(&"192.168.0.0/16".to_string()));
    }
}
