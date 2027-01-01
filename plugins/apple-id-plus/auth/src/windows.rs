// SPDX-License-Identifier: GPL-2.0-only
use super::{Assertion, Challenge};
use std::ptr::{null, null_mut};
use windows_sys::core::w;
use windows_sys::Win32::{
    Foundation::{HWND, NTE_USER_CANCELLED},
    Networking::WindowsWebServices::*,
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow},
};

fn check_assertion_status(hr: i32) -> Result<(), String> {
    match hr {
        0.. => Ok(()),
        NTE_USER_CANCELLED => Err("Windows security-key verification cancelled".into()),
        _ => Err(format!(
            "Windows security-key verification failed (HRESULT 0x{:08X})",
            hr as u32
        )),
    }
}

#[test]
fn distinguishes_cancellation_from_device_failure() {
    use windows_sys::Win32::Foundation::NTE_DEVICE_NOT_FOUND;
    assert_eq!(check_assertion_status(0), Ok(()));
    assert_eq!(
        check_assertion_status(NTE_USER_CANCELLED).unwrap_err(),
        "Windows security-key verification cancelled"
    );
    let failure = check_assertion_status(NTE_DEVICE_NOT_FOUND).unwrap_err();
    assert!(!failure.contains("cancelled"));
    assert!(failure.contains("0x80090035"));
}

struct Owner(HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: created and destroyed on the calling thread; never shared.
        unsafe {
            DestroyWindow(self.0);
        }
    }
}
struct OwnedAssertion(*mut WEBAUTHN_ASSERTION);
impl Drop for OwnedAssertion {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: only pointers returned by WebAuthNAuthenticatorGetAssertion.
            unsafe {
                WebAuthNFreeAssertion(self.0);
            }
        }
    }
}

// Copy bounded fields while the owning WEBAUTHN_ASSERTION is alive.
unsafe fn copy(ptr: *const u8, len: u32, max: usize) -> Result<Vec<u8>, String> {
    if len as usize > max || (len != 0 && ptr.is_null()) {
        return Err("Windows returned invalid security-key data".into());
    }
    if len == 0 {
        return Ok(Vec::new());
    }
    // SAFETY: caller supplies a Windows-owned field, checked for null and bounded.
    Ok(unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec())
}

pub(super) fn get_assertion(c: &Challenge, data: &[u8]) -> Result<Assertion, String> {
    // Never borrow the foreground window: it may belong to an unrelated app.
    // STATIC is a predefined system class. This hidden top-level window owns
    // the Windows Security modal dialog and lives until the synchronous call ends.
    let owner = Owner(unsafe {
        CreateWindowExW(
            0,
            w!("STATIC"),
            w!("Windrop Apple ID Plus"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        )
    });
    if owner.0.is_null() {
        return Err("cannot create security-key dialog owner".into());
    }
    let mut credentials: Vec<WEBAUTHN_CREDENTIAL> = c
        .credentials
        .iter()
        .map(|id| WEBAUTHN_CREDENTIAL {
            dwVersion: WEBAUTHN_CREDENTIAL_CURRENT_VERSION,
            cbId: id.len() as u32,
            pbId: id.as_ptr() as *mut u8,
            pwszCredentialType: w!("public-key"),
        })
        .collect();
    let client = WEBAUTHN_CLIENT_DATA {
        dwVersion: WEBAUTHN_CLIENT_DATA_CURRENT_VERSION,
        cbClientDataJSON: data.len() as u32,
        pbClientDataJSON: data.as_ptr() as *mut u8,
        pwszHashAlgId: w!("SHA-256"),
    };
    // Version 1 deliberately avoids dependencies on newer Windows API versions.
    // OS collects any key PIN; it never enters windrop stdin, settings or logs.
    let options = WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS {
        dwVersion: WEBAUTHN_AUTHENTICATOR_GET_ASSERTION_OPTIONS_VERSION_1,
        dwTimeoutMilliseconds: 120_000,
        CredentialList: WEBAUTHN_CREDENTIALS {
            cCredentials: credentials.len() as u32,
            pCredentials: credentials.as_mut_ptr(),
        },
        dwAuthenticatorAttachment: WEBAUTHN_AUTHENTICATOR_ATTACHMENT_CROSS_PLATFORM,
        dwUserVerificationRequirement: WEBAUTHN_USER_VERIFICATION_REQUIREMENT_PREFERRED,
        ..Default::default()
    };
    let mut result = OwnedAssertion(null_mut());
    // SAFETY: every input buffer lives through this synchronous call; result is
    // released by RAII even on errors. Only RP apple.com and the validated allowlist
    // reach this function. The OS handles PIN, touch, timeout and user cancellation.
    let hr = unsafe {
        WebAuthNAuthenticatorGetAssertion(
            owner.0,
            w!("apple.com"),
            &client,
            &options,
            &mut result.0,
        )
    };
    check_assertion_status(hr)?;
    if result.0.is_null() {
        return Err("Windows returned no security-key assertion".into());
    }
    // SAFETY: result is owned and non-null until after all fields are copied.
    unsafe {
        let a = &*result.0;
        Ok(Assertion {
            authenticator_data: copy(a.pbAuthenticatorData, a.cbAuthenticatorData, 65536)?,
            signature: copy(a.pbSignature, a.cbSignature, 8192)?,
            credential: copy(a.Credential.pbId, a.Credential.cbId, 1024)?,
            user: copy(a.pbUserId, a.cbUserId, 64)?,
        })
    }
}
