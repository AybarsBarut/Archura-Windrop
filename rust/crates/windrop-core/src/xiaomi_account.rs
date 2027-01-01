// SPDX-License-Identifier: GPL-2.0-only
//! Xiaomi MiConnect account identity & Lyra certificate manager
//! (`app/Windrop.Core/Protocols/xiaomi/XiaomiLyraIdentity.cs`).

use crate::l10n::L;
use crate::updater;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD as B64URL};
use base64::Engine;
use p256::ecdsa::{signature::Verifier, Signature as P256Signature, VerifyingKey as P256VerifyingKey};
use p256::pkcs8::DecodePrivateKey;
use p256::SecretKey;
use rand::RngCore;
use ring::signature::{self as ring_sig, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;
use x509_parser::pem::parse_x509_pem;
use x509_parser::prelude::*;

pub const PC_DEVICE_TYPE: i32 = 4;
pub const OTHER_PC_DEVICE_TYPE: i32 = 21;
pub const LOGIN_URL: &str = "https://account.xiaomi.com/pass/serviceLogin";
pub const QR_URL: &str = "https://account.xiaomi.com/longPolling/loginUrl";
pub const IDM_ORIGIN: &str = "https://idm.api.io.mi.com";
pub const SID: &str = "miconnect";

static RECEIVE_GATE: Mutex<Option<Instant>> = Mutex::new(None);

// A worker keeps its authenticated LAN session in memory. Invalidate it even
// when the user signs in again without changing any transport settings.
pub(crate) static ACCOUNT_CHANGED: std::sync::LazyLock<tokio::sync::watch::Sender<()>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct XiaomiLyraCredentials {
    pub sid: String,
    pub user_id: String,
    pub c_user_id: String,
    pub security: String,
    pub service_token: String,
}

impl Default for XiaomiLyraCredentials {
    fn default() -> Self {
        Self {
            sid: SID.to_string(),
            user_id: String::new(),
            c_user_id: String::new(),
            security: String::new(),
            service_token: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct XiaomiLyraDevice {
    pub device_id: String,
    pub device_type: i32,
    pub created_epoch: i64,
}

impl Default for XiaomiLyraDevice {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            device_type: PC_DEVICE_TYPE,
            created_epoch: 0,
        }
    }
}

/// Loaded and validated Xiaomi Lyra account identity on disk.
#[derive(Debug, Clone)]
pub struct XiaomiLyraAccount {
    pub directory: PathBuf,
    pub credentials: XiaomiLyraCredentials,
    pub device: XiaomiLyraDevice,
    pub device_key_pem: String,
    pub cert2_pem: String,
    pub cert3_pem: String,
}

impl XiaomiLyraAccount {
    pub fn uid(&self) -> &str {
        &self.credentials.user_id
    }

    pub fn device_id(&self) -> &str {
        &self.device.device_id
    }

    pub fn device_type(&self) -> i32 {
        self.device.device_type
    }

    pub fn short_id(&self) -> String {
        let hash = Sha256::digest(self.device_id().as_bytes());
        hex::encode_upper(hash)[..8].to_string()
    }

    pub fn full_id(&self) -> String {
        hex::encode_upper(Sha256::digest(self.device_id().as_bytes()))
    }

    pub fn account_id(&self) -> String {
        hex::encode_upper(Sha256::digest(self.uid().as_bytes()))
    }

    pub fn load(directory: &Path) -> Result<Self, String> {
        let creds_bytes = fs::read(directory.join("credentials.json"))
            .map_err(|e| format!("read credentials.json: {e}"))?;
        let credentials: XiaomiLyraCredentials = serde_json::from_slice(&creds_bytes)
            .map_err(|e| format!("parse credentials.json: {e}"))?;
        let dev_bytes = fs::read(directory.join("device.json"))
            .map_err(|e| format!("read device.json: {e}"))?;
        let device: XiaomiLyraDevice =
            serde_json::from_slice(&dev_bytes).map_err(|e| format!("parse device.json: {e}"))?;

        if credentials.sid != SID
            || credentials.user_id.is_empty()
            || credentials.security.is_empty()
            || credentials.service_token.is_empty()
            || device.device_id.is_empty()
            || !matches!(device.device_type, PC_DEVICE_TYPE | OTHER_PC_DEVICE_TYPE)
        {
            return Err("Xiaomi account identity is incomplete".into());
        }

        let device_key_pem = fs::read_to_string(directory.join("device-key.pem"))
            .map_err(|e| format!("read device-key.pem: {e}"))?;
        let cert2_pem = fs::read_to_string(directory.join("cert2.pem"))
            .map_err(|e| format!("read cert2.pem: {e}"))?;
        let cert3_pem = fs::read_to_string(directory.join("cert3.pem"))
            .map_err(|e| format!("read cert3.pem: {e}"))?;

        Ok(Self {
            directory: directory.to_path_buf(),
            credentials,
            device,
            device_key_pem,
            cert2_pem,
            cert3_pem,
        })
    }

    /// Validates expiration, CN subject, issuer signature (`cert2` -> `cert3`), and EC public key match.
    pub fn validate(&self) -> Result<(), String> {
        let (_, pem2) = parse_x509_pem(self.cert2_pem.as_bytes())
            .map_err(|e| format!("parse cert2 PEM: {e}"))?;
        let (_, cert2) =
            X509Certificate::from_der(&pem2.contents).map_err(|e| format!("parse cert2 DER: {e}"))?;

        let (_, pem3) = parse_x509_pem(self.cert3_pem.as_bytes())
            .map_err(|e| format!("parse cert3 PEM: {e}"))?;
        let (_, cert3) =
            X509Certificate::from_der(&pem3.contents).map_err(|e| format!("parse cert3 DER: {e}"))?;

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        for cert in [&cert2, &cert3] {
            let nb = cert.validity().not_before.timestamp();
            let na = cert.validity().not_after.timestamp();
            if now_secs < nb || now_secs > na {
                return Err("Xiaomi device certificate has expired".into());
            }
        }

        let cn = common_name(&cert3)?;
        let expected_cn =
            XiaomiLyraAccountManager::device_subject(self.uid(), self.device_id(), self.device_type());
        if cn != expected_cn {
            return Err("Xiaomi device certificate does not match this PC".into());
        }

        verify_certificate_signature(&cert3, &cert2)?;

        let secret = SecretKey::from_pkcs8_pem(&self.device_key_pem)
            .map_err(|e| format!("parse device-key.pem: {e}"))?;
        let expected_pub = secret.public_key();
        let cert_pub = p256::PublicKey::from_sec1_bytes(&cert3.public_key().subject_public_key.data)
            .map_err(|_| "Xiaomi device certificate has no valid EC P-256 key".to_string())?;
        if expected_pub != cert_pub {
            return Err("Xiaomi device key does not match its certificate".into());
        }
        Ok(())
    }

    pub fn validate_peer_certificate_der(
        &self,
        peer_der: &[u8],
        expected_type: i32,
        expected_short: Option<&str>,
    ) -> Result<String, String> {
        let (_, pem2) = parse_x509_pem(self.cert2_pem.as_bytes())
            .map_err(|e| format!("parse cert2 PEM: {e}"))?;
        let (_, cert2) =
            X509Certificate::from_der(&pem2.contents).map_err(|e| format!("parse cert2 DER: {e}"))?;
        let (_, peer) =
            X509Certificate::from_der(peer_der).map_err(|e| format!("parse peer DER: {e}"))?;

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        if now_secs < peer.validity().not_before.timestamp()
            || now_secs > peer.validity().not_after.timestamp()
        {
            return Err("Peer Xiaomi certificate has expired".into());
        }

        verify_certificate_signature(&peer, &cert2)?;

        let cn = common_name(&peer)?;
        let parts: Vec<&str> = cn.split('.').collect();
        if !matches!(parts.len(), 4 | 5) || parts[0] != "lyra" {
            return Err("Peer Xiaomi certificate has an invalid identity".into());
        }
        let peer_type: i32 = parts[3]
            .parse()
            .map_err(|_| "Peer Xiaomi device type is invalid".to_string())?;
        if peer_type != expected_type {
            return Err("Peer Xiaomi device type does not match discovery".into());
        }
        let expected_account = base64_url(&Sha256::digest(format!("{}{}", parts[2], self.uid()).as_bytes()));
        if parts[1] != expected_account {
            return Err("The Xiaomi phone is signed in to another account".into());
        }
        if parts.len() == 5 {
            let branch: i32 = parts[4]
                .parse()
                .map_err(|_| "Unsupported Xiaomi IoT certificate".to_string())?;
            if (branch & 1) != 0 {
                return Err("Unsupported Xiaomi IoT certificate".into());
            }
        }
        let raw_hash = from_base64_url(parts[2])?;
        let hex_hash = hex::encode_upper(raw_hash);
        if hex_hash.len() < 8 {
            return Err("Peer Xiaomi ID is too short".into());
        }
        let short_id = hex_hash[..8].to_string();
        if let Some(exp) = expected_short {
            if !short_id.eq_ignore_ascii_case(exp) {
                return Err("Peer Xiaomi certificate does not match discovery".into());
            }
        }
        Ok(short_id)
    }
}

fn common_name(cert: &X509Certificate<'_>) -> Result<String, String> {
    for rdn in cert.subject().iter_common_name() {
        if let Ok(s) = rdn.as_str() {
            if !s.is_empty() {
                return Ok(s.to_string());
            }
        }
    }
    Err("Xiaomi certificate is missing its common name".into())
}

fn verify_certificate_signature(
    cert: &X509Certificate<'_>,
    issuer: &X509Certificate<'_>,
) -> Result<(), String> {
    let oid = cert.signature_algorithm.algorithm.to_id_string();
    let tbs = cert.tbs_certificate.as_ref();
    let sig_bytes = cert.signature_value.as_ref();

    let ok = match oid.as_str() {
        // ecdsa-with-SHA256
        "1.2.840.10045.4.3.2" => {
            let vk = P256VerifyingKey::from_sec1_bytes(&issuer.public_key().subject_public_key.data)
                .map_err(|_| "invalid EC issuer key".to_string())?;
            let sig = P256Signature::from_der(sig_bytes)
                .map_err(|_| "invalid ECDSA DER signature".to_string())?;
            vk.verify(tbs, &sig).is_ok()
        }
        // sha256WithRSAEncryption
        "1.2.840.113549.1.1.11" => {
            let spki_pk = UnparsedPublicKey::new(
                &ring_sig::RSA_PKCS1_2048_8192_SHA256,
                &issuer.public_key().subject_public_key.data,
            );
            spki_pk.verify(tbs, sig_bytes).is_ok()
        }
        _ => false,
    };

    if ok {
        Ok(())
    } else {
        Err("Invalid Xiaomi certificate signature".into())
    }
}

/// Active QR login handle; wait on [`Self::wait`] to complete authentication and register certificates.
pub struct XiaomiLyraQrLogin {
    client: reqwest::Client,
    pub image_path: PathBuf,
    polling_url: String,
    deadline: Instant,
    idm_origin: String,
}

impl XiaomiLyraQrLogin {
    pub async fn wait(&self) -> Result<XiaomiLyraAccount, String> {
        let authorized: Value;
        loop {
            let remaining = self.deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("Xiaomi login QR code expired".into());
            }
            let wait_for = remaining.min(Duration::from_secs(50));
            match tokio::time::timeout(wait_for, self.client.get(&self.polling_url).send()).await {
                Ok(Ok(resp)) => {
                    if !resp.status().is_success() {
                        return Err(format!("Xiaomi QR poll HTTP {}", resp.status().as_u16()));
                    }
                    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
                    let stripped = strip_json_prefix(&bytes);
                    authorized = serde_json::from_slice(stripped)
                        .map_err(|e| format!("parse QR poll JSON: {e}"))?;
                    break;
                }
                Ok(Err(e)) => return Err(format!("QR poll failed: {e}")),
                Err(_) => {
                    if Instant::now() >= self.deadline {
                        return Err("Xiaomi login QR code expired".into());
                    }
                }
            }
        }

        if let Some(code) = authorized.get("code").and_then(Value::as_i64) {
            if code != 0 {
                return Err("Xiaomi login was not authorized".into());
            }
        }
        let location = authorized
            .get("location")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Xiaomi login response is missing its callback".to_string())?;

        let resp = self
            .client
            .get(location)
            .send()
            .await
            .map_err(|e| format!("Xiaomi callback failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Xiaomi callback HTTP {}", resp.status().as_u16()));
        }
        let mut service_token = String::new();
        for c in resp.cookies() {
            if c.name() == "miconnect_serviceToken" {
                service_token = c.value().to_string();
                break;
            }
            if c.name() == "serviceToken" && service_token.is_empty() {
                service_token = c.value().to_string();
            }
        }

        let creds = XiaomiLyraCredentials {
            sid: SID.to_string(),
            user_id: scalar_prop(&authorized, "userId"),
            c_user_id: scalar_prop(&authorized, "cUserId"),
            security: scalar_prop(&authorized, "ssecurity"),
            service_token,
        };
        if creds.user_id.is_empty() || creds.security.is_empty() || creds.service_token.is_empty() {
            return Err("Xiaomi login did not return complete credentials".into());
        }

        XiaomiLyraAccountManager::register_with_origin(&creds, &self.idm_origin).await
    }
}

