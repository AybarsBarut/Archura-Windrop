// SPDX-License-Identifier: GPL-2.0-only
//! TLS identity files, AirDrop contact hashing, vCard (`.vcf`) parsing, and PEM
//! private-key parsing/validation.
//!
//! Mirrors:
//! - `app/Windrop.Core/Identity/Identity.cs`
//! - `app/Windrop.Core/Identity/ContactsVcf.cs`
//! - `app/Windrop.Core/Identity/PemKey.cs`

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{compiler_fence, Ordering};
use thiserror::Error;
use uuid::Uuid;

/// File name written inside the Apple identity directory by [`import_contacts_vcf`].
pub const CONTACT_HASH_FILE: &str = "contact_hashes.txt";

/// File names for the receiver's self-signed TLS identity inside [`keys_dir`].
pub const SELF_SIGNED_CERT_FILE: &str = "certificate.self-signed.pem";
pub const SELF_SIGNED_KEY_FILE: &str = "key.self-signed.pem";

// ---------------------------------------------------------------------------
// Identity directory & private file helpers (Identity.cs)
// ---------------------------------------------------------------------------

/// Where the desktop client keeps the Apple ID AirDrop identity
/// (`AppleIdentity.Dir`), given its data folder (`%LOCALAPPDATA%\windrop`).
/// Not the folder of the receiver's self-signed certificate: the engine finds
/// that one itself.
pub fn apple_identity_dir(data: &Path) -> PathBuf {
    apple_profile(data).join("identity")
}

pub const APPLE_TPM_PROFILE: &str = "appleid-plus-tpm-v1";
pub const APPLE_TPM_KEY: &str = "key.cng-tpm-v1";

pub fn is_tpm_profile(profile: &Path) -> bool {
    profile.file_name().and_then(|name| name.to_str()) == Some(APPLE_TPM_PROFILE)
}

pub fn apple_profile(data: &Path) -> PathBuf {
    let protected = data.join(APPLE_TPM_PROFILE);
    // A damaged/inaccessible protected profile must not reselect legacy.
    if !matches!(protected.symlink_metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        protected
    } else {
        data.join("appleid")
    }
}

/// Encodes `der` as a standard 64-column PEM block with a trailing `\n`,
/// matching `PemEncoding.Write(label, data) + "\n"` in `Identity.cs`.
pub fn pem_encode(label: &str, der: &[u8]) -> String {
    let encoded = BASE64_STANDARD.encode(der);
    let mut out = String::with_capacity(encoded.len() + label.len() * 2 + 40);
    out.push_str("-----BEGIN ");
    out.push_str(label);
    out.push_str("-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str("-----END ");
    out.push_str(label);
    out.push_str("-----\n");
    out
}

/// Writes a private key or identity file atomically and restricts NTFS
/// permissions to the current signed-in user and `LOCAL SYSTEM`.
pub fn write_private_file(path: &Path, content: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(format!(".tmp-{}", Uuid::new_v4().simple()));
    let tmp = PathBuf::from(tmp_name);

    let result = (|| -> io::Result<()> {
        {
            let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
            file.write_all(content)?;
            file.flush()?;
        }
        // Best-effort ACL restriction, mirroring Identity.cs.
        let _ = lock_to_current_user(&tmp);
        atomic_replace(&tmp, path)
    })();

    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Restricts `path` so only the current user and `LOCAL SYSTEM` have full
/// control (protected DACL, inheritance stripped). Best-effort on filesystems
/// without NTFS ACLs.
pub fn lock_to_current_user(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        lock_to_current_user_windows(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(windows)]
fn lock_to_current_user_windows(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, BOOL, ERROR_SUCCESS, HANDLE};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
    };
    use windows_sys::Win32::Security::{
        GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION,
        PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let sid_string = unsafe {
        let mut token: HANDLE = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }

        let mut needed: u32 = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut needed);
        if needed == 0 {
            let err = io::Error::last_os_error();
            CloseHandle(token);
            return Err(err);
        }

        let mut buf = vec![0u8; needed as usize];
        let ok = GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            needed,
            &mut needed,
        );
        CloseHandle(token);
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }

        let user = ptr::read_unaligned(buf.as_ptr() as *const TOKEN_USER);
        let mut wide_sid: *mut u16 = ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut wide_sid) == 0 || wide_sid.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0usize;
        while *wide_sid.add(len) != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(wide_sid, len));
        LocalFree(wide_sid.cast());
        s
    };

    // Protected DACL granting Full Access (FA) only to current user and SYSTEM.
    let sddl = format!("D:P(A;;FA;;;{sid_string})(A;;FA;;;SY)");
    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let path_wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    unsafe {
        let mut sd: PSECURITY_DESCRIPTOR = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
            || sd.is_null()
        {
            return Err(io::Error::last_os_error());
        }

        let mut dacl_present: BOOL = 0;
        let mut dacl: *mut ACL = ptr::null_mut();
        let mut dacl_defaulted: BOOL = 0;
        let got_dacl =
            GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted);
        if got_dacl == 0 || dacl_present == 0 || dacl.is_null() {
            let err = io::Error::last_os_error();
            LocalFree(sd);
            return Err(err);
        }

        let status = SetNamedSecurityInfoW(
            path_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            dacl,
            ptr::null(),
        );
        LocalFree(sd);

        if status != ERROR_SUCCESS {
            return Err(io::Error::from_raw_os_error(status as i32));
        }
    }
    Ok(())
}

fn atomic_replace(tmp: &Path, destination: &Path) -> io::Result<()> {
    if fs::rename(tmp, destination).is_ok() {
        return Ok(());
    }
    if destination.exists() {
        fs::remove_file(destination)?;
    }
    fs::rename(tmp, destination)
}

// ---------------------------------------------------------------------------
// Contact normalization, AirDrop hashing & vCard parser (ContactsVcf.cs)
// ---------------------------------------------------------------------------

/// Lowercase 64-character hex SHA-256 of the UTF-8 encoding of `value`.
pub fn sha256_hex(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    hex::encode(digest)
}

