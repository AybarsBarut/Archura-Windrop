use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use windrop_appleid_tpm::{
    envelope::{self, Purpose},
    sealing::UserTpm,
    signing, KEY_REFERENCE,
};
use windrop_core::{
    appleid::{AppleIdSession, AppleIdentity, MacImport, MacImportError, SignInResult},
    identity::{country_code_for_region, import_contacts_vcf, is_tpm_profile, APPLE_TPM_PROFILE},
    modules::{load_enabled_modules, ModuleSettingsStore, Modules},
    xiaomi_account::XiaomiLyraAccountManager as Lyra,
};
use windrop_win_platform::dpapi::WinDpapiCipher;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    sync::Mutex as AsyncMutex,
};
struct Login {
    child: Child,
    lines: Lines<BufReader<ChildStdout>>,
    email: String,
}
#[derive(Default)]
pub(super) struct Accounts {
    apple: AsyncMutex<Option<Login>>,
    pub(super) xiaomi: AsyncMutex<Option<tokio::task::JoinHandle<Result<String, String>>>>,
}
fn country() -> &'static str {
    let mut locale = [0u16; 85];
    let n = unsafe {
        windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
            locale.as_mut_ptr(),
            locale.len() as i32,
        )
    };
    let name = String::from_utf16_lossy(&locale[..n.saturating_sub(1).max(0) as usize]);
    country_code_for_region(name.rsplit('-').next().unwrap_or_default())
}
fn adi() -> Result<PathBuf, String> {
    Ok(
        PathBuf::from(std::env::var_os("ProgramData").ok_or("ProgramData not set")?)
            .join("Apple Computer/iTunes/adi"),
    )
}
pub(super) fn apple() -> Value {
    let out = AppleIdentity::default_out_dir();
    let signed = AppleIdentity::present(&out);
    json!({"phase":if signed{"signed_in"}else{"signed_out"},"signedIn":signed,
        "email":AppleIdentity::account(&out),"name":AppleIdentity::source(&out),
        "hasLocalState":out.is_dir() || std::env::var_os("LOCALAPPDATA").is_some_and(|p|PathBuf::from(p).join("WirDrop/device.txt").is_file()),
        "expires":AppleIdentity::certificate_until_epoch(&out),"contactsCount":AppleIdentity::contact_count(&out),"error":"","busy":false,
        "adiProvisioned":adi().is_ok_and(|path|path.exists())})
}
pub(super) fn xiaomi() -> Value {
    let account = Lyra::try_load();
    json!({"phase":if account.is_some(){"signed_in"}else{"idle"},"signedIn":account.is_some(),
    "qrDataUrl":null,"userId":account.as_ref().map(|v|v.uid()).unwrap_or_default(),"nickname":"","error":""})
}
fn plus_active(plugins: &Path, enabled: bool) -> bool {
    enabled
        && load_enabled_modules(&plugins.with_file_name("modules.json")).has(Modules::APPLE_ID_PLUS)
}

const APP_PASSWORD_MODULE: &str = "appleidplus";
const APP_PASSWORD_KEY: &str = "contactsAppPassword";
const TPM_CONTACT_PASSWORD: &str = "contacts-app-password.tpm";
const LEGACY_SECRETS: &[&str] = &[
    "session.plist",
    "gs-token.txt",
    "contacts.token",
    "identity/key.pk8.der",
];

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn retire_legacy_credentials(legacy: &Path) -> std::io::Result<()> {
    if AppleIdentity::source(legacy) == "mac" {
        return Err(std::io::Error::other(
            "a separate Mac identity occupies the legacy profile",
        ));
    }
    for name in LEGACY_SECRETS
        .iter()
        .copied()
        .chain(["identity/source.txt", "identity/account.txt"])
    {
        remove_if_present(&legacy.join(name))?;
    }
    Ok(())
}

