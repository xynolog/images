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
//!
//! A refusal names the member, `graph.uri`, and what was expected of it, and
//! never any part of what was written, which may hold a password.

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
    let refused = |why: &str| GraphError::Unreached(format!("graph.uri {why}"));
    // The parser names the kind of fault, and holds nothing of what it read.
    let url = Url::parse(&uri.0)
        .map_err(|fault| refused(&format!("is no address of a server: {fault}")))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refused(
            "holds a user or a password, where the configuration names the user and the environment holds the password",
        ));
    }
    if !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return Err(refused(
            "has a path, a query or a fragment, where a Neo4j is named by its scheme, its host and its port alone",
        ));
    }
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(|| refused("names no host"))?;
    // The brackets round an IPv6 address are a URL's, and no part of it.
    let dialled = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let bolt = |transport| Address::Bolt {
        host: dialled.to_owned(),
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
        _ => Err(refused(
            "has a scheme that is none of a Neo4j's: bolt, bolt+s, http and https are",
        )),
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
    fn a_server_named_by_its_ipv6_address_is_dialled_at_the_address_without_a_urls_brackets() {
        assert_eq!(of("bolt://[::1]:7688"), bolt("::1", 7688, Transport::Plain));
        assert_eq!(
            of("bolt+s://[2001:db8::7]"),
            bolt("2001:db8::7", 7687, Transport::Tls)
        );
        assert_eq!(of("http://[::1]:7474"), query_api("http://[::1]:7474/"));
    }

    #[test]
    fn an_address_that_is_more_than_a_server_is_refused_by_what_was_expected() {
        let signs_in = "graph.uri holds a user or a password, where the configuration names the user and the environment holds the password";
        let more = "graph.uri has a path, a query or a fragment, where a Neo4j is named by its scheme, its host and its port alone";
        let scheme =
            "graph.uri has a scheme that is none of a Neo4j's: bolt, bolt+s, http and https are";
        for (uri, said) in [
            ("bolt://ada:hunter2@graphbox:7687", signs_in),
            ("http://hunter2@graphbox:7474", signs_in),
            ("bolt+ssc://ada:hunter2@graphbox:7687", signs_in),
            ("http://graphbox:7474/db/hunter2", more),
            ("bolt://graphbox:7687?password=hunter2", more),
            ("bolt://graphbox:7687#hunter2", more),
            // A password no URL can hold as it is: the rest of it is read as a fragment.
            ("bolt://ada:12#hunter2@graphbox:7687", more),
            ("bolt+ssc://graphbox:7687", scheme),
            ("hunter2://graphbox:7687", scheme),
            ("bolt:///", "graph.uri names no host"),
        ] {
            assert_eq!(refused(uri), said, "{uri}");
        }
    }

    #[test]
    fn an_address_that_cannot_be_read_is_refused_by_its_kind_of_fault_and_nothing_it_holds() {
        for (uri, fault) in [
            ("hunter2", "relative URL without a base"),
            ("http://ada:hunter2@", "empty host"),
            ("bolt://ada:hunter2@graphbox:bolt", "invalid port number"),
            ("bolt://ada:hunter/2@graphbox:7687", "invalid port number"),
            ("http://ada:hunter2@127.0.0.999", "invalid IPv4 address"),
            ("http://ada:hunter2@[graphbox]", "invalid IPv6 address"),
            (
                "http://ada:hunter2@graph|box",
                "invalid international domain name",
            ),
        ] {
            assert_eq!(
                refused(uri),
                format!("graph.uri is no address of a server: {fault}"),
                "{uri}"
            );
        }
    }
}
