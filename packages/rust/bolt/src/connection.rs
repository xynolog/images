//! One Bolt connection: opened, signed in, then one exchange after another.

use std::collections::BTreeMap;

use tokio::io::{AsyncRead, AsyncWrite};

use crate::error::BoltError;
use crate::server::Server;
use crate::value::Value;
use crate::version::Version;

/// What a connection is carried on: TCP, or TLS over TCP.
pub(crate) trait Wire: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Wire for T {}

/// A statement's answer: the names of its columns, and its records, each a
/// value per column.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub fields: Vec<String>,
    pub records: Vec<Vec<Value>>,
}

/// A connection, signed in and ready.
pub struct Connection {}

impl Connection {
    /// The handshake, HELLO, and from 5.1 LOGON, on `wire`.
    pub(crate) async fn start(
        _wire: Box<dyn Wire>,
        _server: &Server,
    ) -> Result<Connection, BoltError> {
        todo!("a connection opened")
    }

    /// The version the server chose.
    pub fn version(&self) -> Version {
        todo!("the version chosen")
    }

    /// The server's name for this connection (HELLO's `connection_id`).
    pub fn id(&self) -> &str {
        todo!("the connection's name")
    }

    /// `query` with `parameters`, as a statement on its own.
    pub async fn run(
        &mut self,
        _query: &str,
        _parameters: &BTreeMap<String, Value>,
    ) -> Result<Answer, BoltError> {
        todo!("a statement")
    }

    /// BEGIN, in the database.
    pub async fn begin(&mut self) -> Result<Transaction<'_>, BoltError> {
        todo!("a transaction")
    }
}

/// An explicit transaction: BEGIN, then statements, then COMMIT or ROLLBACK.
pub struct Transaction<'c> {
    connection: &'c mut Connection,
}

impl Transaction<'_> {
    pub async fn run(
        &mut self,
        _query: &str,
        _parameters: &BTreeMap<String, Value>,
    ) -> Result<Answer, BoltError> {
        todo!("a statement in {}", self.connection.id())
    }

    pub async fn commit(self) -> Result<(), BoltError> {
        todo!("COMMIT")
    }

    pub async fn rollback(self) -> Result<(), BoltError> {
        todo!("ROLLBACK")
    }
}

#[cfg(test)]
mod tests;
