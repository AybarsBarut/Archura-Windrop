// SPDX-License-Identifier: GPL-2.0-only
//! The TLS identity: a self-signed certificate (made here, no OpenSSL needed)
//! or, for Contacts Only, the Apple ID AirDrop identity in WINDROP_IDENTITY.
//!
//! The Apple ID folder holds certificate.der, a PKCS#8 key or a TPM key reference,
//! validation_record.cms, optionally intermediate.der and contact_hashes.txt.
//! With one, the certificate goes on TLS (both sides), the record is sent as
//! Receiver/SenderRecordData, and the owner's hash prefixes go into the
//! Bluetooth beacon, the way a Mac does.
use windrop_appleid_tpm::KEY_REFERENCE;
use regex::bytes::Regex;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::pem::{self, PemObject};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{ClientConfig, DigitallySignedStruct, DistinguishedName, ServerConfig, SignatureScheme};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const CERTIFICATE: &str = "certificate.self-signed.pem";
const KEY: &str = "key.self-signed.pem";

#[derive(Debug)]
pub struct IdentityError(pub String);
impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub fn default_keys_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("winawdl").join("keys")
}

#[allow(deprecated)]
fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

type Chain = (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>);

/// The self-signed pair, created on first use; one the Python engine made
/// with OpenSSL is reused, so the iPhone sees the same certificate.
pub fn self_signed(keys_dir: &Path) -> Result<Chain, IdentityError> {
    let cert_path = keys_dir.join(CERTIFICATE);
    let key_path = keys_dir.join(KEY);
    if cert_path.is_file() && key_path.is_file() {
        if let Ok(pair) = load_pem(&cert_path, &key_path) {
            return Ok(pair);
        }
        log::warn!("the stored self-signed certificate cannot be read; making a new one");
    }
    std::fs::create_dir_all(keys_dir)
        .map_err(|e| IdentityError(format!("{}: {e}", keys_dir.display())))?;
    let (der_bytes, pem) = generate_keypair_pkcs8()?;
    let pkcs8 = PrivatePkcs8KeyDer::from(der_bytes);
    let kp = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&pkcs8, &rcgen::PKCS_RSA_SHA256)
        .or_else(|_| {
            rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&pkcs8, &rcgen::PKCS_ECDSA_P256_SHA256)
        })
        .map_err(|e| IdentityError(e.to_string()))?;
    let mut params = rcgen::CertificateParams::new(Vec::<String>::new())
        .map_err(|e| IdentityError(e.to_string()))?;
    params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "AirDrop receiver");
    let cert = params
        .self_signed(&kp)
        .map_err(|e| IdentityError(e.to_string()))?;
    std::fs::write(&cert_path, cert.pem()).map_err(|e| IdentityError(e.to_string()))?;
    std::fs::write(&key_path, pem.as_bytes()).map_err(|e| IdentityError(e.to_string()))?;
    Ok((vec![cert.der().clone()], PrivateKeyDer::Pkcs8(pkcs8)))
}