/// Manages `%LocalAppData%\windrop\xiaomi-account*` credentials and Lyra certificates.
pub struct XiaomiLyraAccountManager;

impl XiaomiLyraAccountManager {
    pub fn account_directory() -> PathBuf {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join("windrop").join("xiaomi-account")
    }

    pub fn receive_account_directory() -> PathBuf {
        PathBuf::from(format!("{}-receive", Self::account_directory().display()))
    }

    pub fn try_load() -> Option<XiaomiLyraAccount> {
        Self::try_load_directory(&Self::account_directory())
    }

    pub fn try_load_receive() -> Option<XiaomiLyraAccount> {
        let sender = Self::try_load()?;
        if let Some(acc) = Self::try_load_directory(&Self::receive_account_directory()) {
            if acc.device_type() == OTHER_PC_DEVICE_TYPE && acc.uid() == sender.uid() {
                return Some(acc);
            }
        }
        (sender.device_type() == OTHER_PC_DEVICE_TYPE).then_some(sender)
    }

    pub fn try_load_directory(dir: &Path) -> Option<XiaomiLyraAccount> {
        for file in [
            "credentials.json",
            "device.json",
            "device-key.pem",
            "cert2.pem",
            "cert3.pem",
        ] {
            if !dir.join(file).exists() {
                return None;
            }
        }
        let account = XiaomiLyraAccount::load(dir).ok()?;
        account.validate().ok()?;
        Some(account)
    }