/// First 4 lowercase hex characters (2 bytes) of the SHA-256 contact hash,
/// as advertised in Apple AirDrop short-hash contact records.
pub fn airdrop_short_hash(value: &str) -> String {
    let full = sha256_hex(value);
    full[..4].to_string()
}

/// Extracts the 4-character short hash prefix from an existing full SHA-256 hex digest.
pub fn airdrop_short_hash_from_full(full_hex: &str) -> &str {
    let len = full_hex.len().min(4);
    &full_hex[..len]
}

/// Normalizes an email address for contact matching (trimmed + lowercased).
pub fn normalize_email(raw: &str) -> String {
    raw.trim().to_lowercase()
}

/// Maps a two-letter ISO region code to the default dialing country code used
/// when a vCard phone number omits a country prefix, matching `ContactsVcf.CountryCode()`.
pub fn country_code_for_region(two_letter_iso_region: &str) -> &'static str {
    match two_letter_iso_region.trim().to_ascii_uppercase().as_str() {
        "TW" => "886",
        "HK" => "852",
        "MO" => "853",
        "SG" => "65",
        "US" | "CA" => "1",
        "JP" => "81",
        "KR" => "82",
        _ => "86",
    }
}

/// `text` after an ASCII `prefix`, compared ignoring case. The prefix length may fall
/// inside a multi-byte character of `text`, so `text[..prefix.len()]` could panic.
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, rest) = text.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

/// Candidate phone number spellings to hash and compare against Apple AirDrop
/// validation records, matching `ContactsVcf.PhoneSpellings`.
pub fn phone_spellings(raw: &str, country_code: &str) -> Vec<String> {
    let mut text = raw;
    if let Some(number) = strip_prefix_ignore_case(text, "tel:") {
        // URI parameters such as `;ext=42` are not part of the phone number.
        text = number.split_once(';').map_or(number, |(num, _)| num);
    }
    text = text.trim_start();
    let digits: String = text.chars().filter(char::is_ascii_digit).collect();
    if digits.len() < 5 {
        return Vec::new();
    }

    let e164 = if text.starts_with('+') {
        format!("+{digits}")
    } else if let Some(rest) = digits.strip_prefix("00") {
        format!("+{rest}")
    } else if country_code == "1" && digits.len() == 10 {
        format!("+1{digits}")
    } else if country_code == "1" && digits.len() == 11 && digits.starts_with('1') {
        format!("+{digits}")
    } else if digits.len() == 11 && digits.starts_with('1') {
        format!("+86{digits}")
    } else if let Some(rest) = digits.strip_prefix('0') {
        format!("+{country_code}{rest}")
    } else {
        format!("+{digits}")
    };

    let mut variants = vec![e164.clone(), e164[1..].to_string(), digits];
    let cc_prefix = format!("+{country_code}");
    if let Some(national) = e164.strip_prefix(&cc_prefix) {
        variants.push(format!("0{national}"));
    }
    if let Some(cn_national) = e164.strip_prefix("+86") {
        variants.push(cn_national.to_string());
    }
    variants
}

/// Returns the normalized E.164 representation of a phone number, or `None` if
/// fewer than 5 digits remain.
pub fn normalize_phone_e164(raw: &str, country_code: &str) -> Option<String> {
    phone_spellings(raw, country_code).into_iter().next()
}

/// Produces the deduplicated SHA-256 hex hashes for an email address
/// (both lowercased and exact trimmed forms, matching `ContactsVcf.cs`).
pub fn email_hashes(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let lower = trimmed.to_lowercase();
    let mut out = Vec::with_capacity(2);
    let h_lower = sha256_hex(&lower);
    out.push(h_lower.clone());
    if lower != trimmed {
        let h_exact = sha256_hex(trimmed);
        if h_exact != h_lower {
            out.push(h_exact);
        }
    }
    out
}

/// Produces the deduplicated SHA-256 hex hashes for all AirDrop phone spellings.
pub fn phone_hashes(raw: &str, country_code: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for spelling in phone_spellings(raw, country_code) {
        let digest = sha256_hex(&spelling);
        if seen.insert(digest.clone()) {
            out.push(digest);
        }
    }
    out
}

/// One parsed contact entry from a `.vcf` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VCardContact {
    pub full_name: Option<String>,
    pub emails: Vec<String>,
    pub phones: Vec<String>,
}

/// Result of reading a `.vcf` file for AirDrop contact hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VCardHashesResult {
    /// Unique lowercase 64-char SHA-256 hex hashes.
    pub hashes: Vec<String>,
    /// Number of `BEGIN:VCARD` cards encountered.
    pub people: usize,
}

impl VCardHashesResult {
    /// Formats the hashes as a `\n`-joined list matching `ContactsVcf.Read`.
    pub fn to_hash_file_text(&self) -> String {
        self.hashes.join("\n")
    }
}

