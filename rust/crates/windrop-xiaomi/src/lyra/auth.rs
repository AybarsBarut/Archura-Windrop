// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use aes_gcm::{aead::Aead, Aes128Gcm, Aes256Gcm, KeyInit};
use p256::{
    ecdh::EphemeralSecret,
    ecdsa::{
        signature::{Signer, Verifier},
        Signature, SigningKey, VerifyingKey,
    },
    elliptic_curve::sec1::ToEncodedPoint,
    pkcs8::DecodePrivateKey,
    PublicKey,
};
use x509_parser::prelude::*;

pub fn seal(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    let nonce = rand::random::<[u8; 12]>();
    let encrypted = if key.len() == 16 {
        Aes128Gcm::new_from_slice(key)?.encrypt((&nonce).into(), data)
    } else {
        Aes256Gcm::new_from_slice(key)?.encrypt((&nonce).into(), data)
    }
    .map_err(|_| "seal failed")?;
    Ok([nonce.as_slice(), &encrypted].concat())
}
pub fn open(key: &[u8], packet: &[u8]) -> Result<Vec<u8>> {
    ensure(packet.len() >= 28, "short encrypted packet")?;
    let (n, body) = packet.split_at(12);
    Ok(if key.len() == 16 {
        Aes128Gcm::new_from_slice(key)?.decrypt(n.into(), body)
    } else {
        Aes256Gcm::new_from_slice(key)?.decrypt(n.into(), body)
    }
    .map_err(|_| "invalid authentication tag")?)
}
// An mDNS receiver can already be authenticated when BLE verifies its endpoint.
// Compare against the actual session certificate, never just the address.
pub(super) struct ReceiverIdentity {
    pin: watch::Receiver<Option<Arc<[u8]>>>,
    authenticated: std::sync::OnceLock<Arc<[u8]>>,
}

impl ReceiverIdentity {
    pub(super) fn new(pin: watch::Receiver<Option<Arc<[u8]>>>) -> Self {
        Self { pin, authenticated: Default::default() }
    }

    pub(super) fn verify(&self, cert: &[u8]) -> Result<()> {
        let leaf = self.authenticated.get_or_init(|| Arc::from(cert));
        ensure(leaf.as_ref() == cert, "receiver identity changed")?;
        if let Some(expected) = self.pin.borrow().as_deref() {
            ensure(expected == cert, "peer certificate changed")?;
        }
        Ok(())
    }

    pub(super) async fn wait_for_pin(&self) -> Result<()> {
        let mut pin = self.pin.clone();
        let expected = pin.wait_for(Option::is_some).await?;
        ensure(
            self.authenticated.get().map(AsRef::as_ref) == expected.as_deref(),
            "peer certificate changed",
        )
    }
}

