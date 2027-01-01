// SPDX-License-Identifier: GPL-2.0-only
//! Internal TPM helper mode. The desktop must opt in and provide an isolated profile.
use windrop_appleid_tpm::{
    envelope::{self, Purpose},
    sealing::UserTpm,
    signing, KeyId, KEY_REFERENCE,
};
use std::{fs, io, path::Path};

const PROFILE: &str = "appleid-plus-tpm-v1";

pub fn enabled() -> bool {
    std::env::var_os("APPLEID_PLUS_TPM").as_deref() == Some(std::ffi::OsStr::new("1"))
}

fn profile_name(out: &Path) -> bool {
    out.file_name()
        .and_then(|f| f.to_str())
        .is_some_and(|f| f.eq_ignore_ascii_case(PROFILE))
}

pub fn check_profile(out: &Path) -> Result<(), String> {
    if enabled() != profile_name(out) {
        return Err("TPM mode requires its dedicated Apple ID Plus profile".into());
    }
    if enabled() {
        fs::create_dir_all(out).map_err(|err| err.to_string())?;
        let actual = fs::canonicalize(out).map_err(|err| err.to_string())?;
        if !out.is_absolute() || !profile_name(&actual) {
            return Err("TPM profile path must resolve to the dedicated profile".into());
        }
    }
    Ok(())
}

fn purpose(path: &Path) -> Result<Purpose, String> {
    match path.file_name().and_then(|name| name.to_str()) {
        Some("session.plist") => Ok(Purpose::Session),
        Some("gs-token.txt") => Ok(Purpose::AirDropToken),
        Some("contacts.token") => Ok(Purpose::ContactsToken),
        Some("contacts-app-password.tpm") => Ok(Purpose::ContactsAppPassword),
        _ => Err("unknown TPM credential type".into()),
    }
}

pub fn write_secret(path: &Path, data: &[u8]) -> Result<(), String> {
    use io::Write;
    let encrypted = envelope::protect(&UserTpm, purpose(path)?, data).map_err(|e| e.to_string())?;
    let mut pending =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("missing credential directory")?)
            .map_err(|err| err.to_string())?;
    pending
        .write_all(&encrypted)
        .and_then(|()| pending.as_file().sync_all())
        .map_err(|err| err.to_string())?;
    pending.persist(path).map_err(|err| err.error.to_string())?;
    Ok(())
}

pub fn read_secret(path: &Path) -> Result<Vec<u8>, String> {
    use io::Read;
    let mut bytes = Vec::new();
    // The inner parser checks each field; limit the outer file read as well.
    let cap = 1024 * 1024 + 8192;
    fs::File::open(path)
        .and_then(|file| file.take(cap).read_to_end(&mut bytes))
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 == cap {
        return Err("TPM credential exceeds the size limit".into());
    }
    envelope::unprotect(&UserTpm, purpose(path)?, &bytes)
        .map(|plain| plain.to_vec())
        .map_err(|e| e.to_string())
}

/// Build and verify a protected replacement without changing the legacy account.
/// Activation and retirement of the legacy state belong to the desktop, not
/// this helper. The destination must not already contain an account.
pub async fn migrate(
    out: &Path,
    app_password: Option<&str>,
    issue: impl AsyncFnOnce(&Path) -> i32,
) -> Result<(), String> {
    if !enabled() {
        return Err("TPM migration requires TPM mode".into());
    }
    migrate_profile(out, async |stage| {
        if let Some(plain) = app_password {
            crate::log_line("TPM migration: protecting saved contacts app password");
            migrate_app_password(stage, plain)?;
            crate::log_line("TPM migration: verified contacts app password");
        }
        crate::log_line("TPM migration: starting certificate enrollment");
        Ok(issue(stage).await)
    })
    .await
}

