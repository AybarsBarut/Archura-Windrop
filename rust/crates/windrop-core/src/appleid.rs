// SPDX-License-Identifier: GPL-2.0-only
//! Apple ID identity, Mac certificate/key import, and sign-in/ADI helpers.
//! Mirrors `AppleIdentity.cs`, `PemKey.cs`, `MacImport.cs`, and `AppleIdSession.cs`.

use crate::identity::{
    apple_identity_dir, lock_to_current_user, parse_all_pem_blocks, parse_private_key_pem,
    read_contacts_vcf, PemKeyError, PemKeyKind, TraditionalCipher, CONTACT_HASH_FILE,
};
use crate::l10n::L;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use md5::{Digest as _, Md5};
use pkcs1::der::Encode as _;
use pkcs1::RsaPrivateKey as Pkcs1RsaPrivateKey;
use pkcs8::{AlgorithmIdentifierRef, EncryptedPrivateKeyInfo, ObjectIdentifier, PrivateKeyInfo};
const RSA_OID: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1");
use regex::Regex;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use x509_parser::prelude::*;

static WRITER_GATE: Mutex<()> = Mutex::new(());

// ---------------------------------------------------------------------------
// AppleIdentity (`AppleIdentity.cs`)
// ---------------------------------------------------------------------------

pub struct AppleIdentity;

impl AppleIdentity {
    pub fn default_out_dir() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        crate::identity::apple_profile(&base.join("windrop"))
    }

    pub fn dir(out_dir: &Path) -> PathBuf {
        out_dir.join("identity")
    }

    pub fn present(out_dir: &Path) -> bool {
        crate::airdrop_engine::has_apple_identity(&Self::dir(out_dir))
    }

    pub fn in_use(out_dir: &Path, apple_id_on: bool) -> bool {
        apple_id_on && Self::present(out_dir)
    }

    /// Who can send to this PC right now: `"off"`, `"contacts"`, or `"everyone"`.
    pub fn receiving(
        out_dir: &Path,
        apple_id_on: bool,
        allow: bool,
        receive: &str,
    ) -> &'static str {
        if !allow {
            "off"
        } else if receive == "contacts" && apple_id_on && Self::present(out_dir) {
            "contacts"
        } else {
            "everyone"
        }
    }

    pub fn source(out_dir: &Path) -> String {
        Self::read_marker(out_dir, "source.txt").trim().to_string()
    }

    pub fn account(out_dir: &Path) -> String {
        Self::read_marker(out_dir, "account.txt").trim().to_string()
    }

    pub fn contact_count(out_dir: &Path) -> usize {
        Self::read_marker(out_dir, CONTACT_HASH_FILE)
            .lines()
            .filter(|line| line.trim().len() == 64)
            .count()
    }

    /// 2-byte SHA-256 prefixes (matching Apple AirDrop BLE `0x05` hash slots)
    /// for the owner's own Apple ID record (`validation_record.cms`) and all
    /// imported contacts (`contact_hashes.txt`).
    pub fn ble_contact_short_hashes(out_dir: &Path) -> std::collections::HashSet<[u8; 2]> {
        let mut out = std::collections::HashSet::new();
        let insert_hex = |s: &str, set: &mut std::collections::HashSet<[u8; 2]>| {
            let trimmed = s.trim();
            if trimmed.len() == 64 {
                if let (Ok(b0), Ok(b1)) = (
                    u8::from_str_radix(&trimmed[0..2], 16),
                    u8::from_str_radix(&trimmed[2..4], 16),
                ) {
                    if [b0, b1] != [0, 0] {
                        set.insert([b0, b1]);
                    }
                }
            }
        };

        for line in Self::read_marker(out_dir, CONTACT_HASH_FILE).lines() {
            insert_hex(line, &mut out);
        }

        if let Ok(record) = fs::read(Self::dir(out_dir).join("validation_record.cms")) {
            for hash in MacImport::record_short_hashes(&record) {
                if hash != [0, 0] {
                    out.insert(hash);
                }
            }
        }

        out
    }

    pub fn certificate_until_epoch(out_dir: &Path) -> Option<i64> {
        let der = fs::read(Self::dir(out_dir).join("certificate.der")).ok()?;
        let (_, cert) = X509Certificate::from_der(&der).ok()?;
        Some(cert.validity().not_after.timestamp())
    }

    fn read_marker(out_dir: &Path, name: &str) -> String {
        fs::read_to_string(Self::dir(out_dir).join(name))
            .unwrap_or_default()
            .trim_start_matches('\u{feff}')
            .to_owned()
    }

    pub fn default_identity_dir_from_data(data_dir: &Path) -> PathBuf {
        apple_identity_dir(data_dir)
    }
}

// ---------------------------------------------------------------------------
// PEM RSA Key Decryption (`PemKey.cs`)
// ---------------------------------------------------------------------------

/// Parsed RSA private key represented as PKCS#1 DER + PKCS#1 public key DER + PKCS#8 DER.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedRsaKey {
    pub pkcs1_der: Vec<u8>,
    pub pkcs8_der: Vec<u8>,
    pub public_pkcs1_der: Vec<u8>,
}