fn remove_protected_profile(
    out: &Path,
    delete_key: impl FnOnce(&windrop_appleid_tpm::KeyId) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // Signing out must work without a usable TPM. The key left behind cannot be
    // exported, and signs for nobody once its certificate and session are gone.
    let key = AppleIdentity::dir(out).join(KEY_REFERENCE);
    match signing::read_key_id(&key) {
        Ok(id) => {
            if let Err(error) = delete_key(&id) {
                eprintln!("appleid: the TPM key could not be deleted: {error}");
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
        Err(error) => eprintln!("appleid: the TPM key reference cannot be read: {error}"),
    }
    std::fs::remove_dir_all(out)
}

#[cfg(test)]
#[test]
fn sign_out_removes_protected_profile_when_cng_key_is_already_gone() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join(APPLE_TPM_PROFILE);
    let identity = AppleIdentity::dir(&out);
    std::fs::create_dir_all(&identity).unwrap();
    std::fs::write(identity.join(KEY_REFERENCE), b"00112233445566778899aabbccddeeff").unwrap();
    std::fs::write(out.join("session.plist"), b"fixture").unwrap();
    // signing::delete returns success when CNG reports a missing key.
    remove_protected_profile(&out, |id| {
        assert_eq!(id.as_str(), "00112233445566778899aabbccddeeff");
        Ok(())
    }).unwrap();
    assert!(!out.exists());
}

#[cfg(test)]
#[test]
fn sign_out_removes_protected_profile_without_a_usable_tpm() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join(APPLE_TPM_PROFILE);
    let identity = AppleIdentity::dir(&out);
    for reference in [b"00112233445566778899aabbccddeeff".as_slice(), b"damaged"] {
        std::fs::create_dir_all(&identity).unwrap();
        std::fs::write(identity.join(KEY_REFERENCE), reference).unwrap();
        std::fs::write(out.join("session.plist"), b"fixture").unwrap();
        remove_protected_profile(&out, |_| Err(std::io::Error::other("provider unavailable")))
            .unwrap();
        assert!(!out.exists());
    }
}

/// The contacts password of a protected profile: None when none is saved, an
/// error when the TPM cannot open the saved one. Blocks on the TPM.
fn unseal_app_password(out: &Path) -> std::io::Result<Option<String>> {
    use std::io::Read;
    let file = match std::fs::File::open(out.join(TPM_CONTACT_PASSWORD)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let mut encrypted = Vec::new();
    file.take(8192).read_to_end(&mut encrypted)?;
    let value = envelope::unprotect(&UserTpm, Purpose::ContactsAppPassword, &encrypted)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(std::str::from_utf8(&value)
        .ok()
        .and_then(clean_app_password)
        .map(str::to_owned))
}

#[cfg(test)]
#[test]
fn an_unreadable_sealed_password_is_not_reported_as_missing() {
    let root = tempfile::tempdir().unwrap();
    assert!(unseal_app_password(root.path()).unwrap().is_none());
    std::fs::write(root.path().join(TPM_CONTACT_PASSWORD), b"damaged").unwrap();
    assert!(unseal_app_password(root.path()).is_err());
}

fn clean_app_password(value: &str) -> Option<&str> {
    let value = value.trim();
    (!value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control))
        .then_some(value)
}

