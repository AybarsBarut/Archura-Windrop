// SPDX-License-Identifier: GPL-2.0-only
//! Mirror App.KeepAppleIdFresh; never spawn a second identity writer.
use super::{Desktop, Duration, Value};
use windrop_core::appleid::AppleIdentity;
use std::{path::Path, time::Instant};

const FIRST: Duration = Duration::from_secs(120);
const PENDING: Duration = Duration::from_secs(900);
const NORMAL: Duration = Duration::from_secs(43200);

pub(super) struct Renewal {
    due: Option<Instant>,
    pub reload: bool,
}
impl Renewal {
    pub fn new(now: Instant) -> Self {
        Self {
            due: Some(now + FIRST),
            reload: false,
        }
    }
    pub fn start(&mut self, now: Instant, enabled: bool, source: &Path) -> bool {
        if !self.due.is_some_and(|deadline| deadline <= now) {
            return false;
        }
        if !enabled || AppleIdentity::source(source) != "appleid" {
            self.due = Some(now + NORMAL);
            return false;
        }
        self.due = None;
        true
    }
    pub fn finish(&mut self, now: Instant, enabled: bool, path: &Path, changed: bool) {
        self.reload |= changed && enabled;
        if self.due.is_none() {
            let pending = enabled
                && AppleIdentity::source(path) == "appleid"
                && !AppleIdentity::present(path);
            self.due = Some(now + if pending { PENDING } else { NORMAL });
        }
    }
    pub fn retry(&mut self, now: Instant) {
        self.due = Some(now + FIRST)
    }
}

pub(super) async fn refresh(d: &Desktop, path: &Path) -> bool {
    let before = AppleIdentity::certificate_until_epoch(path);
    let result = tokio::time::timeout(
        Duration::from_secs(180),
        d.account_action("appleid_auto_refresh", &Value::Null),
    )
    .await;
    matches!(result, Ok(Ok(_)))
        && AppleIdentity::present(path)
        && AppleIdentity::certificate_until_epoch(path) != before
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_handles_pending_busy_imported_and_disabled() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let id = path.join("identity");
        std::fs::create_dir(&id).unwrap();
        let write = |s: &str| std::fs::write(id.join("source.txt"), s).unwrap();
        write("\u{feff}appleid\r\n");
        let now = Instant::now();
        let mut r = Renewal::new(now);
        assert!(!r.start(now + Duration::from_secs(119), true, path));
        let first = now + FIRST;
        assert!(r.start(first, true, path));
        assert!(!r.start(first + NORMAL, true, path));
        r.finish(first, true, path, false);
        assert_eq!(r.due, Some(first + PENDING));
        assert!(!r.reload);
        for name in ["key.pk8.der", "certificate.der", "validation_record.cms"] {
            std::fs::write(id.join(name), b"fixture").unwrap();
        }
        let next = first + PENDING;
        assert!(r.start(next, true, path));
        r.finish(next, true, path, true);
        assert!(r.reload);
        assert_eq!(r.due, Some(next + NORMAL));
        assert!(!r.start(next + NORMAL, false, path));
        write("mac");
        assert!(!r.start(next + NORMAL * 2, true, path));
        write("appleid");
        let login = next + NORMAL * 2;
        r.retry(login);
        assert!(r.start(login + FIRST, true, path));
    }
}