/// Decodes and (if encrypted) decrypts a PEM RSA private key (PKCS#1, traditional
/// OpenSSL encrypted PKCS#1 with DES-EDE3/AES-128/AES-192/AES-256 CBC, unencrypted
/// PKCS#8, or PKCS#8 `ENCRYPTED PRIVATE KEY`), returning the parsed [`DecryptedRsaKey`].
pub fn decrypt_rsa_private_key_pem(
    pem: &str,
    passphrase: Option<&str>,
) -> Result<DecryptedRsaKey, PemKeyError> {
    let parsed = parse_private_key_pem(pem)?;
    match parsed.kind {
        PemKeyKind::Pkcs1RsaPrivateKey => {
            rsa_from_pkcs1_der(parsed.der(), PemKeyError::UnsupportedFormat)
        }
        PemKeyKind::Pkcs8PrivateKey => {
            rsa_from_pkcs8_der(parsed.der(), PemKeyError::UnsupportedFormat)
        }
        PemKeyKind::EncryptedPkcs8PrivateKey => {
            let pass = passphrase.ok_or(PemKeyError::NeedsPassphrase)?;
            let enc = EncryptedPrivateKeyInfo::try_from(parsed.der())
                .map_err(|_| PemKeyError::UnsupportedFormat)?;
            let secret = enc
                .decrypt(pass.as_bytes())
                .map_err(|_| PemKeyError::WrongPassphrase)?;
            rsa_from_pkcs8_der(secret.as_bytes(), PemKeyError::UnsupportedFormat)
        }
        PemKeyKind::EncryptedPkcs1RsaPrivateKey(ref enc) => {
            let pass = passphrase.ok_or(PemKeyError::NeedsPassphrase)?;
            let mut key = vec![0u8; enc.cipher.key_len()];
            derive_traditional_evp_key(pass, &enc.iv[..8], &mut key);
            let mut buf = parsed.der().to_vec();
            let pt = match enc.cipher {
                TraditionalCipher::DesEde3Cbc => {
                    cbc::Decryptor::<des::TdesEde3>::new_from_slices(&key, &enc.iv)
                        .map_err(|_| PemKeyError::UnsupportedFormat)?
                        .decrypt_padded_mut::<Pkcs7>(&mut buf)
                        .map_err(|_| PemKeyError::WrongPassphrase)?
                }
                TraditionalCipher::Aes128Cbc => {
                    cbc::Decryptor::<aes::Aes128>::new_from_slices(&key, &enc.iv)
                        .map_err(|_| PemKeyError::UnsupportedFormat)?
                        .decrypt_padded_mut::<Pkcs7>(&mut buf)
                        .map_err(|_| PemKeyError::WrongPassphrase)?
                }
                TraditionalCipher::Aes192Cbc => {
                    cbc::Decryptor::<aes::Aes192>::new_from_slices(&key, &enc.iv)
                        .map_err(|_| PemKeyError::UnsupportedFormat)?
                        .decrypt_padded_mut::<Pkcs7>(&mut buf)
                        .map_err(|_| PemKeyError::WrongPassphrase)?
                }
                TraditionalCipher::Aes256Cbc => {
                    cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &enc.iv)
                        .map_err(|_| PemKeyError::UnsupportedFormat)?
                        .decrypt_padded_mut::<Pkcs7>(&mut buf)
                        .map_err(|_| PemKeyError::WrongPassphrase)?
                }
            };
            rsa_from_pkcs1_der(pt, PemKeyError::WrongPassphrase)
        }
    }
}

fn rsa_from_pkcs1_der(
    pkcs1_der: &[u8],
    err_kind: PemKeyError,
) -> Result<DecryptedRsaKey, PemKeyError> {
    let key = Pkcs1RsaPrivateKey::try_from(pkcs1_der).map_err(|_| err_kind)?;
    let pub_key = key.public_key();
    let public_pkcs1_der = pub_key
        .to_der()
        .map_err(|_| PemKeyError::UnsupportedFormat)?;
    let alg = AlgorithmIdentifierRef {
        oid: RSA_OID,
        parameters: Some(pkcs1::der::asn1::Null.into()),
    };
    let pki = PrivateKeyInfo::new(alg, pkcs1_der);
    let pkcs8_der = pki.to_der().map_err(|_| PemKeyError::UnsupportedFormat)?;
    Ok(DecryptedRsaKey {
        pkcs1_der: pkcs1_der.to_vec(),
        pkcs8_der,
        public_pkcs1_der,
    })
}

fn rsa_from_pkcs8_der(
    pkcs8_der: &[u8],
    err_kind: PemKeyError,
) -> Result<DecryptedRsaKey, PemKeyError> {
    let pki = PrivateKeyInfo::try_from(pkcs8_der).map_err(|_| err_kind.clone())?;
    if pki.algorithm.oid != RSA_OID {
        return Err(PemKeyError::UnsupportedFormat);
    }
    let key = Pkcs1RsaPrivateKey::try_from(pki.private_key).map_err(|_| err_kind)?;
    let public_pkcs1_der = key
        .public_key()
        .to_der()
        .map_err(|_| PemKeyError::UnsupportedFormat)?;
    Ok(DecryptedRsaKey {
        pkcs1_der: pki.private_key.to_vec(),
        pkcs8_der: pkcs8_der.to_vec(),
        public_pkcs1_der,
    })
}

/// Traditional OpenSSL PEM `EVP_BytesToKey` using MD5 with the first 8 IV bytes as salt.
fn derive_traditional_evp_key(passphrase: &str, salt8: &[u8], out_key: &mut [u8]) {
    let pass_bytes = passphrase.as_bytes();
    let mut prev: Option<[u8; 16]> = None;
    let mut offset = 0usize;
    while offset < out_key.len() {
        let mut hasher = Md5::new();
        if let Some(d) = prev {
            hasher.update(d);
        }
        hasher.update(pass_bytes);
        hasher.update(salt8);
        let digest: [u8; 16] = hasher.finalize().into();
        let copy_len = (out_key.len() - offset).min(16);
        out_key[offset..offset + copy_len].copy_from_slice(&digest[..copy_len]);
        offset += copy_len;
        prev = Some(digest);
    }
}

// ---------------------------------------------------------------------------
// MacImport (`MacImport.cs`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacImportError {
    None,
    MissingFile,
    NeedsPassphrase,
    WrongPassphrase,
    UnsupportedKey,
    BadCertificate,
    KeyMismatch,
    ExpiredCertificate,
    BadRecord,
    ContactsUnreadable,
    ReadFailed,
    WriteFailed,
    Busy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacImportResult {
    pub error: MacImportError,
    pub missing_file: Option<String>,
}

impl MacImportResult {
    fn err(error: MacImportError) -> Self {
        Self {
            error,
            missing_file: None,
        }
    }
}

pub struct MacImport;

impl MacImport {
    pub const CERTIFICATE_FILE: &'static str = "certificate.pem";
    pub const KEY_FILE: &'static str = "key.pem";
    pub const RECORD_FILE: &'static str = "validation_record.cms";

