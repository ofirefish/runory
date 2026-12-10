use std::sync::{Arc, Mutex};
use std::time::Duration;

use ring::digest::{digest, SHA256};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::domain::{AppError, AppResult};

const TLS_PROBE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BaotaTlsStatus {
    Trusted,
    Pinned {
        fingerprint: String,
    },
    Untrusted {
        fingerprint: String,
    },
    Changed {
        expected_fingerprint: String,
        actual_fingerprint: String,
    },
}

pub fn format_cert_fingerprint(der: &[u8]) -> String {
    let hash = digest(&SHA256, der);
    let mut hex = String::with_capacity(hash.as_ref().len() * 2 + 7);
    hex.push_str("SHA256:");
    for byte in hash.as_ref() {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn default_crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn standard_root_store() -> RootCertStore {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    roots
}

pub fn build_rustls_config(pinned_fingerprint: Option<&str>) -> AppResult<Arc<ClientConfig>> {
    let provider = default_crypto_provider();
    let config = if let Some(expected) = pinned_fingerprint {
        let verifier = Arc::new(PinnedCertVerifier {
            expected_fingerprint: expected.to_owned(),
            provider: Arc::clone(&provider),
        });
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| AppError::ConnectionLost)?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth()
    } else {
        ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|_| AppError::ConnectionLost)?
            .with_root_certificates(standard_root_store())
            .with_no_client_auth()
    };
    Ok(Arc::new(config))
}

/// Probe a Baota HTTPS endpoint:
/// 1) Try standard WebPKI verification first.
/// 2) If untrusted (self-signed), capture the leaf certificate SHA-256 fingerprint
///    and compare against any user-trusted pin.
pub async fn probe_tls_certificate(
    host: &str,
    port: u16,
    trusted_fingerprint: Option<&str>,
) -> AppResult<BaotaTlsStatus> {
    let server_name = ServerName::try_from(host.to_owned()).map_err(|_| AppError::InvalidProfile)?;

    // First attempt: standard WebPKI verification.
    let standard_config = build_rustls_config(None)?;
    let stream = timeout(TLS_PROBE_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| AppError::ConnectionTimeout)?
        .map_err(|_| AppError::ConnectionRefused)?;
    let connector = TlsConnector::from(standard_config);
    if timeout(
        TLS_PROBE_TIMEOUT,
        connector.connect(server_name.clone(), stream),
    )
    .await
    .map_err(|_| AppError::ConnectionTimeout)?
    .is_ok()
    {
        return Ok(BaotaTlsStatus::Trusted);
    }

    // Second attempt: capture the leaf certificate fingerprint without trusting arbitrary certs.
    let captured = Arc::new(Mutex::new(None::<String>));
    let provider = default_crypto_provider();
    let probe_verifier = Arc::new(ProbeCertVerifier {
        captured: Arc::clone(&captured),
        provider: Arc::clone(&provider),
    });
    let probe_config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| AppError::ConnectionLost)?
        .dangerous()
        .with_custom_certificate_verifier(probe_verifier)
        .with_no_client_auth();
    let stream = timeout(TLS_PROBE_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| AppError::ConnectionTimeout)?
        .map_err(|_| AppError::ConnectionRefused)?;
    let connector = TlsConnector::from(Arc::new(probe_config));
    let _ = timeout(TLS_PROBE_TIMEOUT, connector.connect(server_name, stream))
        .await
        .map_err(|_| AppError::ConnectionTimeout)?;

    let actual_fingerprint = captured
        .lock()
        .ok()
        .and_then(|guard| guard.clone())
        .ok_or(AppError::BaotaTlsUntrusted)?;

    Ok(evaluate_fingerprint(trusted_fingerprint, actual_fingerprint))
}

pub fn evaluate_fingerprint(
    trusted_fingerprint: Option<&str>,
    actual_fingerprint: String,
) -> BaotaTlsStatus {
    match trusted_fingerprint {
        Some(expected) if expected.eq_ignore_ascii_case(&actual_fingerprint) => {
            BaotaTlsStatus::Pinned {
                fingerprint: actual_fingerprint,
            }
        }
        Some(expected) => BaotaTlsStatus::Changed {
            expected_fingerprint: expected.to_owned(),
            actual_fingerprint,
        },
        None => BaotaTlsStatus::Untrusted {
            fingerprint: actual_fingerprint,
        },
    }
}

#[derive(Debug)]
struct PinnedCertVerifier {
    expected_fingerprint: String,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for PinnedCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let actual = format_cert_fingerprint(end_entity.as_ref());
        if actual.eq_ignore_ascii_case(&self.expected_fingerprint) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(TlsError::General(
                "pinned Baota TLS certificate fingerprint mismatch".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug)]
struct ProbeCertVerifier {
    captured: Arc<Mutex<Option<String>>>,
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for ProbeCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if let Ok(mut guard) = self.captured.lock() {
            *guard = Some(format_cert_fingerprint(end_entity.as_ref()));
        }
        // Always reject after capturing so the probe connection never completes as trusted.
        Err(TlsError::General("baota tls probe complete".into()))
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sha256_fingerprint_consistently() {
        let fp = format_cert_fingerprint(b"demo-cert");
        assert!(fp.starts_with("SHA256:"));
        assert_eq!(fp.len(), 7 + 64);
    }

    #[test]
    fn evaluates_unknown_pinned_and_changed_fingerprints() {
        let fp = "SHA256:abcd".to_owned();
        assert_eq!(
            evaluate_fingerprint(None, fp.clone()),
            BaotaTlsStatus::Untrusted {
                fingerprint: fp.clone()
            }
        );
        assert_eq!(
            evaluate_fingerprint(Some("SHA256:ABCD"), fp.clone()),
            BaotaTlsStatus::Pinned {
                fingerprint: fp.clone()
            }
        );
        assert_eq!(
            evaluate_fingerprint(Some("SHA256:1234"), fp.clone()),
            BaotaTlsStatus::Changed {
                expected_fingerprint: "SHA256:1234".into(),
                actual_fingerprint: fp,
            }
        );
    }
}