fn required<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v[k].as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{k} required"))
}
impl Desktop {
    fn account_patch(&self, patch: &Value) -> Reply {
        self.core.update_settings(patch).map_err(err)?;
        Ok(json!({"saved":true}))
    }
    fn helper(&self, mode: &str) -> Result<Command, String> {
        let settings = self.core.settings().map_err(err)?;
        let mut out = AppleIdentity::default_out_dir();
        let migration = mode == "--migrate-tpm";
        if migration {
            out = out.with_file_name(APPLE_TPM_PROFILE);
        }
        let protected = is_tpm_profile(&out);
        let plus_installed =
            load_enabled_modules(&self.core.paths().plugins.with_file_name("modules.json"))
                .has(Modules::APPLE_ID_PLUS);
        if protected && !plus_installed {
            return Err(L::t("aid.tpmNeedsPlus"));
        }
        let plus = protected || plus_active(&self.core.paths().plugins, settings.apple_id_plus_on);
        let (folder, name) = if plus {
            ("appleid-plus", "appleid-plus.exe")
        } else {
            ("appleid", "appleid.exe")
        };
        let exe = std::env::current_exe()
            .map_err(err)?
            .with_file_name(folder)
            .join(name);
        if !exe.is_file() {
            return Err(L::t("aid.noTool"));
        }
        if !migration {
            std::fs::create_dir_all(&out).map_err(err)?;
        }
        let mut command = Command::new(&exe);
        command
            .arg(mode)
            .current_dir(exe.parent().unwrap())
            .creation_flags(0x08000000)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("APPLEID_OUT", &out)
            .env("APPLEID_PLUS_TPM", if protected { "1" } else { "0" })
            .env("APPLEID_LOG", out.join("appleid.log"))
            .env("APPLEID_CC", country())
            .env("APPLEID_LANG", &settings.language)
            .env(
                "APPLEID_PLUS_NO_HEADER_FALLBACK",
                if plus && settings.apple_id_plus_no_header_fallback {
                    "1"
                } else {
                    "0"
                },
            )
            .env(
                "APPLEID_PLUS_APP_PASSWORD_CONTACTS",
                if plus && settings.apple_id_plus_app_password_contacts {
                    "1"
                } else {
                    "0"
                },
            );
        for (key, value) in [
            ("APPLEID_CLIENT_INFO", &settings.apple_id_client_info),
            ("APPLEID_USER_AGENT", &settings.apple_id_user_agent),
        ] {
            if let Some(v) = AppleIdSession::clean_header(Some(value)) {
                command.env(key, v);
            }
        }
        Ok(command)
    }
    async fn apple_login(&self, a: &Value, new: bool) -> Reply {
        let mut session = self.accounts.apple.lock().await;
        let (mut login, input) = if new {
            session.take();
            let email = required(a, "email")?.trim().to_owned();
            let password = required(a, "password")?;
            let mut child = self
                .helper("--json")?
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(err)?;
            let lines = BufReader::new(child.stdout.take().ok_or("missing output pipe")?).lines();
            let input = json!({"email":email,"password":password,"model":"MacBookPro18,3"});
            (
                Login {
                    child,
                    lines,
                    email,
                },
                input,
            )
        } else {
            let code = required(a, "code")?;
            (
                session.take().ok_or("sign-in expired")?,
                json!({"code":code}),
            )
        };
        let pipe = login.child.stdin.as_mut().ok_or("missing input pipe")?;
        pipe.write_all(format!("{input}\n").as_bytes())
            .await
            .map_err(err)?;
        pipe.flush().await.map_err(err)?;
        let mut result = SignInResult::err(L::t("aid.ended"));
        while let Some(line) = login.lines.next_line().await.map_err(err)? {
            let Some((event, msg)) = AppleIdSession::parse_sign_in_event(&line) else {
                continue;
            };
            match event.as_str() {
                "need_code" => {
                    let mut dto = apple();
                    dto["phase"] = json!("needs_2fa");
                    dto["email"] = json!(login.email);
                    *session = Some(login);
                    return Ok(dto);
                }
                "done" => result = SignInResult::ok(),
                "later" => result = SignInResult::pending(),
                "error" => {
                    result = SignInResult::err(
                        msg["msg"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| L::t("aid.ended")),
                    )
                }
                _ => {}
            }
        }
        let code = login.child.wait().await.map_err(err)?.code().unwrap_or(-1);
        let s = self.core.settings().map_err(err)?;
        let result = AppleIdSession::complete_sign_in(
            &AppleIdentity::default_out_dir(),
            &login.email,
            result,
            code,
            Some(&s.apple_id_client_info),
            Some(&s.apple_id_user_agent),
        );
        if let Some(error) = result.failure {
            return Err(error);
        }
        self.account_patch(&json!({"AppleIdOn":true}))?;
        let mut dto = apple();
        if result.pending {
            dto["phase"] = json!("signing_in");
        }
        Ok(dto)
    }
    fn app_password_store(&self) -> ModuleSettingsStore {
        ModuleSettingsStore::new(self.core.paths().settings.with_file_name("module-settings"))
    }