/// Decodes a `QUOTED-PRINTABLE` encoded string (RFC 2045 / vCard 2.1) into UTF-8.
/// Soft line breaks (`=\r\n` and `=\n`) are removed before hex decoding.
pub fn decode_quoted_printable(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' {
            if i + 2 < bytes.len() && bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < bytes.len() {
                if let (Some(hi), Some(lo)) =
                    (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
                {
                    out.push((hi << 4) | lo);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Unfolds vCard logical lines:
/// - Standard RFC 2425 / 6350 folding: `\r\n ` / `\r\n\t` / `\n ` / `\n\t`
/// - Quoted-Printable soft line breaks: trailing `=` on a `QUOTED-PRINTABLE` line
pub fn unfold_vcard_lines(text: &str) -> Vec<String> {
    // Strip optional UTF-8 BOM.
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut lines: Vec<String> = Vec::new();
    let mut in_qp_continuation = false;

    for raw_line in text.split('\n') {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        if in_qp_continuation {
            if let Some(prev) = lines.last_mut() {
                // Remove trailing '=' soft line break from previous fragment.
                prev.pop();
                prev.push_str(line);
                in_qp_continuation = prev.ends_with('=');
                continue;
            }
            in_qp_continuation = false;
        }

        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(prev) = lines.last_mut() {
                prev.push_str(rest);
                if has_quoted_printable_param(prev) && prev.ends_with('=') {
                    in_qp_continuation = true;
                }
                continue;
            }
        }

        let is_qp_soft_break = has_quoted_printable_param(line) && line.ends_with('=');
        lines.push(line.to_string());
        in_qp_continuation = is_qp_soft_break;
    }

    lines
}

fn has_quoted_printable_param(line: &str) -> bool {
    let Some((header, _)) = line.split_once(':') else {
        return false;
    };
    header.split(';').skip(1).any(|param| {
        let p = param.trim();
        p.eq_ignore_ascii_case("QUOTED-PRINTABLE")
            || p.split_once('=').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("ENCODING")
                    && v.trim().eq_ignore_ascii_case("QUOTED-PRINTABLE")
            })
    })
}

fn parse_vcard_property(line: &str) -> Option<(&str, String)> {
    let (header, raw_value) = line.split_once(':')?;
    let mut parts = header.split(';');
    let raw_name = parts.next()?.trim();
    // Strip optional vCard group prefix such as `item1.EMAIL`.
    let name = raw_name.rsplit_once('.').map_or(raw_name, |(_, n)| n);
    let is_qp = parts.any(|param| {
        let p = param.trim();
        p.eq_ignore_ascii_case("QUOTED-PRINTABLE")
            || p.split_once('=').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("ENCODING")
                    && v.trim().eq_ignore_ascii_case("QUOTED-PRINTABLE")
            })
    });
    let value = if is_qp {
        decode_quoted_printable(raw_value).trim().to_string()
    } else {
        raw_value.trim().to_string()
    };
    Some((name, value))
}

/// Parses a single-card or multi-card `.vcf` string into structured [`VCardContact`] records.
pub fn parse_vcards(text: &str) -> Vec<VCardContact> {
    let mut contacts = Vec::new();
    let mut current: Option<VCardContact> = None;

    for line in unfold_vcard_lines(text) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if strip_prefix_ignore_case(trimmed, "BEGIN:VCARD").is_some() {
            if let Some(prev) = current.take() {
                contacts.push(prev);
            }
            current = Some(VCardContact::default());
            continue;
        }
        if strip_prefix_ignore_case(trimmed, "END:VCARD").is_some() {
            if let Some(done) = current.take() {
                contacts.push(done);
            }
            continue;
        }

        let Some(card) = current.as_mut() else {
            continue;
        };
        let Some((name, value)) = parse_vcard_property(&line) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        if name.eq_ignore_ascii_case("FN") {
            if card.full_name.is_none() {
                card.full_name = Some(value);
            }
        } else if name.eq_ignore_ascii_case("EMAIL") {
            card.emails.push(value);
        } else if name.eq_ignore_ascii_case("TEL") {
            card.phones.push(value);
        }
    }

    if let Some(dangling) = current.take() {
        contacts.push(dangling);
    }
    contacts
}

/// Extracts AirDrop contact SHA-256 hashes and person count from `.vcf` content,
/// matching `ContactsVcf.Read`.
pub fn read_contacts_vcf_str(text: &str, country_code: &str) -> VCardHashesResult {
    let mut hashes = BTreeSet::new();
    let mut people = 0usize;

    for line in unfold_vcard_lines(text) {
        if strip_prefix_ignore_case(&line, "BEGIN:VCARD").is_some() {
            people += 1;
            continue;
        }
        let Some((name, value)) = parse_vcard_property(&line) else {
            continue;
        };
        if name.eq_ignore_ascii_case("EMAIL") {
            for hash in email_hashes(&value) {
                hashes.insert(hash);
            }
        } else if name.eq_ignore_ascii_case("TEL") {
            for hash in phone_hashes(&value, country_code) {
                hashes.insert(hash);
            }
        }
    }

    VCardHashesResult {
        hashes: hashes.into_iter().collect(),
        people,
    }
}

/// Reads a `.vcf` file from disk and computes its AirDrop contact hashes.
pub fn read_contacts_vcf(path: &Path, country_code: &str) -> io::Result<VCardHashesResult> {
    let text = fs::read_to_string(path)?;
    Ok(read_contacts_vcf_str(&text, country_code))
}

/// Imports a `.vcf` file into `identity_dir/contact_hashes.txt` atomically.
/// Returns the number of vCard people read.
pub fn import_contacts_vcf(
    vcf_path: &Path,
    identity_dir: &Path,
    country_code: &str,
) -> io::Result<usize> {
    let parsed = read_contacts_vcf(vcf_path, country_code)?;
    fs::create_dir_all(identity_dir)?;
    let pending = identity_dir.join(format!("{CONTACT_HASH_FILE}.{}", Uuid::new_v4().simple()));
    let target = identity_dir.join(CONTACT_HASH_FILE);
    let write_res = (|| -> io::Result<()> {
        fs::write(&pending, parsed.to_hash_file_text())?;
        atomic_replace(&pending, &target)
    })();
    if pending.exists() {
        let _ = fs::remove_file(&pending);
    }
    write_res?;
    Ok(parsed.people)
}

// ---------------------------------------------------------------------------
// PEM block parsing, extraction & validation (PemKey.cs)
// ---------------------------------------------------------------------------

/// Error categories matching `PemKeyError` in `PemKey.cs`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PemKeyError {
    #[error("PEM private key requires a passphrase")]
    NeedsPassphrase,
    #[error("wrong passphrase for encrypted PEM private key")]
    WrongPassphrase,
    #[error("unsupported or malformed PEM key format")]
    UnsupportedFormat,
}

/// Traditional OpenSSL PEM symmetric ciphers accepted by `PemKey.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraditionalCipher {
    DesEde3Cbc,
    Aes128Cbc,
    Aes192Cbc,
    Aes256Cbc,
}

impl TraditionalCipher {
    pub fn from_dek_name(name: &str) -> Option<Self> {
        match name {
            "DES-EDE3-CBC" => Some(Self::DesEde3Cbc),
            "AES-128-CBC" => Some(Self::Aes128Cbc),
            "AES-192-CBC" => Some(Self::Aes192Cbc),
            "AES-256-CBC" => Some(Self::Aes256Cbc),
            _ => None,
        }
    }

