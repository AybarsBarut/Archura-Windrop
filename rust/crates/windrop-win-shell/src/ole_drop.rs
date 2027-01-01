// SPDX-License-Identifier: GPL-2.0-only
//! Native COM `IDropTarget` (`CF_HDROP`, `FileGroupDescriptorW` + `FileContents`, URLs)
//! and async WebView2 child HWND `RevokeDragDrop` + `RegisterDragDrop` takeover (`app/client/DropData.cs`).

use crate::contract::{DropHitTarget, ShellEvent, WebViewWindowKind};
use windrop_core::transfers::is_sendable_url;
use std::cell::RefCell;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, oneshot};
use windows::core::implement;
use windows::Win32::Foundation::{
    BOOL, DV_E_FORMATETC, E_FAIL, HGLOBAL, HWND, LPARAM, POINT, POINTL, S_OK,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Com::{
    IDataObject, IStream, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL, TYMED_ISTREAM,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_HDROP,
    CF_TEXT, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{EnumChildWindows, GetClassNameW, IsWindow};

pub const MAX_VIRTUAL_FILES: usize = 16;
pub const MAX_VIRTUAL_BYTES: usize = 64 * 1024 * 1024;

const DESCRIPTOR_SIZE: usize = 592; // sizeof(FILEDESCRIPTORW)
const ATTR_OFFSET: usize = 36; // dwFileAttributes
const NAME_OFFSET: usize = 72; // cFileName[260]
const NAME_BYTES: usize = 520; // 260 * sizeof(WCHAR)
const FILE_ATTR_DIRECTORY: u32 = 0x10;

fn cf_file_group_descriptor_w() -> u16 {
    static CF: OnceLock<u16> = OnceLock::new();
    *CF.get_or_init(|| unsafe {
        RegisterClipboardFormatW(windows::core::w!("FileGroupDescriptorW")) as u16
    })
}

fn cf_file_contents() -> u16 {
    static CF: OnceLock<u16> = OnceLock::new();
    *CF.get_or_init(|| unsafe {
        RegisterClipboardFormatW(windows::core::w!("FileContents")) as u16
    })
}

fn cf_uniform_resource_locator_w() -> u16 {
    static CF: OnceLock<u16> = OnceLock::new();
    *CF.get_or_init(|| unsafe {
        RegisterClipboardFormatW(windows::core::w!("UniformResourceLocatorW")) as u16
    })
}

fn cf_uniform_resource_locator() -> u16 {
    static CF: OnceLock<u16> = OnceLock::new();
    *CF.get_or_init(|| unsafe {
        RegisterClipboardFormatW(windows::core::w!("UniformResourceLocator")) as u16
    })
}

fn cf_moz_url() -> u16 {
    static CF: OnceLock<u16> = OnceLock::new();
    *CF.get_or_init(|| unsafe {
        RegisterClipboardFormatW(windows::core::w!("text/x-moz-url")) as u16
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractedDrop {
    pub items: Vec<String>,
    pub too_many_virtual: bool,
}

/// Inspects clipboard/OLE headers without reading `FileContents` or writing to disk.
pub fn can_drop_data_object(data: &IDataObject) -> bool {
    if !extract_file_drop(data).is_empty() {
        return true;
    }
    let (descs, too_many) = list_virtual_files(data);
    if !descs.is_empty() || too_many {
        return true;
    }
    extract_url(data).is_some()
}

/// Extracts local files, virtual browser files (`FileGroupDescriptorW` + `FileContents`), or URLs.
pub fn extract_dropped_data_object(data: &IDataObject) -> ExtractedDrop {
    let files = extract_file_drop(data);
    if !files.is_empty() {
        return ExtractedDrop {
            items: files,
            too_many_virtual: false,
        };
    }

    let (descs, too_many) = list_virtual_files(data);
    if too_many {
        return ExtractedDrop {
            items: Vec::new(),
            too_many_virtual: true,
        };
    }
    if !descs.is_empty() {
        let saved = extract_virtual_files(data, &descs);
        if !saved.is_empty() {
            return ExtractedDrop {
                items: saved,
                too_many_virtual: false,
            };
        }
    }

    if let Some(url) = extract_url(data) {
        return ExtractedDrop {
            items: vec![url],
            too_many_virtual: false,
        };
    }

    ExtractedDrop::default()
}

fn extract_file_drop(data: &IDataObject) -> Vec<String> {
    let mut fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    unsafe {
        if data.QueryGetData(&fmt).is_err() {
            return Vec::new();
        }
        let Ok(mut medium) = data.GetData(&mut fmt) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if medium.tymed == TYMED_HGLOBAL.0 as u32 && !medium.u.hGlobal.0.is_null() {
            let hdrop = HDROP(medium.u.hGlobal.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len == 0 {
                    continue;
                }
                let mut buf = vec![0u16; len as usize + 1];
                let copied = DragQueryFileW(hdrop, i, Some(&mut buf));
                if copied > 0 {
                    let s = String::from_utf16_lossy(&buf[..copied as usize]);
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        out.push(trimmed.to_string());
                    }
                }
            }
        }
        ReleaseStgMedium(&mut medium);
        out
    }
}

pub fn parse_file_group_descriptor_w(bytes: &[u8]) -> (Vec<(usize, String)>, bool) {
    if bytes.len() < 4 {
        return (Vec::new(), false);
    }
    let count = i32::from_le_bytes(bytes[0..4].try_into().unwrap());
    if count <= 0 {
        return (Vec::new(), false);
    }
    let count = count as usize;
    if count > MAX_VIRTUAL_FILES {
        return (Vec::new(), true);
    }
    let mut result = Vec::new();
    for i in 0..count {
        let offset = 4 + i * DESCRIPTOR_SIZE;
        if offset + DESCRIPTOR_SIZE > bytes.len() {
            break;
        }
        let attrs = u32::from_le_bytes(
            bytes[offset + ATTR_OFFSET..offset + ATTR_OFFSET + 4]
                .try_into()
                .unwrap(),
        );
        if (attrs & FILE_ATTR_DIRECTORY) != 0 {
            continue;
        }
        let raw_u16: Vec<u16> = bytes[offset + NAME_OFFSET..offset + NAME_OFFSET + NAME_BYTES]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        let raw_name = String::from_utf16_lossy(&raw_u16);
        let file_name = Path::new(raw_name.trim())
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .trim();
        if file_name.is_empty() {
            continue;
        }
        let lower_ext = Path::new(file_name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| format!(".{}", s.to_ascii_lowercase()))
            .unwrap_or_default();
        // Skip .url/.webloc so browser link drags fall through to UniformResourceLocatorW.
        if lower_ext == ".url" || lower_ext == ".webloc" {
            continue;
        }
        result.push((i, file_name.to_string()));
    }
    (result, false)
}

fn list_virtual_files(data: &IDataObject) -> (Vec<(usize, String)>, bool) {
    let cf = cf_file_group_descriptor_w();
    if let Some(bytes) = read_format_bytes(data, cf, -1, 256 * 1024) {
        parse_file_group_descriptor_w(&bytes)
    } else {
        (Vec::new(), false)
    }
}

fn extract_virtual_files(data: &IDataObject, descriptors: &[(usize, String)]) -> Vec<String> {
    let cf = cf_file_contents();
    let mut saved = Vec::with_capacity(descriptors.len());
    for (index, name) in descriptors {
        let Some(bytes) = read_format_bytes(data, cf, *index as i32, MAX_VIRTUAL_BYTES) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let path = Path::new(name);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_else(|| picture_extension(&bytes).to_string());
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        if let Ok(written) = write_shared_temp(Some(stem), "image", &ext, &bytes) {
            saved.push(written.to_string_lossy().into_owned());
        }
    }
    saved
}

fn extract_url(data: &IDataObject) -> Option<String> {
    let candidates = [
        (cf_uniform_resource_locator_w(), true),
        (cf_moz_url(), true),
        (cf_uniform_resource_locator(), false),
        (CF_UNICODETEXT.0, true),
        (CF_TEXT.0, false),
    ];
    for (cf, prefer_utf16) in candidates {
        let Some(bytes) = read_format_bytes(data, cf, -1, 64 * 1024) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        let text = decode_clipboard_text_bytes(&bytes, prefer_utf16);
        let first_line = text
            .split(['\r', '\n', '\0'])
            .map(str::trim)
            .find(|s| !s.is_empty());
        if let Some(line) = first_line {
            if is_sendable_url(line) {
                return Some(line.to_string());
            }
        }
    }
    None
}

pub fn decode_clipboard_text_bytes(bytes: &[u8], prefer_utf16: bool) -> String {
    if prefer_utf16 && bytes.len() >= 2 && bytes.contains(&0) {
        let u16s: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .take_while(|&u| u != 0)
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end]).into_owned()
    }
}

fn read_format_bytes(
    data: &IDataObject,
    cf_format: u16,
    lindex: i32,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let mut fmt = FORMATETC {
        cfFormat: cf_format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex,
        tymed: (TYMED_ISTREAM.0 | TYMED_HGLOBAL.0) as u32,
    };
    unsafe {
        if data.QueryGetData(&fmt).is_err() {
            return None;
        }
        let Ok(mut medium) = data.GetData(&mut fmt) else {
            return None;
        };
        let res = if medium.tymed == TYMED_ISTREAM.0 as u32 {
            // Borrow IStream without taking ownership (ReleaseStgMedium frees it).

            medium
                .u
                .pstm
                .as_ref()
                .and_then(|stream| read_com_stream(stream, max_bytes))
        } else if medium.tymed == TYMED_HGLOBAL.0 as u32 && !medium.u.hGlobal.0.is_null() {
            read_hglobal(medium.u.hGlobal, max_bytes)
        } else {
            None
        };
        ReleaseStgMedium(&mut medium);
        res
    }
}

pub fn read_com_stream(stream: &IStream, max_bytes: usize) -> Option<Vec<u8>> {
    unsafe {
        let _ = stream.Seek(0, windows::Win32::System::Com::STREAM_SEEK_SET, None);
        let mut out = Vec::new();
        let mut buf = vec![0u8; 65536];
        loop {
            let mut read = 0u32;
            let hr = stream.Read(
                buf.as_mut_ptr() as *mut c_void,
                buf.len() as u32,
                Some(&mut read),
            );
            if hr.is_err() && read == 0 {
                return None;
            }
            if read == 0 {
                break;
            }
            if out.len() + (read as usize) > max_bytes {
                return None;
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
        Some(out)
    }
}

pub fn read_hglobal(hglobal: HGLOBAL, max_bytes: usize) -> Option<Vec<u8>> {
    unsafe {
        let size = GlobalSize(hglobal);
        if size == 0 || size > max_bytes {
            return None;
        }
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(ptr as *const u8, size);
        let out = slice.to_vec();
        let _ = GlobalUnlock(hglobal);
        Some(out)
    }
}

pub fn picture_extension(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        ".jpg"
    } else if bytes.len() >= 4 && bytes.starts_with(b"GIF") {
        ".gif"
    } else if bytes.len() >= 2 && bytes.starts_with(b"BM") {
        ".bmp"
    } else if bytes.len() >= 12 && &bytes[8..12] == b"WEBP" {
        ".webp"
    } else {
        ".png"
    }
}

pub fn share_file_name(title: Option<&str>, fallback: &str) -> String {
    let raw = title.unwrap_or("");
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.');
    let truncated: String = trimmed.chars().take(60).collect();
    let final_s = truncated.trim();
    if final_s.is_empty() {
        fallback.to_string()
    } else {
        final_s.to_string()
    }
}

pub fn write_shared_temp(
    title: Option<&str>,
    fallback: &str,
    extension: &str,
    bytes: &[u8],
) -> std::io::Result<PathBuf> {
    let root = std::env::temp_dir().join("windrop-share");
    if let Ok(entries) = fs::read_dir(&root) {
        let cutoff = SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(86_400))
            .unwrap_or(UNIX_EPOCH);
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_dir() {
                    if let Ok(created) = meta.created() {
                        if created < cutoff {
                            let _ = fs::remove_dir_all(entry.path());
                        }
                    }
                }
            }
        }
    }
    let stamp = uuid::Uuid::new_v4().simple().to_string();
    let folder = root.join(&stamp[..16]);
    fs::create_dir_all(&folder)?;
    let ext = if extension.starts_with('.') {
        extension.to_string()
    } else {
        format!(".{extension}")
    };
    let path = folder.join(format!("{}{}", share_file_name(title, fallback), ext));
    fs::write(&path, bytes)?;
    Ok(path)
}