    pub async fn ensure_receive() -> Option<XiaomiLyraAccount> {
        if let Some(acc) = Self::try_load_receive() {
            return Some(acc);
        }
        {
            let gate = RECEIVE_GATE.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(until) = *gate {
                if Instant::now() < until {
                    return None;
                }
            }
        }
        let sender = Self::try_load()?;
        match Self::register_into(
            &sender.credentials,
            &Self::receive_account_directory(),
            OTHER_PC_DEVICE_TYPE,
            "windows-receiver",
            IDM_ORIGIN,
        )
        .await
        {
            Ok(acc) => Some(acc),
            Err(_) => {
                let mut gate = RECEIVE_GATE.lock().unwrap_or_else(|e| e.into_inner());
                *gate = Some(Instant::now() + Duration::from_secs(300));
                None
            }
        }
    }

    pub async fn begin_qr_login() -> Result<XiaomiLyraQrLogin, String> {
        let directory = Self::account_directory();
        fs::create_dir_all(&directory).map_err(|e| format!("create account dir: {e}"))?;

        let client = reqwest::Client::builder()
            .cookie_store(true)
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(60))
            .user_agent("Windrop/2.6 (Windows)")
            .build()
            .map_err(|e| format!("http client: {e}"))?;

        let initial_url = format!("{LOGIN_URL}?sid={SID}&_json=true");
        let initial = get_json(&client, &initial_url).await?;
        let qr_params = [
            ("sid", req_str(&initial, "sid")?),
            ("qs", req_str(&initial, "qs")?),
            ("callback", req_str(&initial, "callback")?),
            ("serviceParam", req_str(&initial, "serviceParam")?),
            ("_sign", req_str(&initial, "_sign")?),
            ("_qrsize", "400".to_string()),
            ("_locale", "zh_CN".to_string()),
            ("_hasLogo", "false".to_string()),
        ];
        let qr = client
            .get(QR_URL)
            .query(&qr_params)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !qr.status().is_success() {
            return Err(format!("Xiaomi QR HTTP {}", qr.status().as_u16()));
        }
        let qr_bytes = qr.bytes().await.map_err(|e| e.to_string())?;
        let qr_json: Value = serde_json::from_slice(strip_json_prefix(&qr_bytes))
            .map_err(|e| format!("parse QR response: {e}"))?;
        if qr_json.get("code").and_then(Value::as_i64).unwrap_or(0) != 0 {
            return Err("Xiaomi QR initialization was rejected".into());
        }
        let qr_endpoint = req_str(&qr_json, "qr")?;
        let img_bytes = client
            .get(&qr_endpoint)
            .send()
            .await
            .map_err(|e| e.to_string())?
            .bytes()
            .await
            .map_err(|e| e.to_string())?;
        let image_path = directory.join("qr.png");
        fs::write(&image_path, &img_bytes).map_err(|e| format!("write qr.png: {e}"))?;
        let timeout_secs = qr_json
            .get("timeout")
            .and_then(Value::as_i64)
            .unwrap_or(180)
            .clamp(30, 600) as u64;

