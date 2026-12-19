use std::sync::Arc;

use rustls::{CertificateError, ClientConfig, RootCertStore};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsConnector;

use super::{connect, handshake_failed};
use crate::error::BoltError;

/// A resolver takes `127.1` for 127.0.0.1, and a certificate can name no
/// such host.
#[tokio::test]
async fn a_host_no_certificate_can_carry_is_refused_and_not_said() {
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("the versions ring has")
            .with_root_certificates(RootCertStore::empty())
            .with_no_client_auth();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a listener");
    let tcp = TcpStream::connect(listener.local_addr().expect("its address"))
        .await
        .expect("a connection");
    let refused = connect(&TlsConnector::from(Arc::new(config)), "127.1", tcp)
        .await
        .expect_err("a name no certificate can carry");
    assert_eq!(
        refused.to_string(),
        "TLS could not be made ready: the host is not a name a certificate can carry: invalid dns name"
    );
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