fn migrate_app_password(stage: &Path, plain: &str) -> Result<(), String> {
    const CONTEXT: &str = "Contacts app password migration failed";
    if plain.is_empty() || plain.len() > 128 || plain.chars().any(char::is_control) {
        return Err(format!("{CONTEXT}: invalid saved value"));
    }
    let target = stage.join("contacts-app-password.tpm");
    write_secret(&target, plain.as_bytes()).map_err(|e| format!("{CONTEXT}: seal/write: {e}"))?;
    let actual = zeroize::Zeroizing::new(
        read_secret(&target).map_err(|e| format!("{CONTEXT}: read/unseal: {e}"))?,
    );
    if actual.as_slice() != plain.as_bytes() {
        return Err(format!("{CONTEXT}: verification failed"));
    }
    Ok(())
}

pub fn migration_log_path(out: &Path) -> Result<std::path::PathBuf, String> {
    if !enabled() || !out.is_absolute() || !profile_name(out) {
        return Err("TPM migration requires its dedicated Apple ID Plus profile".into());
    }
    Ok(out.with_file_name("appleid-tpm-migration.log"))
}

async fn migrate_profile(
    out: &Path,
    issue: impl AsyncFnOnce(&Path) -> Result<i32, String>,
) -> Result<(), String> {
    use std::os::windows::fs::OpenOptionsExt;
    if !out.is_absolute() || !profile_name(out) {
        return Err("TPM migration requires its dedicated Apple ID Plus profile".into());
    }
    let parent = out.parent().ok_or("missing profile parent")?;
    let _lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(parent.join("appleid-plus-tpm-migration.lock"))
        .map_err(|e| format!("could not lock TPM migration: {e}"))?;
    if !matches!(out.symlink_metadata(), Err(err) if err.kind() == io::ErrorKind::NotFound) {
        return Err("TPM profile already exists; refusing to replace it".into());
    }
    let legacy = parent.join("appleid");
    let old_identity = legacy.join("identity");
    let read_meta =
        |name: &str| -> Result<Vec<u8>, String> { read_bounded(&old_identity.join(name), 8192) };
    let account = read_meta("account.txt")?;
    if !std::str::from_utf8(&account).is_ok_and(|value| !value.trim().is_empty())
        || !String::from_utf8_lossy(&read_meta("source.txt")?)
            .trim_start_matches('\u{feff}')
            .trim()
            .eq_ignore_ascii_case("appleid")
    {
        return Err("only a saved Apple ID login can be migrated".into());
    }
    let temp = tempfile::Builder::new()
        .prefix("appleid-tpm-migration-")
        .tempdir_in(parent)
        .map_err(|e| e.to_string())?;
    let stage = temp.path().join(PROFILE);
    fs::create_dir(&stage).map_err(|e| e.to_string())?;
    migrate_credentials(&legacy, &stage)?;
    // With no status.json in staging, refresh must issue a new certificate
    // for the TPM key, rather than renew the software identity's record.
    let status = issue(&stage).await?;
    crate::log_line(&format!(
        "TPM migration: certificate enrollment returned {status}"
    ));
    let identity = stage.join("identity");
    let cleanup_key = signing::read_key_id(&identity.join(KEY_REFERENCE)).ok();
    let result = publish_migration(
        &stage,
        out,
        &old_identity,
        &account,
        status,
        cleanup_key.as_ref(),
    );
    if let (Err(_), Some(id)) = (&result, cleanup_key) {
        if signing::delete(&id).is_err() {
            let _ = temp.keep();
            eprintln!("could not clean up the uncommitted TPM key");
        }
    }
    result
}

