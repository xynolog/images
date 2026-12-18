//! One Bolt connection: opened, signed in, then one exchange after another.

use std::collections::BTreeMap;
use std::sync::Arc;

use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ConfigBuilder, WantsVerifier};
use rustls_platform_verifier::BuilderVerifierExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufStream};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

use crate::chunk;
use crate::error::BoltError;
use crate::message::{self, Response};
use crate::server::{Server, Transport};
use crate::value::Value;
use crate::version::Version;

/// What a connection is carried on: TCP, or TLS over TCP.
pub(crate) trait Wire: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Wire for T {}

/// TLS as the workspace makes it, with the provider the process installed;
/// none for a plain connection.
pub(crate) fn tls_connector(transport: Transport) -> Result<Option<TlsConnector>, BoltError> {
    let config = match transport {
        Transport::Plain => return Ok(None),
        Transport::Tls => tls_builder(&installed_provider()?)?
            .with_platform_verifier()
            .map_err(|error| BoltError::Tls(error.to_string()))?,
        Transport::TlsAnyCertificate => todo!("bolt+ssc"),
    }
    .with_no_client_auth();
    Ok(Some(TlsConnector::from(Arc::new(config))))
}

fn installed_provider() -> Result<Arc<CryptoProvider>, BoltError> {
    CryptoProvider::get_default()
        .cloned()
        .ok_or_else(|| BoltError::Tls("no crypto provider is installed for the process".to_owned()))
}

fn tls_builder(
    provider: &Arc<CryptoProvider>,
) -> Result<ConfigBuilder<ClientConfig, WantsVerifier>, BoltError> {
    ClientConfig::builder_with_provider(Arc::clone(provider))
        .with_safe_default_protocol_versions()
        .map_err(|error| BoltError::Tls(error.to_string()))
}

/// A statement's answer: the names of its columns, and its records, each a
/// value per column.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub fields: Vec<String>,
    pub records: Vec<Vec<Value>>,
}

/// A connection, signed in and ready. A [`crate::pool::Pool`] lends it to one
/// task at a time.
pub struct Connection {
    stream: BufStream<Box<dyn Wire>>,
    version: Version,
    id: String,
    database: String,
    phase: Phase,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Ready,
    Transaction,
    /// In the middle of an exchange, or left with a transaction open: what
    /// the server will send or expect next is not known. A connection left
    /// so is never used again.
    Unsettled,
}

/// The summary that ended one request's answer, and the records before it.
struct Summary {
    metadata: BTreeMap<String, Value>,
    records: Vec<Vec<Value>>,
}

impl Connection {
    pub(crate) async fn open(
        server: &Server,
        tls: Option<&TlsConnector>,
    ) -> Result<Connection, BoltError> {
        let tcp = TcpStream::connect((server.host.as_str(), server.port)).await?;
        tcp.set_nodelay(true)?;
        let wire: Box<dyn Wire> = match tls {
            None => Box::new(tcp),
            Some(connector) => {
                let name = ServerName::try_from(server.host.clone()).map_err(|error| {
                    BoltError::Tls(format!(
                        "{} is not a name a certificate can carry: {error}",
                        server.host
                    ))
                })?;
                Box::new(connector.connect(name, tcp).await?)
            }
        };
        Connection::start(wire, server).await
    }

    /// The handshake, HELLO, and from 5.1 LOGON, on `wire`.
    pub(crate) async fn start(
        wire: Box<dyn Wire>,
        server: &Server,
    ) -> Result<Connection, BoltError> {
        let mut stream = BufStream::new(wire);
        stream.write_all(&server.versions.handshake()).await?;
        stream.flush().await?;
        let mut answer = [0; 4];
        stream.read_exact(&mut answer).await?;
        let version = server.versions.chosen(answer)?;
        let hello = greet(&mut stream, version, message::hello(version, server)?).await?;
        let id = message::string(&hello, "connection_id", "HELLO's SUCCESS")?;
        if version.logs_on() {
            greet(&mut stream, version, message::logon(server)?).await?;
        }
        Ok(Connection {
            stream,
            version,
            id,
            database: server.database.clone(),
            phase: Phase::Ready,
        })
    }

    /// The version the server chose.
    pub fn version(&self) -> Version {
        self.version
    }

    /// The server's name for this connection (HELLO's `connection_id`).
    pub fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn reusable(&self) -> bool {
        self.phase == Phase::Ready
    }

    /// `query` with `parameters`, as a statement on its own, which the server
    /// commits: RUN in the database, then PULL of every record.
    pub async fn run(
        &mut self,
        query: &str,
        parameters: &BTreeMap<String, Value>,
    ) -> Result<Answer, BoltError> {
        let requests = [
            message::run(query, parameters, Some(&self.database))?,
            message::pull()?,
        ];
        answer(self.exchange(&requests).await?)
    }

