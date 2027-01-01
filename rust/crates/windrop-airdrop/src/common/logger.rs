// SPDX-License-Identifier: GPL-2.0-only
//! A small logger to standard error, "YYYY-MM-DD HH:MM:SS,mmm LEVEL message"
//! in local time as engine.py logged, which the client keeps in engine.log.
use log::{Level, LevelFilter, Metadata, Record};
use std::io::Write;

enum Entry { Line(String), Flush(std::sync::mpsc::SyncSender<()>) }
struct Stderr;
static QUEUE: std::sync::OnceLock<std::sync::mpsc::SyncSender<Entry>> = std::sync::OnceLock::new();

impl log::Log for Stderr {
    fn enabled(&self, _: &Metadata) -> bool {
        true
    }
    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let level = match record.level() {
            Level::Error => "ERROR",
            Level::Warn => "WARNING",
            Level::Info => "INFO",
            Level::Debug | Level::Trace => "DEBUG",
        };
        // Python logging's own layout (engine.py): report.ps1 reads the date.
        let (y, mo, d, h, mi, s, ms) = local_now();
        let line = format!(
            "{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02},{ms:03} {level} {}\n",
            record.args()
        );
        if let Some(tx) = QUEUE.get() {
            if record.level() <= Level::Warn {
                let _ = tx.send(Entry::Line(line));
            } else {
                let _ = tx.try_send(Entry::Line(line));
            }
        } else {
            let _ = std::io::stderr().lock().write_all(line.as_bytes());
        }
    }
    fn flush(&self) {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        if let Some(q) = QUEUE.get() {
            if q.try_send(Entry::Flush(tx)).is_ok() {
                let _ = rx.recv_timeout(std::time::Duration::from_millis(500));
            }
        }
    }
}

pub fn init(trace: bool) {
    if log::set_logger(&Stderr).is_err() { return; }
    let (tx, rx) = std::sync::mpsc::sync_channel(256);
    if std::thread::Builder::new().name("airdrop-log".into()).spawn(move || {
        let mut sink = std::io::stderr();
        while let Ok(item) = rx.recv() {
            match item {
                Entry::Line(s) => { let _ = sink.write_all(s.as_bytes()); }
                Entry::Flush(done) => { let _ = sink.flush(); let _ = done.send(()); }
            }
        }
    }).is_ok() { let _ = QUEUE.set(tx); }
    log::set_max_level(if trace { LevelFilter::Debug } else { LevelFilter::Info });
}

/// Local wall-clock time: year, month, day, hour, minute, second, millisecond.
#[cfg(windows)]
fn local_now() -> (u16, u16, u16, u16, u16, u16, u16) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds)
}

#[cfg(unix)]
fn local_now() -> (u16, u16, u16, u16, u16, u16, u16) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = now.as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    (
        (tm.tm_year + 1900) as u16,
        (tm.tm_mon + 1) as u16,
        tm.tm_mday as u16,
        tm.tm_hour as u16,
        tm.tm_min as u16,
        tm.tm_sec as u16,
        now.subsec_millis() as u16,
    )
}