#[cfg(windows)]
fn generate_keypair_pkcs8() -> Result<(Vec<u8>, String), IdentityError> {
    use base64::Engine;
    use windows::Win32::Security::Cryptography::{
        BCryptCloseAlgorithmProvider, BCryptDestroyKey, BCryptExportKey, BCryptFinalizeKeyPair,
        BCryptGenerateKeyPair, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE, BCRYPT_KEY_HANDLE,
        BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_RSAFULLPRIVATE_BLOB, BCRYPT_RSA_ALGORITHM,
    };

    struct AlgGuard(BCRYPT_ALG_HANDLE);
    impl Drop for AlgGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
    struct KeyGuard(BCRYPT_KEY_HANDLE);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = BCryptDestroyKey(self.0);
            }
        }
    }

    let mut alg = BCRYPT_ALG_HANDLE::default();
    unsafe {
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_RSA_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    }
    .ok()
    .map_err(|e| IdentityError(format!("BCryptOpenAlgorithmProvider: {e}")))?;
    let _alg_guard = AlgGuard(alg);

    let mut key = BCRYPT_KEY_HANDLE::default();
    unsafe { BCryptGenerateKeyPair(alg, &mut key, 2048, 0) }
        .ok()
        .map_err(|e| IdentityError(format!("BCryptGenerateKeyPair: {e}")))?;
    let _key_guard = KeyGuard(key);

    unsafe { BCryptFinalizeKeyPair(key, 0) }
        .ok()
        .map_err(|e| IdentityError(format!("BCryptFinalizeKeyPair: {e}")))?;

    let mut blob_len = 0u32;
    unsafe {
        BCryptExportKey(
            key,
            None,
            BCRYPT_RSAFULLPRIVATE_BLOB,
            None,
            &mut blob_len,
            0,
        )
    }
    .ok()
    .map_err(|e| IdentityError(format!("BCryptExportKey size: {e}")))?;

    let mut blob = vec![0u8; blob_len as usize];
    unsafe {
        BCryptExportKey(
            key,
            None,
            BCRYPT_RSAFULLPRIVATE_BLOB,
            Some(&mut blob),
            &mut blob_len,
            0,
        )
    }
    .ok()
    .map_err(|e| IdentityError(format!("BCryptExportKey: {e}")))?;
    blob.truncate(blob_len as usize);

    if blob.len() < 24 {
        return Err(IdentityError("short RSA key blob".into()));
    }
    let u32_le = |off: usize| u32::from_le_bytes(blob[off..off + 4].try_into().unwrap()) as usize;
    let cb_pub_exp = u32_le(8);
    let cb_mod = u32_le(12);
    let cb_p1 = u32_le(16);
    let cb_p2 = u32_le(20);

    let mut off = 24;
    let take = |off: &mut usize, len: usize| -> Result<&[u8], IdentityError> {
        let end = off
            .checked_add(len)
            .filter(|&e| e <= blob.len())
            .ok_or_else(|| IdentityError("truncated RSA key blob".into()))?;
        let slice = &blob[*off..end];
        *off = end;
        Ok(slice)
    };
    let e = take(&mut off, cb_pub_exp)?;
    let n = take(&mut off, cb_mod)?;
    let p = take(&mut off, cb_p1)?;
    let q = take(&mut off, cb_p2)?;
    let dp = take(&mut off, cb_p1)?;
    let dq = take(&mut off, cb_p2)?;
    let qinv = take(&mut off, cb_p1)?;
    let d = take(&mut off, cb_mod)?;

    let mut pkcs1_body = Vec::with_capacity(1400);
    der_integer(&mut pkcs1_body, &[0]);
    for int_bytes in [n, e, d, p, q, dp, dq, qinv] {
        der_integer(&mut pkcs1_body, int_bytes);
    }
    let pkcs1 = der_tlv(0x30, &pkcs1_body);

    // AlgorithmIdentifier: SEQUENCE { OID 1.2.840.113549.1.1.1 (rsaEncryption), NULL }
    const RSA_ALG_ID: &[u8] = &[
        0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01, 0x05, 0x00,
    ];
    let mut pkcs8_body = Vec::with_capacity(pkcs1.len() + 32);
    der_integer(&mut pkcs8_body, &[0]);
    pkcs8_body.extend_from_slice(RSA_ALG_ID);
    pkcs8_body.extend_from_slice(&der_tlv(0x04, &pkcs1));
    let pkcs8 = der_tlv(0x30, &pkcs8_body);

    let b64 = base64::engine::general_purpose::STANDARD.encode(&pkcs8);
    let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).unwrap());
        pem.push('\n');
    }
    pem.push_str("-----END PRIVATE KEY-----\n");
    Ok((pkcs8, pem))
}

#[cfg(not(windows))]
fn generate_keypair_pkcs8() -> Result<(Vec<u8>, String), IdentityError> {
    let kp = rcgen::KeyPair::generate().map_err(|e| IdentityError(e.to_string()))?;
    Ok((kp.serialize_der(), kp.serialize_pem()))
}

fn der_len(out: &mut Vec<u8>, len: usize) {
    if len < 0x80 {
        out.push(len as u8);
    } else {
        let be = len.to_be_bytes();
        let first = be.iter().position(|&b| b != 0).unwrap_or(be.len() - 1);
        let slice = &be[first..];
        out.push(0x80 | (slice.len() as u8));
        out.extend_from_slice(slice);
    }
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + body.len());
    out.push(tag);
    der_len(&mut out, body.len());
    out.extend_from_slice(body);
    out
}

