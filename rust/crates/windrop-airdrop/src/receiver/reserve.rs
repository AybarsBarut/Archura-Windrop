// SPDX-License-Identifier: GPL-2.0-only
//! Reserve after local consent and before acknowledging an offer. The lease
//! moves to the upload worker, or drops on cancel, disconnect or expiry.
use super::{upload_slots, Budget, UploadFail};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use tokio::sync::OwnedSemaphorePermit;

fn ledger() -> &'static Mutex<HashMap<PathBuf, u64>> {
    static RESERVED: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();
    RESERVED.get_or_init(Default::default)
}

pub(crate) struct Lease {
    _slot: OwnedSemaphorePermit,
    _memory: tokio::sync::SemaphorePermit<'static>,
    dest: PathBuf,
    bytes: u64,
}

fn charge(limit: u64, others: u64, requested: Option<u64>) -> Result<u64, UploadFail> {
    let remaining = limit.saturating_sub(others);
    let bytes = requested.unwrap_or(16 * 1024 * 1024).max(1);
    if remaining < bytes {
        return Err(UploadFail::Http(413, "insufficient unreserved receive space".into()));
    }
    Ok(bytes)
}

impl Lease {
    pub(super) fn acquire(dest: &Path, percent: u64, total: Option<u64>) -> Result<Self, UploadFail> {
        let slot = upload_slots().clone().try_acquire_owned()
            .map_err(|_| UploadFail::Http(503, "too many uploads in progress".into()))?;
        let memory = crate::control::memory().try_acquire_many(12)
            .map_err(|_| UploadFail::Http(503, "receive buffers busy".into()))?;
        let mut lease = Self {
            _memory: memory,
            _slot: slot, dest: dest.canonicalize().unwrap_or_else(|_| dest.to_owned()), bytes: 0,
        };
        lease.refresh(percent, total)?;
        Ok(lease)
    }

    pub(super) fn path(&self) -> &Path { &self.dest }

    pub(super) fn refresh(&mut self, percent: u64, total: Option<u64>) -> Result<Budget, UploadFail> {
        let mut budget = Budget::new(&self.dest, percent)?;
        let mut guard = ledger().lock().unwrap_or_else(|e| e.into_inner());
        let others = guard.get(&self.dest).copied().unwrap_or_default().saturating_sub(self.bytes);
        let wanted = match (total, self.bytes) {
            (Some(n), held) => Some(n.max(held)),
            (None, 0) => None,
            (None, held) => Some(held),
        };
        self.bytes = charge(budget.byte_limit, others, wanted)?;
        guard.insert(self.dest.clone(), others + self.bytes);
        budget.byte_limit -= others;
        Ok(budget)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut guard = ledger().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(held) = guard.get_mut(&self.dest) {
            *held = held.saturating_sub(self.bytes);
            if *held == 0 { guard.remove(&self.dest); }
        }
    }
}

#[cfg(test)]
#[test]
fn reservations_do_not_overcommit_or_wrap() {
    assert!(charge(100, 90, Some(11)).is_err());
    assert_eq!(charge(100, 90, Some(10)).ok(), Some(10));
    assert!(charge(100, u64::MAX, Some(1)).is_err());
}