        Ok(XiaomiLyraQrLogin {
            client,
            image_path,
            polling_url: req_str(&qr_json, "lp")?,
            deadline: Instant::now() + Duration::from_secs(timeout_secs),
            idm_origin: IDM_ORIGIN.to_string(),
        })
    }

    pub async fn register(credentials: &XiaomiLyraCredentials) -> Result<XiaomiLyraAccount, String> {
        Self::register_with_origin(credentials, IDM_ORIGIN).await
    }

    pub async fn register_with_origin(
        credentials: &XiaomiLyraCredentials,
        idm_origin: &str,
    ) -> Result<XiaomiLyraAccount, String> {
        let account = Self::register_into(
            credentials,
            &Self::account_directory(),
            PC_DEVICE_TYPE,
            "windows",
            idm_origin,
        )
        .await?;
        ACCOUNT_CHANGED.send_replace(());
        {
            let mut gate = RECEIVE_GATE.lock().unwrap_or_else(|e| e.into_inner());
            *gate = None;
        }
        let _ = Self::register_into(
            credentials,
            &Self::receive_account_directory(),
            OTHER_PC_DEVICE_TYPE,
            "windows-receiver",
            idm_origin,
        )
        .await;
        Ok(account)
    }

    pub async fn register_into(
        credentials: &XiaomiLyraCredentials,
        directory: &Path,
        device_type: i32,
        device_prefix: &str,
        idm_origin: &str,
    ) -> Result<XiaomiLyraAccount, String> {
        fs::create_dir_all(directory).map_err(|e| format!("create dir: {e}"))?;
        fs::write(
            directory.join("credentials.json"),
            serde_json::to_vec(credentials).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("write credentials.json: {e}"))?;

        let client = updater::build_http_client(Duration::from_secs(30), "Windrop/2.6 (Windows)")?;

        let cert2 = account_post(
            &client,
            credentials,
            "/appgateway/miot/miconnect_server/MiconnectService/common/lv2Cert",
            b"{}",
            idm_origin,
        )
        .await?;
        let cert2_pem = req_str(&cert2, "cert")?;
        fs::write(directory.join("cert2.pem"), cert2_pem.as_bytes())
            .map_err(|e| format!("write cert2.pem: {e}"))?;

        let device_id = format!("{device_prefix}-{}", Uuid::new_v4().simple());
        let created_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let device = XiaomiLyraDevice {
            device_id: device_id.clone(),
            device_type,
            created_epoch,
        };
        fs::write(
            directory.join("device.json"),
            serde_json::to_vec(&device).map_err(|e| e.to_string())?,
        )
        .map_err(|e| format!("write device.json: {e}"))?;

        let key_pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)
            .map_err(|e| format!("ECDSA keygen failed: {e}"))?;
        let key_pem = key_pair.serialize_pem();
        fs::write(directory.join("device-key.pem"), key_pem.as_bytes())
            .map_err(|e| format!("write device-key.pem: {e}"))?;

        let subject = Self::device_subject(&credentials.user_id, &device_id, device_type);
        let mut params = rcgen::CertificateParams::new(Vec::new())
            .map_err(|e| format!("CSR params failed: {e}"))?;
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, subject);
        let csr = params
            .serialize_request(&key_pair)
            .map_err(|e| format!("CSR serialize failed: {e}"))?
            .pem()
            .map_err(|e| format!("CSR pem failed: {e}"))?;
        fs::write(directory.join("device.csr.pem"), csr.as_bytes())
            .map_err(|e| format!("write device.csr.pem: {e}"))?;

        let mut payload = serde_json::to_vec(&serde_json::json!({
            "did": base64_url(&Sha256::digest(device_id.as_bytes())),
            "deviceType": device_type,
            "csr": csr,
        }))
        .map_err(|e| e.to_string())?;
        payload.push(b'\n');

        let cert3 = account_post(
            &client,
            credentials,
            "/appgateway/miot/miconnect_server/MiconnectService/common/lyra/getCert",
            &payload,
            idm_origin,
        )
        .await?;
        fs::write(
            directory.join("cert3.pem"),
            req_str(&cert3, "cert")?.as_bytes(),
        )
        .map_err(|e| format!("write cert3.pem: {e}"))?;

        let account = XiaomiLyraAccount::load(directory)?;
        account.validate()?;
        Ok(account)
    }

    pub fn device_subject(uid: &str, device_id: &str, device_type: i32) -> String {
        let device = base64_url(&Sha256::digest(device_id.as_bytes()));
        let account = base64_url(&Sha256::digest(format!("{device}{uid}").as_bytes()));
        format!("lyra.{account}.{device}.{device_type}")
    }

    pub fn sign_out() {
        for dir in [Self::account_directory(), Self::receive_account_directory()] {
            let _ = fs::remove_dir_all(dir);
        }
        ACCOUNT_CHANGED.send_replace(());
    }

    pub fn status_line() -> String {
        if let Some(acc) = Self::try_load() {
            L::f("mx.lyra.signedInAs", &[&acc.uid()])
        } else {
            L::t("mx.lyra.notSignedIn")
        }
    }
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<Value, String> {
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    serde_json::from_slice(strip_json_prefix(&bytes)).map_err(|e| format!("parse JSON: {e}"))
}