fn der_integer(out: &mut Vec<u8>, bytes: &[u8]) {
    let first = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len().saturating_sub(1));
    let trimmed = if bytes.is_empty() {
        &[0u8][..]
    } else {
        &bytes[first..]
    };
    let pad = (trimmed[0] & 0x80 != 0) as usize;
    out.push(0x02);
    der_len(out, trimmed.len() + pad);
    if pad == 1 {
        out.push(0x00);
    }
    out.extend_from_slice(trimmed);
}

fn load_pem(cert: &Path, key: &Path) -> Result<Chain, IdentityError> {
    let e = |x: pem::Error| IdentityError(x.to_string());
    let certs = CertificateDer::pem_file_iter(cert)
        .map_err(e)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(e)?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(e)?;
    if certs.is_empty() {
        return Err(IdentityError("no certificate".into()));
    }
    Ok((certs, key))
}

/// The Apple ID AirDrop identity, when WINDROP_IDENTITY names a complete one.
pub struct AppleId {
    dir: PathBuf,
    tpm: bool,
    pub contacts_only: bool,
}

fn has_tpm_reference(dir: &Path) -> bool {
    // A malformed or unreadable reference is a protected identity failure,
    // not an instruction to use a legacy key or become anonymous.
    !matches!(dir.join(KEY_REFERENCE).symlink_metadata(), Err(err) if err.kind() == std::io::ErrorKind::NotFound)
}

static APPLE: OnceLock<Option<AppleId>> = OnceLock::new();

pub fn apple() -> Option<&'static AppleId> {
    APPLE
        .get_or_init(|| {
            let dir = PathBuf::from(std::env::var_os("WINDROP_IDENTITY")?);
            let tpm = require_tpm() || has_tpm_reference(&dir);
            let legacy = ["certificate.der", "key.pk8.der", "validation_record.cms"]
                .iter()
                .all(|n| dir.join(n).is_file());
            (tpm || legacy).then(|| AppleId {
                dir,
                tpm,
                contacts_only: std::env::var("WINDROP_RECEIVE").as_deref() == Ok("contacts"),
            })
        })
        .as_ref()
}

/// Says in the log which identity this engine runs with: without one, an iPhone
/// set to Contacts Only neither wakes for the beacon nor answers.
pub fn log_apple() {
    match apple() {
        Some(a) => {
            let (emails, phones) = record_hashes(&a.record().unwrap_or_default());
            log::info!(
                "Apple ID identity: {} email and {} phone hashes, {} contacts, receiving from {}",
                emails.len(),
                phones.len(),
                a.contacts().len(),
                if a.contacts_only {
                    "contacts"
                } else {
                    "everyone"
                }
            );
        }
        None => log::info!("no Apple ID identity"),
    }
}

