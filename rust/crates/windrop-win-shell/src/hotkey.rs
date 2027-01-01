// SPDX-License-Identifier: GPL-2.0-only
//! Global shortcut (`RegisterHotKey`) and active Explorer selection via `Shell.Application` COM
//! (`app/client/Hotkey.cs` & `Shell.cs`).

use crate::d2d::ensure_com_sta;
use std::path::PathBuf;
use windows::core::{Interface, BSTR, VARIANT};
use windows::Win32::Foundation::VARIANT_BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSIDFromProgID, CoCreateInstance, IDispatch, CLSCTX_LOCAL_SERVER, DISPATCH_METHOD,
    DISPATCH_PROPERTYGET, DISPPARAMS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

pub const HOTKEY_ID: i32 = 0x6E6B; // "nk"
pub const DEFAULT_HOTKEY: &str = "Win+Shift+D";

/// Parses `"Ctrl+Alt+K"` / `"Win+Shift+D"` into `(modifiers, vk)`.
/// Requires at least one modifier and one non-modifier key.
pub fn try_parse_combo(combo: &str) -> Option<(u32, u32)> {
    let mut mods = 0u32;
    let mut vk: Option<u32> = None;

    for raw in combo.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL.0,
            "alt" => mods |= MOD_ALT.0,
            "shift" => mods |= MOD_SHIFT.0,
            "win" | "windows" => mods |= MOD_WIN.0,
            _ => {
                if vk.is_some() {
                    return None;
                }
                vk = parse_key_vk(part);
                vk?;
            }
        }
    }

    match (mods, vk) {
        (m, Some(k)) if m != 0 => Some((m, k)),
        _ => None,
    }
}

fn parse_key_vk(key: &str) -> Option<u32> {
    let u = key.trim().to_ascii_uppercase();
    if u.len() == 1 {
        let b = u.as_bytes()[0];
        if b.is_ascii_uppercase() || b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if u.len() == 2 && u.starts_with('D') {
        let b = u.as_bytes()[1];
        if b.is_ascii_digit() {
            return Some(b as u32);
        }
    }
    if let Some(rest) = u.strip_prefix('F') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=24).contains(&n) {
                return Some(0x70 + (n - 1)); // VK_F1..VK_F24
            }
        }
    }
    match u.as_str() {
        "SPACE" => Some(0x20),
        "ENTER" | "RETURN" => Some(0x0D),
        "TAB" => Some(0x09),
        "ESCAPE" | "ESC" => Some(0x1B),
        "BACK" | "BACKSPACE" => Some(0x08),
        "DELETE" | "DEL" => Some(0x2E),
        "INSERT" | "INS" => Some(0x2D),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "PAGEUP" | "PRIOR" => Some(0x21),
        "PAGEDOWN" | "NEXT" => Some(0x22),
        "LEFT" => Some(0x25),
        "UP" => Some(0x26),
        "RIGHT" => Some(0x27),
        "DOWN" => Some(0x28),
        "OEMPLUS" | "PLUS" => Some(0xBB),
        "OEMMINUS" | "MINUS" => Some(0xBD),
        "OEMCOMMA" | "COMMA" => Some(0xBC),
        "OEMPERIOD" | "PERIOD" => Some(0xBE),
        _ => None,
    }
}

/// Formats `"Win+Shift+D"` / `"Ctrl+D1"` as `"Win + Shift + D"` / `"Ctrl + 1"`.
pub fn format_display(combo: &str) -> String {
    combo
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let bytes = p.as_bytes();
            if bytes.len() == 2
                && (bytes[0] == b'D' || bytes[0] == b'd')
                && bytes[1].is_ascii_digit()
            {
                &p[1..]
            } else {
                p
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Manages `RegisterHotKey` on an owned Win32 HWND.
pub struct HotkeyHandle {
    hwnd: HWND,
    registered: bool,
}

impl HotkeyHandle {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered: false,
        }
    }

    pub fn update(&mut self, enabled: bool, combo: &str) -> bool {
        self.unregister();
        if !enabled {
            return true;
        }
        let Some((mods, vk)) = try_parse_combo(combo) else {
            return false;
        };
        let ok = unsafe {
            RegisterHotKey(
                self.hwnd,
                HOTKEY_ID,
                HOT_KEY_MODIFIERS(mods | MOD_NOREPEAT.0),
                vk,
            )
            .is_ok()
        };
        self.registered = ok;
        ok
    }

    pub fn unregister(&mut self) {
        if self.registered && !self.hwnd.0.is_null() {
            unsafe {
                let _ = UnregisterHotKey(self.hwnd, HOTKEY_ID);
            }
            self.registered = false;
        }
    }

    pub fn is_hotkey_message(wparam: WPARAM, _lparam: LPARAM) -> bool {
        wparam.0 as i32 == HOTKEY_ID
    }
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        self.unregister();
    }
}

