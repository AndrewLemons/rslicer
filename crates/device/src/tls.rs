//! TLS for devices on a local network.
//!
//! Printers almost always present a self-signed certificate. The reference answers that by switching verification
//! off for every host. Here the first contact fails with [`Error::UntrustedCertificate`], the user compares or
//! accepts the fingerprint, and from then on only that certificate is accepted.

use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock};

use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::error::{Error, Result};

/// SHA-256 of a certificate in DER form, written as in every browser: `AB:CD:…`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    fn of(certificate: &CertificateDer<'_>) -> Self {
        Self(Sha256::digest(certificate).into())
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, byte) in self.0.iter().enumerate() {
            write!(f, "{}{byte:02X}", if index > 0 { ":" } else { "" })?;
        }
        Ok(())
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({self})")
    }
}

impl From<Fingerprint> for String {
    fn from(value: Fingerprint) -> Self {
        value.to_string()
    }
}

impl TryFrom<String> for Fingerprint {
    type Error = Error;
    fn try_from(text: String) -> Result<Self> {
        text.parse()
    }
}

impl FromStr for Fingerprint {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        let invalid =
            || Error::InvalidConfig("a certificate fingerprint must be 32 hexadecimal bytes".into());
        let digits: Vec<u8> = text
            .bytes()
            .filter(|byte| !matches!(byte, b':' | b' '))
            .map(|byte| (byte as char).to_digit(16).map(|digit| digit as u8).ok_or_else(invalid))
            .collect::<Result<_>>()?;
        let mut bytes = [0; 32];
        if digits.len() != 64 {
            return Err(invalid());
        }
        for (byte, pair) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
            *byte = pair[0] << 4 | pair[1];
        }
        Ok(Self(bytes))
    }
}

/// How the identity of a device is checked. Holds nothing secret and is stored with the printer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Trust {
    /// Certificates the user accepted for this device. If there are any, no other is accepted, whoever signed it.
    pub pins: Vec<Fingerprint>,
    /// Extra certificate authorities, PEM (Orca: `printhost_cafile`). They only count without pins.
    pub ca_file: Option<PathBuf>,
}

/// What a device presented, for the user to judge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateInfo {
    pub host: String,
    pub fingerprint: Fingerprint,
    pub subject: String,
    pub issuer: String,
    /// RFC 2822 dates, empty when the certificate could not be parsed.
    pub not_before: String,
    pub not_after: String,
}

impl CertificateInfo {
    fn read(host: String, certificate: &CertificateDer<'_>) -> Self {
        let mut info = Self {
            host,
            fingerprint: Fingerprint::of(certificate),
            subject: String::new(),
            issuer: String::new(),
            not_before: String::new(),
            not_after: String::new(),
        };
        if let Ok((_, parsed)) = X509Certificate::from_der(certificate) {
            info.subject = crate::error::excerpt(&parsed.subject().to_string());
            info.issuer = crate::error::excerpt(&parsed.issuer().to_string());
            info.not_before = parsed.validity().not_before.to_rfc2822().unwrap_or_default();
            info.not_after = parsed.validity().not_after.to_rfc2822().unwrap_or_default();
        }
        info
    }
}

fn provider() -> &'static Arc<CryptoProvider> {
    static PROVIDER: OnceLock<Arc<CryptoProvider>> = OnceLock::new();
    PROVIDER.get_or_init(|| Arc::new(rustls_graviola::default_provider()))
}

/// Reading the system's certificates takes tens of milliseconds and a megabyte, so it happens on the first
/// handshake that needs them and all printers share the result.
fn system_authorities() -> Option<&'static WebPkiServerVerifier> {
    static AUTHORITIES: OnceLock<Option<Arc<WebPkiServerVerifier>>> = OnceLock::new();
    AUTHORITIES
        .get_or_init(|| {
            let loaded = rustls_native_certs::load_native_certs();
            for error in &loaded.errors {
                tracing::warn!(%error, "could not read some system certificates");
            }
            let mut roots = RootCertStore::empty();
            roots.add_parsable_certificates(loaded.certs);
            authorities(roots)
                .inspect_err(|error| tracing::warn!(%error, "no usable system certificates"))
                .ok()
        })
        .as_deref()
}

