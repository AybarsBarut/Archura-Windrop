// SPDX-License-Identifier: GPL-2.0-only
use crate::{storage::wide, tap_net::string, wlan::value};
use std::{
    collections::BTreeMap,
    ptr::{null, null_mut},
};
use uuid::Uuid;
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree, HANDLE},
    Security::{Authorization::ConvertSidToStringSidW, GetTokenInformation, TokenUser, TOKEN_USER},
    Globalization::{GetGeoInfoW, GEO_ISO2},
    System::Registry::*,
};
pub fn is_enterprise_profile(xml: &str) -> bool {
    value(xml, "useOneX").is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
}
#[repr(C)]
struct Session {
    id: u32,
    name: *const u16,
    state: i32,
}
#[link(name = "kernel32")]
extern "system" {
    fn WTSGetActiveConsoleSessionId() -> u32;
}
#[link(name = "wtsapi32")]
extern "system" {
    fn WTSEnumerateSessionsW(
        server: usize,
        reserved: u32,
        version: u32,
        list: *mut *mut Session,
        count: *mut u32,
    ) -> i32;
    fn WTSQueryUserToken(id: u32, token: *mut HANDLE) -> i32;
    fn WTSFreeMemory(p: *mut Session);
}
#[link(name = "advapi32")]
extern "system" {
    fn ImpersonateLoggedOnUser(h: HANDLE) -> i32;
    fn RevertToSelf() -> i32;
}
// Bind a user EAP profile to the current physical console logon. Neither a
// token handle nor a user identifier is passed to the radio or persisted.
pub(crate) fn console_logon() -> Option<u64> {
    use windows_sys::Win32::Security::{TokenStatistics, TOKEN_STATISTICS};
    unsafe {
        let session = WTSGetActiveConsoleSessionId();
        let mut token = null_mut();
        if matches!(session, 0 | u32::MAX) || WTSQueryUserToken(session, &mut token) == 0 {
            return None;
        }
        let mut stats = std::mem::MaybeUninit::<TOKEN_STATISTICS>::zeroed();
        let size = std::mem::size_of::<TOKEN_STATISTICS>() as u32;
        let mut returned = 0;
        let ok = GetTokenInformation(token, TokenStatistics, stats.as_mut_ptr().cast(), size, &mut returned);
        CloseHandle(token);
        if ok == 0 || returned != size || WTSGetActiveConsoleSessionId() != session {
            return None;
        }
        let luid = stats.assume_init().AuthenticationId;
        let value = ((luid.HighPart as u32 as u64) << 32) | u64::from(luid.LowPart);
        (value != 0).then_some(value)
    }
}