impl AppleId {
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(name)).ok()
    }

    /// The validation record, read fresh: appleid.exe renews it while we run.
    pub fn record(&self) -> Option<Vec<u8>> {
        self.read("validation_record.cms")
    }

    fn certificates(&self) -> Option<Vec<CertificateDer<'static>>> {
        let mut certs = vec![CertificateDer::from(self.read("certificate.der")?)];
        if let Some(i) = self.read("intermediate.der") {
            certs.push(CertificateDer::from(i));
        }
        Some(certs)
    }

    fn chain(&self) -> Option<Chain> {
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.read("key.pk8.der")?));
        Some((self.certificates()?, key))
    }

    #[cfg(windows)]
    fn tpm_certified_key(&self) -> Result<rustls::sign::CertifiedKey, IdentityError> {
        use windrop_appleid_tpm::signing;
        if !matches!(self.dir.join("key.pk8.der").symlink_metadata(), Err(err) if err.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(IdentityError(
                "TPM identity must not contain a software key".into(),
            ));
        }
        if self.record().is_none_or(|record| record.is_empty()) {
            return Err(IdentityError(
                "TPM identity is missing its validation record".into(),
            ));
        }
        let certs = self
            .certificates()
            .ok_or_else(|| IdentityError("TPM identity is missing its certificate".into()))?;
        let id = signing::read_key_id(&self.dir.join(KEY_REFERENCE))
            .map_err(|err| IdentityError(err.to_string()))?;
        let signer = signing::open(&id).map_err(|err| IdentityError(err.to_string()))?;
        let key = rustls::sign::CertifiedKey::new(certs, Arc::new(TpmSigner(Arc::new(signer) as Arc<dyn rustls::sign::SigningKey>)));
        key.keys_match()
            .map_err(|err| IdentityError(err.to_string()))?;
        Ok(key)
    }

    #[cfg(not(windows))]
    fn tpm_certified_key(&self) -> Result<rustls::sign::CertifiedKey, IdentityError> {
        Err(IdentityError(
            "the Windows TPM identity is unavailable on this platform".into(),
        ))
    }

    pub fn contacts(&self) -> HashSet<String> {
        let Some(text) = self.read("contact_hashes.txt") else {
            return HashSet::new();
        };
        String::from_utf8_lossy(&text)
            .lines()
            .map(|l| l.trim().to_lowercase())
            .filter(|l| l.len() == 64)
            .collect()
    }

    /// Whether a sender's record belongs to the owner or a contact.
    pub fn is_contact(&self, sender_record: Option<&[u8]>) -> bool {
        self.contact_with(self.record().as_deref(), sender_record)
    }

    fn contact_with(&self, own_record: Option<&[u8]>, sender_record: Option<&[u8]>) -> bool {
        let Some(sr) = sender_record.filter(|r| !r.is_empty()) else {
            return false;
        };
        if let (Some(own), Some(theirs)) =
            (own_record.and_then(alt_dsid), alt_dsid(sr))
        {
            if own == theirs {
                return true;
            }
        }
        let (emails, phones) = record_hashes(sr);
        let known = self.contacts();
        emails
            .iter()
            .chain(phones.iter())
            .any(|h| known.contains(h))
    }

    /// The beacon's four two-byte prefixes as 16 hex digits.
    pub fn ble_hashes(&self) -> String {
        let (emails, phones) = record_hashes(&self.record().unwrap_or_default());
        let first2 = |v: &Vec<String>, i: usize| {
            v.get(i)
                .map(|h| h[..4].to_string())
                .unwrap_or_else(|| "0000".into())
        };
        format!(
            "{}{}{}{}",
            first2(&emails, 0),
            first2(&phones, 0),
            first2(&emails, 0),
            first2(&emails, 1)
        )
    }
}

fn hex_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<string>\s*([0-9A-Fa-f]{64})\s*</string>").unwrap())
}
fn data_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<data>\s*([A-Za-z0-9+/=\s]+?)\s*</data>").unwrap())
}

fn array<'a>(blob: &'a [u8], key: &[u8]) -> &'a [u8] {
    let needle = [b"<key>".as_slice(), key, b"</key>"].concat();
    let Some(at) = find(blob, &needle, 0) else {
        return b"";
    };
    let Some(start) = find(blob, b"<array>", at) else {
        return b"";
    };
    let Some(end) = find(blob, b"</array>", start) else {
        return b"";
    };
    &blob[start..end]
}

fn find(h: &[u8], n: &[u8], from: usize) -> Option<usize> {
    h.get(from..)?
        .windows(n.len())
        .position(|w| w == n)
        .map(|p| p + from)
}

fn hashes(body: &[u8]) -> Vec<String> {
    use base64::Engine;
    let mut out: Vec<String> = hex_re()
        .captures_iter(body)
        .map(|c| String::from_utf8_lossy(&c[1]).to_lowercase())
        .collect();
    for c in data_re().captures_iter(body) {
        let compact: Vec<u8> = c[1]
            .iter()
            .copied()
            .filter(|b| !b.is_ascii_whitespace())
            .collect();
        if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(compact) {
            if raw.len() == 32 {
                out.push(hex::encode(raw));
            }
        }
    }
    out
}

/// (email hashes, phone hashes) a record vouches for. Read without checking it.
pub fn record_hashes(blob: &[u8]) -> (Vec<String>, Vec<String>) {
    if blob.is_empty() {
        return (vec![], vec![]);
    }
    (
        hashes(array(blob, b"ValidatedEmailHashes")),
        hashes(array(blob, b"ValidatedPhoneHashes")),
    )
}

pub fn alt_dsid(blob: &[u8]) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| {
        Regex::new(r"<key>altDsID</key>\s*<string>\s*([^<]+?)\s*</string>").unwrap()
    });
    re.captures(blob)
        .map(|c| String::from_utf8_lossy(&c[1]).into_owned())
}

