//! The way to a JanusGraph, and nothing else: where its Gremlin server is,
//! how a statement is sent to it, and how a failure comes back. What is
//! sent is `gremlin::statements`', and what comes back is read by
//! `gremlin::answers`.
//!
//! A statement is `POST /gremlin` with `{"gremlin", "language"}`, over HTTP:
//! the server must serve HTTP (its channelizer's), as Protocol's
//! `JanusGraphConfig` says. The server runs each request in a transaction
//! of its own, every traversal of it, and answers in typed GraphSON 3.0.
//!
//! A failure is answered with a status that is no success and a body that
//! names the exception at the root of it. Two kinds say that the statement
//! lost a race with another and was rolled back: a lock JanusGraph's storage
//! could not take, and a deadlock its storage broke by cancelling this one.
//! It is sent again, after a wait that grows each time, a bounded number of
//! times: every statement does the same thing twice (`gremlin::statements`).
//! After a deadlock that holds only for a statement the server commits: the
//! one that makes the indexes may have made them by then, and is not sent
//! again.

use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderValue};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use xynolog::types::JanusGraphConfig;
use xynolog_graph::store::GraphError;

use crate::gremlin::answers::results;
use crate::gremlin::statements::Statement;

/// GraphSON 3.0, typed: the JSON a JanusGraph serves as shipped.
const GRAPHSON: HeaderValue = HeaderValue::from_static("application/vnd.gremlin-v3.0+json");

/// The package of the exceptions JanusGraph's storage throws where it
/// could not take a lock: another transaction held it, or changed what it
/// guards first.
const LOCKING: &str = "org.janusgraph.diskstorage.locking.";

/// The exception BerkeleyDB, the storage of a JanusGraph as shipped, throws
/// in the transaction it cancels to break a deadlock. Where JanusGraph was
/// checking a lock then, it throws one of `LOCKING`'s with this at its root,
/// and the server names the root alone.
const DEADLOCK: &str = "com.sleepycat.je.DeadlockException";

/// How many times a statement that lost a race is sent, and how long the
/// first wait before sending it again is. Each wait is twice the one before.
const ATTEMPTS: u32 = 8;
const FIRST_WAIT: Duration = Duration::from_millis(25);

/// A JanusGraph's Gremlin server, as a store and a reader ask it.
pub(crate) struct Connection {
    client: Client,
    gremlin: Url,
}

/// A failure, as the Gremlin server writes one.
#[derive(Deserialize)]
struct Failed {
    message: String,
    exceptions: Vec<String>,
}