    pub fn key_len(self) -> usize {
        match self {
            Self::DesEde3Cbc => 24,
            Self::Aes128Cbc => 16,
            Self::Aes192Cbc => 24,
            Self::Aes256Cbc => 32,
        }
    }

    pub fn iv_len(self) -> usize {
        match self {
            Self::DesEde3Cbc => 8,
            Self::Aes128Cbc | Self::Aes192Cbc | Self::Aes256Cbc => 16,
        }
    }
}

/// Parsed `DEK-Info` encryption metadata on a traditional OpenSSL `RSA PRIVATE KEY` PEM block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraditionalEncryption {
    pub cipher: TraditionalCipher,
    pub iv: Vec<u8>,
}

/// Classification of a private key PEM block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PemKeyKind {
    Pkcs1RsaPrivateKey,
    Pkcs8PrivateKey,
    EncryptedPkcs8PrivateKey,
    EncryptedPkcs1RsaPrivateKey(TraditionalEncryption),
}

impl PemKeyKind {
    pub fn is_encrypted(&self) -> bool {
        matches!(
            self,
            Self::EncryptedPkcs8PrivateKey | Self::EncryptedPkcs1RsaPrivateKey(_)
        )
    }
}

/// A generic PEM block extracted from text (certificate, private key, CSR, etc.).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PemBlock {
    pub label: String,
    pub headers: Vec<(String, String)>,
    pub der: Vec<u8>,
}

/// A validated private-key PEM block whose DER payload is zeroed on drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPemKey {
    pub label: String,
    pub kind: PemKeyKind,
    der: Vec<u8>,
}

impl ParsedPemKey {
    pub fn der(&self) -> &[u8] {
        &self.der
    }

    pub fn is_encrypted(&self) -> bool {
        self.kind.is_encrypted()
    }
}

impl Drop for ParsedPemKey {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.der);
    }
}

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        unsafe {
            std::ptr::write_volatile(b, 0);
        }
    }
    compiler_fence(Ordering::SeqCst);
}

/// Extracts all valid PEM blocks from `pem` (useful for multi-cert PEM chains).
pub fn parse_all_pem_blocks(pem: &str) -> Vec<PemBlock> {
    let mut blocks = Vec::new();
    let mut rest = pem;
    while let Some((block, consumed)) = parse_next_pem_block(rest) {
        blocks.push(block);
        rest = &rest[consumed..];
    }
    blocks
}

/// Extracts the first PEM block from `pem`.
pub fn parse_pem_block(pem: &str) -> Result<PemBlock, PemKeyError> {
    parse_next_pem_block(pem)
        .map(|(b, _)| b)
        .ok_or(PemKeyError::UnsupportedFormat)
}

fn parse_next_pem_block(pem: &str) -> Option<(PemBlock, usize)> {
    const BEGIN: &str = "-----BEGIN ";
    let start = pem.find(BEGIN)?;
    let from_begin = &pem[start..];
    let after_begin = &from_begin[BEGIN.len()..];
    let nl = after_begin.find('\n')?;
    let first_line = after_begin[..nl].trim_end_matches('\r');
    let label = first_line.strip_suffix("-----")?;
    if label.is_empty() {
        return None;
    }

    let lines = &after_begin[nl + 1..];
    let footer = format!("-----END {label}-----");
    let end = lines.find(&footer)?;
    if end < 1 || lines.as_bytes()[end - 1] != b'\n' {
        return None;
    }

    let mut body = lines[..end].trim();
    let mut headers = Vec::new();

    // Parse optional RFC 1421 headers (`Key: Value`) before the base64 body.
    while let Some(line_end) = body.find('\n') {
        let candidate = body[..line_end].trim_end_matches('\r');
        if candidate.is_empty() {
            body = body[line_end + 1..].trim();
            break;
        }
        if let Some((k, v)) = candidate.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
            body = &body[line_end + 1..];
        } else {
            break;
        }
    }

    let b64: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    if b64.is_empty() {
        return None;
    }
    let der = BASE64_STANDARD.decode(b64.as_bytes()).ok()?;
    if der.is_empty() {
        return None;
    }

    let consumed = start + BEGIN.len() + nl + 1 + end + footer.len();
    Some((
        PemBlock {
            label: label.to_string(),
            headers,
            der,
        },
        consumed,
    ))
}

