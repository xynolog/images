//! What can go wrong in speaking Bolt.

use std::fmt;

use crate::version::Versions;

#[derive(Debug)]
pub enum BoltError {
    /// The server could not be reached, or the connection to it broke.
    Io(std::io::Error),
    /// TLS could not be made ready: no crypto provider is installed for the
    /// process, the platform's verifier could not be made, or the host is not
    /// a name a certificate can carry.
    Tls(String),
    /// The TLS handshake failed: the server's certificate was refused (no
    /// root the platform trusts vouches for it, or it is not for the host's
    /// name), or the server refused the client.
    TlsHandshake(rustls::Error),
    /// The server speaks none of the versions proposed.
    NoVersion(Versions),
    /// The server chose a version that is not one of those proposed.
    Refused { major: u8, minor: u8 },
    /// Neo4j answered FAILURE. A statement's FAILURE has already been
    /// answered with RESET, so the connection is ready again; a FAILURE in a
    /// transaction has rolled the transaction back.
    Failure(Failure),
    /// An answer holds a structure this client does not read, by its
    /// signature. The rest of that answer is unread, so the connection is not
    /// used again.
    UnsupportedStructure(u8),
    /// A value that cannot be sent: a node, a relationship or a path, which
    /// only Neo4j answers, or one larger than PackStream can state.
    Unsendable(String),
    /// The server's bytes or messages are not what Bolt states.
    Protocol(String),
    /// The transaction has ended already: a statement in it failed, and the
    /// RESET that answered the failure rolled it back.
    TransactionEnded,
    /// The connection was left in the middle of an exchange, or with a
    /// transaction open, and is not used again.
    Broken,
}

/// Neo4j's FAILURE: its code (`Neo.ClientError.Statement.SyntaxError`, for
/// one) and its message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub code: String,
    pub message: String,
}

impl fmt::Display for BoltError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BoltError::Io(error) => write!(f, "the connection to Neo4j failed: {error}"),
            BoltError::Tls(reason) => write!(f, "TLS could not be made ready: {reason}"),
            BoltError::TlsHandshake(error) => write!(f, "the TLS handshake failed: {error}"),
            BoltError::NoVersion(proposed) => {
                write!(f, "the server speaks none of {proposed}")
            }
            BoltError::Refused { major, minor } => write!(
                f,
                "the server chose Bolt {major}.{minor}, which was not proposed"
            ),
            BoltError::Failure(failure) => {
                write!(f, "Neo4j answered {}: {}", failure.code, failure.message)
            }
            BoltError::UnsupportedStructure(signature) => write!(
                f,
                "Neo4j answered a structure of signature 0x{signature:02X}, which this client does not read"
            ),
            BoltError::Unsendable(what) => write!(f, "{what} cannot be sent"),
            BoltError::Protocol(what) => write!(f, "the server broke Bolt: {what}"),
            BoltError::TransactionEnded => write!(
                f,
                "the transaction has ended: a statement in it failed and was rolled back"
            ),
            BoltError::Broken => write!(
                f,
                "the connection was left mid-exchange or with a transaction open"
            ),
        }
    }
}

impl std::error::Error for BoltError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BoltError::Io(error) => Some(error),
            BoltError::TlsHandshake(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for BoltError {
    fn from(error: std::io::Error) -> BoltError {
        BoltError::Io(error)
    }
}
