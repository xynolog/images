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

/// How the connection is carried: `bolt` or `bolt+s`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Plain,
    /// TLS, the server's certificate verified by the platform's verifier
    /// against the platform's roots, for the host's name.
    Tls,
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
