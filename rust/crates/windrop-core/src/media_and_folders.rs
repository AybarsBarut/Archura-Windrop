// SPDX-License-Identifier: GPL-2.0-only
//! Media classification, receive folder routing, quick-mode selection state machine,
//! Mark-of-the-Web download tagging, file timestamp preservation, received text
//! extraction, and preflight send validation.
//!
//! Mirrors:
//! - `app/Windrop.Core/Settings/MediaTypes.cs`
//! - `app/Windrop.Core/Settings/ReceiveFolders.cs`
//! - `app/Windrop.Core/Settings/QuickModeSelection.cs`
//! - `app/Windrop.Core/Transfers/DownloadMarker.cs`
//! - `app/Windrop.Core/Transfers/FileTimestamps.cs`
//! - `app/Windrop.Core/Transfers/ReceivedText.cs`
//! - `app/Windrop.Core/Transfers/SendRules.cs`

use crate::history::TransferHistory;
use crate::transfers::{is_sendable_url, sanitize_incoming_name};
#[cfg(test)]
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(test)]
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;

// ---------------------------------------------------------------------------
// MediaTypes & ThemeFormat (MediaTypes.cs)
// ---------------------------------------------------------------------------

/// Shared theme package format limits used by StoreCatalog and Theme.
pub struct ThemeFormat;

impl ThemeFormat {
    pub const MAX_ZIP_PACK_BYTES: usize = 16 * 1024 * 1024;
    pub const FILE_EXTENSION: &'static str = ".windroptheme";
    pub const ALT_FILE_EXTENSION: &'static str = ".windroptheme.json";
}

pub use windrop_transfer::{
    media::{MediaCategory, MediaTypes},
    store::DownloadMarker,
    time::{FileTimestampSet, FileTimestamps},
};
use windrop_transfer::store::is_reparse_point;

// ---------------------------------------------------------------------------
// ReceiveFolders (ReceiveFolders.cs + per-device / per-category routing)
// ---------------------------------------------------------------------------

/// Default receive folder resolution matching `ReceiveFolders.cs`.
pub struct ReceiveFolders;

impl ReceiveFolders {
    /// Legacy default (`%USERPROFILE%\Downloads\windrop`).
    pub fn legacy_default() -> PathBuf {
        env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(|base| PathBuf::from(base).join("Downloads").join("windrop"))
            .unwrap_or_else(|| PathBuf::from("Downloads").join("windrop"))
    }

    /// Current default receive folder: follows the Windows Known Folder
    /// `FOLDERID_Downloads` (even if redirected and not yet created), falling
    /// back to [`Self::legacy_default`].
    pub fn default_folder() -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(downloads) = windows_downloads_known_folder() {
                return downloads.join("windrop");
            }
        }
        Self::legacy_default()
    }

    /// Resolves the effective receive folder given an optional persisted
    /// `SaveFolder` / `CustomSaveFolder`. When unset, blank, or equal to the
    /// legacy default, follows [`Self::default_folder`].
    pub fn resolve_effective(custom_save_folder: Option<&str>) -> PathBuf {
        match custom_save_folder.map(str::trim).filter(|s| !s.is_empty()) {
            None => Self::default_folder(),
            Some(chosen) => {
                let legacy = Self::legacy_default();
                if same_folder_path(Path::new(chosen), &legacy) {
                    Self::default_folder()
                } else {
                    PathBuf::from(chosen)
                }
            }
        }
    }
}

fn same_folder_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = p
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_string();
        #[cfg(windows)]
        {
            s.to_lowercase()
        }
        #[cfg(not(windows))]
        {
            s
        }
    };
    norm(a) == norm(b)
}

/// Optional per-device / per-category receive folder router built on top of
/// [`ReceiveFolders`].
#[derive(Debug, Clone, Default)]
pub struct ReceiveFolderRouter {
    /// Fallback root folder; when empty, falls back to [`ReceiveFolders::default_folder`].
    pub base_folder: PathBuf,
    /// Explicit per-device folder overrides (matched case-insensitively).
    pub per_device: HashMap<String, PathBuf>,
    /// Explicit per-media-category folder overrides.
    pub per_category: HashMap<MediaCategory, PathBuf>,
    /// When true and no explicit device override exists, nest under `<root>/<sanitized_device>`.
    pub group_by_device: bool,
    /// When true and no explicit category override exists, nest under `<root>/<category>`.
    pub group_by_category: bool,
}

impl ReceiveFolderRouter {
    pub fn new(base_folder: impl Into<PathBuf>) -> Self {
        Self {
            base_folder: base_folder.into(),
            ..Self::default()
        }
    }

    pub fn set_device_folder(&mut self, device_name: &str, folder: impl Into<PathBuf>) {
        self.per_device
            .insert(device_name.trim().to_lowercase(), folder.into());
    }

    pub fn set_category_folder(&mut self, category: MediaCategory, folder: impl Into<PathBuf>) {
        self.per_category.insert(category, folder.into());
    }

    /// Resolves the target directory for an incoming file from an optional sender device.
    ///
    /// Priority:
    /// 1. Explicit `per_device` folder override
    /// 2. Explicit `per_category` folder override
    /// 3. Fallback `base_folder` (or [`ReceiveFolders::default_folder`] if unset),
    ///    optionally nested by sanitized device name and/or media category.
    pub fn resolve_for(&self, file_name: &str, device_name: Option<&str>) -> PathBuf {
        let category = MediaTypes::classify(file_name);

        if let Some(dev) = device_name.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(explicit) = self.per_device.get(&dev.to_lowercase()) {
                return explicit.clone();
            }
        }

        if let Some(explicit) = self.per_category.get(&category) {
            return explicit.clone();
        }

        let mut target = if self.base_folder.as_os_str().is_empty() {
            ReceiveFolders::default_folder()
        } else {
            self.base_folder.clone()
        };

        if self.group_by_device {
            if let Some(dev) = device_name.map(str::trim).filter(|s| !s.is_empty()) {
                let safe_dev = sanitize_incoming_name(dev);
                target = target.join(safe_dev);
            }
        }
        if self.group_by_category {
            target = target.join(category.default_subfolder());
        }
        target
    }
}