/// Parses and structurally validates a PEM private key block (PKCS#1, PKCS#8,
/// encrypted PKCS#8, or traditional OpenSSL encrypted PKCS#1), matching `PemKey.cs`.
pub fn parse_private_key_pem(pem: &str) -> Result<ParsedPemKey, PemKeyError> {
    const BEGIN: &str = "-----BEGIN ";
    let start = pem.find(BEGIN).ok_or(PemKeyError::UnsupportedFormat)?;
    let from_begin = &pem[start..];
    let mut lines = &from_begin[BEGIN.len()..];
    let first_line = read_pem_line(&mut lines)?;
    let label = first_line
        .strip_suffix("-----")
        .ok_or(PemKeyError::UnsupportedFormat)?;

    let pkcs1 = label == "RSA PRIVATE KEY";
    let encrypted_pkcs8 = label == "ENCRYPTED PRIVATE KEY";
    if !pkcs1 && !encrypted_pkcs8 && label != "PRIVATE KEY" {
        return Err(PemKeyError::UnsupportedFormat);
    }

    let footer = format!("-----END {label}-----");
    let end = lines.find(&footer).ok_or(PemKeyError::UnsupportedFormat)?;
    if end < 1 || lines.as_bytes()[end - 1] != b'\n' {
        return Err(PemKeyError::UnsupportedFormat);
    }

    let mut body = lines[..end].trim();
    let mut traditional: Option<TraditionalEncryption> = None;

    if pkcs1 && body.starts_with("Proc-Type:") {
        let proc_line = read_pem_line(&mut body)?;
        let proc_val = proc_line["Proc-Type:".len()..].trim();
        if proc_val != "4,ENCRYPTED" {
            return Err(PemKeyError::UnsupportedFormat);
        }
        let dek_line = read_pem_line(&mut body)?;
        const DEK_PREFIX: &str = "DEK-Info:";
        let dek = dek_line
            .strip_prefix(DEK_PREFIX)
            .ok_or(PemKeyError::UnsupportedFormat)?
            .trim();
        let (cipher_name, iv_hex) = dek.split_once(',').ok_or(PemKeyError::UnsupportedFormat)?;
        let cipher = TraditionalCipher::from_dek_name(cipher_name.trim())
            .ok_or(PemKeyError::UnsupportedFormat)?;
        let iv_hex = iv_hex.trim();
        if iv_hex.len() != cipher.iv_len() * 2 {
            return Err(PemKeyError::UnsupportedFormat);
        }
        let iv = hex::decode(iv_hex).map_err(|_| PemKeyError::UnsupportedFormat)?;
        traditional = Some(TraditionalEncryption { cipher, iv });
    }

    let b64: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    if b64.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }
    let der = BASE64_STANDARD
        .decode(b64.as_bytes())
        .map_err(|_| PemKeyError::UnsupportedFormat)?;
    if der.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }

    let kind = if let Some(enc) = traditional {
        if der.len() % enc.iv.len() != 0 {
            return Err(PemKeyError::UnsupportedFormat);
        }
        PemKeyKind::EncryptedPkcs1RsaPrivateKey(enc)
    } else if encrypted_pkcs8 {
        check_encrypted_pkcs8(&der)?;
        PemKeyKind::EncryptedPkcs8PrivateKey
    } else if pkcs1 {
        check_pkcs1_rsa_private_key(&der)?;
        PemKeyKind::Pkcs1RsaPrivateKey
    } else {
        check_pkcs8_private_key(&der)?;
        PemKeyKind::Pkcs8PrivateKey
    };

    Ok(ParsedPemKey {
        label: label.to_string(),
        kind,
        der,
    })
}

/// Parses and validates a PEM private key, enforcing that encrypted keys receive
/// a passphrase (`PemKeyError::NeedsPassphrase`).
pub fn validate_private_key_pem(
    pem: &str,
    passphrase: Option<&str>,
) -> Result<ParsedPemKey, PemKeyError> {
    let parsed = parse_private_key_pem(pem)?;
    if parsed.is_encrypted() && passphrase.is_none() {
        return Err(PemKeyError::NeedsPassphrase);
    }
    Ok(parsed)
}

/// Reads a PEM private key file from disk (zeroing the temporary file buffer)
/// and validates it.
pub fn read_private_key_pem_file(
    path: &Path,
    passphrase: Option<&str>,
) -> Result<ParsedPemKey, PemKeyError> {
    let mut raw = fs::read(path).map_err(|_| PemKeyError::UnsupportedFormat)?;
    let res = match std::str::from_utf8(&raw) {
        Ok(text) => validate_private_key_pem(text, passphrase),
        Err(_) => Err(PemKeyError::UnsupportedFormat),
    };
    zeroize_bytes(&mut raw);
    res
}

fn read_pem_line<'a>(text: &mut &'a str) -> Result<&'a str, PemKeyError> {
    let end = text.find('\n').ok_or(PemKeyError::UnsupportedFormat)?;
    let line = text[..end].trim_end_matches('\r');
    *text = &text[end + 1..];
    Ok(line)
}

// ---------------------------------------------------------------------------
// Minimal ASN.1 DER / BER structural validators matching PemKey.cs
// ---------------------------------------------------------------------------

struct Asn1Cursor<'a> {
    data: &'a [u8],
}

impl<'a> Asn1Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    fn read_tlv(&mut self, allow_indefinite: bool) -> Result<(u8, &'a [u8]), PemKeyError> {
        if self.data.len() < 2 {
            return Err(PemKeyError::UnsupportedFormat);
        }
        let tag = self.data[0];
        let len_byte = self.data[1];
        let mut offset = 2usize;

        if len_byte == 0x80 {
            if !allow_indefinite || (tag & 0x20) == 0 {
                return Err(PemKeyError::UnsupportedFormat);
            }
            // Scan constructed indefinite-length contents until EOC (0x00, 0x00).
            let mut sub = Asn1Cursor::new(&self.data[offset..]);
            let start_len = sub.data.len();
            loop {
                if sub.data.len() < 2 {
                    return Err(PemKeyError::UnsupportedFormat);
                }
                if sub.data[0] == 0x00 && sub.data[1] == 0x00 {
                    let body_len = start_len - sub.data.len();
                    let body = &self.data[offset..offset + body_len];
                    self.data = &sub.data[2..];
                    return Ok((tag, body));
                }
                sub.read_tlv(true)?;
            }
        }

        let len = if (len_byte & 0x80) == 0 {
            len_byte as usize
        } else {
            let num_bytes = (len_byte & 0x7F) as usize;
            if num_bytes == 0 || num_bytes > 4 || self.data.len() < offset + num_bytes {
                return Err(PemKeyError::UnsupportedFormat);
            }
            let mut v = 0usize;
            for &b in &self.data[offset..offset + num_bytes] {
                v = (v << 8) | (b as usize);
            }
            offset += num_bytes;
            v
        };

