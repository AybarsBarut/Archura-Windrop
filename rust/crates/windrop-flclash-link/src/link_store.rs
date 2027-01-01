// SPDX-License-Identifier: GPL-2.0-only
//! Persistent lease and status storage for `windrop-flclash-link` (`%LocalAppData%\windrop\flclash-link`).

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lease {
    pub previous: String,
    pub applied: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkStatus {
    pub phase: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub station_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub struct LinkStore {
    dir: PathBuf,
    lease_file: String,
    status_file: String,
    last: Option<LinkStatus>,
}

impl LinkStore {
    pub fn default_directory() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("windrop").join("flclash-link")
    }

    pub fn new(dir: impl Into<PathBuf>, lease_file: &str, status_file: &str) -> Self {
        Self {
            dir: dir.into(),
            lease_file: lease_file.to_string(),
            status_file: status_file.to_string(),
            last: None,
        }
    }

    fn lease_path(&self) -> PathBuf {
        self.dir.join(&self.lease_file)
    }

    pub fn read_lease(&self) -> io::Result<Option<Lease>> {
        let path = self.lease_path();
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)?;
        let lease: Lease = serde_json::from_str(&text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(Some(lease))
    }

    pub fn save_lease(&self, lease: Option<&Lease>) -> io::Result<()> {
        let path = self.lease_path();
        match lease {
            None => {
                if path.exists() {
                    std::fs::remove_file(&path)?;
                }
                Ok(())
            }
            Some(l) => write_atomic(&self.dir, &path, l),
        }
    }

    pub fn status(
        &mut self,
        phase: &str,
        interface_name: Option<String>,
        station_id: Option<Uuid>,
        detail: Option<String>,
    ) {
        let next = LinkStatus {
            phase: phase.to_string(),
            interface_name,
            station_id,
            detail,
        };
        if self.last.as_ref() == Some(&next) {
            return;
        }
        let payload = serde_json::json!({
            "phase": next.phase,
            "interfaceName": next.interface_name,
            "stationId": next.station_id,
            "detail": next.detail,
        });
        let path = self.dir.join(&self.status_file);
        let _ = write_atomic(&self.dir, &path, &payload);
        self.last = Some(next);
    }
}

fn write_atomic<T: Serialize>(dir: &Path, path: &Path, value: &T) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    let json = serde_json::to_string(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn test_tempdir(prefix: &str) -> tempfile::TempDir {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("test-tmp");
        let _ = std::fs::create_dir_all(&base);
        tempfile::Builder::new().prefix(prefix).tempdir_in(base).unwrap()
    }

    #[test]
    fn lease_round_trip_and_clear() {
        let tmp = test_tempdir("lease-");
        let mut store = LinkStore::new(tmp.path(), "lease.json", "status.json");
        assert_eq!(store.read_lease().unwrap(), None);
        let lease = Lease {
            previous: "Ethernet".into(),
            applied: "windrop".into(),
            core_path: Some("C:\\FlClash\\FlClashCore.exe".into()),
        };
        store.save_lease(Some(&lease)).unwrap();
        assert_eq!(store.read_lease().unwrap(), Some(lease));
        store.status("station", Some("windrop".into()), None, None);
        assert!(tmp.path().join("status.json").exists());
        store.save_lease(None).unwrap();
        assert_eq!(store.read_lease().unwrap(), None);
    }
}