    async fn load_saved_app_password(&self) -> Result<Option<String>, String> {
        let out = AppleIdentity::default_out_dir();
        if is_tpm_profile(&out) {
            return tokio::task::spawn_blocking(move || unseal_app_password(&out))
                .await
                .map_err(err)?
                .map_err(err);
        }
        Ok(self.load_legacy_app_password())
    }

    /// Asked with every status poll, so it does not use the TPM.
    fn has_saved_app_password(&self) -> bool {
        let out = AppleIdentity::default_out_dir();
        if is_tpm_profile(&out) {
            return out.join(TPM_CONTACT_PASSWORD).is_file();
        }
        self.load_legacy_app_password().is_some()
    }

    fn load_legacy_app_password(&self) -> Option<String> {
        self.app_password_store()
            .load(APP_PASSWORD_MODULE, &WinDpapiCipher)
            .get(APP_PASSWORD_KEY)
            .and_then(|value| clean_app_password(value).map(str::to_owned))
    }

    fn save_saved_app_password(&self, password: &str) -> Result<(), String> {
        let out = AppleIdentity::default_out_dir();
        if is_tpm_profile(&out) {
            use std::io::Write;
            let data =
                envelope::protect(&UserTpm, Purpose::ContactsAppPassword, password.as_bytes())
                    .map_err(err)?;
            let mut pending = tempfile::NamedTempFile::new_in(&out).map_err(err)?;
            pending
                .write_all(&data)
                .and_then(|()| pending.as_file().sync_all())
                .map_err(err)?;
            pending
                .persist(out.join(TPM_CONTACT_PASSWORD))
                .map_err(err)?;
            return Ok(());
        }
        self.app_password_store()
            .save(
                APP_PASSWORD_MODULE,
                APP_PASSWORD_KEY,
                password,
                true,
                &WinDpapiCipher,
            )
            .map_err(|e| format!("{}: {e}", L::t("aid.plusContactKeySaveFailed")))
    }

    pub(super) fn clear_saved_app_password(&self) {
        let out = AppleIdentity::default_out_dir();
        if is_tpm_profile(&out) {
            let _ = remove_if_present(&out.join(TPM_CONTACT_PASSWORD));
        }
        let _ = self
            .app_password_store()
            .remove(APP_PASSWORD_MODULE, APP_PASSWORD_KEY);
    }

    async fn sync_app_password_contacts(&self, email: &str, password: &str) -> Result<(), String> {
        let mut child = self
            .helper("--contacts-app-password")?
            .stdin(Stdio::piped())
            .spawn()
            .map_err(err)?;
        let mut stdin = child.stdin.take().ok_or("missing contacts input pipe")?;
        stdin
            .write_all(format!("{}\n", json!({"email":email,"password":password})).as_bytes())
            .await
            .map_err(err)?;
        drop(stdin);
        let status = tokio::time::timeout(Duration::from_secs(180), child.wait())
            .await
            .map_err(|_| "contacts timeout")?
            .map_err(err)?;
        if status.success() {
            Ok(())
        } else {
            Err("CardDAV helper failed".into())
        }
    }