fn migrate_credentials(legacy: &Path, stage: &Path) -> Result<(), String> {
    let mut have_login = false;
    for (name, can_refresh) in [
        ("session.plist", true),
        ("gs-token.txt", true),
        ("contacts.token", false),
    ] {
        let source = legacy.join(name);
        match source.symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Ok(meta) if meta.file_type().is_file() => (),
            _ => return Err(format!("invalid legacy credential: {name}")),
        }
        crate::log_line(&format!("TPM migration: reading legacy {name}"));
        let plain = zeroize::Zeroizing::new(
            crate::secret::read_legacy(&source)
                .map_err(|e| format!("Could not read legacy {name}: {e}"))?,
        );
        if plain.is_empty() {
            return Err(format!("empty legacy credential: {name}"));
        }
        let target = stage.join(name);
        write_secret(&target, &plain).map_err(|e| format!("Could not seal/write {name}: {e}"))?;
        let verified =
            read_secret(&target).map_err(|e| format!("Could not read/unseal {name}: {e}"))?;
        if zeroize::Zeroizing::new(verified).as_slice() != plain.as_slice() {
            return Err(format!("TPM credential verification failed: {name}"));
        }
        crate::log_line(&format!("TPM migration: verified sealed {name}"));
        have_login |= can_refresh;
    }
    if !have_login {
        return Err("no saved Apple ID login or AirDrop token to migrate".into());
    }
    Ok(())
}