struct Impersonation;
impl Drop for Impersonation {
    fn drop(&mut self) {
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort()
        }
    }
}
type Values = BTreeMap<Vec<u16>, (u32, Vec<u8>)>;
trait Store {
    fn read(&self, id: Uuid) -> Option<Values>;
    fn write_empty(&mut self, id: Uuid, v: &Values) -> bool;
    fn delete(&mut self, id: Uuid) -> bool;
}
fn move_key(s: &mut dyn Store, from: Uuid, to: Uuid) -> bool {
    let Some(data) = s.read(from) else {
        return false;
    };
    from != to
        && !data.is_empty()
        && s.write_empty(to, &data)
        && s.read(to).as_ref() == Some(&data)
        && s.read(from).as_ref() == Some(&data)
        && s.delete(from)
}
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}
fn open(root: HKEY, name: &str, access: u32) -> Option<Key> {
    let mut h = null_mut();
    if unsafe { RegOpenKeyExW(root, wide(name).as_ptr(), 0, access, &mut h) } == 0 {
        Some(Key(h))
    } else {
        None
    }
}
impl Store for Key {
    fn read(&self, id: Uuid) -> Option<Values> {
        let k = open(self.0, &id.braced().to_string(), KEY_READ)?;
        let mut out = Values::new();
        for i in 0.. {
            let mut n = 16384;
            let mut name = vec![0u16; n as usize];
            let mut kind = 0;
            let mut len = 0;
            unsafe {
                match RegEnumValueW(
                    k.0,
                    i,
                    name.as_mut_ptr(),
                    &mut n,
                    null(),
                    &mut kind,
                    null_mut(),
                    &mut len,
                ) {
                    259 => return Some(out),
                    0 => {}
                    _ => return None,
                }
                if len > 16 * 1024 * 1024 {
                    return None;
                }
                name.truncate(n as usize);
                name.push(0);
                let mut data = vec![0; len as usize];
                if RegQueryValueExW(
                    k.0,
                    name.as_ptr(),
                    null(),
                    &mut kind,
                    data.as_mut_ptr(),
                    &mut len,
                ) != 0
                {
                    return None;
                }
                data.truncate(len as usize);
                out.insert(name, (kind, data));
            }
        }
        None
    }
    fn write_empty(&mut self, id: Uuid, v: &Values) -> bool {
        unsafe {
            let mut h = null_mut();
            let mut disposition = 0;
            if RegCreateKeyExW(
                self.0,
                wide(&id.braced().to_string()).as_ptr(),
                0,
                null(),
                0,
                KEY_READ | KEY_WRITE,
                null(),
                &mut h,
                &mut disposition,
            ) != 0
            {
                return false;
            }
            let k = Key(h);
            if disposition != REG_CREATED_NEW_KEY && !self.read(id).is_some_and(|d| d.is_empty()) {
                return false;
            }
            v.iter().all(|(name, (t, b))| {
                RegSetValueExW(k.0, name.as_ptr(), 0, *t, b.as_ptr(), b.len() as u32) == 0
            })
        }
    }
    fn delete(&mut self, id: Uuid) -> bool {
        unsafe { RegDeleteKeyW(self.0, wide(&id.braced().to_string()).as_ptr()) == 0 }
    }
}
unsafe fn sid_of(token: HANDLE) -> Option<String> {
    let mut buf = [0u64; 128];
    if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), 1024, &mut 0) == 0 {
        return None;
    }
    let mut p = null_mut();
    if ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut p) == 0 {
        return None;
    }
    let sid = string(p);
    LocalFree(p.cast());
    Some(sid)
}
unsafe fn migrate(token: HANDLE, from: Uuid, to: Uuid) -> bool {
    let Some(sid) = sid_of(token) else {
        return false;
    };
    // HKU is user writable. Never follow keys there with SYSTEM privileges.
    if ImpersonateLoggedOnUser(token) == 0 {
        return false;
    }
    let _guard = Impersonation;
    open(
        HKEY_USERS,
        &format!(r"{sid}\Software\Microsoft\Wlansvc\UserData\Profiles"),
        KEY_READ | KEY_WRITE,
    )
    .is_some_and(|mut k| move_key(&mut k, from, to))
}
pub fn move_user_data(from: Uuid, to: Uuid) -> usize {
    unsafe {
        let mut p = null_mut();
        let mut n = 0;
        let mut moved = 0;
        if WTSEnumerateSessionsW(0, 0, 1, &mut p, &mut n) == 0 {
            return 0;
        }
        for i in 0..n {
            let mut token = null_mut();
            if WTSQueryUserToken((*p.add(i as usize)).id, &mut token) != 0 {
                moved += migrate(token, from, to) as usize;
                CloseHandle(token);
            }
        }
        WTSFreeMemory(p);
        moved
    }
}
fn text(k: &Key, name: &str) -> Option<String> {
    let mut data = [0u16; 32];
    let mut len = std::mem::size_of_val(&data) as u32;
    let mut kind = 0;
    let found = unsafe {
        RegQueryValueExW(k.0, wide(name).as_ptr(), null(), &mut kind, data.as_mut_ptr().cast(), &mut len)
    };
    if found != 0 || kind != REG_SZ {
        return None;
    }
    let used = data.get(..len as usize / 2)?;
    let end = used.iter().position(|c| *c == 0).unwrap_or(used.len());
    Some(String::from_utf16_lossy(&used[..end]))
}
fn region_code(s: &str) -> Option<String> {
    let s = s.trim();
    (s.len() == 2 && s.bytes().all(|c| c.is_ascii_alphabetic())).then(|| s.to_ascii_uppercase())
}
/// "Country or region" in Windows Settings, below one user's registry root.
fn region_below(root: HKEY, prefix: &str) -> Option<String> {
    let k = open(root, &format!(r"{prefix}Control Panel\International\Geo"), KEY_READ)?;
    if let Some(code) = text(&k, "Name").as_deref().and_then(region_code) {
        return Some(code);
    }
    // Older profiles only have the numeric location.
    let nation: i32 = text(&k, "Nation")?.trim().parse().ok()?;
    let mut buf = [0u16; 8];
    let len = unsafe { GetGeoInfoW(nation, GEO_ISO2, buf.as_mut_ptr(), buf.len() as i32, 0) };
    let used = buf.get(..usize::try_from(len).ok()?.checked_sub(1)?)?;
    region_code(&String::from_utf16_lossy(used))
}
unsafe fn region_of(token: HANDLE) -> Option<String> {
    let sid = sid_of(token)?;
    // HKU is user writable, so it is read with the user's own rights.
    if ImpersonateLoggedOnUser(token) == 0 {
        return None;
    }
    let _guard = Impersonation;
    region_below(HKEY_USERS, &format!(r"{sid}\"))
}
/// The region of the user at the screen. The service runs as LocalSystem,
/// whose own profile can name another country.
pub fn signed_in_region() -> Option<String> {
    const ACTIVE: i32 = 0;
    unsafe {
        let mut p = null_mut();
        let mut n = 0;
        if WTSEnumerateSessionsW(0, 0, 1, &mut p, &mut n) == 0 {
            return None;
        }
        let mut found = None;
        for i in 0..n {
            let session = &*p.add(i as usize);
            let mut token = null_mut();
            if session.state == ACTIVE && WTSQueryUserToken(session.id, &mut token) != 0 {
                found = region_of(token);
                CloseHandle(token);
            }
            if found.is_some() {
                break;
            }
        }
        WTSFreeMemory(p);
        found
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_codes_are_two_letters() {
        assert_eq!(region_code(" jp ").as_deref(), Some("JP"));
        for bad in ["", "J", "JPN", "001", "0x", "日"] {
            assert_eq!(region_code(bad), None, "{bad}");
        }
    }
    #[test]
    fn registry_region_matches_windows() {
        use windows_sys::Win32::Globalization::GetUserDefaultGeoName;
        let mut buf = [0u16; 16];
        let len = unsafe { GetUserDefaultGeoName(buf.as_mut_ptr(), 16) };
        let windows = usize::try_from(len).ok().and_then(|n| n.checked_sub(1))
            .and_then(|n| region_code(&String::from_utf16_lossy(&buf[..n])));
        if let Some(found) = region_below(HKEY_CURRENT_USER, "") {
            assert_eq!(Some(found), windows);
        }
    }
}
#[cfg_attr(test, test)]
pub fn selftest() {
    assert!(is_enterprise_profile("<x:useOneX> TRUE </x:useOneX>"));
    assert!(!is_enterprise_profile("not xml"));
    assert!(!is_enterprise_profile("<useOneX>false</useOneX>"));
    struct Mock(BTreeMap<Uuid, Values>, bool);
    impl Store for Mock {
        fn read(&self, id: Uuid) -> Option<Values> {
            self.0.get(&id).cloned()
        }
        fn write_empty(&mut self, id: Uuid, v: &Values) -> bool {
            if self.0.contains_key(&id) {
                return false;
            }
            self.0
                .insert(id, if self.1 { Values::new() } else { v.clone() });
            true
        }
        fn delete(&mut self, id: Uuid) -> bool {
            self.0.remove(&id).is_some()
        }
    }
    let [a, b, c, d] = std::array::from_fn(|_| Uuid::new_v4());
    let val = |v| Values::from([(wide("MSMUserData"), (REG_BINARY, v))]);
    let mut s = Mock(
        BTreeMap::from([(a, val(vec![1, 2, 3])), (c, val(vec![9]))]),
        false,
    );
    assert!(move_key(&mut s, a, b));
    assert!(!move_key(&mut s, a, b));
    assert!(!move_key(&mut s, b, c));
    assert_eq!(s.read(c), Some(val(vec![9])));
    s.1 = true;
    assert!(!move_key(&mut s, b, d));
    assert_eq!(s.read(b), Some(val(vec![1, 2, 3])));
}