/// Callback interface for native `IDropTarget` instances (`DragFloatWindow` and WebView2 hosts).
pub trait DropCallback: Send + Sync + 'static {
    fn on_drag_enter(&self, has_payload: bool, pt_screen: POINT) -> DROPEFFECT;
    fn on_drag_over(&self, has_payload: bool, pt_screen: POINT) -> DROPEFFECT;
    fn on_drag_leave(&self);
    fn on_drop(&self, dropped: ExtractedDrop, pt_screen: POINT) -> DROPEFFECT;
}

#[implement(IDropTarget)]
pub struct NativeDropTarget {
    callback: Arc<dyn DropCallback>,
    has_payload: RefCell<bool>,
}

impl NativeDropTarget {
    pub fn new(callback: Arc<dyn DropCallback>) -> Self {
        Self {
            callback,
            has_payload: RefCell::new(false),
        }
    }
}

impl IDropTarget_Impl for NativeDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let ok = pdataobj.is_some_and(can_drop_data_object);
        *self.has_payload.borrow_mut() = ok;
        let eff = self.callback.on_drag_enter(ok, POINT { x: pt.x, y: pt.y });
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = eff;
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let ok = *self.has_payload.borrow();
        let eff = self.callback.on_drag_over(ok, POINT { x: pt.x, y: pt.y });
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = eff;
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        *self.has_payload.borrow_mut() = false;
        self.callback.on_drag_leave();
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Option<&IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        *self.has_payload.borrow_mut() = false;
        let extracted = pdataobj
            .map(extract_dropped_data_object)
            .unwrap_or_default();
        let eff = self.callback.on_drop(extracted, POINT { x: pt.x, y: pt.y });
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = eff;
            }
        }
        Ok(())
    }
}

