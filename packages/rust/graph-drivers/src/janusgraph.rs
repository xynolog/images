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
//! could not take, and a transaction its storage cancelled, to break a
//! deadlock or since it waited too long for a lock. It is sent again
//! (`race`): every statement does the same thing twice
//! (`gremlin::statements`). Once cancelled, that holds only for a statement
//! the server commits: the one that makes the indexes may have made them by
//! then, and is not sent again.

use std::net::Ipv6Addr;

use reqwest::header::{ACCEPT, HeaderValue};
use reqwest::{Client, Url};
use serde::Deserialize;
use serde_json::{Value, json};
use xynolog::types::JanusGraphConfig;
use xynolog_graph::store::GraphError;

use crate::gremlin::answers::results;
use crate::gremlin::statements::Statement;
use crate::race;

/// GraphSON 3.0, typed: the JSON a JanusGraph serves as shipped.
const GRAPHSON: HeaderValue = HeaderValue::from_static("application/vnd.gremlin-v3.0+json");

/// The package of the exceptions JanusGraph's storage throws where it
/// could not take a lock: another transaction held it, or changed what it
/// guards first.
const LOCKING: &str = "org.janusgraph.diskstorage.locking.";

/// The exceptions BerkeleyDB, the storage of a JanusGraph as shipped, throws
/// in a transaction it cancels: one to break a deadlock, and one that has
/// waited half a second for a lock. Where JanusGraph was checking a lock
/// then, it throws one of `LOCKING`'s with one of these at its root, and the
/// server names the root alone.
const CANCELLED: [&str; 2] = [
    "com.sleepycat.je.DeadlockException",
    "com.sleepycat.je.LockTimeoutException",
];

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
    /// The Gremlin server `config` names. Nothing is asked of it yet. Its
    /// host is a name or an address, an IPv6 one in brackets or without. A
    /// host that is neither is refused, naming its member, `graph.host`, and
    /// not what was written there.
    pub(crate) fn new(config: &JanusGraphConfig) -> Result<Connection, GraphError> {
        let refused = |why: &str| GraphError::Unreached(format!("graph.host {why}"));
        let mut gremlin = Url::parse("http://janusgraph/gremlin").expect("a URL");
        let address = config
            .host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'))
            .unwrap_or(&config.host);
        if let Ok(address) = address.parse::<Ipv6Addr>() {
            gremlin
                .set_ip_host(address.into())
                .expect("an http URL takes any address");
        } else if config.host.contains(':') {
            // `set_host` would cut the host here, and take what is before the colon.
            return Err(refused(
                "holds a colon and is no IPv6 address, where it is a host alone and graph.port is its port",
            ));
        } else {
            gremlin
                .set_host(Some(&config.host))
                .map_err(|_| refused("is no host's name or address"))?;
        }
        gremlin
            .set_port(Some(config.port))
            .expect("an http URL takes any port");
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
        results(&race::until_not_lost(|| self.ask(statement)).await?)
    }

    /// One request: the server's answer, or the failure it named.
    async fn ask(&self, statement: &Statement) -> Result<Value, race::Failed> {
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
            return Ok(serde_json::from_slice(&body).map_err(|failed| {
                GraphError::Answered(format!(
                    "JanusGraph answered {status} with no JSON: {failed}"
                ))
            })?);
        }
        let failed: Failed = serde_json::from_slice(&body).map_err(|_| {
            GraphError::Answered(format!(
                "JanusGraph answered {status}: {}",
                String::from_utf8_lossy(&body[..body.len().min(512)])
            ))
        })?;
        Err(race::Failed {
            lost_a_race: lost_a_race(statement, &failed),
            said: GraphError::Answered(failed.message),
        })
    }
}

/// Whether a failure says that `statement` lost a race with another, and
/// wrote nothing.
fn lost_a_race(statement: &Statement, failed: &Failed) -> bool {
    failed.exceptions.iter().any(|exception| {
        exception.starts_with(LOCKING)
            || (CANCELLED.contains(&exception.as_str()) && statement.committed_by_the_server())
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
    fn a_server_named_by_its_ipv6_address_is_reached_there_in_brackets_or_without() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        for (host, gremlin) in [
            ("::1", "http://[::1]:8182/gremlin"),
            ("[::1]", "http://[::1]:8182/gremlin"),
            ("fe80::1", "http://[fe80::1]:8182/gremlin"),
            ("2001:db8::7", "http://[2001:db8::7]:8182/gremlin"),
        ] {
            let connection = Connection::new(&config(host, 8182)).expect(host);
            assert_eq!(connection.gremlin.as_str(), gremlin, "{host}");
        }
    }

    #[test]
    fn a_host_with_a_port_or_a_password_beside_it_is_refused_and_not_cut_at_its_colon() {
        for host in [
            "graphbox:9999",
            "graphbox:",
            "127.0.0.1:9999",
            "[::1]:9999",
            "[graphbox:9999]",
            "ada:hunter2@graphbox",
            "http://graphbox",
        ] {
            let Err(refused) = Connection::new(&config(host, 8182)) else {
                panic!("{host}: a host with more beside it was taken");
            };
            assert_eq!(
                refused.to_string(),
                "graph.host holds a colon and is no IPv6 address, where it is a host alone and graph.port is its port",
                "{host}"
            );
        }
    }

    #[test]
    fn a_host_that_is_no_host_is_refused_by_its_member_and_nothing_it_holds() {
        for host in ["no host/at all", "hunter2@graphbox"] {
            let Err(refused) = Connection::new(&config(host, 8182)) else {
                panic!("{host}: a host that is no host was taken");
            };
            assert_eq!(
                refused.to_string(),
                "graph.host is no host's name or address",
                "{host}"
            );
        }
    }

    #[test]
    fn a_lock_not_taken_and_a_transaction_cancelled_are_lost_races_and_nothing_else_is() {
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
        assert!(lost("com.sleepycat.je.LockTimeoutException"));
        assert!(!lost("com.sleepycat.je.EnvironmentFailureException"));
        assert!(!lost("java.lang.IllegalStateException"));
        assert!(!lost(
            "org.apache.tinkerpop.gremlin.language.grammar.GremlinParserException"
        ));
    }
}