/// Returns files/folders selected in the foreground Windows Explorer window (`Shell.Application`).
pub fn explorer_selection() -> Vec<PathBuf> {
    ensure_com_sta();
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return Vec::new();
        }
        let fg_val = fg.0 as isize;
        let Ok(clsid) = CLSIDFromProgID(windows::core::w!("Shell.Application")) else {
            return Vec::new();
        };
        let Ok(shell): windows::core::Result<IDispatch> =
            CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER)
        else {
            return Vec::new();
        };

        let Some(windows_disp) = dispatch_get(&shell, "Windows") else {
            return Vec::new();
        };
        let count = dispatch_get_i32(&windows_disp, "Count").unwrap_or(0);
        for i in 0..count {
            let Some(win) = dispatch_call_i32(&windows_disp, "Item", i) else {
                continue;
            };
            let Some(hwnd_val) = dispatch_get_isize(&win, "HWND") else {
                continue;
            };
            if hwnd_val != fg_val {
                continue;
            }
            let Some(doc) = dispatch_get(&win, "Document") else {
                continue;
            };
            let Some(selected) = dispatch_call(&doc, "SelectedItems") else {
                continue;
            };
            let sel_count = dispatch_get_i32(&selected, "Count").unwrap_or(0);
            let mut picked = Vec::with_capacity(sel_count.max(0) as usize);
            for j in 0..sel_count {
                if let Some(item) = dispatch_call_i32(&selected, "Item", j) {
                    if let Some(path) = dispatch_get_string(&item, "Path") {
                        if !path.is_empty() {
                            picked.push(PathBuf::from(path));
                        }
                    }
                }
            }
            return picked;
        }
    }
    Vec::new()
}

unsafe fn get_dispid(disp: &IDispatch, name: &str) -> Option<i32> {
    let wide = BSTR::from(name);
    let mut ptr = wide.as_ptr();
    let mut dispid = 0i32;
    disp.GetIDsOfNames(
        &windows::core::GUID::zeroed(),
        &mut ptr as *mut *const u16 as *mut windows::core::PCWSTR,
        1,
        0x0409,
        &mut dispid,
    )
    .ok()?;
    Some(dispid)
}

unsafe fn invoke_no_args(disp: &IDispatch, name: &str, flags: u16) -> Option<VARIANT> {
    let dispid = get_dispid(disp, name)?;
    let mut params = DISPPARAMS::default();
    let mut result = VARIANT::default();
    disp.Invoke(
        dispid,
        &windows::core::GUID::zeroed(),
        0x0409,
        windows::Win32::System::Com::DISPATCH_FLAGS(flags),
        &mut params,
        Some(&mut result),
        None,
        None,
    )
    .ok()?;
    Some(result)
}

unsafe fn invoke_one_i32(disp: &IDispatch, name: &str, arg: i32) -> Option<VARIANT> {
    let dispid = get_dispid(disp, name)?;
    let mut v_arg = VARIANT::from(arg);
    let mut params = DISPPARAMS {
        rgvarg: &mut v_arg,
        cArgs: 1,
        ..Default::default()
    };
    let mut result = VARIANT::default();
    disp.Invoke(
        dispid,
        &windows::core::GUID::zeroed(),
        0x0409,
        DISPATCH_METHOD | DISPATCH_PROPERTYGET,
        &mut params,
        Some(&mut result),
        None,
        None,
    )
    .ok()?;
    Some(result)
}

unsafe fn variant_to_dispatch(v: &VARIANT) -> Option<IDispatch> {
    let unk: windows::core::IUnknown = v.try_into().ok()?;
    unk.cast().ok()
}

unsafe fn dispatch_get(disp: &IDispatch, name: &str) -> Option<IDispatch> {
    let v = invoke_no_args(disp, name, (DISPATCH_PROPERTYGET | DISPATCH_METHOD).0)?;
    variant_to_dispatch(&v)
}

unsafe fn dispatch_call(disp: &IDispatch, name: &str) -> Option<IDispatch> {
    let v = invoke_no_args(disp, name, (DISPATCH_METHOD | DISPATCH_PROPERTYGET).0)?;
    variant_to_dispatch(&v)
}

unsafe fn dispatch_call_i32(disp: &IDispatch, name: &str, arg: i32) -> Option<IDispatch> {
    let v = invoke_one_i32(disp, name, arg)?;
    variant_to_dispatch(&v)
}

unsafe fn dispatch_get_i32(disp: &IDispatch, name: &str) -> Option<i32> {
    let v = invoke_no_args(disp, name, DISPATCH_PROPERTYGET.0)?;
    i32::try_from(&v).ok()
}

unsafe fn dispatch_get_isize(disp: &IDispatch, name: &str) -> Option<isize> {
    let v = invoke_no_args(disp, name, DISPATCH_PROPERTYGET.0)?;
    if let Ok(x) = i64::try_from(&v) {
        return Some(x as isize);
    }
    i32::try_from(&v).ok().map(|x| x as isize)
}

unsafe fn dispatch_get_string(disp: &IDispatch, name: &str) -> Option<String> {
    let v = invoke_no_args(disp, name, DISPATCH_PROPERTYGET.0)?;
    let b: BSTR = (&v).try_into().ok()?;
    Some(b.to_string())
}

pub fn unused_variant_bool() -> VARIANT_BOOL {
    VARIANT_BOOL(0)
}