    /// BEGIN, in the database.
    pub async fn begin(&mut self) -> Result<Transaction<'_>, BoltError> {
        self.exchange(&[message::begin(&self.database)?]).await?;
        self.phase = Phase::Transaction;
        Ok(Transaction {
            connection: self,
            open: true,
        })
    }

    /// GOODBYE, which the server answers by closing the connection and
    /// nothing else.
    pub(crate) async fn goodbye(mut self) -> Result<(), BoltError> {
        send(&mut self.stream, &[message::goodbye()]).await?;
        let mut said = Vec::new();
        match self.stream.read_to_end(&mut said).await {
            Ok(_) => {}
            // TLS closed without its close_notify: closed all the same.
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => {}
            Err(error) => return Err(BoltError::Io(error)),
        }
        if said.is_empty() {
            Ok(())
        } else {
            Err(BoltError::Protocol(format!(
                "GOODBYE was answered with {} bytes, where Bolt states none",
                said.len()
            )))
        }
    }

    /// Sends `requests` at once, then reads the answer to each: its records,
    /// then its SUCCESS. Once one is answered FAILURE, the server IGNOREs
    /// those after it; then RESET makes the connection ready again, and the
    /// failure is the error.
    async fn exchange(&mut self, requests: &[Vec<u8>]) -> Result<Vec<Summary>, BoltError> {
        let resting = self.phase;
        if resting == Phase::Unsettled {
            return Err(BoltError::Broken);
        }
        self.phase = Phase::Unsettled;
        send(&mut self.stream, requests).await?;
        let mut summaries = Vec::with_capacity(requests.len());
        let mut failure = None;
        for _ in requests {
            let mut records = Vec::new();
            loop {
                match (receive(&mut self.stream).await?, &failure) {
                    (Response::Record(values), None) => records.push(values),
                    (Response::Success(metadata), None) => {
                        summaries.push(Summary { metadata, records });
                        break;
                    }
                    (Response::Failure(metadata), None) => {
                        failure = Some(message::failure(self.version, &metadata)?);
                        break;
                    }
                    (Response::Ignored, Some(_)) => break,
                    (other, _) => {
                        return Err(BoltError::Protocol(format!(
                            "{} where Bolt states none",
                            other.name()
                        )));
                    }
                }
            }
        }
        if let Some(failure) = failure {
            send(&mut self.stream, &[message::reset()]).await?;
            match receive(&mut self.stream).await? {
                Response::Success(_) => self.phase = Phase::Ready,
                other => {
                    return Err(BoltError::Protocol(format!(
                        "RESET was answered {}",
                        other.name()
                    )));
                }
            }
            return Err(BoltError::Failure(failure));
        }
        self.phase = resting;
        Ok(summaries)
    }
}

/// An explicit transaction: BEGIN, then statements, then COMMIT or ROLLBACK.
/// Dropped while open, it leaves its connection unusable, and the pool
/// closes that connection, which the server rolls the transaction back for.
pub struct Transaction<'c> {
    connection: &'c mut Connection,
    open: bool,
}

impl Transaction<'_> {
    /// `query` with `parameters`, in the transaction: RUN, then PULL of every
    /// record. If it fails, the transaction is rolled back and has ended.
    pub async fn run(
        &mut self,
        query: &str,
        parameters: &BTreeMap<String, Value>,
    ) -> Result<Answer, BoltError> {
        if !self.open {
            return Err(BoltError::TransactionEnded);
        }
        let requests = [message::run(query, parameters, None)?, message::pull()?];
        let answered = self.connection.exchange(&requests).await;
        if answered.is_err() {
            self.open = false;
        }
        answer(answered?)
    }

    pub async fn commit(mut self) -> Result<(), BoltError> {
        self.end(message::commit()).await
    }

    /// ROLLBACK. A transaction a failure ended was rolled back already.
    pub async fn rollback(mut self) -> Result<(), BoltError> {
        if !self.open {
            return Ok(());
        }
        self.end(message::rollback()).await
    }

    async fn end(&mut self, request: Vec<u8>) -> Result<(), BoltError> {
        if !self.open {
            return Err(BoltError::TransactionEnded);
        }
        self.open = false;
        self.connection.exchange(&[request]).await?;
        self.connection.phase = Phase::Ready;
        Ok(())
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if self.open {
            self.connection.phase = Phase::Unsettled;
        }
    }
}

/// RUN's SUCCESS names the columns; PULL's ends the records.
fn answer(summaries: Vec<Summary>) -> Result<Answer, BoltError> {
    let [run, pull] = <[Summary; 2]>::try_from(summaries)
        .map_err(|_| BoltError::Protocol("not one answer to each of RUN and PULL".to_owned()))?;
    let fields = match run.metadata.get("fields") {
        Some(Value::List(fields)) => fields
            .iter()
            .map(|field| match field {
                Value::String(field) => Ok(field.clone()),
                other => Err(BoltError::Protocol(format!(
                    "RUN's SUCCESS named a field {other:?}"
                ))),
            })
            .collect::<Result<Vec<String>, BoltError>>()?,
        other => {
            return Err(BoltError::Protocol(format!(
                "RUN's SUCCESS held {other:?} under `fields`, where Bolt states a list of strings"
            )));
        }
    };
    if pull.metadata.get("has_more") == Some(&Value::Boolean(true)) {
        return Err(BoltError::Protocol(
            "PULL of every record was answered that more remain".to_owned(),
        ));
    }
    Ok(Answer {
        fields,
        records: pull.records,
    })
}

/// HELLO or LOGON, answered SUCCESS, or FAILURE, after which the server
/// closes the connection.
async fn greet(
    stream: &mut BufStream<Box<dyn Wire>>,
    version: Version,
    request: Vec<u8>,
) -> Result<BTreeMap<String, Value>, BoltError> {
    send(stream, &[request]).await?;
    match receive(stream).await? {
        Response::Success(metadata) => Ok(metadata),
        Response::Failure(metadata) => {
            Err(BoltError::Failure(message::failure(version, &metadata)?))
        }
        other => Err(BoltError::Protocol(format!(
            "signing in was answered {}",
            other.name()
        ))),
    }
}

async fn send(
    stream: &mut BufStream<Box<dyn Wire>>,
    requests: &[Vec<u8>],
) -> Result<(), BoltError> {
    let mut chunked = Vec::new();
    for request in requests {
        chunk::chunk(request, &mut chunked);
    }
    stream.write_all(&chunked).await?;
    stream.flush().await?;
    Ok(())
}

async fn receive(stream: &mut BufStream<Box<dyn Wire>>) -> Result<Response, BoltError> {
    message::response(&chunk::message(stream).await?)
}

#[cfg(test)]
mod tests;