#[cfg(windows)]
fn windows_downloads_known_folder() -> Option<PathBuf> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_EXPAND_SZ, REG_SZ,
    };

    // Read HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders
    // value `{374DE290-123F-4565-9164-39C4925E467B}` (FOLDERID_Downloads) without statically
    // linking shell32.dll / ole32.dll so headless/service processes stay free of user32.dll.
    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    let subkey = to_wide(r"Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders");
    let value_name = to_wide("{374DE290-123F-4565-9164-39C4925E467B}");
    let mut hkey: HKEY = ptr::null_mut();
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if status != 0 {
        return None;
    }
    struct KeyGuard(HKEY);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
    let _guard = KeyGuard(hkey);

    let mut reg_type = 0u32;
    let mut size = 0u32;
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            ptr::null(),
            &mut reg_type,
            ptr::null_mut(),
            &mut size,
        )
    };
    if status != 0 || size == 0 || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            ptr::null(),
            &mut reg_type,
            buf.as_mut_ptr(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let byte_len = (size as usize).min(buf.len()) & !1;
    let u16s: Vec<u16> = buf[..byte_len]
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
    let raw = String::from_utf16_lossy(&u16s[..end]);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let expanded = expand_percent_env_vars(trimmed);
    if expanded.trim().is_empty() {
        None
    } else {
        Some(PathBuf::from(expanded))
    }
}

#[cfg(windows)]
fn expand_percent_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty() {
                if let Ok(val) = std::env::var(var_name) {
                    out.push_str(&val);
                } else {
                    out.push('%');
                    out.push_str(var_name);
                    out.push('%');
                }
            } else {
                out.push('%');
            }
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// QuickModeSelection (QuickModeSelection.cs)
// ---------------------------------------------------------------------------

pub type SendModeFn =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;
pub type RequestStatusFn = Arc<dyn Fn() + Send + Sync>;
pub type ChangedCallback = Arc<dyn Fn() + Send + Sync>;

struct QuickModeInner {
    requested: Option<String>,
    error_key: Option<String>,
    sent: Option<String>,
    unconfirmed: Option<String>,
    receipt: Option<oneshot::Sender<bool>>,
    session: u64,
    running: bool,
    on_changed: Vec<ChangedCallback>,
}

/// Tracks quick-menu mode intent until a service snapshot confirms the setting.
///
/// Mirrors `app/Windrop.Core/Settings/QuickModeSelection.cs`:
/// - Rapid edits coalesce so intermediate modes are skipped once the in-flight
///   acknowledgement completes.
/// - Snapshots arriving before a write completes do not prematurely confirm it.
/// - Disconnect invalidates the session so stale in-flight completions are ignored.
#[derive(Clone)]
pub struct QuickModeSelection {
    inner: Arc<Mutex<QuickModeInner>>,
    send: SendModeFn,
    request_status: RequestStatusFn,
    confirm_timeout: Duration,
}

