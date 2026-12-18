//! Where a Neo4j is, as its `uri` says, and which connection reaches it.
//!
//! The scheme picks the connection: `bolt://` and `bolt+s://` are Bolt,
//! plain and over TLS; `http://` and `https://` are the server's Query API.
//! An address that gives no port takes the one the launcher probes when it
//! reads the same address: 7687 for Bolt, and HTTP's own, 80 and 443, for
//! the Query API.
//!
//! An address is a server and nothing more. One that holds a user or a
//! password is refused, since the password is never a value of the
//! configuration; and so is one with a path, a query or a fragment, which
//! no connection here has a use for.

use reqwest::Url;
use xynolog::types::Neo4jUri;
use xynolog_bolt::server::Transport;
use xynolog_graph::store::GraphError;

/// The port Neo4j listens for Bolt on, and the one an address of either
/// Bolt scheme without a port reaches.
const BOLT_PORT: u16 = 7687;

/// How a store reaches its Neo4j.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Address {
    Bolt {
        host: String,
        port: u16,
        transport: Transport,
    },
    /// The server's root: the Query API's paths are under it.
    QueryApi(Url),
}

/// The address `uri` states, or why it is no address a store can reach a
/// Neo4j by.
pub(crate) fn address(uri: &Neo4jUri) -> Result<Address, GraphError> {
    let stated = uri.0.as_str();
    let refused = |why: &str| GraphError::Unreached(format!("neo4j uri {stated}: {why}"));
    let url = Url::parse(stated).map_err(|unparsed| refused(&unparsed.to_string()))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused(
            "it holds a user or a password, where the configuration names the user and the environment holds the password",
        ));
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err(refused(
            "it has a path, a query or a fragment, where a Neo4j is named by its host and port alone",
        ));
    }
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| refused("it names no host"))?;
    let bolt = |transport| Address::Bolt {
        host: host.to_owned(),
        port: url.port().unwrap_or(BOLT_PORT),
        transport,
    };
    match url.scheme() {
        "bolt" => Ok(bolt(Transport::Plain)),
        "bolt+s" => Ok(bolt(Transport::Tls)),
        "http" | "https" => {
            let mut root = url.clone();
            root.set_path("/");
            Ok(Address::QueryApi(root))
        }
        other => Err(refused(&format!(
            "{other}:// is no scheme of a Neo4j: bolt, bolt+s, http and https are"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use reqwest::Url;
    use xynolog::types::Neo4jUri;
    use xynolog_bolt::server::Transport;

    use super::{Address, address};

    fn of(uri: &str) -> Address {
        address(&Neo4jUri(uri.to_owned())).expect("an address")
    }

    fn refused(uri: &str) -> String {
        address(&Neo4jUri(uri.to_owned()))
            .expect_err("refused")
            .to_string()
    }

    fn bolt(host: &str, port: u16, transport: Transport) -> Address {
        Address::Bolt {
            host: host.to_owned(),
            port,
            transport,
        }
    }

    fn query_api(root: &str) -> Address {
        Address::QueryApi(Url::parse(root).expect("a root"))
    }

    #[test]
    fn the_scheme_picks_the_connection_and_a_port_stated_is_kept() {
        assert_eq!(
            of("bolt://neo4j:7688"),
            bolt("neo4j", 7688, Transport::Plain)
        );
        assert_eq!(
            of("bolt+s://graph.example.org:7689"),
            bolt("graph.example.org", 7689, Transport::Tls)
        );
        assert_eq!(of("http://neo4j:7474"), query_api("http://neo4j:7474/"));
        assert_eq!(
            of("https://graph.example.org:8443/"),
            query_api("https://graph.example.org:8443/")
        );
    }

    #[test]
    fn an_address_without_a_port_takes_the_one_the_launcher_probes() {
        assert_eq!(of("bolt://neo4j"), bolt("neo4j", 7687, Transport::Plain));
        assert_eq!(of("bolt+s://neo4j"), bolt("neo4j", 7687, Transport::Tls));
        let Address::QueryApi(plain) = of("http://neo4j") else {
            panic!("the Query API");
        };
        assert_eq!(plain.port_or_known_default(), Some(80));
        let Address::QueryApi(secure) = of("https://neo4j") else {
            panic!("the Query API");
        };
        assert_eq!(secure.port_or_known_default(), Some(443));
    }

    #[test]
    fn an_address_that_is_more_than_a_server_is_refused_and_named() {
        for (uri, said) in [
            ("bolt://neo4j:secret@neo4j:7687", "a user or a password"),
            ("http://neo4j@neo4j:7474", "a user or a password"),
            (
                "http://neo4j:7474/db/neo4j",
                "a path, a query or a fragment",
            ),
            (
                "bolt://neo4j:7687?routing=yes",
                "a path, a query or a fragment",
            ),
            (
                "bolt+ssc://neo4j:7687",
                "bolt+ssc:// is no scheme of a Neo4j",
            ),
            ("neo4j://neo4j:7687", "neo4j:// is no scheme of a Neo4j"),
        ] {
            let refusal = refused(uri);
            assert!(
                refusal.starts_with(&format!("neo4j uri {uri}: ")) && refusal.contains(said),
                "{uri}: {refusal}"
            );
        }
    }
}
