use std::sync::Arc;

use rustls::CertificateError;
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};

use super::{AnyCertificate, handshake_failed};
use crate::error::BoltError;

fn any_certificate() -> AnyCertificate {
    AnyCertificate(Arc::new(rustls::crypto::ring::default_provider()))
}

#[test]
fn a_refused_handshake_keeps_rustls_error() {
    let refused = handshake_failed(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer),
    ));
    assert!(
        matches!(
            refused,
            BoltError::TlsHandshake(rustls::Error::InvalidCertificate(
                CertificateError::UnknownIssuer
            ))
        ),
        "{refused:?}"
    );
}

#[test]
fn a_broken_connection_in_the_handshake_stays_the_connections() {
    let broken = handshake_failed(std::io::Error::new(
        std::io::ErrorKind::UnexpectedEof,
        "tls handshake eof",
    ));
    assert!(
        matches!(&broken, BoltError::Io(error) if error.kind() == std::io::ErrorKind::UnexpectedEof),
        "{broken:?}"
    );
}

#[test]
fn bolt_ssc_takes_any_certificate_for_any_name() {
    let taken = any_certificate().verify_server_cert(
        &CertificateDer::from(vec![0x30, 0x00]),
        &[],
        &ServerName::try_from("not-the-certificates-name").expect("a name"),
        &[],
        UnixTime::now(),
    );
    assert!(taken.is_ok());
}

#[test]
fn bolt_ssc_offers_the_providers_signature_schemes() {
    let provider = rustls::crypto::ring::default_provider();
    let schemes = any_certificate().supported_verify_schemes();
    assert!(!schemes.is_empty());
    assert_eq!(
        schemes,
        provider
            .signature_verification_algorithms
            .supported_schemes()
    );
}