impl QuickModeSelection {
    pub const DEFAULT_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);

    pub fn new(send: SendModeFn, request_status: RequestStatusFn) -> Self {
        Self::with_timeout(send, request_status, Self::DEFAULT_CONFIRM_TIMEOUT)
    }

    pub fn with_timeout(
        send: SendModeFn,
        request_status: RequestStatusFn,
        confirm_timeout: Duration,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(QuickModeInner {
                requested: None,
                error_key: None,
                sent: None,
                unconfirmed: None,
                receipt: None,
                session: 0,
                running: false,
                on_changed: Vec::new(),
            })),
            send,
            request_status,
            confirm_timeout,
        }
    }

    pub fn requested(&self) -> Option<String> {
        self.inner.lock().unwrap().requested.clone()
    }

    pub fn error_key(&self) -> Option<String> {
        self.inner.lock().unwrap().error_key.clone()
    }

    pub fn on_changed(&self, callback: ChangedCallback) {
        self.inner.lock().unwrap().on_changed.push(callback);
    }

    fn notify_changed(&self) {
        let callbacks = self.inner.lock().unwrap().on_changed.clone();
        for cb in callbacks {
            cb();
        }
    }

    /// Requests a new mode. Starts the background apply loop if not already running.
    pub fn select(&self, mode: impl Into<String>) {
        let mode = mode.into();
        let spawn_session = {
            let mut st = self.inner.lock().unwrap();
            st.requested = Some(mode);
            st.error_key = None;
            st.unconfirmed = None;
            if st.running {
                None
            } else {
                st.running = true;
                Some(st.session)
            }
        };
        self.notify_changed();

        if let Some(session) = spawn_session {
            let this = self.clone();
            tokio::spawn(async move {
                this.apply(session).await;
            });
        }
    }

    /// Records a mode observed in a live service status snapshot.
    pub fn observe(&self, mode: &str) {
        let changed = {
            let mut st = self.inner.lock().unwrap();
            if st.sent.as_deref() == Some(mode) {
                if let Some(tx) = st.receipt.take() {
                    let _ = tx.send(true);
                }
            }
            if st.unconfirmed.as_deref() == Some(mode) {
                st.error_key = None;
                st.unconfirmed = None;
                true
            } else {
                false
            }
        };
        if changed {
            self.notify_changed();
        }
    }

    /// Invalidates any in-flight write on IPC disconnect.
    pub fn disconnected(&self) {
        {
            let mut st = self.inner.lock().unwrap();
            st.session = st.session.wrapping_add(1);
            st.running = false;
            if let Some(tx) = st.receipt.take() {
                let _ = tx.send(false);
            }
            st.sent = None;
            st.unconfirmed = None;
            st.error_key = if st.requested.is_some() {
                Some("mode.notSent".to_string())
            } else {
                None
            };
            st.requested = None;
        }
        self.notify_changed();
    }

    async fn apply(&self, session: u64) {
        loop {
            let target = {
                let mut st = self.inner.lock().unwrap();
                if st.session != session {
                    return;
                }
                match st.requested.clone() {
                    Some(t) => t,
                    None => {
                        st.running = false;
                        return;
                    }
                }
            };

            let written = (self.send)(target.clone()).await;

            let mut error: Option<&'static str> = None;
            let receipt_rx = {
                let mut st = self.inner.lock().unwrap();
                if st.session != session {
                    return;
                }
                if !written {
                    error = Some("mode.notSent");
                    None
                } else {
                    let (tx, rx) = oneshot::channel();
                    st.sent = Some(target.clone());
                    st.receipt = Some(tx);
                    Some(rx)
                }
            };

            if let Some(rx) = receipt_rx {
                // Ask on the same pipe for a fresh status snapshot even if an
                // automatic broadcast already arrived before the write completed.
                (self.request_status)();
                match tokio::time::timeout(self.confirm_timeout, rx).await {
                    Ok(Ok(_confirmed)) => {}
                    Ok(Err(_closed)) => {}
                    Err(_elapsed) => {
                        error = Some("mode.notConfirmed");
                    }
                }
            }

            let should_notify = {
                let mut st = self.inner.lock().unwrap();
                if st.session != session {
                    return;
                }
                st.sent = None;
                st.receipt = None;
                if st.requested.as_deref() != Some(target.as_str()) {
                    // A newer selection arrived while waiting; loop to send it.
                    continue;
                }
                st.requested = None;
                st.error_key = error.map(str::to_string);
                st.unconfirmed = if error == Some("mode.notConfirmed") {
                    Some(target)
                } else {
                    None
                };
                true
            };

            if should_notify {
                self.notify_changed();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// ReceivedText (ReceivedText.cs + URL/text classification & safe .txt naming)
// ---------------------------------------------------------------------------

/// Maximum cumulative byte budget for reading a batch of received text/note files.
pub const MAX_RECEIVED_TEXT_BYTES: usize = 8 * 1024 * 1024;

/// Classification of received plain text payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceivedTextKind {
    Url(String),
    Text(String),
}

/// Pure text / Apple Notes extraction and classification helpers matching `ReceivedText.cs`.
pub struct ReceivedText;

impl ReceivedText {
    /// Classifies received text as either a single sendable web URL or plain text.
    /// Returns `None` when the text is empty or whitespace-only.
    pub fn classify(raw: &str) -> Option<ReceivedTextKind> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if is_sendable_url(trimmed) {
            Some(ReceivedTextKind::Url(trimmed.to_string()))
        } else {
            Some(ReceivedTextKind::Text(raw.to_string()))
        }
    }

    /// Generates a safe `.txt` filename from received text (first non-empty line,
    /// falling back to `fallback_stem` or `"note"`).
    pub fn safe_txt_name(text: &str, fallback_stem: &str) -> String {
        let first_line = text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("");
        let seed = if first_line.is_empty() {
            let fb = fallback_stem.trim();
            if fb.is_empty() { "note" } else { fb }
        } else {
            first_line
        };
        let clipped: String = seed
            .chars()
            .take(64)
            .map(|ch| if ch == '/' || ch == '\\' { '_' } else { ch })
            .collect();
        let mut sanitized = sanitize_incoming_name(&clipped);
        if sanitized.len() >= 4 && sanitized[sanitized.len() - 4..].eq_ignore_ascii_case(".txt") {
            return sanitized;
        }
        sanitized.push_str(".txt");
        sanitized
    }

    /// Reads a batch of `.txt` / `.notesairdropdocument` files (up to
    /// [`MAX_RECEIVED_TEXT_BYTES`] total), returning `None` if any file is not a
    /// supported regular text/note file, is empty, contains NUL bytes, or fails to decode.
    pub fn try_read_batch<P: AsRef<Path>>(paths: &[P]) -> Option<String> {
        let mut contents = Vec::new();
        let mut remaining = MAX_RECEIVED_TEXT_BYTES;
        for path in paths {
            let text = Self::try_read_file(path.as_ref(), &mut remaining)?;
            contents.push(text);
        }
        if contents.is_empty() {
            return None;
        }
        #[cfg(windows)]
        let sep = "\r\n\r\n";
        #[cfg(not(windows))]
        let sep = "\n\n";
        Some(contents.join(sep))
    }

    fn try_read_file(path: &Path, remaining_bytes: &mut usize) -> Option<String> {
        let ext = path.extension().and_then(|e| e.to_str())?;
        let is_note = ext.eq_ignore_ascii_case("notesairdropdocument");
        if !is_note && !ext.eq_ignore_ascii_case("txt") {
            return None;
        }

        let meta = fs::symlink_metadata(path).ok()?;
        if meta.is_dir() || is_reparse_point(&meta) {
            return None;
        }

        let len = usize::try_from(meta.len()).ok()?;
        if len == 0 || len > *remaining_bytes {
            return None;
        }

        let bytes = fs::read(path).ok()?;
        if bytes.is_empty() || bytes.len() > *remaining_bytes {
            return None;
        }

        let text = if is_note {
            Self::read_note_text(&bytes)?
        } else {
            decode_text_with_bom(&bytes)?
        };

        if text.is_empty() || text.contains('\0') {
            return None;
        }
        *remaining_bytes -= bytes.len();
        Some(text)
    }

    /// Extracts UTF-8 note text from an Apple `.notesairdropdocument` protobuf payload:
    /// unwraps four nested field-1 messages, reads field-2 UTF-8 text, and strips `\u{FFFC}`.
    pub fn read_note_text(document: &[u8]) -> Option<String> {
        let mut body = document;
        for _ in 0..4 {
            body = read_protobuf_bytes_field(body, 1)?;
        }
        let text_bytes = read_protobuf_bytes_field(body, 2)?;
        let text = std::str::from_utf8(text_bytes).ok()?;
        Some(text.replace('\u{FFFC}', ""))
    }
}

pub(crate) fn decode_text_with_bom(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(rest).ok().map(str::to_string);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        if rest.len() % 2 != 0 {
            return None;
        }
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16(&units).ok();
    }
    std::str::from_utf8(bytes).ok().map(str::to_string)
}

fn read_protobuf_bytes_field<'a>(mut message: &'a [u8], field_number: u32) -> Option<&'a [u8]> {
    let mut found: Option<&'a [u8]> = None;
    while !message.is_empty() {
        let tag = read_varint(&mut message)?;
        if tag < 8 || tag > u32::MAX as u64 {
            return None;
        }
        match tag & 7 {
            0 => {
                read_varint(&mut message)?;
            }
            1 => {
                if message.len() < 8 {
                    return None;
                }
                message = &message[8..];
            }
            2 => {
                let len = usize::try_from(read_varint(&mut message)?).ok()?;
                if len > message.len() {
                    return None;
                }
                let payload = &message[..len];
                message = &message[len..];
                if (tag >> 3) as u32 == field_number {
                    found = Some(payload);
                }
            }
            5 => {
                if message.len() < 4 {
                    return None;
                }
                message = &message[4..];
            }
            _ => return None,
        }
    }
    found
}