    async fn enable_apple_tpm(&self) -> Reply {
        let writer = self
            .accounts
            .apple
            .try_lock()
            .map_err(|_| L::t("aid.ended"))?;
        if writer.is_some() {
            return Err(L::t("aid.ended"));
        }
        let legacy = AppleIdentity::default_out_dir();
        if is_tpm_profile(&legacy) {
            return Ok(apple());
        }
        let settings = self.core.settings().map_err(err)?;
        if !plus_active(&self.core.paths().plugins, settings.apple_id_plus_on) {
            return Err(L::t("aid.tpmNeedsPlus"));
        }
        // A Mac-imported key is not an Apple login and cannot be reissued here.
        let source = AppleIdentity::source(&legacy);
        if !source.is_empty() && source != "appleid" {
            return Err(L::t("aid.tpmNeedsLogin"));
        }
        if source.is_empty() && !LEGACY_SECRETS.iter().any(|name| legacy.join(name).exists()) {
            let sealed = envelope::protect(
                &UserTpm,
                Purpose::Session,
                b"Windrop TPM availability test",
            )
            .map_err(err)?;
            envelope::unprotect(&UserTpm, Purpose::Session, &sealed).map_err(err)?;
            let id = windrop_appleid_tpm::KeyId::random().map_err(err)?;
            let probe = signing::create(&id).map_err(err)?;
            let csr = signing::airdrop_csr(probe);
            signing::delete(&id).map_err(err)?;
            csr.map_err(err)?;
            std::fs::create_dir(legacy.with_file_name(APPLE_TPM_PROFILE)).map_err(err)?;
            return Ok(apple());
        }
        let mut child = self
            .helper("--migrate-tpm")?
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(err)?;
        let password = self.load_legacy_app_password().map(zeroize::Zeroizing::new);
        let input = zeroize::Zeroizing::new(
            serde_json::to_vec(&json!({"appPassword":password.as_deref()})).map_err(err)?,
        );
        let mut stdin = child.stdin.take().ok_or("missing migration input")?;
        stdin.write_all(&input).await.map_err(err)?;
        stdin.write_all(b"\n").await.map_err(err)?;
        drop(stdin);
        let result = tokio::time::timeout(Duration::from_secs(600), child.wait_with_output())
            .await
            .map_err(|_| L::t("aid.ended"))?
            .map_err(err)?;
        if !result.status.success() {
            let detail = String::from_utf8_lossy(&result.stderr);
            return Err(format!(
                "{} {}",
                L::t("aid.tpmFailed"),
                detail.lines().last().unwrap_or_default()
            ));
        }
        let out = AppleIdentity::default_out_dir();
        if !is_tpm_profile(&out) || !AppleIdentity::present(&out) {
            return Err(L::t("aid.tpmFailed"));
        }
        self.account_patch(&json!({"AppleIdOn":true}))?;
        let mut status = apple();
        if retire_legacy_credentials(&legacy).is_err()
            || self
                .app_password_store()
                .remove(APP_PASSWORD_MODULE, APP_PASSWORD_KEY)
                .is_err()
        {
            status["warning"] = json!(L::t("aid.tpmCleanupWarning"));
        }
        Ok(status)
    }