    pub fn import(
        folder: &Path,
        out_dir: &Path,
        passphrase: Option<&str>,
        contacts_file: Option<&Path>,
        country_code: &str,
    ) -> MacImportResult {
        let Ok(_guard) = WRITER_GATE.try_lock() else {
            return MacImportResult::err(MacImportError::Busy);
        };

        for name in [Self::CERTIFICATE_FILE, Self::KEY_FILE, Self::RECORD_FILE] {
            if !folder.join(name).exists() {
                return MacImportResult {
                    error: MacImportError::MissingFile,
                    missing_file: Some(name.to_string()),
                };
            }
        }

        let Ok(cert_pem) = fs::read_to_string(folder.join(Self::CERTIFICATE_FILE)) else {
            return MacImportResult::err(MacImportError::ReadFailed);
        };
        let certs_der: Vec<Vec<u8>> = parse_all_pem_blocks(&cert_pem)
            .into_iter()
            .filter(|b| b.label == "CERTIFICATE")
            .map(|b| b.der)
            .collect();
        if certs_der.is_empty() {
            return MacImportResult::err(MacImportError::BadCertificate);
        }

        let mut parsed_certs = Vec::with_capacity(certs_der.len());
        for der in &certs_der {
            let Ok((_, c)) = X509Certificate::from_der(der) else {
                return MacImportResult::err(MacImportError::BadCertificate);
            };
            parsed_certs.push(c);
        }

        let Ok(key_pem) = fs::read_to_string(folder.join(Self::KEY_FILE)) else {
            return MacImportResult::err(MacImportError::ReadFailed);
        };
        let rsa_key = match decrypt_rsa_private_key_pem(&key_pem, passphrase) {
            Ok(k) => k,
            Err(PemKeyError::NeedsPassphrase) => {
                return MacImportResult::err(MacImportError::NeedsPassphrase)
            }
            Err(PemKeyError::WrongPassphrase) => {
                return MacImportResult::err(MacImportError::WrongPassphrase)
            }
            Err(PemKeyError::UnsupportedFormat) => {
                return MacImportResult::err(MacImportError::UnsupportedKey)
            }
        };

        let expected_pub_der = &rsa_key.public_pkcs1_der;

        let leaf_idx = parsed_certs
            .iter()
            .position(|c| cert_rsa_key_matches(c, expected_pub_der));
        let Some(leaf_idx) = leaf_idx else {
            return MacImportResult::err(MacImportError::KeyMismatch);
        };
        let leaf = &parsed_certs[leaf_idx];
        let leaf_der = &certs_der[leaf_idx];

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        if leaf.validity().not_after.timestamp() < now_secs {
            return MacImportResult::err(MacImportError::ExpiredCertificate);
        }

        let issuer_der = find_issuer_der(leaf, &parsed_certs, &certs_der);

        let Ok(record) = fs::read(folder.join(Self::RECORD_FILE)) else {
            return MacImportResult::err(MacImportError::ReadFailed);
        };
        if !Self::has_record_hashes(&record) {
            return MacImportResult::err(MacImportError::BadRecord);
        }

        let contacts_hashes = if let Some(cf) = contacts_file {
            match read_contacts_vcf(cf, country_code) {
                Ok(res) => Some(res.to_hash_file_text()),
                Err(_) => return MacImportResult::err(MacImportError::ContactsUnreadable),
            }
        } else {
            None
        };

        if install_identity(
            out_dir,
            leaf_der,
            issuer_der.as_deref(),
            &rsa_key.pkcs8_der,
            &record,
            contacts_hashes.as_deref(),
        )
        .is_err()
        {
            return MacImportResult::err(MacImportError::WriteFailed);
        }

        MacImportResult::err(MacImportError::None)
    }

    pub fn record_short_hashes(record: &[u8]) -> Vec<[u8; 2]> {
        static ARRAY_RE: OnceLock<Regex> = OnceLock::new();
        static HEX_RE: OnceLock<Regex> = OnceLock::new();
        static DATA_RE: OnceLock<Regex> = OnceLock::new();

        let array_re = ARRAY_RE.get_or_init(|| {
            Regex::new(r"(?s)<key>Validated(?:Email|Phone)Hashes</key>\s*<array>(.*?)</array>")
                .unwrap()
        });
        let hex_re =
            HEX_RE.get_or_init(|| Regex::new(r"<string>\s*([0-9A-Fa-f]{64})\s*</string>").unwrap());
        let data_re =
            DATA_RE.get_or_init(|| Regex::new(r"<data>([A-Za-z0-9+/=\s]+)</data>").unwrap());

        let mut out = Vec::new();
        let text: String = record.iter().map(|&b| b as char).collect();
        for caps in array_re.captures_iter(&text) {
            let body = &caps[1];
            for hm in hex_re.captures_iter(body) {
                let hex = &hm[1];
                if let (Ok(b0), Ok(b1)) = (
                    u8::from_str_radix(&hex[0..2], 16),
                    u8::from_str_radix(&hex[2..4], 16),
                ) {
                    out.push([b0, b1]);
                }
            }
            for dm in data_re.captures_iter(body) {
                let b64: String = dm[1].chars().filter(|c| !c.is_whitespace()).collect();
                if let Ok(decoded) = B64.decode(b64.as_bytes()) {
                    if decoded.len() == 32 {
                        out.push([decoded[0], decoded[1]]);
                    }
                }
            }
        }
        out
    }

    pub fn has_record_hashes(record: &[u8]) -> bool {
        !Self::record_short_hashes(record).is_empty()
    }
}

fn cert_rsa_key_matches(cert: &X509Certificate<'_>, expected_pkcs1_der: &[u8]) -> bool {
    cert.public_key().subject_public_key.data.as_ref() == expected_pkcs1_der
}

