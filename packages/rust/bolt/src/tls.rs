//! TLS as the workspace makes it: rustls, with the crypto provider the
//! process installed.

use std::sync::Arc;

use rustls::ClientConfig;
use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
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
    match transport {
        Transport::Plain => Ok(None),
        Transport::Tls => {
            let provider = CryptoProvider::get_default().cloned().ok_or_else(|| {
                BoltError::Tls("no crypto provider is installed for the process".to_owned())
            })?;
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .and_then(|builder| builder.with_platform_verifier())
                .map_err(|error| BoltError::Tls(error.to_string()))?
                .with_no_client_auth();
            Ok(Some(TlsConnector::from(Arc::new(config))))
        }
    }
}

/// The TLS handshake over `tcp`, for `host`'s name.
pub(crate) async fn connect(
    connector: &TlsConnector,
    host: &str,
    tcp: TcpStream,
) -> Result<TlsStream<TcpStream>, BoltError> {
    let name = ServerName::try_from(host.to_owned()).map_err(|error| {
        BoltError::Tls(format!(
            "the host is not a name a certificate can carry: {error}"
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

#[cfg(test)]
mod tests;