/// WebView2 drop handler that forwards `DragOver` hit-queries and `Drop` payloads to `Coordinator`.
struct WebViewDropCallback {
    host_hwnd: isize,
    _kind: WebViewWindowKind,
    event_tx: mpsc::Sender<ShellEvent>,
}

impl DropCallback for WebViewDropCallback {
    fn on_drag_enter(&self, has_payload: bool, pt_screen: POINT) -> DROPEFFECT {
        self.on_drag_over(has_payload, pt_screen)
    }

    fn on_drag_over(&self, has_payload: bool, pt_screen: POINT) -> DROPEFFECT {
        if !has_payload {
            return DROPEFFECT_NONE;
        }
        let mut client_pt = pt_screen;
        unsafe {
            let _ = ScreenToClient(HWND(self.host_hwnd as *mut _), &mut client_pt);
        }
        let (tx, mut rx) = oneshot::channel::<DropHitTarget>();
        if self
            .event_tx
            .try_send(ShellEvent::WebViewDropQuery {
                hwnd: self.host_hwnd,
                x_client: client_pt.x,
                y_client: client_pt.y,
                reply: tx,
            })
            .is_ok()
        {
            // Brief wait so UI hit-testing responds synchronously during OLE DragOver without blocking pump long.
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(25) {
                match rx.try_recv() {
                    Ok(hit) => {
                        return if hit.accepted {
                            DROPEFFECT_COPY
                        } else {
                            DROPEFFECT_NONE
                        };
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    Err(oneshot::error::TryRecvError::Closed) => break,
                }
            }
        }
        DROPEFFECT_COPY
    }

    fn on_drag_leave(&self) {
        let _ = self.event_tx.try_send(ShellEvent::WebViewDragLeft {
            hwnd: self.host_hwnd,
        });
    }

    fn on_drop(&self, dropped: ExtractedDrop, pt_screen: POINT) -> DROPEFFECT {
        if dropped.items.is_empty() && !dropped.too_many_virtual {
            return DROPEFFECT_NONE;
        }
        let mut client_pt = pt_screen;
        unsafe {
            let _ = ScreenToClient(HWND(self.host_hwnd as *mut _), &mut client_pt);
        }
        let _ = self.event_tx.try_send(ShellEvent::WebViewDropped {
            hwnd: self.host_hwnd,
            x_client: client_pt.x,
            y_client: client_pt.y,
            items: dropped.items,
            too_many_virtual: dropped.too_many_virtual,
        });
        DROPEFFECT_COPY
    }
}

/// Finds WebView2 child HWNDs (`Chrome_WidgetWin_0`, `Chrome_WidgetWin_1`, `Chrome_RenderWidgetHostHWND`)
/// and replaces their `IDropTarget` with Rust's `NativeDropTarget`.
pub fn attach_webview_drop_target(
    host_hwnd: isize,
    kind: WebViewWindowKind,
    event_tx: mpsc::Sender<ShellEvent>,
) -> usize {
    if host_hwnd == 0 {
        return 0;
    }
    let host = HWND(host_hwnd as *mut _);
    if !unsafe { IsWindow(host).as_bool() } {
        return 0;
    }

    let mut targets = collect_webview_child_hwnds(host);
    if !targets.contains(&host) {
        targets.push(host);
    }

    let mut attached = 0usize;
    for target in targets {
        let cb = Arc::new(WebViewDropCallback {
            host_hwnd,
            _kind: kind,
            event_tx: event_tx.clone(),
        });
        let drop_target: IDropTarget = NativeDropTarget::new(cb).into();
        unsafe {
            let _ = RevokeDragDrop(target);
            if RegisterDragDrop(target, &drop_target).is_ok() {
                attached += 1;
            }
        }
    }
    attached
}

pub fn collect_webview_child_hwnds(parent: HWND) -> Vec<HWND> {
    struct Ctx {
        found: Vec<HWND>,
    }
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut Ctx);
        let mut buf = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Chrome_WidgetWin_0" | "Chrome_WidgetWin_1" | "Chrome_RenderWidgetHostHWND"
            ) {
                ctx.found.push(hwnd);
            }
        }
        BOOL(1)
    }

    let mut ctx = Ctx { found: Vec::new() };
    unsafe {
        let _ = EnumChildWindows(
            parent,
            Some(enum_proc),
            LPARAM(&mut ctx as *mut Ctx as isize),
        );
    }
    ctx.found
}