fn authorities(roots: RootCertStore) -> Result<Arc<WebPkiServerVerifier>> {
    WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider().clone())
        .build()
        .map_err(|error| Error::Tls(error.to_string()))
}

/// The TLS settings of one printer, shared by all its connections so that sessions can be resumed.
#[derive(Clone)]
pub(crate) struct Tls {
    pub config: Arc<ClientConfig>,
    verifier: Arc<PinningVerifier>,
}

impl Tls {
    pub fn new(trust: &Trust) -> Result<Self> {
        Self::with_versions(trust, rustls::DEFAULT_VERSIONS)
    }

    /// For Bambu Lab printers: none needs TLS 1.3, and some firmware hangs when it is offered.
    pub fn tls12(trust: &Trust) -> Result<Self> {
        Self::with_versions(trust, &[&rustls::version::TLS12])
    }

    /// The same trust with a session memory of its own. Sessions are remembered per host name only, so several
    /// services on one printer would otherwise resume each other's sessions.
    pub fn isolated(&self) -> Self {
        let mut config = (*self.config).clone();
        config.resumption = rustls::client::Resumption::in_memory_sessions(4);
        Self { config: Arc::new(config), verifier: self.verifier.clone() }
    }

    fn with_versions(trust: &Trust, versions: &[&'static rustls::SupportedProtocolVersion]) -> Result<Self> {
        let custom = match &trust.ca_file {
            None => None,
            Some(path) => {
                let certificates = CertificateDer::pem_file_iter(path)
                    .and_then(|certificates| certificates.collect::<Result<Vec<_>, _>>())
                    .map_err(|error| {
                        Error::InvalidConfig(format!("certificate file {}: {error}", path.display()))
                    })?;
                let mut roots = RootCertStore::empty();
                if roots.add_parsable_certificates(certificates).0 == 0 {
                    return Err(Error::InvalidConfig(format!("{} contains no certificate", path.display())));
                }
                Some(authorities(roots)?)
            }
        };
        let verifier = Arc::new(PinningVerifier {
            pins: trust.pins.clone(),
            custom,
            algorithms: provider().signature_verification_algorithms,
            refused: Mutex::new(None),
        });
        let config = ClientConfig::builder_with_provider(provider().clone())
            .with_protocol_versions(versions)
            .map_err(|error| Error::Tls(error.to_string()))?
            .dangerous()
            .with_custom_certificate_verifier(verifier.clone())
            .with_no_client_auth();
        Ok(Self { config: Arc::new(config), verifier })
    }

    /// The certificate the last handshake was refused for. HTTP and FTP layers flatten TLS errors to text, so the
    /// typed error is recovered from here.
    pub fn take_refusal(&self) -> Option<Error> {
        let info = crate::lock(&self.verifier.refused).take()?;
        Some(if self.verifier.pins.is_empty() {
            Error::UntrustedCertificate(info)
        } else {
            Error::CertificateChanged(info)
        })
    }

    pub async fn connect<S>(&self, host: &str, stream: S) -> Result<tokio_rustls::client::TlsStream<S>>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    {
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_| Error::InvalidConfig(format!("{host} is not a valid host name")))?;
        let handshake = tokio_rustls::TlsConnector::from(self.config.clone()).connect(name, stream);
        match tokio::time::timeout(crate::net::CONNECT_TIMEOUT, handshake).await {
            Err(_) => Err(Error::Timeout(crate::net::CONNECT_TIMEOUT)),
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(error)) => Err(self.take_refusal().unwrap_or_else(|| match error.get_ref() {
                Some(_) => Error::Tls(error.to_string()),
                None => Error::network(host, error),
            })),
        }
    }
}

#[derive(Debug)]
struct PinningVerifier {
    pins: Vec<Fingerprint>,
    custom: Option<Arc<WebPkiServerVerifier>>,
    algorithms: WebPkiSupportedAlgorithms,
    refused: Mutex<Option<Box<CertificateInfo>>>,
}