pub struct Account {
    path: PathBuf,
    pub uid: String,
    pub kind: u64,
    pub full: String,
    key: SigningKey,
    issuer: Vec<u8>,
    pub cert: Vec<u8>,
    // A BLE-discovered endpoint must not silently switch to another phone
    // on the same account between discovery and the transfer handshake.
    pub(super) expected_peer: Option<Arc<[u8]>>,
    pub(super) receiver: Option<Arc<ReceiverIdentity>>,
    // Discovery verifies full certificates in memory, without modifying the
    // credential cache used by established receive sessions.
    #[cfg(windows)]
    discovery_leaf: Option<std::sync::OnceLock<Arc<[u8]>>>,
}
fn parse(der: &[u8]) -> Result<X509Certificate<'_>> {
    let (rest, c) = parse_x509_certificate(der).map_err(|_| "invalid Lyra certificate")?;
    ensure(
        rest.is_empty() && c.validity().is_valid(),
        "expired or invalid Lyra certificate",
    )?;
    Ok(c)
}
fn pem(path: PathBuf) -> Result<Vec<u8>> {
    Ok(x509_parser::pem::parse_x509_pem(&std::fs::read(path)?)
        .map_err(|_| "invalid certificate PEM")?
        .1
        .contents)
}
impl Account {
    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            path: PathBuf::new(),
            uid: String::new(),
            kind: 4,
            full: String::new(),
            key: SigningKey::random(&mut rand::rngs::OsRng),
            issuer: Vec::new(),
            cert: Vec::new(),
            expected_peer: None,
            receiver: None,
            #[cfg(windows)]
            discovery_leaf: None,
        }
    }

    pub fn load(path: PathBuf) -> Result<Self> {
        let doc = |file: &str| -> Result<Value> {
            Ok(serde_json::from_slice(&std::fs::read(path.join(file))?)?)
        };
        let c = doc("credentials.json")?;
        let d = doc("device.json")?;
        ensure(
            c["Sid"] == "miconnect"
                && ["Security", "ServiceToken", "UserId"]
                    .iter()
                    .all(|k| c[*k].as_str().is_some_and(|s| !s.is_empty())),
            "Xiaomi sign-in required",
        )?;
        let uid = c["UserId"].as_str().unwrap().to_owned();
        let kind = d["DeviceType"]
            .as_u64()
            .filter(|t| matches!(t, 4 | 21))
            .ok_or("invalid PC type")?;
        let full = sha(d["DeviceId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("missing device ID")?);
        let key =
            SigningKey::from_pkcs8_pem(&std::fs::read_to_string(path.join("device-key.pem"))?)?;
        let a = Self {
            key,
            issuer: pem(path.join("cert2.pem"))?,
            cert: pem(path.join("cert3.pem"))?,
            expected_peer: None,
            receiver: None,
            #[cfg(windows)]
            discovery_leaf: None,
            uid,
            kind,
            full,
            path,
        };
        let verified = a.verify_cert(&a.cert, kind, &a.full)?;
        ensure(
            a.key.verifying_key() == &verified,
            "local certificate and key differ",
        )?;
        Ok(a)
    }
    pub fn short(&self) -> &str {
        &self.full[..8]
    }
    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        let sig: Signature = self.key.sign(data);
        sig.to_der().as_bytes().to_vec()
    }
    fn verify_cert(&self, der: &[u8], kind: u64, id: &str) -> Result<VerifyingKey> {
        let issuer = parse(&self.issuer)?;
        let leaf = parse(der)?;
        leaf.verify_signature(Some(issuer.public_key()))
            .map_err(|_| "untrusted Lyra certificate")?;
        let cn = leaf
            .subject()
            .iter_common_name()
            .next()
            .ok_or("no subject")?
            .as_str()?;
        let p: Vec<_> = cn.split('.').collect();
        ensure(
            matches!(p.len(), 4 | 5) && p[0] == "lyra" && p[3].parse::<u64>()? == kind,
            "wrong Lyra device",
        )?;
        if p.len() == 5 {
            ensure(p[4].parse::<u32>()? & 1 == 0, "unsupported IoT certificate")?
        }
        let account = URL64.encode(Sha256::digest(format!("{}{}", p[2], self.uid)));
        ensure(p[1] == account, "peer belongs to another account")?;
        let hash = hex::encode_upper(URL64.decode(p[2].trim_end_matches('='))?);
        ensure(
            (id.len() == 8 || id.len() == 64) && hash.starts_with(&id.to_ascii_uppercase()),
            "device ID mismatch",
        )?;
        Ok(VerifyingKey::from_sec1_bytes(
            leaf.public_key().subject_public_key.data.as_ref(),
        )?)
    }
}
pub struct Handshake<'a> {
    account: &'a Account,
    kind: u64,
    id: &'a str,
    secret: EphemeralSecret,
    point: Vec<u8>,
    nonce: Vec<u8>,
    peer: Vec<u8>,
    shared: Vec<u8>,
    pending: [u8; 32],
    cached: bool,
}
fn flag() -> AuthFlag {
    msg!(AuthFlag,enabled:1)
}
fn pair(m: PairAuthMessage) -> Vec<u8> {
    msg!(AuthEnvelope,family:2,subkind:4,pair:m).encode_to_vec()
}
fn cached(m: CertificateAuthMessage) -> Vec<u8> {
    msg!(AuthEnvelope,family:4,subkind:5,certificate:m).encode_to_vec()
}
impl<'a> Handshake<'a> {
    pub fn new(account: &'a Account, kind: u64, id: &'a str) -> Result<Self> {
        ensure(
            id.len() == 8 && id.bytes().all(|v| v.is_ascii_hexdigit()),
            "bad peer short ID",
        )?;
        let secret = EphemeralSecret::random(&mut rand::rngs::OsRng);
        Ok(Self {
            account,
            kind,
            id,
            point: secret
                .public_key()
                .to_encoded_point(false)
                .as_bytes()
                .to_vec(),
            secret,
            nonce: rand::random::<[u8; 32]>().to_vec(),
            peer: vec![],
            shared: vec![],
            pending: [0; 32],
            cached: false,
        })
    }
    fn suite(&self) -> EncryptionSuite {
        msg!(EncryptionSuite,id:1,nonce:self.nonce.clone(),capability:if self.cached{64}else{16},cipher:if self.cached{2}else{8},point:msg!(KeyPoint,kind:1,data:self.point.clone()))
    }
    pub fn hello(&self) -> Vec<u8> {
        pair(
            msg!(PairAuthMessage,kind:1,notify:msg!(PairClientNotify,suite:self.suite(),flag2:flag(),flag3:flag())),
        )
    }
    fn derive(&mut self, s: EncryptionSuite, server: bool) -> Result<()> {
        let (cap, cipher, salt) = if self.cached {
            (
                64,
                2,
                "5ed5a3f836f6b54f7b1efad02714d5177b8a1f0f19e369cc0be8d98ba6297317",
            )
        } else {
            (
                16,
                8,
                "329bfc53393655d75ab08398ca9191effaa337f2e0beb573b1f9a3d015576480",
            )
        };
        ensure(
            s.id() == 1
                && s.capability() & cap == cap
                && s.cipher() & cipher == cipher
                && s.nonce().len() == 32
                && self.shared.is_empty(),
            "invalid suite",
        )?;
        let p = s.point.as_ref().ok_or("missing point")?;
        ensure(
            p.kind() == 1 && p.data().len() == 65 && p.data()[0] == 4,
            "bad ECDH format",
        )?;
        self.peer = p.data().to_vec();
        self.shared = self
            .secret
            .diffie_hellman(&PublicKey::from_sec1_bytes(&self.peer)?)
            .raw_secret_bytes()
            .to_vec();
        let info = if server {
            [s.nonce(), &self.nonce]
        } else {
            [self.nonce.as_slice(), s.nonce()]
        }
        .concat();
        hkdf::Hkdf::<Sha256>::new(Some(&hex::decode(salt)?), &self.shared)
            .expand(&info, &mut self.pending)
            .map_err(|_| "HKDF failed")?;
        Ok(())
    }
    fn proof(&self) -> Result<Vec<u8>> {
        let sig = self
            .account
            .sign(&[self.point.as_slice(), &self.peer].concat());
        let data = if self.cached {
            sig
        } else {
            msg!(Credential,certificate:self.account.cert.clone(),signature:sig).encode_to_vec()
        };
        seal(&self.shared, &data)
    }
    fn verify(&self, encrypted: &[u8]) -> Result<()> {
        let path = self
            .account
            .path
            .join("peer-certificates")
            .join(format!("{}-{}.der", self.id, self.kind));
        let clear = open(&self.shared, encrypted)?;
        let (cert, sig) = if self.cached {
            (std::fs::read(&path)?, clear)
        } else {
            let c = Credential::decode(clear.as_slice())?;
            (
                c.certificate.ok_or("missing certificate")?,
                c.signature.ok_or("missing signature")?,
            )
        };
        let key = self.account.verify_cert(&cert, self.kind, self.id)?;
        key.verify(
            &[self.peer.as_slice(), &self.point].concat(),
            &Signature::from_der(&sig)?,
        )?;
        if let Some(expected) = &self.account.expected_peer {
            ensure(expected.as_ref() == cert.as_slice(), "peer certificate changed")?;
        }
        if let Some(receiver) = &self.account.receiver {
            receiver.verify(&cert)?;
        }
        #[cfg(windows)]
        if let Some(leaf) = &self.account.discovery_leaf {
            return ensure(leaf.get_or_init(|| Arc::from(cert.as_slice())).as_ref() == cert,
                "discovery identity changed");
        }
        if !self.cached {
            let dir = path.parent().unwrap();
            std::fs::create_dir_all(dir)?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
            std::io::Write::write_all(&mut tmp, &cert)?;
            tmp.persist(path)?;
        }
        Ok(())
    }
    pub fn client_finish(&mut self, raw: &[u8]) -> Result<Vec<u8>> {
        let e = AuthEnvelope::decode(raw)?;
        ensure(e.family() == 2 && e.subkind() == 4, "pairing refused")?;
        let p = e.pair.ok_or("no pair")?;
        ensure(p.kind() == 2, "out of order")?;
        let reply = p.reply.ok_or("no reply")?;
        self.derive(reply.suite.ok_or("no suite")?, false)?;
        self.verify(&reply.encrypted_credential.ok_or("no credential")?)?;
        Ok(pair(
            msg!(PairAuthMessage,kind:3,finished:msg!(PairClientFinished,encrypted_credential:self.proof()?)),
        ))
    }
    pub fn confirm(&self, raw: &[u8]) -> Result<[u8; 32]> {
        let e = AuthEnvelope::decode(raw)?;
        ensure(
            e.family() == 2 && e.subkind() == 4 && !self.shared.is_empty(),
            "invalid proof",
        )?;
        let p = e.pair.ok_or("no pair")?;
        ensure(p.kind() == 4, "wrong proof stage")?;
        let proof = open(
            &self.pending,
            p.proof.ok_or("missing proof")?.encrypted_proof(),
        )?;
        ensure(
            proof == [self.shared.as_slice(), &self.peer].concat(),
            "account proof mismatch",
        )?;
        Ok(self.pending)
    }
    pub fn server_reply(&mut self, raw: &[u8]) -> Result<Vec<u8>> {
        let e = AuthEnvelope::decode(raw)?;
        if e.family() == 4 && e.subkind() == 5 {
            let m = e.certificate.ok_or("no certificate auth")?;
            ensure(m.kind() == 1, "expected notify")?;
            let n = m.notify.ok_or("no notify")?;
            ensure(n.marker() == 4, "invalid certificate marker")?;
            self.cached = true;
            self.derive(n.suite.ok_or("no suite")?, true)?;
            Ok(cached(
                msg!(CertificateAuthMessage,kind:2,reply:msg!(CertificateReply,suite:self.suite(),encrypted_signature:self.proof()?,flag4:flag(),flag5:flag())),
            ))
        } else {
            ensure(e.family() == 2 && e.subkind() == 4, "unexpected auth")?;
            let m = e.pair.ok_or("no pair")?;
            ensure(m.kind() == 1, "expected notify")?;
            self.derive(m.notify.and_then(|n| n.suite).ok_or("no suite")?, true)?;
            Ok(pair(
                msg!(PairAuthMessage,kind:2,reply:msg!(PairServerNotify,suite:self.suite(),encrypted_credential:self.proof()?,flag3:flag(),flag4:flag())),
            ))
        }
    }
    pub fn server_finish(&self, raw: &[u8]) -> Result<(Vec<u8>, [u8; 32], Vec<u8>)> {
        let e = AuthEnvelope::decode(raw)?;
        ensure(!self.shared.is_empty(), "hello required")?;
        let (sig, data) = if self.cached {
            ensure(e.family() == 4 && e.subkind() == 5, "expected certificate")?;
            let m = e.certificate.ok_or("no certificate")?;
            ensure(m.kind() == 3, "expected finished")?;
            let f = m.finished.ok_or("missing finished")?;
            (f.encrypted_signature, f.private_data)
        } else {
            ensure(e.family() == 2 && e.subkind() == 4, "expected pair")?;
            let m = e.pair.ok_or("no pair")?;
            ensure(m.kind() == 3, "expected finished")?;
            let f = m.finished.ok_or("missing finished")?;
            (f.encrypted_credential, f.encrypted_private_data)
        };
        self.verify(&sig.ok_or("missing signed credential")?)?;
        let private = match data {
            Some(v) if !v.is_empty() => open(&self.pending, &v)?,
            _ => vec![],
        };
        let proof = seal(
            &self.pending,
            &[self.shared.as_slice(), &self.point].concat(),
        )?;
        let out = if self.cached {
            cached(
                msg!(CertificateAuthMessage,kind:4,proof:msg!(CertificateProof,encrypted_proof:proof)),
            )
        } else {
            pair(msg!(PairAuthMessage,kind:4,proof:msg!(PairServerFinished,encrypted_proof:proof)))
        };
        Ok((out, self.pending, private))
    }
}

#[cfg(windows)]
impl Account {
    pub(super) fn begin_discovery(&mut self) {
        self.discovery_leaf = Some(std::sync::OnceLock::new());
    }

    pub(super) fn verified_leaf(&self) -> Result<Arc<[u8]>> {
        self.discovery_leaf.as_ref().and_then(|slot| slot.get()).cloned()
            .ok_or_else(|| "missing verified leaf".into())
    }
}