/// Minimal in-memory `IDataObject` implementation for self-tests and unit tests.
#[implement(IDataObject)]
pub struct MemoryDataObject {
    entries: Vec<(u16, Vec<u8>)>,
}

impl MemoryDataObject {
    pub fn from_entries(entries: Vec<(u16, Vec<u8>)>) -> Self {
        Self { entries }
    }

    pub fn cf_file_group_descriptor_w() -> u16 {
        cf_file_group_descriptor_w()
    }

    pub fn cf_file_contents() -> u16 {
        cf_file_contents()
    }

    pub fn cf_uniform_resource_locator_w() -> u16 {
        cf_uniform_resource_locator_w()
    }

    pub fn cf_uniform_resource_locator() -> u16 {
        cf_uniform_resource_locator()
    }

    pub fn cf_moz_url() -> u16 {
        cf_moz_url()
    }

    fn find(&self, cf: u16) -> Option<&[u8]> {
        self.entries
            .iter()
            .find(|(f, _)| *f == cf)
            .map(|(_, b)| b.as_slice())
    }
}

impl windows::Win32::System::Com::IDataObject_Impl for MemoryDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows::core::Result<STGMEDIUM> {
        let fmt = unsafe { &*pformatetcin };
        let Some(bytes) = self.find(fmt.cfFormat) else {
            return Err(DV_E_FORMATETC.into());
        };
        unsafe {
            let mem = windows::Win32::System::Memory::GlobalAlloc(
                windows::Win32::System::Memory::GMEM_MOVEABLE,
                bytes.len(),
            )?;
            let ptr = GlobalLock(mem);
            if ptr.is_null() {
                return Err(E_FAIL.into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = GlobalUnlock(mem);
            let mut stg = STGMEDIUM::default();
            stg.tymed = TYMED_HGLOBAL.0 as u32;
            stg.u.hGlobal = mem;
            Ok(stg)
        }
    }

    fn GetDataHere(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *mut STGMEDIUM,
    ) -> windows::core::Result<()> {
        Err(DV_E_FORMATETC.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> windows::core::HRESULT {
        let fmt = unsafe { &*pformatetc };
        if self.find(fmt.cfFormat).is_some() {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> windows::core::HRESULT {
        if !pformatetcout.is_null() {
            unsafe {
                (*pformatetcout).ptd = std::ptr::null_mut();
            }
        }
        S_OK
    }

    fn SetData(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *const STGMEDIUM,
        _frelease: BOOL,
    ) -> windows::core::Result<()> {
        Err(E_FAIL.into())
    }

    fn EnumFormatEtc(
        &self,
        _dwdirection: u32,
    ) -> windows::core::Result<windows::Win32::System::Com::IEnumFORMATETC> {
        Err(E_FAIL.into())
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Option<&windows::Win32::System::Com::IAdviseSink>,
    ) -> windows::core::Result<u32> {
        Err(E_FAIL.into())
    }

    fn DUnadvise(&self, _dwconnection: u32) -> windows::core::Result<()> {
        Err(E_FAIL.into())
    }

    fn EnumDAdvise(&self) -> windows::core::Result<windows::Win32::System::Com::IEnumSTATDATA> {
        Err(E_FAIL.into())
    }
}