/// Per-request snapshot. A record renewal cannot switch identity between
/// the contact check and the response. Never cache a permission decision
/// across requests or fall back to stale contact files on a read error.
#[derive(Default)]
pub(crate) struct Snapshot {
    pub(crate) record: Option<Vec<u8>>,
    /// The record matches a contact. Anyone can copy a record, so this only decides
    /// whether to answer, never whether to accept.
    pub(crate) contact: bool,
    /// The Apple ID the sender proved on this connection (proof::sender).
    pub(crate) account: Option<String>,
    /// That proven Apple ID is the owner's or a contact's.
    pub(crate) proven_contact: bool,
}

pub(crate) fn snapshot(sender: Option<&[u8]>, chain: &[CertificateDer<'_>]) -> Option<Snapshot> {
    let proven = crate::proof::sender(chain, sender);
    let account = proven.as_ref().map(|p| p.id.clone());
    let Some(id) = apple() else { return Some(Snapshot { account, ..Snapshot::default() }) };
    let record = id.record();
    let contact = id.contact_with(record.as_deref(), sender);
    let proven_contact = proven.is_some_and(|p| id.contact_with(record.as_deref(), Some(&p.record)));
    (contact || !id.contacts_only).then_some(Snapshot { record, contact, account, proven_contact })
}

/// Whether the receiver answers this sender: always for Everyone; for
/// Contacts Only, the owner's devices and contacts.
pub fn allowed(sender_record: Option<&[u8]>) -> bool {
    match apple() {
        Some(a) if a.contacts_only => a.is_contact(sender_record),
        _ => true,
    }
}

pub fn is_contact(sender_record: Option<&[u8]>) -> bool {
    apple().is_some_and(|a| a.is_contact(sender_record))
}

pub fn record() -> Option<Vec<u8>> {
    apple().and_then(|a| a.record())
}

/// TPM signatures waiting or running. A chip makes them one at a time, and any
/// device in range can ask for one by opening a TLS connection.
static TPM_SIGNATURES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(8);

/// Signs off the async workers, so that a slow chip holds up only its own
/// handshake, and refuses more than TPM_SIGNATURES at once.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug)]
struct TpmSigner<T>(T);

impl rustls::sign::SigningKey for TpmSigner<Arc<dyn rustls::sign::SigningKey>> {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn rustls::sign::Signer>> {
        let signer = self.0.choose_scheme(offered)?;
        Some(Box::new(TpmSigner(signer)))
    }
    fn public_key(&self) -> Option<rustls::pki_types::SubjectPublicKeyInfoDer<'_>> {
        self.0.public_key()
    }
    fn algorithm(&self) -> rustls::SignatureAlgorithm {
        self.0.algorithm()
    }
}

impl rustls::sign::Signer for TpmSigner<Box<dyn rustls::sign::Signer>> {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        use tokio::runtime::{Handle, RuntimeFlavor};
        let _permit = TPM_SIGNATURES
            .try_acquire()
            .map_err(|_| rustls::Error::General("too many TPM signatures at once".into()))?;
        match Handle::try_current().map(|h| h.runtime_flavor()) {
            Ok(RuntimeFlavor::MultiThread) => {
                tokio::task::block_in_place(|| self.0.sign(message))
            }
            _ => self.0.sign(message),
        }
    }
    fn scheme(&self) -> SignatureScheme {
        self.0.scheme()
    }
}

#[cfg(test)]
#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn tpm_signatures_are_limited_and_leave_the_worker_free() {
    use rustls::sign::Signer;
    #[derive(Debug)]
    struct Slow(std::sync::Mutex<std::sync::mpsc::Receiver<()>>);
    impl Signer for Slow {
        fn sign(&self, _: &[u8]) -> Result<Vec<u8>, rustls::Error> {
            let _ = self.0.lock().unwrap().recv();
            Ok(vec![1])
        }
        fn scheme(&self) -> SignatureScheme {
            SignatureScheme::RSA_PSS_SHA256
        }
    }
    let slow = || {
        let (done, wait) = std::sync::mpsc::channel();
        let signer: Box<dyn Signer> = Box::new(Slow(std::sync::Mutex::new(wait)));
        (done, TpmSigner(signer))
    };
    let mut running = Vec::new();
    for _ in 0..8 {
        let (done, signer) = slow();
        running.push((done, tokio::spawn(async move { signer.sign(b"x") })));
    }
    // This only advances if the blocked signatures left the one worker free.
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while TPM_SIGNATURES.available_permits() > 0 {
            tokio::spawn(async {}).await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let (_done, refused) = slow();
    assert!(refused.sign(b"x").is_err());
    for (done, task) in running {
        drop(done);
        assert_eq!(task.await.unwrap().unwrap(), vec![1]);
    }
    assert_eq!(TPM_SIGNATURES.available_permits(), 8);
}

