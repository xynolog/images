use rustls::CertificateError;

use super::handshake_failed;
use crate::error::BoltError;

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
