// SPDX-License-Identifier: GPL-2.0-only
//! LocalSend trusts the advertised DER hash. Handshake signatures must still
//! prove that the server actually owns the corresponding private key.
use crate::{Error, Result};
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring, verify_tls12_signature, verify_tls13_signature},
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer, ServerName, UnixTime},
    ClientConfig, DigitallySignedStruct, ServerConfig, SignatureScheme,
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::net::TcpStream;
use tokio_rustls::{TlsAcceptor, TlsConnector};

#[cfg(windows)]
use windrop_core::identity::lock_to_current_user;

#[cfg(unix)]
fn lock_to_current_user(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

pub fn matches_peer_certificate(pin: &str, der: Option<&[u8]>) -> bool {
    der.is_some_and(|d| pin.eq_ignore_ascii_case(&hex::encode(Sha256::digest(d))))
}
pub struct Identity {
    pub fingerprint: String,
    pub(crate) server: TlsAcceptor,
    cert: CertificateDer<'static>,
    key: PrivateKeyDer<'static>,
}
impl Identity {
    pub fn load(dir: Option<&Path>) -> io::Result<Self> {
        let generate = || -> io::Result<String> {
            let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()])
                .map_err(io::Error::other)?;
            Ok(pair.cert.pem() + &pair.key_pair.serialize_pem())
        };
        let pem = if let Some(dir) = dir {
            fs::create_dir_all(dir)?;
            let path = dir.join("localsend-identity.pem");
            if !path.try_exists()? {
                let mut f = tempfile::NamedTempFile::new_in(dir)?;
                // Protect the staging file before writing any private bytes.
                lock_to_current_user(f.path())?;
                f.write_all(generate()?.as_bytes())?;
                if let Err(e) = f.persist_noclobber(&path) {
                    if e.error.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e.error);
                    }
                }
            }
            // Also cover older identities and a concurrent creator winning the rename.
            if !fs::symlink_metadata(&path)?.is_file() {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            lock_to_current_user(&path)?;
            fs::read_to_string(path)?
        } else {
            generate()?
        };
        let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
        let cert = CertificateDer::from_pem_slice(pem.as_bytes()).map_err(invalid)?;
        let key = PrivateKeyDer::from_pem_slice(pem.as_bytes()).map_err(invalid)?;
        let server = ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(vec![cert.clone()], key.clone_key())
            .map_err(io::Error::other)?;
        Ok(Self {
            fingerprint: hex::encode_upper(Sha256::digest(&cert)),
            server: TlsAcceptor::from(Arc::new(server)),
            cert,
            key,
        })
    }
    pub(crate) async fn connect(
        &self,
        tcp: TcpStream,
        pin: &str,
    ) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let verifier = Arc::new(Pin {
            expected: pin.into(),
            rejected: AtomicBool::new(false),
        });
        let config = ClientConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .dangerous()
            .with_custom_certificate_verifier(verifier.clone())
            .with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key())
            .map_err(io::Error::other)?;
        let name = ServerName::from(tcp.peer_addr()?.ip());
        TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|e| {
                if verifier.rejected.load(Ordering::Acquire) {
                    Error::PeerCertificateMismatch
                } else {
                    e.into()
                }
            })
    }
}
#[derive(Debug)]
struct Pin {
    expected: String,
    rejected: AtomicBool,
}
impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if matches_peer_certificate(&self.expected, Some(cert.as_ref())) {
            Ok(ServerCertVerified::assertion())
        } else {
            self.rejected.store(true, Ordering::Release);
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }
    fn verify_tls12_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, c, s, &provider().signature_verification_algorithms)
            .inspect_err(|_| self.rejected.store(true, Ordering::Release))
    }
    fn verify_tls13_signature(
        &self,
        m: &[u8],
        c: &CertificateDer<'_>,
        s: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, c, s, &provider().signature_verification_algorithms)
            .inspect_err(|_| self.rejected.store(true, Ordering::Release))
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

// The workspace pins ring as its only TLS backend, like AirDrop.
#[allow(deprecated)]
fn provider() -> rustls::crypto::CryptoProvider {
    ring::default_provider()
}