fn publish_migration(
    stage: &Path,
    out: &Path,
    old_identity: &Path,
    account: &[u8],
    status: i32,
    key_id: Option<&KeyId>,
) -> Result<(), String> {
    let identity = stage.join("identity");
    if status == 2 {
        return Err("Apple rejected the saved login; sign in again to enable TPM".into());
    }
    if status != 0 {
        return Err("could not issue a TPM AirDrop identity; legacy credentials were kept".into());
    }
    let id = key_id.ok_or("TPM key reference is missing")?;
    let certificate = read_bounded(&identity.join("certificate.der"), 65536)?;
    signing::matches_certificate(id, &certificate).map_err(|e| e.to_string())?;
    if !matches!(identity.join("key.pk8.der").symlink_metadata(), Err(err) if err.kind() == io::ErrorKind::NotFound)
        || read_bounded(&identity.join("validation_record.cms"), 1024 * 1024)?.is_empty()
    {
        return Err("incomplete TPM identity".into());
    }
    fs::write(identity.join("source.txt"), b"appleid").map_err(|e| e.to_string())?;
    fs::write(identity.join("account.txt"), account).map_err(|e| e.to_string())?;
    let contacts = old_identity.join("contact_hashes.txt");
    match contacts.symlink_metadata() {
        Ok(meta) if meta.file_type().is_file() => {
            fs::write(
                identity.join("contact_hashes.txt"),
                read_bounded(&contacts, 8 * 1024 * 1024)?,
            )
            .map_err(|e| e.to_string())?;
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => (),
        _ => return Err("invalid legacy contact list".into()),
    }
    fs::rename(stage, out).map_err(|e| e.to_string())
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    use io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > limit {
        return Err("Apple ID file exceeds size limit".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod migration_tests {
    use super::*;

    fn profile() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let legacy = root.path().join("appleid");
        let identity = legacy.join("identity");
        fs::create_dir_all(&identity).unwrap();
        fs::write(identity.join("account.txt"), b"test@example.invalid").unwrap();
        fs::write(identity.join("source.txt"), b"appleid").unwrap();
        fs::write(identity.join("key.pk8.der"), b"legacy-key-fixture").unwrap();
        root
    }

    #[test]
    fn app_password_error_identifies_the_stage_without_echoing_the_value() {
        let root = tempfile::tempdir().unwrap();
        let rejected = "synthetic-secret\n";
        let error = migrate_app_password(root.path(), rejected).unwrap_err();
        assert_eq!(
            error,
            "Contacts app password migration failed: invalid saved value"
        );
        assert!(!root.path().join("contacts-app-password.tpm").exists());
    }

    #[test]
    #[ignore = "requires native TPM and current-user DPAPI; uses a synthetic app password"]
    fn seals_and_verifies_the_saved_contacts_app_password() {
        let root = tempfile::tempdir().unwrap();
        migrate_app_password(root.path(), "synthetic-test-password").unwrap();
        assert_eq!(
            read_secret(&root.path().join("contacts-app-password.tpm")).unwrap(),
            b"synthetic-test-password"
        );
    }

    #[tokio::test]
    async fn rejects_plaintext_credentials_and_does_not_replace_destination() {
        let root = profile();
        let legacy = root.path().join("appleid");
        let target = root.path().join(PROFILE);
        fs::write(legacy.join("session.plist"), b"not DPAPI").unwrap();
        let result = migrate_profile(&target, async |_| panic!("must not reach issuer")).await;
        assert!(result.unwrap_err().contains("not protected"));
        assert!(!target.exists());
        fs::create_dir(&target).unwrap();
        fs::write(target.join("sentinel"), b"existing profile").unwrap();
        let result = migrate_profile(&target, async |_| panic!("must not reach issuer")).await;
        assert!(result.unwrap_err().contains("already exists"));
        assert_eq!(
            fs::read(target.join("sentinel")).unwrap(),
            b"existing profile"
        );
    }

    #[tokio::test]
    #[ignore = "requires native TPM and current-user DPAPI; uses only synthetic credentials"]
    async fn migrates_existing_dpapi_credentials_and_keeps_originals_if_issuance_fails() {
        let root = profile();
        let legacy = root.path().join("appleid");
        let source = legacy.join("session.plist");
        let target = root.path().join(PROFILE);
        let plain = b"synthetic existing session";
        crate::secret::write_legacy_fixture(&source, plain).unwrap();
        let original = fs::read(&source).unwrap();
        let result = migrate_profile(&target, async |stage| {
            assert_eq!(read_secret(&stage.join("session.plist")).unwrap(), plain);
            assert!(crate::secret::read_legacy(&stage.join("session.plist")).is_err());
            assert!(!stage.join("identity").join("key.pk8.der").exists());
            Ok(2)
        })
        .await;
        assert!(result.unwrap_err().contains("sign in again"));
        assert!(!target.exists());
        assert_eq!(fs::read(source).unwrap(), original);
        assert_eq!(
            fs::read(legacy.join("identity/key.pk8.der")).unwrap(),
            b"legacy-key-fixture"
        );
    }

    #[tokio::test]
    #[ignore = "requires native TPM and current-user DPAPI; uses a local test issuer"]
    async fn publishes_sealed_credentials_and_tpm_certificate_together() {
        let root = profile();
        let legacy = root.path().join("appleid");
        let target = root.path().join(PROFILE);
        crate::secret::write_legacy_fixture(&legacy.join("gs-token.txt"), b"synthetic token")
            .unwrap();
        fs::write(
            legacy.join("identity/contact_hashes.txt"),
            b"contact fixture",
        )
        .unwrap();

        let id = KeyId::random().unwrap();
        let key = signing::create(&id).unwrap();
        // The guard deletes the test key even if this test panics.
        let _cleanup = PendingKey {
            id: id.clone(),
            keep: false,
        };
        let csr = signing::airdrop_csr(key).unwrap();
        let request = rcgen::CertificateSigningRequestParams::from_pem(&csr).unwrap();
        let issuer_key = rcgen::KeyPair::generate().unwrap();
        let issuer = rcgen::CertificateParams::default()
            .self_signed(&issuer_key)
            .unwrap();
        let leaf = request.signed_by(&issuer, &issuer_key).unwrap();
        migrate_profile(&target, async |stage| {
            let identity = stage.join("identity");
            fs::create_dir(&identity).unwrap();
            fs::write(identity.join(KEY_REFERENCE), id.as_str()).unwrap();
            fs::write(identity.join("certificate.der"), leaf.der()).unwrap();
            fs::write(identity.join("validation_record.cms"), b"synthetic record").unwrap();
            Ok(0)
        })
        .await
        .unwrap();

        let identity = target.join("identity");
        assert_eq!(
            read_secret(&target.join("gs-token.txt")).unwrap(),
            b"synthetic token"
        );
        assert_eq!(
            fs::read(identity.join("account.txt")).unwrap(),
            b"test@example.invalid"
        );
        assert_eq!(
            fs::read(identity.join("contact_hashes.txt")).unwrap(),
            b"contact fixture"
        );
        assert!(!identity.join("key.pk8.der").exists());
        assert!(legacy.join("identity/key.pk8.der").exists());
        signing::matches_certificate(&id, leaf.der()).unwrap();
    }
}

pub enum Enrollment {
    Software(Vec<u8>),
    Tpm(PendingKey),
}

pub struct PendingKey {
    id: KeyId,
    keep: bool,
}

impl Drop for PendingKey {
    fn drop(&mut self) {
        if !self.keep && signing::delete(&self.id).is_err() {
            eprintln!("could not clean up the pending AirDrop TPM key");
        }
    }
}

impl Enrollment {
    pub fn prepare(
        software: impl FnOnce() -> Result<(Vec<u8>, String), String>,
    ) -> Result<(Self, String), String> {
        if !enabled() {
            return software().map(|(key, csr)| (Self::Software(key), csr));
        }
        let id = KeyId::random().map_err(|err| err.to_string())?;
        let key = signing::create(&id).map_err(|err| err.to_string())?;
        let pending = PendingKey { id, keep: false };
        let csr = signing::airdrop_csr(key).map_err(|err| err.to_string())?;
        Ok((Self::Tpm(pending), csr))
    }

    pub fn key_file(&self) -> (&'static str, &[u8]) {
        match self {
            Self::Software(key) => ("key.pk8.der", key.as_slice()),
            Self::Tpm(pending) => (KEY_REFERENCE, pending.id.as_str().as_bytes()),
        }
    }

    pub fn commit(
        &mut self,
        dir: &Path,
        leaf: &[u8],
        write: impl FnOnce(&Self, &Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let Self::Tpm(pending) = self else {
            return write(self, dir);
        };
        signing::matches_certificate(&pending.id, leaf).map_err(|e| e.to_string())?;
        let parent = dir.parent().ok_or("missing TPM profile directory")?;
        let staging = tempfile::Builder::new()
            .prefix("identity-stage-")
            .tempdir_in(parent)
            .map_err(|e| e.to_string())?;
        let next = staging.path().join("identity");
        let backup = staging.path().join("previous");
        write(self, &next)?;
        let previous = match dir.symlink_metadata() {
            Ok(meta) if meta.file_type().is_dir() => {
                let id =
                    signing::read_key_id(&dir.join(KEY_REFERENCE)).map_err(|e| e.to_string())?;
                for name in ["contact_hashes.txt", "source.txt", "account.txt"] {
                    match fs::copy(dir.join(name), next.join(name)) {
                        Ok(_) => (),
                        Err(err) if err.kind() == io::ErrorKind::NotFound => (),
                        Err(err) => return Err(err.to_string()),
                    }
                }
                fs::rename(dir, &backup).map_err(|e| e.to_string())?;
                Some(id)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => None,
            Ok(_) => return Err("unexpected destination for TPM identity".into()),
            Err(err) => return Err(err.to_string()),
        };
        if let Err(error) = fs::rename(&next, dir) {
            if previous.is_some() && fs::rename(&backup, dir).is_err() {
                // Preserve the previous identity for recovery, including its key.
                let _ = staging.keep();
                return Err("TPM identity activation and restoration failed".into());
            }
            return Err(error.to_string());
        }
        if let Self::Tpm(pending) = self {
            pending.keep = true;
        }
        if let Some(id) = previous {
            if signing::delete(&id).is_err() {
                let _ = staging.keep();
                eprintln!("could not retire the previous AirDrop TPM key");
            }
        }
        Ok(())
    }
}