fn find_issuer_der(
    leaf: &X509Certificate<'_>,
    certs: &[X509Certificate<'_>],
    ders: &[Vec<u8>],
) -> Option<Vec<u8>> {
    let issued_by = leaf.issuer().as_raw();
    for (i, c) in certs.iter().enumerate() {
        let subj = c.subject().as_raw();
        let iss = c.issuer().as_raw();
        if subj == issued_by && subj != iss {
            return Some(ders[i].clone());
        }
    }
    None
}

fn install_identity(
    out_dir: &Path,
    leaf_der: &[u8],
    issuer_der: Option<&[u8]>,
    key_pk8_der: &[u8],
    record: &[u8],
    contacts: Option<&str>,
) -> std::io::Result<()> {
    let identity = AppleIdentity::dir(out_dir);
    let id = Uuid::new_v4().simple();
    let pending = out_dir.join(format!("identity-import-{id}"));
    let previous = out_dir.join(format!("identity-import-{id}-previous"));

    fs::create_dir_all(out_dir)?;
    fs::create_dir_all(&pending)?;
    let _ = lock_to_current_user(&pending);

    let res = (|| -> std::io::Result<()> {
        fs::write(pending.join("certificate.der"), leaf_der)?;
        if let Some(iss) = issuer_der {
            fs::write(pending.join("intermediate.der"), iss)?;
        }
        fs::write(pending.join("key.pk8.der"), key_pk8_der)?;
        let _ = lock_to_current_user(&pending.join("key.pk8.der"));
        fs::write(pending.join(MacImport::RECORD_FILE), record)?;
        fs::write(pending.join("source.txt"), b"mac")?;

        let old_contacts = identity.join(CONTACT_HASH_FILE);
        let new_contacts = pending.join(CONTACT_HASH_FILE);
        if let Some(c) = contacts {
            fs::write(new_contacts, c.as_bytes())?;
        } else if old_contacts.exists() {
            fs::copy(old_contacts, new_contacts)?;
        }

        let had_identity = identity.exists();
        if had_identity {
            fs::rename(&identity, &previous)?;
        }
        if let Err(e) = fs::rename(&pending, &identity) {
            if had_identity {
                let _ = fs::rename(&previous, &identity);
            }
            return Err(e);
        }
        let _ = fs::remove_dir_all(&previous);
        Ok(())
    })();

    let _ = fs::remove_dir_all(&pending);
    res
}

// ---------------------------------------------------------------------------
// AppleIdSession (`AppleIdSession.cs`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInResult {
    pub failure: Option<String>,
    pub pending: bool,
}

impl SignInResult {
    pub fn ok() -> Self {
        Self {
            failure: None,
            pending: false,
        }
    }
    pub fn pending() -> Self {
        Self {
            failure: None,
            pending: true,
        }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self {
            failure: Some(msg.into()),
            pending: false,
        }
    }
}

pub struct AppleIdSession;

impl AppleIdSession {
    pub const DEFAULT_USER_AGENT: &'static str = "akd/1.0 CFNetwork/3860.100.1 Darwin/25.7.0";
    pub const SUGGESTED_CLIENT_INFO: &'static str =
        "<MacBookPro13,3> <Mac OS X;27.2;26B118> <com.apple.AuthKit/1 (com.apple.akd/1.0)>";
    pub const WIRDROP_REGISTRY_KEY: &'static str = r"Software\WirDrop";

    pub fn clean_header(value: Option<&str>) -> Option<String> {
        let v = value?.trim();
        if v.is_empty() || v.len() > 256 || v.chars().any(char::is_control) {
            return None;
        }
        Some(v.to_string())
    }