async fn account_post(
    client: &reqwest::Client,
    credentials: &XiaomiLyraCredentials,
    path: &str,
    payload: &[u8],
    idm_origin: &str,
) -> Result<Value, String> {
    let mut nonce = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce[..8]);
    let mins = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 60) as u32;
    nonce[8..12].copy_from_slice(&mins.to_be_bytes());

    let security = B64
        .decode(credentials.security.as_bytes())
        .map_err(|e| format!("invalid ssecurity base64: {e}"))?;
    let mut key_input = Vec::with_capacity(security.len() + 12);
    key_input.extend_from_slice(&security);
    key_input.extend_from_slice(&nonce);
    let key: [u8; 32] = Sha256::digest(&key_input).into();

    let encrypted = B64.encode(lyra_encrypt(&key, payload)?);
    let mut hash_rand = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut hash_rand);
    let hash = B64.encode(hash_rand);
    let key_b64 = B64.encode(key);
    let sig_src = format!("POST&{path}&data={encrypted}&rc4_hash__={hash}&{key_b64}");
    let signature = B64.encode(Sha256::digest(sig_src.as_bytes()));
    let nonce_b64 = B64.encode(nonce);

    let url = format!("{}/app{path}", idm_origin.trim_end_matches('/'));
    let resp = client
        .post(&url)
        .header("User-Agent", "IDM")
        .header("X-XIAOMI-PROTOCAL-FLAG", "PROTOCAL-HTTPS")
        .header("MIOT-ENCRYPT-ALGORITHM", "ENCRYPT-AES")
        .header("SHA-ALGORITHM", "HASH-SHA256")
        .header(
            "Cookie",
            format!(
                "serviceToken={}; cUserId={}",
                credentials.service_token, credentials.c_user_id
            ),
        )
        .form(&[
            ("_nonce", nonce_b64.as_str()),
            ("data", encrypted.as_str()),
            ("rc4_hash__", hash.as_str()),
            ("signature", signature.as_str()),
        ])
        .send()
        .await
        .map_err(|e| format!("IDM POST failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("IDM HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
    let clear = if bytes.first() == Some(&b'{') {
        bytes.to_vec()
    } else {
        let text = std::str::from_utf8(&bytes).map_err(|_| "invalid IDM response encoding")?;
        let raw = B64
            .decode(text.trim().as_bytes())
            .map_err(|e| format!("invalid IDM response base64: {e}"))?;
        lyra_decrypt(&key, &raw)?
    };
    let root: Value =
        serde_json::from_slice(&clear).map_err(|e| format!("parse IDM JSON: {e}"))?;
    if root.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
        return Err("Xiaomi account certificate request was rejected".into());
    }
    Ok(root.get("result").cloned().unwrap_or(Value::Null))
}