    pub(super) async fn account_action(&self, cmd: &str, a: &Value) -> Reply {
        let out = AppleIdentity::default_out_dir();
        let protected = is_tpm_profile(&out);
        match cmd {
            "appleid_enable_tpm" => self.enable_apple_tpm().await,
            "mac_import_apply" if protected => Err(L::t("aid.tpmNoMacImport")),
            "appleid_cancel" => {
                self.accounts.apple.lock().await.take();
                Ok(Value::Null)
            }
            "appleid_status" => {
                let settings = self.core.settings().map_err(err)?;
                let mut status = apple();
                status["plusNoHeaderFallback"] = json!(settings.apple_id_plus_no_header_fallback);
                status["plusAppPasswordContacts"] =
                    json!(settings.apple_id_plus_app_password_contacts);
                let plus_enabled =
                    plus_active(&self.core.paths().plugins, settings.apple_id_plus_on);
                status["tpmEnabled"] = json!(protected);
                status["plusEnabled"] = json!(protected || plus_enabled);
                status["plusHasAppPassword"] = json!(
                    (protected || plus_enabled)
                        && settings.apple_id_plus_app_password_contacts
                        && self.has_saved_app_password()
                );
                Ok(status)
            }
            "appleid_save_app_password" => {
                let settings = self.core.settings().map_err(err)?;
                if !(protected
                    || plus_active(&self.core.paths().plugins, settings.apple_id_plus_on))
                    || !settings.apple_id_plus_app_password_contacts
                {
                    return Err(L::t("aid.plusContactKeyNeeded"));
                }
                let password = clean_app_password(a["password"].as_str().unwrap_or_default())
                    .ok_or_else(|| L::t("aid.plusContactKeyInvalid"))?;
                self.save_saved_app_password(password)?;
                Ok(Value::Null)
            }
            "appleid_clear_app_password" => {
                self.clear_saved_app_password();
                Ok(Value::Null)
            }
            "appleid_sign_in" | "appleid_submit_2fa" => tokio::time::timeout(
                Duration::from_secs(600),
                self.apple_login(a, cmd == "appleid_sign_in"),
            )
            .await
            .map_err(|_| L::t("aid.ended"))?,
            "appleid_sign_out" => {
                let mut writer = self.accounts.apple.lock().await;
                writer.take();
                if protected {
                    // Do not restore a legacy profile or touch shared ADI state.
                    let legacy = out.with_file_name("appleid");
                    let (retired, removed) = tokio::task::spawn_blocking(move || {
                        let retired = if AppleIdentity::source(&legacy) != "mac" {
                            retire_legacy_credentials(&legacy)
                        } else {
                            Ok(())
                        };
                        (retired, remove_protected_profile(&out, signing::delete))
                    })
                    .await
                    .map_err(err)?;
                    removed.map_err(err)?;
                    // A file in use there must not keep the account signed in here.
                    if let Err(error) = retired {
                        eprintln!("appleid: old credentials were not fully removed: {error}");
                    }
                } else {
                    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA not set")?;
                    AppleIdSession::sign_out(&out, Path::new(&local));
                }
                self.clear_saved_app_password();
                self.account_patch(&json!({"AppleIdOn":false}))
            }
            "appleid_reset_adi" => {
                AppleIdSession::move_stale_adi(&adi()?);
                Ok(Value::Null)
            }
            "appleid_refresh" | "appleid_auto_refresh" => {
                let writer = self
                    .accounts
                    .apple
                    .try_lock()
                    .map_err(|_| L::t("aid.ended"))?;
                if writer.is_some() {
                    return Err(L::t("aid.ended"));
                }
                if AppleIdentity::source(&out) != "appleid"
                    || (cmd == "appleid_auto_refresh"
                        && !self.core.settings().map_err(err)?.apple_id_on)
                {
                    return Ok(apple());
                }
                let settings = self.core.settings().map_err(err)?;
                let app_password_contacts = settings.apple_id_plus_app_password_contacts
                    && (protected
                        || plus_active(&self.core.paths().plugins, settings.apple_id_plus_on));
                let supplied_password = match a.get("password") {
                    Some(Value::String(value)) => Some(
                        clean_app_password(value)
                            .ok_or_else(|| L::t("aid.plusContactKeyInvalid"))?
                            .to_owned(),
                    ),
                    _ => None,
                };
                let contact_password = if app_password_contacts && cmd == "appleid_refresh" {
                    Some(match supplied_password.clone() {
                        Some(password) => password,
                        None => self
                            .load_saved_app_password()
                            .await?
                            .ok_or_else(|| L::t("aid.plusContactKeyNeeded"))?,
                    })
                } else {
                    None
                };
                if !self
                    .helper("--refresh")?
                    .status()
                    .await
                    .map_err(err)?
                    .success()
                {
                    return Err(L::t("aid.ended"));
                }
                if app_password_contacts {
                    if let Some(password) = contact_password {
                        let email = AppleIdentity::account(&out);
                        if email.is_empty()
                            || self
                                .sync_app_password_contacts(&email, &password)
                                .await
                                .is_err()
                        {
                            // Identity renewal succeeded and still needs to be published to the receiver.
                            let mut status = apple();
                            status["contactsError"] = json!(L::t("aid.plusContactsFailed"));
                            return Ok(status);
                        }
                        if supplied_password.is_some() {
                            if let Err(error) = self.save_saved_app_password(&password) {
                                let mut status = apple();
                                status["contactsError"] = json!(error);
                                return Ok(status);
                            }
                        }
                    }
                } else {
                    let _ = self.helper("--contacts")?.status().await;
                }
                Ok(apple())
            }
            "appleid_import_contacts_vcf" => {
                let Some(file) = rfd::AsyncFileDialog::new()
                    .add_filter("vCard", &["vcf"])
                    .pick_file()
                    .await
                else {
                    return Ok(json!(0));
                };
                let writer = self
                    .accounts
                    .apple
                    .try_lock()
                    .map_err(|_| L::t("aid.ended"))?;
                if writer.is_some() {
                    return Err(L::t("aid.ended"));
                }
                Ok(json!(import_contacts_vcf(
                    file.path(),
                    &AppleIdentity::dir(&out),
                    country()
                )
                .map_err(err)?))
            }
            "appleid_export_log" => {
                let Some(file) = rfd::AsyncFileDialog::new()
                    .set_file_name("windrop-appleid-log.txt")
                    .save_file()
                    .await
                else {
                    return Ok(Value::Null);
                };
                AppleIdSession::export_log(&out, file.path()).map_err(err)?;
                Ok(json!(file.path()))
            }
            "mac_import_scan" => {
                let mut hits = Vec::new();
                if let Some(home) = std::env::var_os("USERPROFILE") {
                    for sub in ["Downloads", "Desktop", "Documents"] {
                        let folder = PathBuf::from(&home).join(sub);
                        for item in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                            let p = item.path();
                            if [
                                MacImport::CERTIFICATE_FILE,
                                MacImport::KEY_FILE,
                                MacImport::RECORD_FILE,
                            ]
                            .iter()
                            .all(|f| p.join(f).is_file())
                            {
                                hits.push(json!({"path":p,"name":item.file_name().to_string_lossy(),"source":sub,"modified":"","contacts":0,"valid":true}));
                            }
                        }
                    }
                }
                Ok(json!(hits))
            }
            "mac_import_apply" => {
                let writer = self
                    .accounts
                    .apple
                    .try_lock()
                    .map_err(|_| L::t("aid.ended"))?;
                if writer.is_some() {
                    return Err(L::t("aid.ended"));
                }
                let result = MacImport::import(
                    Path::new(required(a, "path")?),
                    &out,
                    a["passphrase"].as_str().filter(|v| !v.is_empty()),
                    a["contacts"]
                        .as_str()
                        .filter(|v| !v.is_empty())
                        .map(Path::new),
                    country(),
                );
                if result.error != MacImportError::None {
                    return Err(format!(
                        "{:?}: {}",
                        result.error,
                        result.missing_file.unwrap_or_default()
                    ));
                }
                self.account_patch(&json!({"AppleIdOn":true}))
            }
            "xiaomi_lyra_start_qr_login" | "xiaomi_lyra_poll_login"
                if !self
                    .core
                    .module_enabled(windrop_core::modules::Modules::XIAOMI) =>
            {
                if let Some(task) = self.accounts.xiaomi.lock().await.take() {
                    task.abort();
                }
                Err(L::t("mx.err.notInstalled"))
            }
            "xiaomi_lyra_start_qr_login" => {
                let mut slot = self.accounts.xiaomi.lock().await;
                if let Some(task) = slot.take() {
                    task.abort();
                }
                let login = Lyra::begin_qr_login().await?;
                let bytes = tokio::fs::read(&login.image_path).await.map_err(err)?;
                *slot = Some(tokio::spawn(async move {
                    login.wait().await.map(|v| v.uid().to_owned())
                }));
                Ok(
                    json!({"phase":"waiting_scan","qrDataUrl":format!("data:image/png;base64,{}",STANDARD.encode(bytes)),
                    "userId":"","nickname":"","error":""}),
                )
            }
            "xiaomi_lyra_poll_login" => {
                let mut slot = self.accounts.xiaomi.lock().await;
                if slot.as_ref().is_some_and(|job| !job.is_finished()) {
                    return Ok(
                        json!({"phase":"waiting_scan","qrDataUrl":null,"userId":"","nickname":"","error":""}),
                    );
                }
                if let Some(task) = slot.take() {
                    task.await.map_err(err)??;
                    self.account_patch(&json!({"XiaomiShareOn":true}))?;
                }
                Ok(xiaomi())
            }
            "xiaomi_lyra_logout" => {
                let mut slot = self.accounts.xiaomi.lock().await;
                if let Some(task) = slot.take() {
                    task.abort();
                    let _ = task.await;
                }
                Lyra::sign_out();
                Ok(Value::Null)
            }
            "xiaomi_lyra_status" => Ok(xiaomi()),
            _ => Err("unknown account action".into()),
        }
    }
}