fn read_varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    let mut shift = 0u32;
    while shift <= 63 && !bytes.is_empty() {
        let next = bytes[0];
        *bytes = &bytes[1..];
        if shift == 63 && next > 1 {
            return None;
        }
        value |= ((next & 0x7F) as u64) << shift;
        if (next & 0x80) == 0 {
            return Some(value);
        }
        shift += 7;
    }
    None
}

// ---------------------------------------------------------------------------
// SendRules (SendRules.cs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendProblemKind {
    Folder,
    Missing,
    NotRegular,
    Unreadable,
    SameName,
    TooManyAttachments,
    TooLarge,
}

/// One file-type validation failure with localization keys matching `SendRules.cs`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendProblem {
    pub kind: SendProblemKind,
    pub name: String,
    pub title_key: &'static str,
    pub lead_key: &'static str,
    pub body_key: &'static str,
}

/// Optional validation limits for [`SendRules::check_with_limits`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SendCheckOptions {
    pub max_attachments: Option<usize>,
    pub max_file_bytes: Option<u64>,
    pub reject_symlinks: bool,
}

/// Preflight send validation matching `app/Windrop.Core/Transfers/SendRules.cs`.
pub struct SendRules;

impl SendRules {
    pub fn is_sendable_url(value: &str) -> bool {
        is_sendable_url(value)
    }

    /// Display name for a staged file path or URL, matching `SendRules.Name`.
    pub fn name(path: &str) -> String {
        if path.is_empty() {
            return String::new();
        }
        if Self::is_sendable_url(path) {
            return TransferHistory::short_url_label(path);
        }
        let trimmed = trim_trailing_separators_preserving_root(path);
        match trimmed.rsplit(['\\', '/']).next() {
            Some(leaf) if !leaf.is_empty() => leaf.to_string(),
            _ => path.to_string(),
        }
    }

    /// First reason the selected paths cannot be sent, or `None` when all are
    /// regular files or sendable web URLs.
    pub fn check<S: AsRef<str>>(paths: &[S]) -> Option<SendProblem> {
        Self::check_with_limits(paths, SendCheckOptions::default())
    }

    /// Same as [`Self::check`], with optional attachment count, symlink, and
    /// per-file size limits.
    pub fn check_with_limits<S: AsRef<str>>(
        paths: &[S],
        options: SendCheckOptions,
    ) -> Option<SendProblem> {
        if paths.is_empty() {
            return None;
        }
        if let Some(max) = options.max_attachments {
            if paths.len() > max {
                return Some(SendProblem {
                    kind: SendProblemKind::TooManyAttachments,
                    name: paths.len().to_string(),
                    title_key: "send.fileTitle",
                    lead_key: "send.tooManyLead",
                    body_key: "send.tooManyBody",
                });
            }
        }

        let mut regular = Vec::with_capacity(paths.len());
        for raw in paths {
            let path = raw.as_ref();
            if Self::is_sendable_url(path) {
                continue;
            }
            if Self::is_device_path(path) {
                return Some(Self::not_regular_problem(path));
            }
            let p = Path::new(path);
            if options.reject_symlinks {
                if let Ok(sym) = fs::symlink_metadata(p) {
                    if is_reparse_point(&sym) {
                        return Some(Self::not_regular_problem(path));
                    }
                }
            }
            match fs::metadata(p) {
                Ok(meta) => {
                    if meta.is_dir() {
                        return Some(Self::folder_problem(path));
                    }
                    if !meta.is_file() {
                        return Some(Self::not_regular_problem(path));
                    }
                    if let Some(max_bytes) = options.max_file_bytes {
                        if meta.len() > max_bytes {
                            return Some(SendProblem {
                                kind: SendProblemKind::TooLarge,
                                name: Self::name(path),
                                title_key: "send.fileTitle",
                                lead_key: "send.tooLargeLead",
                                body_key: "send.tooLargeBody",
                            });
                        }
                    }
                    regular.push(path);
                }
                Err(_) => return Some(Self::problem_for(path)),
            }
        }
        Self::same_name_problem(&regular)
    }

    /// Explains an engine rejection reason using the same rules as preflight [`Self::check`].
    pub fn from_engine<S: AsRef<str>>(reason: &str, paths: &[S]) -> Option<SendProblem> {
        let list: Vec<&str> = paths.iter().map(AsRef::as_ref).collect();
        match reason {
            "not_a_file" => {
                if let Some(folder) = list.iter().copied().find(|p| Path::new(p).is_dir()) {
                    return Some(Self::folder_problem(folder));
                }
                let target = list
                    .iter()
                    .copied()
                    .find(|p| !Path::new(p).is_file())
                    .or_else(|| list.first().copied())?;
                Some(Self::problem_for(target))
            }
            "same_name" => Self::same_name_problem(&list),
            "unreadable" => Some(Self::unreadable_problem(list.first().copied().unwrap_or(""))),
            _ => None,
        }
    }

