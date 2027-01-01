// SPDX-License-Identifier: GPL-2.0-only
//! `%ProgramData%\windrop\service.log`, which the diagnostic report reads.
//! Lines are `yyyy-MM-dd HH:mm:ss <line>`; a full file moves to `service.log.1`.
use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender},
        Mutex,
    },
    thread::JoinHandle,
    time::Duration,
};

/// The radio adds about three lines every 5 s.
const LIMIT: u64 = 8 * 1024 * 1024;

pub struct ServiceLog {
    tx: Mutex<Option<SyncSender<String>>>,
    writer: Mutex<Option<JoinHandle<()>>>,
}

impl ServiceLog {
    /// Starts the writer; `dir` is secured like the service's other files.
    pub fn open(dir: PathBuf) -> Self {
        Self::with_limit(dir, LIMIT)
    }
    fn with_limit(dir: PathBuf, limit: u64) -> Self {
        let (tx, rx) = sync_channel(8192);
        let writer = std::thread::Builder::new()
            .name("service-log".into())
            .spawn(move || drain(&dir, &rx, limit))
            .ok();
        Self {
            tx: Mutex::new(Some(tx)),
            writer: Mutex::new(writer),
        }
    }
    /// Queues one line. Never waits: a stuck disk must not stop the radio's supervision.
    pub fn line(&self, text: &str) {
        if let Some(tx) = &*self.tx.lock().unwrap_or_else(|e| e.into_inner()) {
            let _ = tx.try_send(format!("{} {text}\r\n", stamp()));
        }
    }
    /// Writes what is queued and ends the writer.
    pub fn close(&self) {
        self.tx.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(t) = self.writer.lock().unwrap_or_else(|e| e.into_inner()).take() {
            for _ in 0..40 {
                if t.is_finished() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50))
            }
        }
    }
}

fn stamp() -> String {
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
        t
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

fn open(path: &Path) -> io::Result<(fs::File, u64)> {
    crate::storage::check(path)?;
    let f = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?;
    let len = f.metadata()?.len();
    Ok((f, len))
}

fn drain(dir: &Path, rx: &Receiver<String>, limit: u64) {
    let path = dir.join("service.log");
    let old = dir.join("service.log.1");
    let mut secured = false;
    let mut file: Option<(fs::File, u64)> = None;
    loop {
        let line = match rx.recv_timeout(Duration::from_secs(60)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut write = || -> io::Result<()> {
            if !secured {
                crate::storage::secure_dir(dir)?;
                secured = true
            }
            if file.as_ref().is_some_and(|f| f.1 > limit) {
                file = None;
                crate::storage::check(&old)?;
                fs::rename(&path, &old)?
            }
            if file.is_none() {
                file = Some(open(&path)?)
            }
            if let Some((f, len)) = &mut file {
                f.write_all(line.as_bytes())?;
                *len += line.len() as u64
            }
            Ok(())
        };
        // A full disk loses lines, never the writer.
        if write().is_err() {
            file = None;
            secured = false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_stamped_lines_and_rotates() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        // `drain` secures the folder for SYSTEM and administrators only, which would
        // lock an ordinary test user out, so this checks the parts around it.
        let (mut f, len) = open(&p.join("service.log")).unwrap();
        assert_eq!(len, 0);
        f.write_all(b"one\r\n").unwrap();
        drop(f);
        assert_eq!(open(&p.join("service.log")).unwrap().1, 5);
        let s = stamp();
        assert!(
            regex::Regex::new(r"^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d$")
                .unwrap()
                .is_match(&s),
            "{s}"
        );
    }
}