        if self.data.len() < offset + len {
            return Err(PemKeyError::UnsupportedFormat);
        }
        let body = &self.data[offset..offset + len];
        self.data = &self.data[offset + len..];
        Ok((tag, body))
    }

    fn read_sequence(&mut self, allow_indefinite: bool) -> Result<Asn1Cursor<'a>, PemKeyError> {
        let (tag, body) = self.read_tlv(allow_indefinite)?;
        if tag != 0x30 {
            return Err(PemKeyError::UnsupportedFormat);
        }
        Ok(Asn1Cursor::new(body))
    }

    fn read_integer(&mut self) -> Result<&'a [u8], PemKeyError> {
        let (tag, body) = self.read_tlv(false)?;
        if tag != 0x02 || body.is_empty() {
            return Err(PemKeyError::UnsupportedFormat);
        }
        Ok(body)
    }

    fn read_oid(&mut self, allow_indefinite: bool) -> Result<&'a [u8], PemKeyError> {
        let (tag, body) = self.read_tlv(allow_indefinite)?;
        if tag != 0x06 || body.is_empty() {
            return Err(PemKeyError::UnsupportedFormat);
        }
        Ok(body)
    }

    fn read_non_empty_octet_string(&mut self, allow_ber_constructed: bool) -> Result<(), PemKeyError> {
        let (tag, body) = self.read_tlv(allow_ber_constructed)?;
        if tag == 0x04 {
            if body.is_empty() {
                return Err(PemKeyError::UnsupportedFormat);
            }
            return Ok(());
        }
        if allow_ber_constructed && tag == 0x24 {
            let mut sub = Asn1Cursor::new(body);
            let mut total = 0usize;
            while !sub.is_empty() {
                let (ctag, cbody) = sub.read_tlv(true)?;
                if ctag != 0x04 && ctag != 0x24 {
                    return Err(PemKeyError::UnsupportedFormat);
                }
                total += cbody.len();
            }
            if total == 0 {
                return Err(PemKeyError::UnsupportedFormat);
            }
            return Ok(());
        }
        Err(PemKeyError::UnsupportedFormat)
    }
}

/// Mirrors `PemKey.CheckEncryptedPkcs8`: BER/DER `EncryptedPrivateKeyInfo`.
fn check_encrypted_pkcs8(data: &[u8]) -> Result<(), PemKeyError> {
    let mut reader = Asn1Cursor::new(data);
    let mut encrypted = reader.read_sequence(true)?;
    let mut algorithm = encrypted.read_sequence(true)?;
    algorithm.read_oid(true)?;
    if !algorithm.is_empty() {
        algorithm.read_tlv(true)?;
    }
    if !algorithm.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }
    encrypted.read_non_empty_octet_string(true)?;
    if !encrypted.is_empty() || !reader.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }
    Ok(())
}

/// Validates DER PKCS#1 `RSAPrivateKey` (`SEQUENCE` of 9+ `INTEGER`s).
fn check_pkcs1_rsa_private_key(data: &[u8]) -> Result<(), PemKeyError> {
    let mut reader = Asn1Cursor::new(data);
    let mut seq = reader.read_sequence(false)?;
    for _ in 0..9 {
        seq.read_integer()?;
    }
    // Optional multi-prime otherPrimeInfos SEQUENCE when version == 1.
    if !seq.is_empty() {
        seq.read_sequence(false)?;
    }
    if !seq.is_empty() || !reader.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }
    Ok(())
}