    /// Localization key for the compact failure status line, matching `SendRules.FailureStatus`.
    pub fn failure_status_key(reason: &str) -> &'static str {
        match reason {
            "not_a_file" | "not_a_link" => "send.unsupportedType",
            "same_name" => "send.sameNameShort",
            "unreadable" => "send.unreadableShort",
            "receiver_changed" | "gone" => "send.reselect",
            "upload_refused" => "send.notDelivered",
            "unconfirmed" => "send.unconfirmed",
            "mta_v1_receive_only" => "dev.mtaV1",
            "mtav1_concurrent" => "mtav1.concurrentHint",
            _ => "send.genericFailure",
        }
    }

    /// Recognizes Windows device paths, named pipes, volume paths, and reserved
    /// DOS device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`COM9`, `LPT1`..`LPT9`, etc.).
    pub fn is_device_path(path: &str) -> bool {
        if path.starts_with(r"\\.\")
            || starts_with_ignore_ascii_case(path, r"\\?\GLOBALROOT\")
            || starts_with_ignore_ascii_case(path, r"\\?\Volume{")
        {
            return true;
        }
        let name = Self::name(path);
        let stem = name.split('.').next().unwrap_or("");
        stem.eq_ignore_ascii_case("CON")
            || stem.eq_ignore_ascii_case("PRN")
            || stem.eq_ignore_ascii_case("AUX")
            || stem.eq_ignore_ascii_case("NUL")
            || stem.eq_ignore_ascii_case("CONIN$")
            || stem.eq_ignore_ascii_case("CONOUT$")
            || stem.eq_ignore_ascii_case("CLOCK$")
            || is_numbered_device(stem, "COM", 1, 9)
            || is_numbered_device(stem, "LPT", 1, 9)
    }

    fn problem_for(path: &str) -> SendProblem {
        let p = Path::new(path);
        if p.is_dir() {
            return Self::folder_problem(path);
        }
        if Self::is_device_path(path) {
            return Self::not_regular_problem(path);
        }
        match fs::metadata(p) {
            Ok(meta) => {
                if meta.is_dir() {
                    Self::folder_problem(path)
                } else {
                    Self::not_regular_problem(path)
                }
            }
            Err(err) => match err.kind() {
                io::ErrorKind::NotFound => Self::missing_problem(path),
                io::ErrorKind::PermissionDenied => Self::unreadable_problem(path),
                _ => Self::not_regular_problem(path),
            },
        }
    }

    fn folder_problem(path: &str) -> SendProblem {
        SendProblem {
            kind: SendProblemKind::Folder,
            name: Self::name(path),
            title_key: "send.folderTitle",
            lead_key: "send.folderLead",
            body_key: "send.unsupportedType",
        }
    }

    fn missing_problem(path: &str) -> SendProblem {
        SendProblem {
            kind: SendProblemKind::Missing,
            name: Self::name(path),
            title_key: "send.fileTitle",
            lead_key: "send.missingLead",
            body_key: "send.missingBody",
        }
    }

    fn not_regular_problem(path: &str) -> SendProblem {
        SendProblem {
            kind: SendProblemKind::NotRegular,
            name: Self::name(path),
            title_key: "send.fileTitle",
            lead_key: "send.notRegularLead",
            body_key: "send.unsupportedType",
        }
    }

    fn unreadable_problem(path: &str) -> SendProblem {
        SendProblem {
            kind: SendProblemKind::Unreadable,
            name: Self::name(path),
            title_key: "send.fileTitle",
            lead_key: "send.unreadableLead",
            body_key: "send.unreadableBody",
        }
    }

    fn same_name_problem(paths: &[&str]) -> Option<SendProblem> {
        let mut seen = HashSet::new();
        for &path in paths {
            let name = Self::name(path);
            if name.is_empty() {
                continue;
            }
            if !seen.insert(name.to_lowercase()) {
                return Some(SendProblem {
                    kind: SendProblemKind::SameName,
                    name,
                    title_key: "send.sameTitle",
                    lead_key: "send.sameLead",
                    body_key: "send.sameNameBody",
                });
            }
        }
        None
    }
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn is_numbered_device(stem: &str, prefix: &str, first: u8, last: u8) -> bool {
    if stem.len() != prefix.len() + 1 || !starts_with_ignore_ascii_case(stem, prefix) {
        return false;
    }
    let digit = stem.as_bytes()[prefix.len()];
    digit >= b'0' + first && digit <= b'0' + last
}

fn trim_trailing_separators_preserving_root(path: &str) -> &str {
    // Preserve drive roots like `C:\` or POSIX `/`
    if path == "/" || path == "\\" {
        return path;
    }
    let bytes = path.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return path;
    }
    path.trim_end_matches(['\\', '/'])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Notify;

    fn test_temp_dir(prefix: &str) -> tempfile::TempDir {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp");
        fs::create_dir_all(&base).expect("create target/test-tmp");
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(&base)
            .expect("create tempdir inside target/test-tmp")
    }

    fn utc_time(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> SystemTime {
        FileTimestamps::parse_iso_utc(&format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z"))
            .unwrap()
    }

    fn assert_same_second(actual: SystemTime, expected: SystemTime, label: &str) {
        let diff = actual.duration_since(expected)
            .or_else(|_| expected.duration_since(actual))
            .unwrap();
        assert!(
            diff <= Duration::from_millis(1500),
            "{label}: expected diff <= 1.5s, got {diff:?}"
        );
    }

    #[test]
    fn media_types_classifies_extensions_and_live_photo_pairs() {
        assert!(MediaTypes::is_image("IMG_0001.HEIC"));
        assert!(MediaTypes::is_image("photo.webp"));
        assert!(!MediaTypes::is_image("clip.mov"));

        assert!(MediaTypes::is_toast_previewable("banner.PNG"));
        assert!(!MediaTypes::is_toast_previewable("IMG_0001.HEIC"));
        assert!(!MediaTypes::is_toast_previewable("pic.webp"));

        assert!(MediaTypes::is_heic("IMG_0001.heif"));
        assert!(!MediaTypes::is_heic("IMG_0001.jpg"));

        assert!(MediaTypes::is_motion("IMG_0001.MOV"));
        assert!(MediaTypes::is_motion("video.mp4"));
        assert!(!MediaTypes::is_motion("movie.mkv"));
        assert!(MediaTypes::is_video("movie.mkv"));

        assert!(MediaTypes::is_archive("bundle.tar.gz"));
        assert!(MediaTypes::is_archive("backup.7z"));
        assert_eq!(MediaTypes::classify("notes.pdf"), MediaCategory::Document);
        assert_eq!(MediaTypes::classify("song.flac"), MediaCategory::Audio);
        assert_eq!(MediaTypes::classify("app.bin"), MediaCategory::Other);

        assert!(MediaTypes::is_live_photo_pair(
            r"C:\Drop\IMG_1234.HEIC",
            r"C:\Drop\img_1234.mov"
        ));
        assert!(!MediaTypes::is_live_photo_pair(
            r"C:\Drop\IMG_1234.HEIC",
            r"C:\Drop\IMG_9999.MOV"
        ));
        assert!(!MediaTypes::is_live_photo_pair(
            r"C:\Drop\a\IMG_1234.HEIC",
            r"C:\Drop\b\IMG_1234.MOV"
        ));
    }

    #[test]
    fn media_types_folder_boundary_blocks_escape_and_sibling_prefixes() {
        let tmp = test_temp_dir("boundary-");
        let root = tmp.path().join("drop");
        let sibling = tmp.path().join("drop-other");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&sibling).unwrap();

        assert!(MediaTypes::is_inside_folder(root.join("a.jpg"), &root));
        assert!(MediaTypes::is_inside_folder(root.join("sub").join("b.jpg"), &root));
        assert!(!MediaTypes::is_inside_folder(&root, &root));
        assert!(!MediaTypes::is_inside_folder(root.join("..").join("outside.txt"), &root));
        assert!(!MediaTypes::is_inside_folder(sibling.join("a.jpg"), &root));
    }

    #[test]
    fn receive_folders_defaults_and_router_work() {
        let default = ReceiveFolders::default_folder();
        assert!(default.is_absolute());
        assert_eq!(default.file_name().and_then(|s| s.to_str()), Some("windrop"));

        // Legacy default follows Windows Downloads default.
        let legacy = ReceiveFolders::legacy_default();
        assert_eq!(
            ReceiveFolders::resolve_effective(Some(&legacy.to_string_lossy())),
            default
        );
        assert_eq!(ReceiveFolders::resolve_effective(None), default);

        // Explicit custom folder survives.
        let custom = r"D:\Backup\downloads";
        assert_eq!(
            ReceiveFolders::resolve_effective(Some(custom)),
            PathBuf::from(custom)
        );

        // Per-device / per-category / fallback routing.
        let mut router = ReceiveFolderRouter::new(r"D:\Drop");
        router.set_device_folder("iPhone 15", r"D:\FromPhone");
        router.set_category_folder(MediaCategory::Archive, r"D:\Archives");
        router.group_by_device = true;
        router.group_by_category = true;

        assert_eq!(
            router.resolve_for("photo.heic", Some("iphone 15")),
            PathBuf::from(r"D:\FromPhone")
        );
        assert_eq!(
            router.resolve_for("backup.zip", Some("MacBook")),
            PathBuf::from(r"D:\Archives")
        );
        assert_eq!(
            router.resolve_for("photo.heic", Some("MacBook/Pro")),
            PathBuf::from(r"D:\Drop").join("Pro").join("Images")
        );
        assert_eq!(
            router.resolve_for("unknown.dat", None),
            PathBuf::from(r"D:\Drop").join("Other")
        );
    }

    #[tokio::test]
    async fn quick_mode_selection_coalesces_rapid_edits_and_ignores_pre_write_observe() {
        let writes = Arc::new(Mutex::new(Vec::<String>::new()));
        let status_requests = Arc::new(AtomicUsize::new(0));
        let first_requested = Arc::new(Notify::new());
        let second_requested = Arc::new(Notify::new());
        let confirmed = Arc::new(Notify::new());

        let holder: Arc<Mutex<Option<QuickModeSelection>>> = Arc::new(Mutex::new(None));

        let send_writes = writes.clone();
        let send_holder = holder.clone();
        let send: SendModeFn = Arc::new(move |mode: String| {
            let writes = send_writes.clone();
            let holder = send_holder.clone();
            Box::pin(async move {
                writes.lock().unwrap().push(mode.clone());
                // Buffered snapshot arrives before the write completes — must NOT confirm.
                if mode == "off" {
                    let sel = holder.lock().unwrap().clone();
                    if let Some(s) = sel {
                        s.observe(&mode);
                    }
                }
                true
            })
        });

        let req_count = status_requests.clone();
        let first_n = first_requested.clone();
        let second_n = second_requested.clone();
        let request_status: RequestStatusFn = Arc::new(move || {
            let n = req_count.fetch_add(1, Ordering::SeqCst) + 1;
            if n == 1 {
                first_n.notify_one();
            } else if n == 2 {
                second_n.notify_one();
            }
        });

        let selection = QuickModeSelection::with_timeout(send, request_status, Duration::from_secs(3));
        *holder.lock().unwrap() = Some(selection.clone());

        let conf_n = confirmed.clone();
        let sel_cb = selection.clone();
        selection.on_changed(Arc::new(move || {
            if sel_cb.requested().is_none() {
                conf_n.notify_one();
            }
        }));

        selection.select("off");
        first_requested.notified().await;
        assert_eq!(selection.requested().as_deref(), Some("off"));
        assert_eq!(status_requests.load(Ordering::SeqCst), 1);

        selection.select("ondemand");
        selection.select("concurrent");
        assert_eq!(selection.requested().as_deref(), Some("concurrent"));
        assert_eq!(*writes.lock().unwrap(), vec!["off"]);

        selection.observe("off");
        second_requested.notified().await;
        assert_eq!(*writes.lock().unwrap(), vec!["off", "concurrent"]);

        selection.observe("concurrent");
        confirmed.notified().await;
        assert_eq!(selection.requested(), None);
        assert_eq!(selection.error_key(), None);
    }

    #[tokio::test]
    async fn quick_mode_selection_disconnect_and_timeout() {
        // 1. Disconnect while write is pending cancels stale continuation.
        let gate = Arc::new(Mutex::new(None::<oneshot::Sender<bool>>));
        let (tx, rx) = oneshot::channel::<bool>();
        *gate.lock().unwrap() = Some(tx);
        let rx_slot = Arc::new(Mutex::new(Some(rx)));
        let writes = Arc::new(Mutex::new(Vec::<String>::new()));
        let status_requests = Arc::new(AtomicUsize::new(0));
        let write_started = Arc::new(Notify::new());

        let w_clone = writes.clone();
        let rx_clone = rx_slot.clone();
        let ws_clone = write_started.clone();
        let send: SendModeFn = Arc::new(move |mode: String| {
            let writes = w_clone.clone();
            let rx_slot = rx_clone.clone();
            let ws = ws_clone.clone();
            Box::pin(async move {
                writes.lock().unwrap().push(mode);
                ws.notify_one();
                let maybe_rx = rx_slot.lock().unwrap().take();
                match maybe_rx {
                    Some(rx) => rx.await.unwrap_or(false),
                    None => true,
                }
            })
        });

        let sr = status_requests.clone();
        let selection = QuickModeSelection::with_timeout(
            send,
            Arc::new(move || {
                sr.fetch_add(1, Ordering::SeqCst);
            }),
            Duration::from_millis(60),
        );

        selection.select("off");
        write_started.notified().await;
        selection.select("ondemand");
        selection.disconnected();
        selection.observe("concurrent");
        // Late completion on old connection.
        gate.lock().unwrap().take().unwrap().send(true).unwrap();
        tokio::task::yield_now().await;

        assert_eq!(selection.requested(), None);
        assert_eq!(selection.error_key().as_deref(), Some("mode.notSent"));
        assert_eq!(*writes.lock().unwrap(), vec!["off"]);
        assert_eq!(status_requests.load(Ordering::SeqCst), 0);

        // 2. Timeout sets mode.notConfirmed, which clears if a late snapshot matches.
        let done = Arc::new(Notify::new());
        let done_cb = done.clone();
        let sel_cb = selection.clone();
        selection.on_changed(Arc::new(move || {
            if sel_cb.error_key().as_deref() == Some("mode.notConfirmed") {
                done_cb.notify_one();
            }
        }));
        selection.select("concurrent");
        done.notified().await;
        assert_eq!(selection.error_key().as_deref(), Some("mode.notConfirmed"));

        selection.observe("concurrent");
        assert_eq!(selection.error_key(), None);
    }

    fn encode_protobuf_field(field_number: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let tag = ((field_number as u64) << 3) | 2;
        push_varint(&mut out, tag);
        push_varint(&mut out, payload.len() as u64);
        out.extend_from_slice(payload);
        out
    }

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7F) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    #[test]
    fn received_text_reads_txt_notes_classifies_urls_and_names_safely() {
        assert_eq!(
            ReceivedText::classify("  https://example.com/a?b=1  "),
            Some(ReceivedTextKind::Url("https://example.com/a?b=1".to_string()))
        );
        assert_eq!(
            ReceivedText::classify("hello world"),
            Some(ReceivedTextKind::Text("hello world".to_string()))
        );
        assert_eq!(ReceivedText::classify("   \r\n "), None);

        assert_eq!(ReceivedText::safe_txt_name("Meeting: Q4/Plan?", "note"), "Meeting_ Q4_Plan_.txt");
        assert_eq!(ReceivedText::safe_txt_name("CON", "note"), "_CON.txt");
        assert_eq!(ReceivedText::safe_txt_name("   ", "clip"), "clip.txt");
        assert_eq!(ReceivedText::safe_txt_name("readme.txt", "note"), "readme.txt");

        let tmp = test_temp_dir("recv-text-");
        let txt_path = tmp.path().join("hello.txt");
        fs::write(&txt_path, "\u{FEFF}Hello from AirDrop").unwrap();

        // Build a valid 4-level protobuf .notesairdropdocument with object-replacement char.
        let inner = encode_protobuf_field(2, "Note\u{FFFC} body".as_bytes());
        let l3 = encode_protobuf_field(1, &inner);
        let l2 = encode_protobuf_field(1, &l3);
        let l1 = encode_protobuf_field(1, &l2);
        let doc = encode_protobuf_field(1, &l1);
        assert_eq!(ReceivedText::read_note_text(&doc).as_deref(), Some("Note body"));

        let note_path = tmp.path().join("shared.notesairdropdocument");
        fs::write(&note_path, &doc).unwrap();

        let batch = ReceivedText::try_read_batch(&[&txt_path, &note_path]).unwrap();
        assert!(batch.contains("Hello from AirDrop"));
        assert!(batch.contains("Note body"));

        // NUL byte rejected.
        let nul_path = tmp.path().join("bad.txt");
        fs::write(&nul_path, b"abc\0def").unwrap();
        assert_eq!(ReceivedText::try_read_batch(&[&nul_path]), None);

        // Unsupported extension rejected.
        let bin_path = tmp.path().join("data.bin");
        fs::write(&bin_path, b"hello").unwrap();
        assert_eq!(ReceivedText::try_read_batch(&[&bin_path]), None);
    }

    #[test]
    fn send_rules_validates_files_folders_urls_devices_duplicates_and_limits() {
        let tmp = test_temp_dir("send-rules-");
        let dir_a = tmp.path().join("a");
        let dir_b = tmp.path().join("b");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        let f1 = dir_a.join("photo.jpg");
        let f2 = dir_b.join("PHOTO.JPG");
        let f3 = dir_b.join("doc.pdf");
        fs::write(&f1, b"12345").unwrap();
        fs::write(&f2, b"12345").unwrap();
        fs::write(&f3, b"1234567890").unwrap();

        // Regular files + URLs pass.
        assert_eq!(
            SendRules::check(&[
                f1.to_string_lossy().as_ref(),
                f3.to_string_lossy().as_ref(),
                "https://example.com/share",
            ]),
            None
        );

        // Folder rejected.
        let folder_err = SendRules::check(&[dir_a.to_string_lossy().as_ref()]).unwrap();
        assert_eq!(folder_err.kind, SendProblemKind::Folder);

        // Missing file rejected.
        let missing = tmp.path().join("vanished.txt");
        let missing_err = SendRules::check(&[missing.to_string_lossy().as_ref()]).unwrap();
        assert_eq!(missing_err.kind, SendProblemKind::Missing);

        // Case-insensitive duplicate name rejected.
        let dup_err = SendRules::check(&[
            f1.to_string_lossy().as_ref(),
            f2.to_string_lossy().as_ref(),
        ])
        .unwrap();
        assert_eq!(dup_err.kind, SendProblemKind::SameName);

        // Device paths recognized.
        assert!(SendRules::is_device_path(r"\\.\pipe\windrop"));
        assert!(SendRules::is_device_path(r"\\?\GLOBALROOT\Device\Harddisk0"));
        assert!(SendRules::is_device_path("CON"));
        assert!(SendRules::is_device_path(r"C:\tmp\com9.txt"));
        assert!(!SendRules::is_device_path(r"C:\tmp\com10.txt"));
        let dev_err = SendRules::check(&[r"\\.\NUL"]).unwrap();
        assert_eq!(dev_err.kind, SendProblemKind::NotRegular);

        // Optional attachment count & size limits.
        let count_err = SendRules::check_with_limits(
            &[f1.to_string_lossy().as_ref(), f3.to_string_lossy().as_ref()],
            SendCheckOptions {
                max_attachments: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(count_err.kind, SendProblemKind::TooManyAttachments);

        let size_err = SendRules::check_with_limits(
            &[f3.to_string_lossy().as_ref()],
            SendCheckOptions {
                max_file_bytes: Some(8),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(size_err.kind, SendProblemKind::TooLarge);

        // Engine failure keys & URL name shortening.
        assert_eq!(SendRules::failure_status_key("mta_v1_receive_only"), "dev.mtaV1");
        assert_eq!(
            SendRules::failure_status_key("mtav1_concurrent"),
            "mtav1.concurrentHint"
        );
        assert_eq!(SendRules::name("https://example.com/a/b"), "example.com/a/b");
    }

    #[test]
    fn download_marker_and_file_timestamps_preserve_times_and_motw() {
        let tmp = test_temp_dir("motw-ts-");
        let root = tmp.path().join("drop");
        let sub = root.join("nested");
        fs::create_dir_all(&sub).unwrap();

        let single = root.join("single.txt");
        let nested_file = sub.join("inside.txt");
        let outside = tmp.path().join("outside.txt");
        fs::write(&single, b"hello").unwrap();
        fs::write(&nested_file, b"nested").unwrap();
        fs::write(&outside, b"outside").unwrap();

        DownloadMarker::mark_path(&root, Some(tmp.path()));
        // Marking an outside path relative to `root` must be skipped.
        DownloadMarker::mark_path(&outside, Some(&root));

        #[cfg(windows)]
        {
            if let Ok(zone) = DownloadMarker::read_zone_identifier(&single) {
                assert_eq!(zone, DownloadMarker::ZONE_CONTENT);
                assert_eq!(
                    DownloadMarker::read_zone_identifier(&nested_file).unwrap(),
                    DownloadMarker::ZONE_CONTENT
                );
            }
            assert!(DownloadMarker::read_zone_identifier(&outside).is_err());
        }

        // Single mtime aligns ctime, mtime, atime (surviving Zone.Identifier).
        let expected = utc_time(2023, 8, 15, 9, 30, 42);
        assert!(FileTimestamps::apply_received(
            &single,
            FileTimestampSet {
                modified_utc: Some(expected),
                ..Default::default()
            },
            false
        ));
        let meta = fs::metadata(&single).unwrap();
        assert_same_second(meta.modified().unwrap(), expected, "single mtime");
        #[cfg(windows)]
        {
            assert_same_second(meta.created().unwrap(), expected, "single ctime");
            assert_same_second(meta.accessed().unwrap(), expected, "single atime");
        }

        // Distinct ctime/mtime/atime + CopyFromFile.
        let triple = root.join("triple.bin");
        let cloned = root.join("cloned.bin");
        fs::write(&triple, [1u8, 2, 3]).unwrap();
        fs::write(&cloned, [1u8, 2, 3]).unwrap();
        let c_exp = utc_time(2022, 1, 10, 4, 5, 6);
        let m_exp = utc_time(2023, 5, 20, 11, 22, 33);
        let a_exp = utc_time(2024, 11, 3, 18, 44, 55);
        assert!(FileTimestamps::apply_received(
            &triple,
            FileTimestampSet {
                created_utc: Some(c_exp),
                modified_utc: Some(m_exp),
                accessed_utc: Some(a_exp),
            },
            false
        ));
        assert!(FileTimestamps::copy_from_file(&triple, &cloned));
        let cloned_meta = fs::metadata(&cloned).unwrap();
        assert_same_second(cloned_meta.modified().unwrap(), m_exp, "cloned mtime");
        #[cfg(windows)]
        {
            assert_same_second(cloned_meta.created().unwrap(), c_exp, "cloned ctime");
            assert_same_second(cloned_meta.accessed().unwrap(), a_exp, "cloned atime");
        }
    }

    #[test]
    fn file_timestamps_parses_quicktime_mvhd_zip_extra_iso_and_json() {
        let capture = utc_time(2023, 12, 25, 14, 0, 5);
        let mac_sec = (capture.duration_since(UNIX_EPOCH).unwrap().as_secs()
            + FileTimestamps::QUICKTIME_EPOCH_OFFSET_SECS) as u32;

        // Minimal MOV: ftyp (20) + moov (8 + mvhd 32 = 40)
        let mut mov = vec![0u8; 60];
        mov[0..4].copy_from_slice(&20u32.to_be_bytes());
        mov[4..12].copy_from_slice(b"ftypqt  ");
        mov[20..24].copy_from_slice(&40u32.to_be_bytes());
        mov[24..28].copy_from_slice(b"moov");
        mov[28..32].copy_from_slice(&32u32.to_be_bytes());
        mov[32..36].copy_from_slice(b"mvhd");
        mov[36] = 0; // version 0
        mov[40..44].copy_from_slice(&mac_sec.to_be_bytes());
        mov[44..48].copy_from_slice(&mac_sec.to_be_bytes());

        let parsed = FileTimestamps::try_read_quicktime_capture_from_reader(&mut Cursor::new(&mov))
            .expect("parse mvhd");
        assert_same_second(parsed, capture, "QuickTime mvhd");

        // ZIP NTFS 0x000A extra field round-trip.
        let c_exp = utc_time(2022, 1, 10, 4, 5, 6);
        let m_exp = utc_time(2023, 5, 20, 11, 22, 33);
        let a_exp = utc_time(2024, 11, 3, 18, 44, 55);
        let extra = FileTimestamps::encode_zip_ntfs_extra_field(c_exp, m_exp, a_exp);
        let (dos_t, dos_d) = FileTimestamps::to_dos_date_time_utc(m_exp);
        let parsed_zip = FileTimestamps::parse_zip_header_timestamps(dos_t, dos_d, &extra);
        assert_same_second(parsed_zip.created_utc.unwrap(), c_exp, "zip ctime");
        assert_same_second(parsed_zip.modified_utc.unwrap(), m_exp, "zip mtime");
        assert_same_second(parsed_zip.accessed_utc.unwrap(), a_exp, "zip atime");

        // ISO-8601 parsing with Z and explicit offset.
        let iso_z = FileTimestamps::parse_iso_utc("2024-03-18T06:15:20Z").unwrap();
        let iso_off = FileTimestamps::parse_iso_utc("2024-03-18T14:15:20+08:00").unwrap();
        assert_same_second(iso_z, iso_off, "ISO offset conversion");

        // Stored event JSON round-trip.
        let mut root = Map::new();
        root.insert(
            "Sample.DAT".to_string(),
            Value::Object(
                FileTimestampSet {
                    created_utc: Some(c_exp),
                    modified_utc: Some(m_exp),
                    accessed_utc: Some(a_exp),
                }
                .to_json(),
            ),
        );
        let rt = FileTimestamps::parse_stored_event_times(&root);
        let entry = rt.get("sample.dat").expect("case-insensitive key");
        assert_same_second(entry.created_utc.unwrap(), c_exp, "json ctime");
        assert_same_second(entry.modified_utc.unwrap(), m_exp, "json mtime");
        assert_same_second(entry.accessed_utc.unwrap(), a_exp, "json atime");
    }
}