fn require_tpm() -> bool {
    std::env::var_os("WINDROP_REQUIRE_TPM_IDENTITY").as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub fn server_config(keys_dir: &Path) -> Result<Arc<ServerConfig>, IdentityError> {
    if require_tpm() && apple().is_none() {
        return Err(IdentityError(
            "the protected Apple ID identity is unavailable".into(),
        ));
    }
    let builder = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| IdentityError(e.to_string()))?
        .with_client_cert_verifier(Arc::new(AirDropVerifier));
    if let Some(apple) = apple().filter(|a| a.tpm) {
        let resolver = rustls::sign::SingleCertAndKey::from(apple.tpm_certified_key()?);
        return Ok(Arc::new(tune_server(
            builder.with_cert_resolver(Arc::new(resolver)),
        )));
    }
    if let Some((certs, key)) = apple().and_then(|a| a.chain()) {
        match builder.clone().with_single_cert(certs, key) {
            Ok(c) => return Ok(Arc::new(tune_server(c))),
            Err(e) => log::warn!("Apple ID identity unusable, staying anonymous: {e}"),
        }
    }
    let (certs, key) = self_signed(keys_dir)?;
    let c = builder
        .with_single_cert(certs, key)
        .map_err(|e| IdentityError(e.to_string()))?;
    Ok(Arc::new(tune_server(c)))
}

fn tune_server(mut c: ServerConfig) -> ServerConfig {
    c.max_fragment_size = None;
    c.send_tls13_tickets = 0;
    c
}

/// Senders present no client certificate unless they have an Apple ID one:
/// an iPhone rejects a self-signed one with "bad certificate".
pub fn client_config() -> Result<Arc<ClientConfig>, IdentityError> {
    let b = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("protocol versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AirDropVerifier));
    if let Some(apple) = apple().filter(|a| a.tpm) {
        let resolver = rustls::sign::SingleCertAndKey::from(apple.tpm_certified_key()?);
        return Ok(Arc::new(b.with_client_cert_resolver(Arc::new(resolver))));
    }
    if let Some((certs, key)) = apple().and_then(|a| a.chain()) {
        match b.clone().with_client_auth_cert(certs, key) {
            Ok(c) => return Ok(Arc::new(c)),
            Err(e) => log::warn!("Apple ID identity unusable for sending: {e}"),
        }
    }
    Ok(Arc::new(b.with_no_client_auth()))
}

/// Allow self-signed receivers, but require proof of possession of the key.
/// The sender compares the leaf with the one seen during discovery.
#[derive(Debug)]
struct AirDropVerifier;

impl ServerCertVerifier for AirDropVerifier {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let standard = rustls::crypto::verify_tls12_signature(
            msg,
            cert,
            sig,
            &provider().signature_verification_algorithms,
        );
        match standard {
            Ok(valid) => Ok(valid),
            Err(error) => {
                verify_legacy_rsa_signature(msg, cert, sig.scheme, sig.signature(), false)
                    .ok_or(error)
            }
        }
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let standard = rustls::crypto::verify_tls13_signature(
            msg,
            cert,
            sig,
            &provider().signature_verification_algorithms,
        );
        match standard {
            Ok(valid) => Ok(valid),
            Err(error) => verify_legacy_rsa_signature(msg, cert, sig.scheme, sig.signature(), true)
                .ok_or(error),
        }
    }
    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Ask senders for a certificate, as Apple's receivers do, but require none and accept any:
/// an iPhone presents its Apple ID one with /Ask, others have none. Holding the key is
/// proved here; what the certificate is worth, proof::sender decides.
impl ClientCertVerifier for AirDropVerifier {
    fn client_auth_mandatory(&self) -> bool {
        false
    }
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }
    fn verify_client_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        Ok(ClientCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        ServerCertVerifier::verify_tls12_signature(self, msg, cert, sig)
    }
    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        ServerCertVerifier::verify_tls13_signature(self, msg, cert, sig)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ServerCertVerifier::supported_verify_schemes(self)
    }
}