/// Encrypts with AES-256-GCM using a 12-byte random nonce prepended and 16-byte tag appended.
pub fn lyra_encrypt(key: &[u8; 32], plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("aes-gcm init: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);
    let ciphertext = cipher
        .encrypt(&nonce, plaintext)
        .map_err(|e| format!("aes-gcm encrypt: {e}"))?;
    let mut out = Vec::with_capacity(12 + ciphertext.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Decrypts an `[12-byte nonce][ciphertext][16-byte tag]` AES-256-GCM packet.
pub fn lyra_decrypt(key: &[u8; 32], packet: &[u8]) -> Result<Vec<u8>, String> {
    if packet.len() < 28 {
        return Err("Xiaomi encrypted packet is truncated".into());
    }
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|e| format!("aes-gcm init: {e}"))?;
    let mut nonce_bytes = [0u8; 12];
    nonce_bytes.copy_from_slice(&packet[..12]);
    let nonce = Nonce::from(nonce_bytes);
    cipher
        .decrypt(&nonce, &packet[12..])
        .map_err(|_| "Xiaomi encrypted packet authentication failed".into())
}

pub fn base64_url(bytes: &[u8]) -> String {
    B64URL.encode(bytes)
}

pub fn from_base64_url(value: &str) -> Result<Vec<u8>, String> {
    B64URL
        .decode(value.as_bytes())
        .or_else(|_| {
            let mut s = value.replace('-', "+").replace('_', "/");
            while s.len() % 4 != 0 {
                s.push('=');
            }
            B64.decode(s.as_bytes())
        })
        .map_err(|e| format!("invalid base64url: {e}"))
}

pub fn strip_json_prefix(bytes: &[u8]) -> &[u8] {
    const PREFIX: &[u8] = b"&&&START&&&";
    bytes.strip_prefix(PREFIX).unwrap_or(bytes)
}

fn req_str(val: &Value, prop: &str) -> Result<String, String> {
    val.get(prop)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("Xiaomi response is missing {prop}"))
}

fn scalar_prop(val: &Value, prop: &str) -> String {
    match val.get(prop) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lyra_aes_gcm_roundtrip_and_subject_format() {
        let key = [0x42u8; 32];
        let pt = b"hello miconnect cert";
        let ct = lyra_encrypt(&key, pt).unwrap();
        assert_eq!(ct.len(), 12 + pt.len() + 16);
        assert_eq!(lyra_decrypt(&key, &ct).unwrap(), pt);

        let subj = XiaomiLyraAccountManager::device_subject("123456", "windows-abc", 4);
        assert!(subj.starts_with("lyra."));
        assert!(subj.ends_with(".4"));
        assert_eq!(
            strip_json_prefix(b"&&&START&&&{\"code\":0}"),
            b"{\"code\":0}"
        );
    }

    #[test]
    fn account_load_and_validate_with_self_signed_ca() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut ca_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();

        let dev_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let uid = "999888";
        let dev_id = "windows-testdevice";
        let subject = XiaomiLyraAccountManager::device_subject(uid, dev_id, PC_DEVICE_TYPE);
        let mut dev_params = rcgen::CertificateParams::new(Vec::new()).unwrap();
        dev_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, subject);
        let cert3 = dev_params.signed_by(&dev_key, &ca_cert, &ca_key).unwrap();

        fs::write(
            dir.join("credentials.json"),
            serde_json::to_vec(&XiaomiLyraCredentials {
                sid: SID.into(),
                user_id: uid.into(),
                c_user_id: "cu1".into(),
                security: B64.encode([7u8; 16]),
                service_token: "tok".into(),
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("device.json"),
            serde_json::to_vec(&XiaomiLyraDevice {
                device_id: dev_id.into(),
                device_type: PC_DEVICE_TYPE,
                created_epoch: 1000,
            })
            .unwrap(),
        )
        .unwrap();
        fs::write(dir.join("device-key.pem"), dev_key.serialize_pem()).unwrap();
        fs::write(dir.join("cert2.pem"), ca_cert.pem()).unwrap();
        fs::write(dir.join("cert3.pem"), cert3.pem()).unwrap();

        let acc = XiaomiLyraAccount::load(dir).unwrap();
        acc.validate().unwrap();
        assert_eq!(acc.short_id().len(), 8);
    }
}