    /// Redacts personal email addresses, Windows user paths, auth headers, and PC/user names.
    pub fn redact_log(text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        static EMAIL_RE: OnceLock<Regex> = OnceLock::new();
        static USER_PATH_RE: OnceLock<Regex> = OnceLock::new();
        static SECRET_HDR_RE: OnceLock<Regex> = OnceLock::new();

        let email_re = EMAIL_RE.get_or_init(|| {
            Regex::new(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b").unwrap()
        });
        let user_path_re =
            USER_PATH_RE.get_or_init(|| Regex::new(r#"(?i)([A-Z]:\\Users\\)[^\\\s"]+"#).unwrap());
        let secret_re = SECRET_HDR_RE.get_or_init(|| {
            Regex::new(r"(?i)((?:X-Apple-GS-Token|X-Apple-I-MD(?:-M|-RINFO)?|X-Apple-Identity-Token|Authorization|security-code|password)\s*[:=]\s*)\S+")
                .unwrap()
        });

        let mut out = email_re.replace_all(text, "<email>").into_owned();
        out = user_path_re.replace_all(&out, "${1}<user>").into_owned();
        out = secret_re.replace_all(&out, "${1}<redacted>").into_owned();

        if let Ok(user) = std::env::var("USERNAME") {
            if user.len() >= 2 {
                out = replace_ascii_case_insensitive(&out, &user, "<user>");
            }
        }
        if let Ok(pc) = std::env::var("COMPUTERNAME") {
            if pc.len() >= 2 {
                out = replace_ascii_case_insensitive(&out, &pc, "<pc>");
            }
        }
        out
    }

    pub fn export_log(out_dir: &Path, dest_path: &Path) -> std::io::Result<()> {
        let log_path = out_dir.join("appleid.log");
        let raw = fs::read_to_string(&log_path).unwrap_or_default();
        let redacted = Self::redact_log(&raw);
        fs::write(dest_path, redacted.as_bytes())
    }

    /// Moves `adi*.pb` into a timestamped backup folder when none was modified in the last 10 minutes.
    pub fn move_stale_adi(folder: &Path) -> Option<PathBuf> {
        if !folder.exists() {
            return None;
        }
        let entries = fs::read_dir(folder).ok()?;
        let mut adi_files = Vec::new();
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if name.starts_with("adi") && name.ends_with(".pb") {
                let mtime = entry.metadata().and_then(|m| m.modified()).ok();
                if let Some(t) = mtime {
                    if now.duration_since(t).unwrap_or_default() < Duration::from_secs(600) {
                        return None;
                    }
                }
                adi_files.push(path);
            }
        }
        if adi_files.is_empty() {
            return None;
        }
        let stamp = UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
        let backup = folder.join(format!("windrop-backup-{stamp}"));
        fs::create_dir_all(&backup).ok()?;
        for f in adi_files {
            if let Some(name) = f.file_name() {
                fs::rename(&f, backup.join(name)).ok()?;
            }
        }
        Some(backup)
    }

    pub fn complete_sign_in(
        out_dir: &Path,
        email: &str,
        result: SignInResult,
        exit_code: i32,
        custom_client_info: Option<&str>,
        custom_user_agent: Option<&str>,
    ) -> SignInResult {
        if let Some(mut failure) = result.failure {
            let has_custom = Self::clean_header(custom_client_info).is_some()
                || Self::clean_header(custom_user_agent).is_some();
            if has_custom && (failure.contains("-22410") || failure.contains("401")) {
                failure.push('\n');
                failure.push_str(&L::t("aid.headersMismatch"));
            }
            if failure.contains("-22410") {
                failure.push('\n');
                failure.push_str(&L::t("aid.fidoHint"));
            }
            return SignInResult::err(failure);
        }

        let present = AppleIdentity::present(out_dir);
        if exit_code != 0 || (!result.pending && !present) {
            return SignInResult::err(L::t("aid.ended"));
        }

        if !result.pending || !present {
            let dir = AppleIdentity::dir(out_dir);
            let _ = fs::create_dir_all(&dir);
            let _ = fs::write(dir.join("source.txt"), b"appleid");
            let _ = fs::write(dir.join("account.txt"), email.as_bytes());
        }
        result
    }

    pub fn parse_sign_in_event(line: &str) -> Option<(String, Value)> {
        let val: Value = serde_json::from_str(line).ok()?;
        let ev = val.get("ev").and_then(Value::as_str)?.to_string();
        Some((ev, val))
    }

    /// Removes local Apple ID state (`appleid/`, WirDrop `device.txt`, VirtualStore `adi/`, `HKCU\Software\WirDrop`).
    pub fn sign_out(out_dir: &Path, local_app_data: &Path) {
        if out_dir.exists() {
            let _ = fs::remove_dir_all(out_dir);
        }
        let wirdrop_device = local_app_data.join("WirDrop").join("device.txt");
        if wirdrop_device.exists() {
            let _ = fs::remove_file(wirdrop_device);
        }
        let vs_adi = local_app_data
            .join("VirtualStore")
            .join("ProgramData")
            .join("Apple Computer")
            .join("iTunes")
            .join("adi");
        if vs_adi.exists() {
            let _ = fs::remove_dir_all(vs_adi);
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};
            let sub: Vec<u16> = Self::WIRDROP_REGISTRY_KEY
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                RegDeleteTreeW(HKEY_CURRENT_USER, sub.as_ptr());
            }
        }
    }
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    let lower_h = haystack.to_ascii_lowercase();
    let lower_n = needle.to_ascii_lowercase();
    let mut out = String::with_capacity(haystack.len());
    let mut pos = 0;
    while let Some(found) = lower_h[pos..].find(&lower_n) {
        out.push_str(&haystack[pos..pos + found]);
        out.push_str(replacement);
        pos += found + needle.len();
    }
    out.push_str(&haystack[pos..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSPHRASE: &str = "windrop-test";

    const TRADITIONAL_3DES: &str = "\
-----BEGIN RSA PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED
DEK-Info: DES-EDE3-CBC,B241A00FE99DE233

ADx3dDheXe8NHma8ShLFFH5ng6jjLVpe6ofuEfG6Qmdx0vgEU7rkj+5/oKV/TuZ/
g1/4FxL1o+wcei+iCXOHlz29bfl0GnlMMu+GDfFPHepSivjo8azCm5naam5ABfCA
8H6zbKz+mgKSUqEdJIumVNctKJJji54CzCeV71HUjbQjrtNo+XIBY7UbTlBTkvk0
naml1wEOux/Aqk148hTKSZlOXj3vZejoiv2bEk2TdSTyx29Uk7i91PtRf1GEVRQy
fqaCwqrwsE4Nb8vO9XykNVuvaItpjOsTO1IUiZJSoX0MJvSQde/LmHRM59Er8Gaz
j/N0D57Rr9aHieudiYvMWtLzQ+I/Z4Lglwut7kcOmuKEV4JNb447FLAB9gjQZ4vl
QPz3BxDeCHJTX8jiH8uTeiusYrAIzUFtoiDSm5/oqCzji1HoLT27/n3gk3w+Ah53
evuQ5zyvnXpTxwrck4wnByQOFWv1CRvV0Zof9+rIqe4zP8a1CVNQOqHCxHUXsKn6
f4x+rivVzywCRfM3OlYb/P3K3U0gYS8JXQQzP0hAr0dsceodeguIhZlCIt+F4vfD
T1GzDm3qRm8E3zZsakqlW+1A36FknxzxKXk+DfXQ0F7RhA4Y/ghd8A8yx9L1yWDq
N2lIW5N0nLHt+pnMCvUPUUyq2E4w7oJZVO4zgzsdl1/nGg+bZjyeC4w/Cl981Gfd
18mhcCdTdffIJvecNJP0HfzYcOTz8RMeT7lt61p55wm5crqVyqQbX83CJ78RIyNz
pfjo1IrkYmqKVBTT5r5W1nK4Mtb+JRz2sya+GPq1i5wBY0+ZlHHf6dLey+X6n7zg
Slf4Sjz4fW3CwZ8lUQJXh7ZwyvlQVT4so4MXJT4ji+FPnun61xInBxg2MCuG7/i6
1t0Y2w6tv99/uDqElNc5mcsMXbQYSN9EZodqv7qcD7mdw7x9eyd8salRtDAYZi8h
dueJgnph6lfi6AtrYJYWDefVELwtI+FXmWXFKHpKpADkUq7ZsNSP+djO0k/tKoLn
JowFmgjXVcMYBQdVA69Y8198ErEFSy/hpJxOr3+/gvKW/ZmlJs8wsP70UB0XOhEg
kHxwe2LCgKMsn5oQdavQd1mBHThBm0ywmuUk+lTWUYJUtyiQD/KTGhzVsHqxw5qJ
xpCFjdsUp/wNAcAl6evSuUQijEBJXb/6X4lTnfQUNsjXBdrzMLhVCm1fm/T3MP7a
8PEzlN8OADvtFNLqYdMSY0CYK0qab4cebWWUqnob0CD3zWDSuz2D/jJMzx3UB3j8
UlfFIJR2K+B0tHLBGupOKheXTWiI7PUW0iOn5DoNAqCNTcnYlOgkPOyER1NwqMzf
zGBLqIMT6ozKrzuPE9pCTkamR3qMAgTlNBs8dz++mMgpmZtQb7nQeV7qucw9eUdf
I1VKtCaCY6rTMkwyqBpgAXY6Ha0IMtfnpwDmLtpy9l/UKqHa7sFSXv4RVXfrRBBx
TIRtBNhUuYkmhr7rd1ACO5Lqj3kkQtw56RQq5SWtKU18w8MsCtfat6KA/8CGjb7E
HtZDi0Q4Xerq5WJNIol+slbrBuLdO3kbx97WMgOLKTIO4D3i4wnXsg==
-----END RSA PRIVATE KEY-----";

    const TRADITIONAL_AES256: &str = "\
-----BEGIN RSA PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED
DEK-Info: AES-256-CBC,A895D35C7E0B7961364FBF43687B2D18

ZA3iCqIKf4cQTBI1POI3CwiiG2wc/blNFoF/W9iS+XpTRnejQSLgKrJMrKXoCzd5
cQ+AqXiXJedm8IsArr8jLAHAoB0y/NfWGojj+y/AwUbWa882LFxVb3r0qzrnyf8R
s+Dc6+P43Ul2pYq6+HfyQMHtLPEVSlHEIQ4O+YH1kkN0ejfF5venPfGF+DATxH7o
P5uAZQbmj1cNFEdHiyKwsNjoLnhjc429ajhkp4x7oMWvkmut1QcNbGDfFPOyKY6O
V2J0jDtjILpE3yC25qMJNPFCxz2sbPoB2a9mX4bGRutGNXIKFHxLNASLzcozxr/i
MWkQZRh95X9tb3iqB96N0mh7zuhHE60wUNBgVmDSOfXxTMu1a1wVecgAJJrY9oMo
b67sNz469GiAkTzoT72NYKnGiiR9qKXCLiCStKvf1LfGmq8acH/SbSOASL5IKs2t
Twkw4oxW+xq9f3JUdzvr5jUjtN5sdmHFmj87L73EVylBKadYCySL6YyGj5nqUx/u
nAc6DjgkmLonWo+ksjFyV/5JB40LeYGBPTVzJPyQbrk9f5lE/7p51Wp04C7sqsWC
7e52gJ6NWMBfMiNG7FNlTmk5NsP2gVXgnLNLw0OHOIaixZRj/vo86z7UtXyY4Fn2
D5RHoPhp+PSkeg/2gOsnfS9oAC4h/tg6+RmtPUrkSICu+y+oAeWDe7tmSDP4w/8j
LWalGgprnqFfs68DeEfv/CA0BRuz+JGi+AAVSHbzUMz77xS6JKXFNklH9OkjD9tS
2XSlQmnRXyeeI3uXSgS7ugxxFh2ayAeoU3bniyBBBD9Xz7LAn7qsLk5mIqZq3uCS
DQIaD6dik7QaXKJX8I1W3CBTDiC+VX7ks+LbrKUtCgij5kCB76dOcY+hTWBKMoVX
uLvw7kQCBznuAI3FiC65LEd3Y88wxt6L78bkiFCzVXDf8N5XzZf7bm+ftMRjkR/l
wI92i7hvHtdyhLSiPVeR2SiFbN6MqP4VU1y5J9nnEMgpsMswHQZJKlnY7HPpYLyr
QM0hUxWejBNBeuMlfRztf9sRnW9K8mP59PRx09SnZnwZ5hyKd16TOC1suXP0Hbho
zqUL+0sLHpLvBvlXH7+uiRxdq6p2mfQJwEn71fJxdYXLKpIvjcUmPhOp52eZPP13
Tq8eO5w4KsiqoiWH/hQF8ZNvXqauGLYsEnCrE9vFV26FOy7XqQKQ0K/C6ckkBmlU
k9ntR7OR/ej1cO1tOg2P6jSwwpBduFPc0nkJDPmipf+7H53y2dXwxS20Iu0GkEra
f5Ov3btzdvij44/YOWNqvmoZX9ECgAUkyOQ3uLo0KXt5vy7TYJu6v1XnxRWHB9Kl
iJmz4pcr+xPT6I+OJWrtD2kC4wapB0Q36+GaFmY1HZOvBLT6c8T+pVPFEdUOo3aw
DzR8Daam1C3IQZxKNq0lzIENwS3sJZEcU04D2uVz5X41wbT37Z2EpiZHgDwfEWsm
IvhXtAMZ76uOuU5UaxV+HRDPewjSJfxzf2BNEhwwDf0CMSTQ6iOTCjUCEtFOZYoS
ZOTJQWTbaAtVmseSgl1jbNQVoh/IJXJ1QWFUwUDZVFtCzOI9KwhFwiO47b9v0HKg
-----END RSA PRIVATE KEY-----";

    const ENCRYPTED_PKCS8: &str = "\
-----BEGIN ENCRYPTED PRIVATE KEY-----
MIIFNTBfBgkqhkiG9w0BBQ0wUjAxBgkqhkiG9w0BBQwwJAQQvDM2rqU7YYAmK15q
HLdaSQICCAAwDAYIKoZIhvcNAgkFADAdBglghkgBZQMEASoEEC25iz48YVTZmjaR
cv4r5m8EggTQn6xswpCpHJqVG+CW+NXctQ15YjVUh69NOc0lvHVdFNrr8Jwbkmci
C0NW9eYOc3NhG6SQsHEv9Td8bJHL0t/9FTHr7GkyDr4HDALLSe/Cp0kSxcM9eWZb
0wc78d6ZnbGMRw6frnGxYeYeJfdiPIddzcpmdTF+PyukSW4X2+TzBIZZIotZzwws
MA3x6MTdfhLnFaOFuDY/uoNHMXYG9IIs/o+690cjYxp/rIw/tE2oRkYeUVo++7/r
Rd3jQiqzsGLZe4o2GbYrruzylIr/wXoxcaxxbqQ4A5jFPkboGm3Tyi0G4WX8LB/Z
f1FZ4E0lIWkWJXzvjmGFcNrrz6usFOd/9KQpkaOTOSL73LkdjYzKiEKlg1K7JPM6
3LI9m6ryT+Cq4Ozx9i9uN18CwYhRL2hpeyHMRdZ3+HUe3pbdmTkZ59gE7Sv6iZTK
v7RFwZeYa4RUd1b9g/zVfozw0aHrQZjbtqNmVa3zSll+V2VDUfSRMF6hPawKzquH
hQDesSwsK++W3w2s14u/b/UYJUcGKHPOSSf6g+/Tq0OCFL7bCPMFeQb0T4GXiYKL
JlR6oKgvsALS7zNs1YhNgXf7jbNpM2jXU8JgAc9f0jWbpmSjUOdM8D/k/AJ6QqaU
QH63WXEdeCNETjGje8s09x6kq3XalvKtXXS4imhmM56ehdQQQWyJT8MT1F6PaOpd
kVu6gNtzUBLXHOUlZMnPaic0cVkY/zDxelsOhhkC1nXx7oTemru3fi7ndzsHxLFx
GUL1qW3j4NmmET16OrmehYG1pkCelgvinQ6OJGoZOwVuvAQ3+bcu4FmlOaZ7MiG8
ad8YP9CpxIgxejC8J8+8Mmsvixi6tU0PJ3VvYykAIq5Zv0/OvZ5D1uBGyuT4uZPl
5O3R7reLaulH4DQrTIVSpKtVXW/iFn5B2aLJFsnbZGk/zaWeUCDcDgvukoozXjXZ
GJHSehXR5pbNM3R9aNYaaock4FtcUfu68T76CF1BY+zB4jAn86efODDWOXSLxy8t
1JR3K40zOOVxDHdakPHcfMGb2MM3zZnXZrfQDlVuiarqTSwNC0uVvw1bm9hb57zO
olGtdpz14QlE5zDBAIBUyd8SFa+zzgLLdRTeb2pbjlqmNEmGxOmdzPxVylcOFgIn
su+1QFCG3vwhXCK1Ru+a7+k7030OBTG+iWUa05rcLNGxiG4rnuig/DrVHd9Y2nf2
3JY2Jdr91xubeFYeazBI69oYKgQYpq2iNZb/15f9suoC5oExxmt5NlTj1hP6pDF+
EzO9TAB6KQuobckHAHlQhUkkOL77zAANiwWUGVMutqDWhLA68kmj/LEtAMRZTlpT
mk8w5SiIvm+IAHAKrM9HAmZli35PF2C6YHRCreXo2dqKc5NTGixG5H7n707lfEnX
IifJQ0BfWPYAOGoXt6hZR40z9HgF1kZC1IBE1UM4dSiovJ+nR2zF5ERkHumiqFBf
aQiVlmVmj5qQ4B7kP/mxA6E0SLdg5eqY/hkBR4IEaKw/dpNLKmlFHuKXNv2C8rnP
/W4Tv3+LcoIzKlUFBsM5xhYlN7qjXAHbnd71+LSpC2f6yCBvU8IZXp1gGA8NMydP
ndk8+bGPQHtnxFwYpjFznO75doOPzqII1QWEq2jps6nURMueGVRx1ps=
-----END ENCRYPTED PRIVATE KEY-----";

    const PKCS1: &str = "\
-----BEGIN RSA PRIVATE KEY-----
MIIEowIBAAKCAQEA0UiRgXGyZ19d5bUrFpJSivtTeNWBkd2KJhV7+JDYvbd2B7Wx
uJ1iMlaaOttuwHbeFnH0wbLZvMvwV2HU19FHdvbRZ/DgWA5i2H26ApvgXpipl5+B
dlOAfH0GgZ76kd8SsZPKAxZDeDbYqio49yNmddxlDWuGJ5Jhmodf79lC9kl5GwH0
0il7h0KBohDDdeff+u2VUUWvtBjO/zwGOf6/d6EXjoNa5N3ldf8fAHE32p8ptbpn
mN8o49785WyHaZBQqD2Ll+Yws8cEctB6qz6GWYnMJ76JIyYdwBV5KFPBwecsl/W/
5kvv57yaAtYBJR0LQJwgIb3plgjmgNb4wPw/2wIDAQABAoIBAAKsqDtcvhhnFhaY
5ZeQwCBJjOwG4nSAPcM11BM9mp92CDqZ/k7rJ/WXuLnW0wf/nN/xjdyp0fGBM62S
MPufD4g8KDnpUJyfdnDozmc5IbljvwsSfT+LWqF8oYgnhXE2xhDh4BuA/dS78rHd
/0NdPvJzohD1Vk4MJ1Yns7incJ0gFk3a2VHyw1sFF6JeVtxbX6HN4o0QYCIDloXX
HhQ9I8fEFlneNiKWJhkH8V73cVdXSfk+/wpa/c4P6t5DYq978pBuLSKkPLaPHjQr
9ErlFoQOpCY1yOGsQKDnHgTlrnJS/uw5vFjUv5JdplNal33FlmF4x0E8s4badf5c
CDn2vsUCgYEA+5y7cOfcmEzmDmdxTDV/vrYyiVp7M2Qbx12N74xfF5CSfjtHVLqi
mYE9483w5KEXMYp7giVsQlv/8VExezHsOIuR10+fNRb6HSm/+Nm/U3NKe45zZWmO
NkPkDPBLi8GcCvkFEZV4clrl7pZcNq5PVmHwPO1p6zH6hny2OvBd9xUCgYEA1O7e
YW+zWPpWv4GL/E/FhBlR8J89DWMtns7gZW69wjgZuF1NckgZxPJzKX7542o++HbB
e7viHbAm5jtbAY8FvdLHCrCz/80l7ShPLkNlZZi2KHLMkEBahmMNh7mTVtvvqPc7
Fvzj36LHevlDRpvEB/6QxCyMAPjsCKYgQbalFy8CgYBu8UfQ29tvqBCUb1YMlVZT
YADegW/rVAvPl1e7NTjEqjF9yWOFX5nMd6kzZh3+oW0ZogcddqTKichLvlJEENoo
gJn4xxnbDduQulT0RAbRo/dGjaQiJi3XjY3jipy07dSBHhX3D+IBAkV6MwBL+AXx
f9Ou+bwHQY1GeXzcdhnolQKBgQCyT6oYDDMzIsg8LJ7uVlr/6Tgt+RtmN5R/dZyC
NH9hwhr/wdpWBjzWKXX43OUj5NgAt2oFVOvgkp+wkyn9nyhessCNmjXR05icBfJw
um2R65U3QBNABTQJb69n5iaVSS5j300zTekBYM4Nk+kbmttJGoteTDOdqNX31C4U
+X88bwKBgC4toQ3QW8l5JZtGqFilmchq+HKYjDn/9qNE0ihXuVjbQJbF7JDaZlhz
9XN21I618OHyFlQXEL9cPuV/7EILgNgkNXGJ5WAw5UQBhT2Er5zzSkQy9nWfLx0z
HacsL6Zg1miW5tnqqDj0jUKRwL0c7hcsP7DzlXxbP8JuOHVMdvPF
-----END RSA PRIVATE KEY-----";

    const PKCS8: &str = "\
-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDRSJGBcbJnX13l
tSsWklKK+1N41YGR3YomFXv4kNi9t3YHtbG4nWIyVpo6227Adt4WcfTBstm8y/BX
YdTX0Ud29tFn8OBYDmLYfboCm+BemKmXn4F2U4B8fQaBnvqR3xKxk8oDFkN4Ntiq
Kjj3I2Z13GUNa4YnkmGah1/v2UL2SXkbAfTSKXuHQoGiEMN159/67ZVRRa+0GM7/
PAY5/r93oReOg1rk3eV1/x8AcTfanym1umeY3yjj3vzlbIdpkFCoPYuX5jCzxwRy
0HqrPoZZicwnvokjJh3AFXkoU8HB5yyX9b/mS+/nvJoC1gElHQtAnCAhvemWCOaA
1vjA/D/bAgMBAAECggEAAqyoO1y+GGcWFpjll5DAIEmM7AbidIA9wzXUEz2an3YI
Opn+Tusn9Ze4udbTB/+c3/GN3KnR8YEzrZIw+58PiDwoOelQnJ92cOjOZzkhuWO/
CxJ9P4taoXyhiCeFcTbGEOHgG4D91Lvysd3/Q10+8nOiEPVWTgwnViezuKdwnSAW
TdrZUfLDWwUXol5W3Ftfoc3ijRBgIgOWhdceFD0jx8QWWd42IpYmGQfxXvdxV1dJ
+T7/Clr9zg/q3kNir3vykG4tIqQ8to8eNCv0SuUWhA6kJjXI4axAoOceBOWuclL+
7Dm8WNS/kl2mU1qXfcWWYXjHQTyzhtp1/lwIOfa+xQKBgQD7nLtw59yYTOYOZ3FM
NX++tjKJWnszZBvHXY3vjF8XkJJ+O0dUuqKZgT3jzfDkoRcxinuCJWxCW//xUTF7
Mew4i5HXT581FvodKb/42b9Tc0p7jnNlaY42Q+QM8EuLwZwK+QURlXhyWuXullw2
rk9WYfA87WnrMfqGfLY68F33FQKBgQDU7t5hb7NY+la/gYv8T8WEGVHwnz0NYy2e
zuBlbr3COBm4XU1ySBnE8nMpfvnjaj74dsF7u+IdsCbmO1sBjwW90scKsLP/zSXt
KE8uQ2VlmLYocsyQQFqGYw2HuZNW2++o9zsW/OPfosd6+UNGm8QH/pDELIwA+OwI
piBBtqUXLwKBgG7xR9Db22+oEJRvVgyVVlNgAN6Bb+tUC8+XV7s1OMSqMX3JY4Vf
mcx3qTNmHf6hbRmiBx12pMqJyEu+UkQQ2iiAmfjHGdsN25C6VPREBtGj90aNpCIm
LdeNjeOKnLTt1IEeFfcP4gECRXozAEv4BfF/0675vAdBjUZ5fNx2GeiVAoGBALJP
qhgMMzMiyDwsnu5WWv/pOC35G2Y3lH91nII0f2HCGv/B2lYGPNYpdfjc5SPk2AC3
agVU6+CSn7CTKf2fKF6ywI2aNdHTmJwF8nC6bZHrlTdAE0AFNAlvr2fmJpVJLmPf
TTNN6QFgzg2T6Rua20kai15MM52o1ffULhT5fzxvAoGALi2hDdBbyXklm0aoWKWZ
yGr4cpiMOf/2o0TSKFe5WNtAlsXskNpmWHP1c3bUjrXw4fIWVBcQv1w+5X/sQguA
2CQ1cYnlYDDlRAGFPYSvnPNKRDL2dZ8vHTMdpywvpmDWaJbm2eqoOPSNQpHAvRzu
Fyw/sPOVfFs/wm44dUx288U=
-----END PRIVATE KEY-----";

    #[test]
    fn decrypts_all_five_appleid_fixture_key_formats() {
        let base_pub = decrypt_rsa_private_key_pem(PKCS1, None)
            .unwrap()
            .public_pkcs1_der;
        for pem in [TRADITIONAL_3DES, TRADITIONAL_AES256, ENCRYPTED_PKCS8] {
            assert_eq!(
                decrypt_rsa_private_key_pem(pem, None).unwrap_err(),
                PemKeyError::NeedsPassphrase
            );
            assert_eq!(
                decrypt_rsa_private_key_pem(pem, Some("wrong-pass")).unwrap_err(),
                PemKeyError::WrongPassphrase
            );
            let dec = decrypt_rsa_private_key_pem(pem, Some(PASSPHRASE)).unwrap();
            assert_eq!(dec.public_pkcs1_der, base_pub);
        }
        assert_eq!(
            decrypt_rsa_private_key_pem(PKCS8, None)
                .unwrap()
                .public_pkcs1_der,
            base_pub
        );
    }

    #[test]
    fn record_hash_detection_and_adi_backup_and_redaction() {
        let hex = "a".repeat(64);
        let xml_ok = format!(
            "<plist><key>ValidatedEmailHashes</key><array><string>{hex}</string></array></plist>"
        );
        assert!(MacImport::has_record_hashes(xml_ok.as_bytes()));
        assert!(!MacImport::has_record_hashes(b"<plist></plist>"));

        let b64_32 = B64.encode([9u8; 32]);
        let xml_data = format!(
            "<plist><key>ValidatedPhoneHashes</key><array><data>{b64_32}</data></array></plist>"
        );
        assert!(MacImport::has_record_hashes(xml_data.as_bytes()));

        let log =
            r"2026-01-01 alice@example.com C:\Users\alice\Desktop X-Apple-GS-Token: supersecret123";
        let red = AppleIdSession::redact_log(log);
        assert!(!red.contains("alice@example.com"));
        assert!(!red.contains("supersecret123"));
        assert!(red.contains("<email>"));
        assert!(red.contains("<redacted>"));

        let tmp = tempfile::tempdir().unwrap();
        let adi = tmp.path();
        fs::write(adi.join("adi.pb"), b"fresh").unwrap();
        assert!(AppleIdSession::move_stale_adi(adi).is_none());
    }
}