/// Validates DER PKCS#8 `PrivateKeyInfo`.
fn check_pkcs8_private_key(data: &[u8]) -> Result<(), PemKeyError> {
    let mut reader = Asn1Cursor::new(data);
    let mut info = reader.read_sequence(false)?;
    info.read_integer()?; // version
    let mut alg = info.read_sequence(false)?;
    alg.read_oid(false)?;
    if !alg.is_empty() {
        alg.read_tlv(false)?;
    }
    if !alg.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }
    info.read_non_empty_octet_string(false)?;
    // Optional [0] attributes or [1] publicKey
    while !info.is_empty() {
        let (tag, _) = info.read_tlv(false)?;
        if (tag & 0xC0) != 0x80 {
            return Err(PemKeyError::UnsupportedFormat);
        }
    }
    if !reader.is_empty() {
        return Err(PemKeyError::UnsupportedFormat);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_temp_dir(prefix: &str) -> tempfile::TempDir {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/test-tmp");
        fs::create_dir_all(&base).expect("create target/test-tmp");
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in(&base)
            .expect("create tempdir inside target/test-tmp")
    }

    // Same throwaway 2048-bit RSA test fixtures from AppleIdImportFixtures.cs.
    const TEST_PKCS1: &str = "\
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

    const TEST_PKCS8: &str = "\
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

    const TEST_ENCRYPTED_PKCS8: &str = "\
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

    const TEST_TRADITIONAL_3DES: &str = "\
-----BEGIN RSA PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED
DEK-Info: DES-EDE3-CBC,B241A00FE99DE233

ADx3dDheXe8NHma8ShLFFH5ng6jjLVpe6ofuEfG6Qmdx0vgEU7rkj+5/oKV/TuZ/
g1/4FxL1o+wcei+iCXOHlz29bfl0GnlMMu+GDfFPHepSivjo8azCm5naam5ABfCA
-----END RSA PRIVATE KEY-----";

    const TEST_TRADITIONAL_AES256: &str = "\
-----BEGIN RSA PRIVATE KEY-----
Proc-Type: 4,ENCRYPTED
DEK-Info: AES-256-CBC,A895D35C7E0B7961364FBF43687B2D18

ZA3iCqIKf4cQTBI1POI3CwiiG2wc/blNFoF/W9iS+XpTRnejQSLgKrJMrKXoCzd5
cQ+AqXiXJedm8IsArr8jLAHAoB0y/NfWGojj+y/AwUbWa882LFxVb3r0qzrnyf8R
-----END RSA PRIVATE KEY-----";

    #[test]
    fn normalizes_emails_and_computes_airdrop_hashes() {
        assert_eq!(normalize_email("  Friend@Example.TEST "), "friend@example.test");
        let full = sha256_hex("friend@example.test");
        assert_eq!(full.len(), 64);
        assert!(full.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
        assert_eq!(airdrop_short_hash("friend@example.test"), &full[..4]);
        assert_eq!(airdrop_short_hash_from_full(&full), &full[..4]);

        // Mixed-case email yields both lowercased and exact hashes (matching ContactsVcf.cs).
        let mixed = email_hashes("Friend@example.test");
        assert_eq!(mixed.len(), 2);
        assert!(mixed.contains(&sha256_hex("friend@example.test")));
        assert!(mixed.contains(&sha256_hex("Friend@example.test")));

        // Already lowercase yields 1 unique hash.
        assert_eq!(email_hashes("alice@example.test").len(), 1);
    }

    #[test]
    fn country_codes_match_csharp_mapping() {
        assert_eq!(country_code_for_region("TW"), "886");
        assert_eq!(country_code_for_region("hk"), "852");
        assert_eq!(country_code_for_region("MO"), "853");
        assert_eq!(country_code_for_region("SG"), "65");
        assert_eq!(country_code_for_region("US"), "1");
        assert_eq!(country_code_for_region("CA"), "1");
        assert_eq!(country_code_for_region("JP"), "81");
        assert_eq!(country_code_for_region("KR"), "82");
        assert_eq!(country_code_for_region("CN"), "86");
        assert_eq!(country_code_for_region("ZZ"), "86");
    }

    #[test]
    fn phone_spellings_match_appleid_import_selftest_vectors() {
        let cases = [
            ("1", "416-555-0123", "+14165550123", "+4165550123"),
            ("1", "1 (212) 555-0123", "+12125550123", "+8612125550123"),
            ("1", "tel:+1-416-555-0123;ext=42", "+14165550123", "+1416555012342"),
            ("1", "TEL:+1-416-555-0123;ext=42", "+14165550123", "+1416555012342"),
            ("86", "138-0013-8000", "+8613800138000", "+113800138000"),
            ("86", "0086 13800138000", "+8613800138000", "+008613800138000"),
            ("81", "090-1234-5678", "+819012345678", "+09012345678"),
        ];

        for (cc, raw, expected, unexpected) in cases {
            let spellings = phone_spellings(raw, cc);
            assert!(
                spellings.iter().any(|s| s == expected),
                "expected {expected} for ({cc}, {raw}), got {spellings:?}"
            );
            assert!(
                !spellings.iter().any(|s| s == unexpected),
                "unexpected {unexpected} for ({cc}, {raw}), got {spellings:?}"
            );
            assert_eq!(normalize_phone_e164(raw, cc).as_deref(), Some(expected));
        }

        // Short numbers (<5 digits) are ignored.
        assert!(phone_spellings("1234", "1").is_empty());
        assert_eq!(normalize_phone_e164("911", "1"), None);
    }

    #[test]
    fn decodes_quoted_printable_utf8_and_soft_breaks() {
        // "张三" in UTF-8 is E5 BC A0 E4 B8 89.
        let encoded = "=E5=BC=A0=\r\n=E4=B8=89";
        assert_eq!(decode_quoted_printable(encoded), "张三");

        // Mixed ASCII + soft break with LF + lowercase hex.
        assert_eq!(decode_quoted_printable("hello=20=\nworld=21"), "hello world!");
        // Invalid escape sequence passes through literally.
        assert_eq!(decode_quoted_printable("a=ZZb"), "a=ZZb");
    }

    #[test]
    fn parses_multi_card_vcf_with_unfolding_groups_and_quoted_printable() {
        let vcf = concat!(
            "\u{FEFF}",
            "BEGIN:VCARD\r\n",
            "VERSION:2.1\r\n",
            "FN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=E5=BC=A0=\r\n",
            "=E4=B8=89\r\n",
            "item1.EMAIL;TYPE=INTERNET:Friend@\r\n",
            " example.test\r\n",
            "TEL;VALUE=uri:tel:+1-416-\n",
            "\t555-0123;ext=42\r\n",
            "END:VCARD\r\n",
            "BEGIN:VCARD\r\n",
            "VERSION:4.0\r\n",
            "FN:Alice Smith\r\n",
            "EMAIL:alice@example.org\r\n",
            "item2.TEL:138-0013-8000\r\n",
            "END:VCARD\r\n",
        );

        let cards = parse_vcards(vcf);
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].full_name.as_deref(), Some("张三"));
        assert_eq!(cards[0].emails, vec!["Friend@example.test"]);
        assert_eq!(cards[0].phones, vec!["tel:+1-416-555-0123;ext=42"]);

        assert_eq!(cards[1].full_name.as_deref(), Some("Alice Smith"));
        assert_eq!(cards[1].emails, vec!["alice@example.org"]);
        assert_eq!(cards[1].phones, vec!["138-0013-8000"]);

        let result = read_contacts_vcf_str(vcf, "86");
        assert_eq!(result.people, 2);
        assert!(result.hashes.contains(&sha256_hex("friend@example.test")));
        assert!(result.hashes.contains(&sha256_hex("Friend@example.test")));
        assert!(result.hashes.contains(&sha256_hex("alice@example.org")));
        assert!(result.hashes.contains(&sha256_hex("+14165550123")));
        assert!(result.hashes.contains(&sha256_hex("+8613800138000")));
        assert!(!result.hashes.contains(&sha256_hex("+1416555012342")));
    }

    #[test]
    fn reads_vcf_lines_with_multi_byte_text_at_any_offset() {
        for name in ["王小明", "Zoë Müller", "a王小明", "ab王小明", "😀 Bob"] {
            let vcf = format!(
                "BEGIN:VCARD\r\nVERSION:3.0\r\nN:{name};;;;\r\nFN:{name}\r\nORG:{name}\r\n\
                 TEL:电话 138-0013-8000\r\nEMAIL:friend@example.test\r\nend:vcard\r\n"
            );
            let result = read_contacts_vcf_str(&vcf, "86");
            assert_eq!(result.people, 1);
            assert!(result.hashes.contains(&sha256_hex("friend@example.test")));
            assert!(result.hashes.contains(&sha256_hex("+8613800138000")));

            let cards = parse_vcards(&vcf);
            assert_eq!(cards.len(), 1);
            assert_eq!(cards[0].full_name.as_deref(), Some(name));
        }
    }

    #[test]
    fn imports_contacts_vcf_atomically_to_identity_dir() {
        let tmp = test_temp_dir("vcf-import-");
        let vcf_path = tmp.path().join("contacts.vcf");
        let identity_dir = tmp.path().join("identity");
        fs::write(
            &vcf_path,
            "BEGIN:VCARD\r\nVERSION:3.0\r\nEMAIL:Friend@example.test\r\nEND:VCARD\r\n",
        )
        .unwrap();

        let people = import_contacts_vcf(&vcf_path, &identity_dir, "86").unwrap();
        assert_eq!(people, 1);

        let stored = fs::read_to_string(identity_dir.join(CONTACT_HASH_FILE)).unwrap();
        let lines: Vec<&str> = stored.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines.iter().all(|l| l.len() == 64));
    }

    #[test]
    fn parses_and_validates_all_five_pem_key_formats() {
        let pkcs1 = validate_private_key_pem(TEST_PKCS1, None).unwrap();
        assert_eq!(pkcs1.kind, PemKeyKind::Pkcs1RsaPrivateKey);
        assert!(!pkcs1.is_encrypted());
        assert!(!pkcs1.der().is_empty());

        let pkcs8 = validate_private_key_pem(TEST_PKCS8, None).unwrap();
        assert_eq!(pkcs8.kind, PemKeyKind::Pkcs8PrivateKey);
        assert!(!pkcs8.is_encrypted());

        // CRLF line endings work identically.
        let crlf_pkcs8 = TEST_PKCS8.replace('\n', "\r\n");
        assert!(validate_private_key_pem(&crlf_pkcs8, None).is_ok());

        // Encrypted PKCS#8 requires passphrase.
        assert_eq!(
            validate_private_key_pem(TEST_ENCRYPTED_PKCS8, None),
            Err(PemKeyError::NeedsPassphrase)
        );
        let enc8 = validate_private_key_pem(TEST_ENCRYPTED_PKCS8, Some("windrop-test")).unwrap();
        assert_eq!(enc8.kind, PemKeyKind::EncryptedPkcs8PrivateKey);

        // Traditional 3DES requires passphrase and parses 8-byte IV.
        assert_eq!(
            validate_private_key_pem(TEST_TRADITIONAL_3DES, None),
            Err(PemKeyError::NeedsPassphrase)
        );
        let des = validate_private_key_pem(TEST_TRADITIONAL_3DES, Some("windrop-test")).unwrap();
        assert_eq!(
            des.kind,
            PemKeyKind::EncryptedPkcs1RsaPrivateKey(TraditionalEncryption {
                cipher: TraditionalCipher::DesEde3Cbc,
                iv: hex::decode("B241A00FE99DE233").unwrap(),
            })
        );

        // Traditional AES-256 parses 16-byte IV.
        let aes =
            validate_private_key_pem(TEST_TRADITIONAL_AES256, Some("windrop-test")).unwrap();
        assert_eq!(
            aes.kind,
            PemKeyKind::EncryptedPkcs1RsaPrivateKey(TraditionalEncryption {
                cipher: TraditionalCipher::Aes256Cbc,
                iv: hex::decode("A895D35C7E0B7961364FBF43687B2D18").unwrap(),
            })
        );
    }

    #[test]
    fn rejects_invalid_pem_keys() {
        // Unsupported cipher in DEK-Info.
        let bad_cipher = TEST_TRADITIONAL_3DES.replace("DES-EDE3-CBC", "UNSUPPORTED");
        assert_eq!(
            parse_private_key_pem(&bad_cipher),
            Err(PemKeyError::UnsupportedFormat)
        );

        // Wrong IV length.
        let bad_iv = TEST_TRADITIONAL_3DES.replace("B241A00FE99DE233", "B241");
        assert_eq!(
            parse_private_key_pem(&bad_iv),
            Err(PemKeyError::UnsupportedFormat)
        );

        // Unsupported label (e.g. CERTIFICATE is not a private key).
        let cert_pem = pem_encode("CERTIFICATE", &[0x30, 0x03, 0x02, 0x01, 0x00]);
        assert_eq!(
            parse_private_key_pem(&cert_pem),
            Err(PemKeyError::UnsupportedFormat)
        );
        // Generic block parser still accepts CERTIFICATE.
        let block = parse_pem_block(&cert_pem).unwrap();
        assert_eq!(block.label, "CERTIFICATE");
        assert_eq!(block.der, vec![0x30, 0x03, 0x02, 0x01, 0x00]);

        // Trailing garbage inside DER fails PKCS#1/PKCS#8 structural check.
        let mut bad_der = parse_pem_block(TEST_PKCS8).unwrap().der;
        bad_der.push(0x00);
        let bad_pkcs8 = pem_encode("PRIVATE KEY", &bad_der);
        assert_eq!(
            parse_private_key_pem(&bad_pkcs8),
            Err(PemKeyError::UnsupportedFormat)
        );

        // Empty ciphertext octet string in EncryptedPrivateKeyInfo fails.
        // SEQUENCE { SEQUENCE { OID 1.2.840.113549.1.5.13 }, OCTET STRING "" }
        let empty_ct: &[u8] = &[
            0x30, 0x0F, 0x30, 0x0B, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x05,
            0x0D, 0x04, 0x00,
        ];
        let bad_enc8 = pem_encode("ENCRYPTED PRIVATE KEY", empty_ct);
        assert_eq!(
            parse_private_key_pem(&bad_enc8),
            Err(PemKeyError::UnsupportedFormat)
        );
    }

    #[test]
    fn parses_multiple_pem_blocks_and_writes_private_file() {
        let chain = format!(
            "{}\n{}",
            pem_encode("CERTIFICATE", b"cert-one"),
            pem_encode("CERTIFICATE", b"cert-two")
        );
        let blocks = parse_all_pem_blocks(&chain);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].der, b"cert-one");
        assert_eq!(blocks[1].der, b"cert-two");

        let tmp = test_temp_dir("priv-file-");
        let key_path = tmp.path().join("nested").join("key.pem");
        write_private_file(&key_path, TEST_PKCS8.as_bytes()).unwrap();
        let parsed = read_private_key_pem_file(&key_path, None).unwrap();
        assert_eq!(parsed.kind, PemKeyKind::Pkcs8PrivateKey);

        // Overwriting an existing private file succeeds cleanly.
        write_private_file(&key_path, TEST_PKCS1.as_bytes()).unwrap();
        let parsed2 = read_private_key_pem_file(&key_path, None).unwrap();
        assert_eq!(parsed2.kind, PemKeyKind::Pkcs1RsaPrivateKey);
    }
}
