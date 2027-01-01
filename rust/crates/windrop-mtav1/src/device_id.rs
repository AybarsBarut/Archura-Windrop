// SPDX-License-Identifier: GPL-2.0-only
//! The sender id phones remember this PC by.

use sha2::{Digest, Sha256};
use std::sync::OnceLock;
use uuid::Uuid;

/// One v1 identity for the BLE frames, `P2pInfo.id` and WSS `senderId`.
///
/// A phone ignores the credentials of an id it has never seen and only
/// remembers the id (MTA-rs protocol notes, section 4.3). The worker restarts
/// with the service, so a new id per process made each send a first contact
/// (#735). It now lasts until Windows restarts, as in MTA-rs.
#[must_use]
pub fn sender_id() -> String {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        boot_identity().map_or_else(
            || {
                eprintln!("mtav1: no boot identity, using an id for this process only");
                format_id(Uuid::new_v4())
            },
            |(machine, boot)| boot_scoped(&machine, boot),
        )
    })
    .clone()
}

fn format_id(id: Uuid) -> String {
    id.simple().to_string()[..16].to_owned()
}

/// Hashed, so the id on the air does not reveal the machine GUID.
fn boot_scoped(machine: &str, boot: u32) -> String {
    let digest = Sha256::digest(format!("windrop-mtav1:{machine}:{boot}"));
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    format_id(uuid::Builder::from_random_bytes(bytes).into_uuid())
}

#[cfg(not(windows))]
fn boot_identity() -> Option<(String, u32)> {
    None
}

#[cfg(windows)]
fn boot_identity() -> Option<(String, u32)> {
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY};

    let mut guid = [0u8; 128];
    let len = read_hklm(
        r"SOFTWARE\Microsoft\Cryptography",
        "MachineGuid",
        RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
        &mut guid,
    )?;
    let units: Vec<u16> = guid[..len].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    let machine = String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned();

    let mut boot = [0u8; 4];
    // Windows adds one at every start.
    read_hklm(
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management\PrefetchParameters",
        "BootId",
        RRF_RT_REG_DWORD,
        &mut boot,
    )?;
    (!machine.is_empty()).then(|| (machine, u32::from_le_bytes(boot)))
}

#[cfg(windows)]
fn read_hklm(key: &str, name: &str, flags: u32, out: &mut [u8]) -> Option<usize> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE};

    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, name) = (wide(key), wide(name));
    let mut len = u32::try_from(out.len()).ok()?;
    // SAFETY: both strings end in NUL and `len` is the size of `out`.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            flags,
            std::ptr::null_mut(),
            out.as_mut_ptr().cast(),
            &mut len,
        )
    };
    (rc == 0).then_some(len as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_survives_a_worker_restart_but_not_a_reboot() {
        let id = boot_scoped("4c4c4544-0000-1000-8000-000000000001", 439);
        assert_eq!(id.len(), 16);
        assert!(id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(id, boot_scoped("4c4c4544-0000-1000-8000-000000000001", 439));
        assert_ne!(id, boot_scoped("4c4c4544-0000-1000-8000-000000000001", 440));
        assert_ne!(id, boot_scoped("4c4c4544-0000-1000-8000-000000000002", 439));
        assert!(!id.contains("4c4c4544"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_provides_a_boot_identity() {
        // Prefetch can be switched off, which removes BootId. The random id then applies.
        if let Some((machine, boot)) = boot_identity() {
            assert_eq!(machine.len(), 36, "{machine}");
            assert_eq!(sender_id(), boot_scoped(&machine, boot));
        }
        assert_eq!(sender_id(), sender_id());
    }
}
