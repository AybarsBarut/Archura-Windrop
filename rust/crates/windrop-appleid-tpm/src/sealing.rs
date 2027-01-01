// SPDX-License-Identifier: GPL-2.0-only
//! TPM2 keyed-hash sealed objects through Windows TBS, with current-user
//! DPAPI protecting the object's independent random authorization value.

use crate::envelope::SealDataKey;
use purecrypto_tpm::{
    commands::CreatePrimaryResult,
    transport::Transport,
    types::{
        constants::{rh, Alg},
        structures::{Buffer, Public, SensitiveCreate},
    },
    Auth, Error, Tpm,
};
use ring::rand::{SecureRandom, SystemRandom};
use std::{ffi::c_void, io, ptr};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    },
    System::TpmBaseServices::*,
};
use zeroize::{Zeroize, Zeroizing};

struct Tbs(*mut c_void);

impl Tbs {
    fn open() -> io::Result<Self> {
        let mut context = ptr::null_mut();
        // TBS_CONTEXT_PARAMS2: includeTpm20=1, all other bits zero.
        let params = TBS_CONTEXT_PARAMS2 {
            version: TBS_CONTEXT_VERSION_TWO,
            Anonymous: TBS_CONTEXT_PARAMS2_0 { asUINT32: 1 << 2 },
        };
        let status = unsafe { Tbsi_Context_Create((&raw const params).cast(), &mut context) };
        if status != TBS_SUCCESS || context.is_null() {
            return Err(io::Error::other(format!(
                "TBS context status 0x{status:08x}"
            )));
        }
        Ok(Self(context))
    }
}

impl Drop for Tbs {
    fn drop(&mut self) {
        unsafe { Tbsip_Context_Close(self.0) };
    }
}

impl Transport for Tbs {
    fn transmit(&mut self, command: &[u8]) -> purecrypto_tpm::Result<Vec<u8>> {
        let mut response = Zeroizing::new(vec![0; 4096]);
        let mut size = response.len() as u32;
        let status = unsafe {
            Tbsip_Submit_Command(
                self.0,
                TBS_COMMAND_LOCALITY_ZERO,
                TBS_COMMAND_PRIORITY_NORMAL,
                command.as_ptr(),
                command.len() as u32,
                response.as_mut_ptr(),
                &mut size,
            )
        };
        if status != TBS_SUCCESS || size as usize > response.len() {
            return Err(Error::Transport(format!(
                "TBS submit status 0x{status:08x}"
            )));
        }
        Ok(response[..size as usize].to_vec())
    }
}

fn tpm_error(err: Error) -> io::Error {
    io::Error::other(err.to_string())
}

fn with_parent<T>(
    action: impl FnOnce(&mut Tpm<Tbs>, &CreatePrimaryResult) -> purecrypto_tpm::Result<T>,
) -> io::Result<T> {
    let mut tpm = Tpm::new(Tbs::open()?);
    let parent = tpm
        .create_primary(
            purecrypto_tpm::types::Handle(rh::OWNER),
            &SensitiveCreate::default(),
            &Public::ecc_storage_parent(Alg::SHA256),
            &mut Auth::Password(&[]),
        )
        .map_err(tpm_error)?;
    let result = action(&mut tpm, &parent);
    let flush = tpm.flush_context(parent.handle);
    result
        .and_then(|value| flush.map(|_| value))
        .map_err(tpm_error)
}

fn dpapi(bytes: &[u8], protect: bool) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(bytes.to_vec());
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_mut_ptr(),
    };
    let mut label = *b"Windrop Apple ID Plus TPM seal authorization v1";
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: label.len() as u32,
        pbData: label.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if output.pbData.is_null() {
        return Err(io::Error::other("DPAPI returned no data"));
    }
    let result = unsafe {
        let output_data = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = Zeroizing::new(output_data.to_vec());
        output_data.zeroize();
        LocalFree(output.pbData.cast());
        result
    };
    Ok(result)
}

fn field(bytes: &[u8]) -> io::Result<(&[u8], &[u8])> {
    let [lo, hi, tail @ ..] = bytes else {
        return Err(invalid());
    };
    let len = u16::from_le_bytes([*lo, *hi]) as usize;
    tail.split_at_checked(len)
        .filter(|(v, _)| !v.is_empty())
        .ok_or_else(invalid)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid sealed data key")
}

pub struct UserTpm;

impl SealDataKey for UserTpm {
    fn seal(&self, key: &[u8; 32]) -> io::Result<Vec<u8>> {
        let mut auth = Zeroizing::new([0u8; 32]);
        SystemRandom::new()
            .fill(auth.as_mut())
            .map_err(|_| io::Error::other("secure random number generation failed"))?;
        let wrapped_auth = dpapi(&*auth, true)?;
        let sealed = with_parent(|tpm, parent| {
            let mut sensitive = SensitiveCreate {
                user_auth: Buffer(auth.to_vec()),
                data: Buffer(key.to_vec()),
            };
            let result = tpm.create(
                parent.handle,
                &parent.name.0,
                &sensitive,
                &Public::sealed_data(Alg::SHA256),
                &mut Auth::Password(&[]),
            );
            sensitive.user_auth.0.zeroize();
            sensitive.data.0.zeroize();
            result
        })?;
        let mut output = Vec::new();
        for bytes in [&sealed.private.0[..], &sealed.public.0, &wrapped_auth] {
            let len = u16::try_from(bytes.len()).map_err(|_| invalid())?;
            output.extend_from_slice(&len.to_le_bytes());
            output.extend_from_slice(bytes);
        }
        Ok(output)
    }

    fn unseal(&self, blob: &[u8]) -> io::Result<Zeroizing<[u8; 32]>> {
        let (private, tail) = field(blob)?;
        let (public, tail) = field(tail)?;
        let (wrapped_auth, rest) = field(tail)?;
        if !rest.is_empty() || blob.len() > 4096 {
            return Err(invalid());
        }
        let auth = dpapi(wrapped_auth, false)?;
        if auth.len() != 32 {
            return Err(invalid());
        }
        let key = with_parent(|tpm, parent| {
            let item = tpm.load(
                parent.handle,
                &parent.name.0,
                &Buffer(private.to_vec()),
                &Buffer(public.to_vec()),
                &mut Auth::Password(&[]),
            )?;
            let result = tpm
                .unseal(item.handle, &item.name.0, &mut Auth::Password(&auth))
                .map(Zeroizing::new);
            let flush = tpm.flush_context(item.handle);
            result.and_then(|value| flush.map(|_| value))
        })?;
        let mut output = Zeroizing::new([0; 32]);
        if key.len() != output.len() {
            return Err(invalid());
        }
        output.copy_from_slice(&key);
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::envelope::{protect, unprotect, Purpose};

    #[test]
    #[ignore = "requires native TPM 2.0 and a current-user DPAPI profile"]
    fn current_user_tpm_roundtrip() {
        let encrypted = protect(&UserTpm, Purpose::Session, b"synthetic test data").unwrap();
        let output = unprotect(&UserTpm, Purpose::Session, &encrypted).unwrap();
        assert_eq!(&*output, b"synthetic test data");
    }
}
