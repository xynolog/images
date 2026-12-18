//! TLS as the workspace makes it: rustls, with the crypto provider the
//! process installed.

use std::sync::Arc;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ConfigBuilder, DigitallySignedStruct, SignatureScheme, WantsVerifier};
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::error::BoltError;
use crate::server::Transport;

/// What `transport` carries a connection over; nothing for a plain one.
///
/// `bolt+s` verifies with rustls-platform-verifier. On Linux it reads the
/// roots once, here, from the system's certificate store: the file and
/// directory openssl-probe finds, or those `SSL_CERT_FILE` and
/// `SSL_CERT_DIR` name, as rustls-native-certs reads them.
pub(crate) fn connector(transport: Transport) -> Result<Option<TlsConnector>, BoltError> {
    let config = match transport {
        Transport::Plain => return Ok(None),
        Transport::Tls => builder(installed_provider()?)?
            .with_platform_verifier()
            .map_err(|error| BoltError::Tls(error.to_string()))?,
        Transport::TlsAnyCertificate => {
            let provider = installed_provider()?;
            builder(Arc::clone(&provider))?
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
        }
    }
    .with_no_client_auth();
    Ok(Some(TlsConnector::from(Arc::new(config))))
}

/// The TLS handshake over `tcp`, for `host`'s name.
pub(crate) async fn connect(
    connector: &TlsConnector,
    host: &str,
    tcp: TcpStream,
) -> Result<TlsStream<TcpStream>, BoltError> {
    let name = ServerName::try_from(host.to_owned()).map_err(|error| {
        BoltError::Tls(format!(
            "{host} is not a name a certificate can carry: {error}"
        ))
    })?;
    connector.connect(name, tcp).await.map_err(handshake_failed)
}

/// tokio-rustls answers a failed handshake as an `io::Error` that holds
/// rustls' own error. That error is the handshake's; any other is the
/// connection's.
fn handshake_failed(error: std::io::Error) -> BoltError {
    match error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
    {
        Some(refused) => BoltError::TlsHandshake(refused.clone()),
        None => BoltError::Io(error),
    }
}

fn installed_provider() -> Result<Arc<CryptoProvider>, BoltError> {
    CryptoProvider::get_default()
        .cloned()
        .ok_or_else(|| BoltError::Tls("no crypto provider is installed for the process".to_owned()))
}

fn builder(
    provider: Arc<CryptoProvider>,
) -> Result<ConfigBuilder<ClientConfig, WantsVerifier>, BoltError> {
    ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| BoltError::Tls(error.to_string()))
}

/// `bolt+ssc`: the server's certificate is taken whoever signed it and
/// whatever name it is for. The handshake's signatures are still verified,
/// with the provider's algorithms, so the server holds the key of the
/// certificate it presents; nothing proves that certificate is the named
/// server's.
#[derive(Debug)]
struct AnyCertificate(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests;
