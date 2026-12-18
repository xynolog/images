//! Where a Neo4j is and who signs in to it: the plain values a connection is
//! made from. Reading them from a configuration is the caller's.

use std::fmt;

use crate::version::Versions;

#[derive(Clone)]
pub struct Server {
    pub host: String,
    pub port: u16,
    pub transport: Transport,
    /// Signed in with Bolt's `basic` scheme.
    pub user: String,
    pub password: String,
    /// The database every statement and transaction runs in.
    pub database: String,
    pub versions: Versions,
}

/// How the connection is carried: `bolt`, `bolt+s` or `bolt+ssc`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Plain,
    /// `bolt+s`: TLS, the server's certificate verified for the host's name
    /// by the platform's verifier, against the roots the platform trusts. On
    /// Linux those are the system's certificate store, read when the pool is
    /// made: a private certificate authority is trusted by adding it to the
    /// container's system certificates.
    Tls,
    /// `bolt+ssc`: TLS, any certificate the server presents taken. The
    /// connection is encrypted, but nothing proves the server is the one
    /// named: whoever stands between can pose as it and read the password
    /// signing in sends.
    TlsAnyCertificate,
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Server")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("transport", &self.transport)
            .field("user", &self.user)
            .field("database", &self.database)
            .field("versions", &self.versions)
            .finish_non_exhaustive()
    }
}