/// Some receivers (iPhone 7 on iOS 15.8.3, #555) still send a self-signed
/// certificate with a 1024-bit RSA key. The ring provider that rustls uses here
/// only verifies RSA keys of 2048 bits and more, so the handshake signature of
/// such a peer fails with BadSignature. Verify a 1024-bit RSA handshake
/// signature with the rsa crate instead; the proof of possession is still
/// checked. Every other key and scheme stays on rustls's own verification.
fn verify_legacy_rsa_signature(
    msg: &[u8],
    cert: &CertificateDer<'_>,
    scheme: SignatureScheme,
    signature: &[u8],
    tls13: bool,
) -> Option<HandshakeSignatureValid> {
    use rsa::pkcs8::DecodePublicKey;
    use rsa::signature::Verifier;
    use rsa::traits::PublicKeyParts;

    let parsed = rustls::server::ParsedCertificate::try_from(cert).ok()?;
    let spki = parsed.subject_public_key_info();
    let key = rsa::PublicKey::from_public_key_der(spki.as_ref()).ok()?;
    if key.size() != 128 {
        return None; // only the 1024-bit RSA keys that rustls refuses
    }
    let valid = match scheme {
        SignatureScheme::RSA_PSS_SHA256 => verify_pss::<rsa::sha2::Sha256>(&key, msg, signature),
        SignatureScheme::RSA_PSS_SHA384 => verify_pss::<rsa::sha2::Sha384>(&key, msg, signature),
        SignatureScheme::RSA_PSS_SHA512 => verify_pss::<rsa::sha2::Sha512>(&key, msg, signature),
        SignatureScheme::RSA_PKCS1_SHA256 if !tls13 => {
            rsa::pkcs1v15::Signature::try_from(signature)
                .map(|signed| {
                    rsa::pkcs1v15::VerifyingKey::<rsa::sha2::Sha256>::new(key.clone())
                        .verify(msg, &signed)
                        .is_ok()
                })
                .unwrap_or(false)
        }
        SignatureScheme::RSA_PKCS1_SHA384 if !tls13 => {
            rsa::pkcs1v15::Signature::try_from(signature)
                .map(|signed| {
                    rsa::pkcs1v15::VerifyingKey::<rsa::sha2::Sha384>::new(key.clone())
                        .verify(msg, &signed)
                        .is_ok()
                })
                .unwrap_or(false)
        }
        SignatureScheme::RSA_PKCS1_SHA512 if !tls13 => {
            rsa::pkcs1v15::Signature::try_from(signature)
                .map(|signed| {
                    rsa::pkcs1v15::VerifyingKey::<rsa::sha2::Sha512>::new(key.clone())
                        .verify(msg, &signed)
                        .is_ok()
                })
                .unwrap_or(false)
        }
        _ => false,
    };
    valid.then(HandshakeSignatureValid::assertion)
}