impl Connection {
    /// The Gremlin server `config` names. Nothing is asked of it yet. A
    /// host that is no host is refused, naming it.
    pub(crate) fn new(config: &JanusGraphConfig) -> Result<Connection, GraphError> {
        let unreached = || {
            GraphError::Unreached(format!(
                "{}:{} is no address of a server",
                config.host, config.port
            ))
        };
        let mut gremlin = Url::parse("http://janusgraph/gremlin").expect("a URL");
        gremlin
            .set_host(Some(&config.host))
            .map_err(|_| unreached())?;
        gremlin
            .set_port(Some(config.port))
            .map_err(|()| unreached())?;
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|failed| {
                GraphError::Unreached(format!("no HTTP client for JanusGraph: {failed}"))
            })?;
        Ok(Connection { client, gremlin })
    }

    /// `statement`, in a transaction of its own, and every result its last
    /// traversal answers, as plain values.
    pub(crate) async fn run(&self, statement: &Statement) -> Result<Vec<Value>, GraphError> {
        let mut wait = FIRST_WAIT;
        let mut attempt = 1;
        loop {
            match self.ask(statement).await? {
                Ok(envelope) => return results(&envelope),
                Err(failed) if attempt < ATTEMPTS && lost_a_race(statement, &failed) => {
                    tokio::time::sleep(wait).await;
                    wait *= 2;
                    attempt += 1;
                }
                Err(failed) => return Err(GraphError::Answered(failed.message)),
            }
        }
    }

    /// One request: the server's answer, or the failure it named.
    async fn ask(&self, statement: &Statement) -> Result<Result<Value, Failed>, GraphError> {
        let answer = self
            .client
            .post(self.gremlin.clone())
            .header(ACCEPT, GRAPHSON)
            .json(&json!({"gremlin": statement.script(), "language": statement.language()}))
            .send()
            .await
            .map_err(|failed| {
                GraphError::Unreached(format!(
                    "JanusGraph at {} could not be reached: {failed}",
                    self.gremlin
                ))
            })?;
        let status = answer.status();
        let body = answer.bytes().await.map_err(|failed| {
            GraphError::Unreached(format!(
                "JanusGraph at {} broke off its answer: {failed}",
                self.gremlin
            ))
        })?;
        if status.is_success() {
            return serde_json::from_slice(&body).map(Ok).map_err(|failed| {
                GraphError::Answered(format!(
                    "JanusGraph answered {status} with no JSON: {failed}"
                ))
            });
        }
        serde_json::from_slice::<Failed>(&body)
            .map(Err)
            .map_err(|_| {
                GraphError::Answered(format!(
                    "JanusGraph answered {status}: {}",
                    String::from_utf8_lossy(&body[..body.len().min(512)])
                ))
            })
    }
}

/// Whether a failure says that `statement` lost a race with another, and
/// wrote nothing.
fn lost_a_race(statement: &Statement, failed: &Failed) -> bool {
    failed.exceptions.iter().any(|exception| {
        exception.starts_with(LOCKING)
            || (exception == DEADLOCK && statement.committed_by_the_server())
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use xynolog::types::JanusGraphConfig;

    use super::{Connection, Failed, lost_a_race};
    use crate::gremlin::statements::reached;

    fn config(host: &str, port: u16) -> JanusGraphConfig {
        serde_json::from_value(json!({"type": "janusgraph", "host": host, "port": port}))
            .expect("a JanusGraph configuration")
    }

    #[test]
    fn a_statement_goes_to_the_servers_gremlin_path() {
        // reqwest's TLS, where another store's feature links it, takes the
        // process's provider, which a binary installs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let connection =
            Connection::new(&config("janusgraph.internal", 8182)).expect("a connection");
        assert_eq!(
            connection.gremlin.as_str(),
            "http://janusgraph.internal:8182/gremlin"
        );
        let connection = Connection::new(&config("127.0.0.1", 18182)).expect("a connection");
        assert_eq!(
            connection.gremlin.as_str(),
            "http://127.0.0.1:18182/gremlin"
        );
    }

    #[test]
    fn a_host_that_is_no_host_is_refused_naming_it() {
        let Err(refused) = Connection::new(&config("no host/at all", 8182)) else {
            panic!("a host that is no host was taken");
        };
        assert_eq!(
            refused.to_string(),
            "no host/at all:8182 is no address of a server"
        );
    }

    #[test]
    fn a_lock_not_taken_and_a_deadlock_broken_are_lost_races_and_nothing_else_is() {
        let lost = |exception: &str| {
            lost_a_race(
                &reached(),
                &Failed {
                    message: String::new(),
                    exceptions: vec![exception.to_owned()],
                },
            )
        };
        assert!(lost(
            "org.janusgraph.diskstorage.locking.PermanentLockingException"
        ));
        assert!(lost(
            "org.janusgraph.diskstorage.locking.TemporaryLockingException"
        ));
        assert!(lost("com.sleepycat.je.DeadlockException"));
        assert!(!lost("com.sleepycat.je.LockTimeoutException"));
        assert!(!lost("java.lang.IllegalStateException"));
        assert!(!lost(
            "org.apache.tinkerpop.gremlin.language.grammar.GremlinParserException"
        ));
    }
}