impl ServerCertVerifier for PinningVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        // A pin identifies the device by itself: its certificate usually names no host and may well be expired.
        if self.pins.contains(&Fingerprint::of(end_entity)) {
            return Ok(ServerCertVerified::assertion());
        }
        // Whoever pinned a certificate does not want the word of an authority instead, of which anyone can get one.
        let authorities = [self.custom.as_deref(), system_authorities()].into_iter().flatten();
        for authorities in authorities.filter(|_| self.pins.is_empty()) {
            let outcome =
                authorities.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now);
            if let Ok(verified) = outcome {
                return Ok(verified);
            }
        }
        let info = CertificateInfo::read(server_name.to_str().into_owned(), end_entity);
        *crate::lock(&self.refused) = Some(Box::new(info));
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        match rustls::crypto::verify_tls12_signature(message, cert, dss, &self.algorithms) {
            // webpki only reads X.509 v3, but some printers present v1 certificates.
            Err(rustls::Error::InvalidCertificate(_)) => {
                verify_with_key(message, cert, dss, &self.algorithms)
            }
            other => other,
        }
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let bad = || rustls::Error::from(CertificateError::BadEncoding);
        let (_, parsed) = X509Certificate::from_der(cert).map_err(|_| bad())?;
        let key = SubjectPublicKeyInfoDer::from(parsed.public_key().raw);
        rustls::crypto::verify_tls13_signature_with_raw_key(message, &key, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// Proves that the peer holds the certificate's private key, without looking at the rest of the certificate.
fn verify_with_key(
    message: &[u8],
    cert: &CertificateDer<'_>,
    dss: &DigitallySignedStruct,
    algorithms: &WebPkiSupportedAlgorithms,
) -> Result<HandshakeSignatureValid, rustls::Error> {
    let bad = |error| rustls::Error::InvalidCertificate(error);
    let (_, parsed) = X509Certificate::from_der(cert).map_err(|_| bad(CertificateError::BadEncoding))?;
    let key = parsed.public_key();
    let algorithm = algorithm_identifier(key.raw).ok_or_else(|| bad(CertificateError::BadEncoding))?;
    let candidates =
        algorithms.mapping.iter().find(|(scheme, _)| *scheme == dss.scheme).map(|(_, found)| *found);
    let verified = candidates
        .unwrap_or_default()
        .iter()
        .filter(|candidate| candidate.public_key_alg_id().as_ref() == algorithm)
        .any(|candidate| {
            candidate.verify_signature(&key.subject_public_key.data, message, dss.signature()).is_ok()
        });
    if verified { Ok(HandshakeSignatureValid::assertion()) } else { Err(bad(CertificateError::BadSignature)) }
}

/// The content of the AlgorithmIdentifier inside a DER SubjectPublicKeyInfo.
fn algorithm_identifier(spki: &[u8]) -> Option<&[u8]> {
    fn sequence(der: &[u8]) -> Option<&[u8]> {
        let (&tag, rest) = der.split_first()?;
        let (&first, mut rest) = rest.split_first()?;
        let mut length = first as usize;
        if first & 0x80 != 0 {
            let count = (first & 0x7f) as usize;
            if count > 4 {
                return None;
            }
            length = rest.get(..count)?.iter().fold(0, |value, &byte| value << 8 | byte as usize);
            rest = &rest[count..];
        }
        if tag == 0x30 { rest.get(..length) } else { None }
    }
    sequence(sequence(spki)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_parse_what_they_print() {
        let fingerprint = Fingerprint::of(&CertificateDer::from(vec![1, 2, 3]));
        let text = fingerprint.to_string();
        assert_eq!(text.len(), 95);
        assert_eq!(text.parse::<Fingerprint>().unwrap(), fingerprint);
        assert_eq!(text.replace(':', "").to_lowercase().parse::<Fingerprint>().unwrap(), fingerprint);
        assert!("AB:CD".parse::<Fingerprint>().is_err());
        assert!("zz".repeat(32).parse::<Fingerprint>().is_err());
    }
}
