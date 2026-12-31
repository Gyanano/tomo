//! Encrypted connections between paired devices.
//!
//! Every device has a certificate of its own that no authority signs. Its SHA-256 is the identity of
//! the device: both sides learn it when they are paired and accept nothing else afterwards, from
//! whatever address it comes.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, DistinguishedName, Error, ServerConfig,
    SignatureScheme,
};
use sha2::{Digest, Sha256};

/// Certificate and private key, both in DER.
#[derive(Clone)]
pub(super) struct Identity {
    pub(super) cert: Vec<u8>,
    pub(super) key: Vec<u8>,
}

impl Identity {
    pub(super) fn new() -> Result<Self, String> {
        let made = rcgen::generate_simple_self_signed(vec!["tomo".to_string()]).map_err(|e| e.to_string())?;
        Ok(Self { cert: made.cert.der().to_vec(), key: made.signing_key.serialize_der() })
    }

    pub(super) fn print(&self) -> String {
        print_of(&self.cert)
    }

    fn chain(&self) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let key = PrivatePkcs8KeyDer::from(self.key.clone());
        (vec![CertificateDer::from(self.cert.clone())], PrivateKeyDer::Pkcs8(key))
    }
}

/// Fingerprint of a certificate.
pub(super) fn print_of(cert: &[u8]) -> String {
    hex::encode(Sha256::digest(cert))
}

/// `ring` builds for Windows without further tools. It has no key exchange against quantum
/// computers, which would need another library.
#[allow(deprecated)]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Accepts one certificate when connecting (`print`), or any when somebody connects. In the second
/// case the caller proves only that the certificate is its own, and the requests decide who it is.
#[derive(Debug)]
struct Known {
    print: Option<String>,
    provider: Arc<CryptoProvider>,
}

impl Known {
    fn check(&self, cert: &CertificateDer<'_>) -> Result<(), Error> {
        match &self.print {
            Some(print) if *print != print_of(cert) => {
                Err(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
            }
            _ => Ok(()),
        }
    }

    fn signed(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn only_tls13() -> Error {
    Error::General("only TLS 1.3 is spoken here".to_string())
}

impl ServerCertVerifier for Known {
    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        self.check(cert).map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(only_tls13())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.signed(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

impl ClientCertVerifier for Known {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        cert: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        self.check(cert).map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        Err(only_tls13())
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        self.signed(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.schemes()
    }
}

/// Speaks only with the device that has the certificate `print`.
pub(super) fn client(me: &Identity, print: &str) -> Result<ClientConfig, String> {
    let known = Known { print: Some(print.to_string()), provider: provider() };
    let (chain, key) = me.chain();
    ClientConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(known))
        .with_client_auth_cert(chain, key)
        .map_err(|e| e.to_string())
}

pub(super) fn server(me: &Identity) -> Result<ServerConfig, String> {
    let known = Known { print: None, provider: provider() };
    let (chain, key) = me.chain();
    ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|e| e.to_string())?
        .with_client_cert_verifier(Arc::new(known))
        .with_single_cert(chain, key)
        .map_err(|e| e.to_string())
}