fn verify_pss<D>(key: &rsa::PublicKey, msg: &[u8], signature: &[u8]) -> bool
where
    D: rsa::sha2::digest::Digest + rsa::sha2::digest::FixedOutputReset,
{
    use rsa::signature::Verifier;
    let Ok(signature) = rsa::pss::Signature::try_from(signature) else {
        return false;
    };
    rsa::pss::VerifyingKey::<D>::new(key.clone())
        .verify(msg, &signature)
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_signed_round_trip() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("nd-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (certs1, _) = self_signed(&dir).unwrap();
        assert_eq!(certs1.len(), 1);
        let (certs2, _) = load_pem(&dir.join(CERTIFICATE), &dir.join(KEY)).unwrap();
        assert_eq!(certs1, certs2);
        assert!(server_config(&dir).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_pem_skips_other_sections_and_reports_missing_parts() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("nd-pem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        self_signed(&dir).unwrap();
        let (cert, key) = (dir.join(CERTIFICATE), dir.join(KEY));
        let both = std::fs::read_to_string(&cert).unwrap() + &std::fs::read_to_string(&key).unwrap();
        let bundle = dir.join("bundle.pem");
        std::fs::write(&bundle, both).unwrap();

        // One file holding the certificate and the key works for both arguments.
        let (certs, _) = load_pem(&bundle, &bundle).unwrap();
        assert_eq!(certs, load_pem(&cert, &key).unwrap().0);
        // A file without the wanted part is an error, not an empty identity.
        assert!(load_pem(&key, &key).is_err());
        assert!(load_pem(&cert, &cert).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn invalid_tpm_identity_is_not_treated_as_a_legacy_identity() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("nd-tpm-id-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(KEY_REFERENCE), b"invalid").unwrap();
        std::fs::write(dir.join("certificate.der"), b"fixture").unwrap();
        std::fs::write(dir.join("validation_record.cms"), b"fixture").unwrap();
        std::fs::write(dir.join("key.pk8.der"), b"fixture").unwrap();
        let identity = AppleId {
            tpm: has_tpm_reference(&dir),
            contacts_only: true,
            dir: dir.clone(),
        };
        assert!(identity.tpm);
        assert!(identity
            .tpm_certified_key()
            .unwrap_err()
            .0
            .contains("must not contain a software key"));
        std::fs::remove_file(dir.join("key.pk8.der")).unwrap();
        assert!(identity
            .tpm_certified_key()
            .unwrap_err()
            .0
            .contains("invalid TPM key reference"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Senders are asked for a certificate, and get in with any or none.
    #[tokio::test]
    async fn senders_connect_with_and_without_a_certificate() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("nd-client-cert-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let server = server_config(&dir).unwrap();
        for versions in [&[&rustls::version::TLS13][..], &[&rustls::version::TLS12][..]] {
            for present in [false, true] {
                let builder = ClientConfig::builder_with_provider(provider())
                    .with_protocol_versions(versions)
                    .unwrap()
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(AirDropVerifier));
                let client = if present {
                    let (certs, key) = self_signed(&dir).unwrap();
                    builder.with_client_auth_cert(certs, key).unwrap()
                } else {
                    builder.with_no_client_auth()
                };
                let (a, b) = tokio::io::duplex(1 << 16);
                let (accepted, connected) = tokio::join!(
                    tokio_rustls::TlsAcceptor::from(server.clone()).accept(a),
                    tokio_rustls::TlsConnector::from(Arc::new(client))
                        .connect(ServerName::try_from("airdrop.local").unwrap(), b),
                );
                connected.unwrap();
                let tls = accepted.unwrap();
                let chain = tls.get_ref().1.peer_certificates().unwrap_or_default();
                assert_eq!(chain.len(), present as usize);
                assert!(crate::proof::sender(chain, Some(b"record")).is_none());
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A self-signed 1024-bit RSA certificate like the one an iPhone on iOS 15
    /// presents (#555), with CertificateVerify-shaped messages signed under
    /// the RSA schemes it can choose. The fixture holds no private key.
    #[test]
    fn legacy_rsa_1024_handshake_signatures() {
        const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/rsa1024");
        let message = std::fs::read(format!("{DIR}/message.bin")).unwrap();
        let cert = CertificateDer::from(std::fs::read(format!("{DIR}/cert.der")).unwrap());

        for (scheme, file, tls13) in [
            (SignatureScheme::RSA_PSS_SHA256, "pss-sha256.sig", true),
            (SignatureScheme::RSA_PSS_SHA384, "pss-sha384.sig", true),
            (SignatureScheme::RSA_PKCS1_SHA256, "pkcs1-sha256.sig", false),
            (SignatureScheme::RSA_PKCS1_SHA384, "pkcs1-sha384.sig", false),
            (SignatureScheme::RSA_PKCS1_SHA512, "pkcs1-sha512.sig", false),
        ] {
            let signature = std::fs::read(format!("{DIR}/{file}")).unwrap();
            assert!(
                verify_legacy_rsa_signature(&message, &cert, scheme, &signature, tls13).is_some(),
                "{scheme:?}: the signature should be accepted"
            );

            let mut changed = signature.clone();
            changed[0] ^= 1;
            assert!(
                verify_legacy_rsa_signature(&message, &cert, scheme, &changed, tls13).is_none(),
                "{scheme:?}: a changed signature must be refused"
            );
        }

        let pkcs1 = std::fs::read(format!("{DIR}/pkcs1-sha256.sig")).unwrap();
        assert!(
            verify_legacy_rsa_signature(
                &message,
                &cert,
                SignatureScheme::RSA_PKCS1_SHA256,
                &pkcs1,
                true
            )
            .is_none(),
            "TLS 1.3 does not use RSA PKCS#1 signatures"
        );
    }
}
