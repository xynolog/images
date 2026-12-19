//! The store and the reader a configuration names: one case for each kind
//! of `GraphConfig`, and for each kind this build was made without.
//!
//! Every configuration is read from JSON, as a service reads its document.

use serde_json::{Value, json};
use xynolog::read_as;
use xynolog::types::{GraphConfig, ResourceDescriptor};
#[cfg(any(feature = "janusgraph", feature = "neo4j"))]
use xynolog_graph::store::GraphError;
use xynolog_graph::store::{GraphDatabase, GraphReader, ResourceQuery};
use xynolog_graph_drivers::factory::{
    FactoryError, GraphStoreDriver, create_graph_database, create_graph_reader,
};

fn config(stated: Value) -> GraphConfig {
    serde_json::from_value(stated).expect("a GraphConfig")
}

fn memory() -> GraphConfig {
    config(json!({"type": "memory"}))
}

fn resource() -> ResourceDescriptor {
    read_as(json!({
        "@context": "https://schema.org/",
        "@id": "res-on",
        "name": "On",
        "entityTypes": ["Person"],
        "representations": [{"mediaType": "text/plain", "checksum": "sha256:test-content", "rel": "original"}],
        "archived": false,
        "dateCreated": "2020-03-04T05:06:07.000Z",
        "wasAttributedTo": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
    }))
    .expect("a resource")
}

fn everything() -> ResourceQuery {
    ResourceQuery {
        entity_types: Vec::new(),
        search: None,
        archived: None,
        offset: 0,
        limit: 10,
    }
}

fn refused<T>(made: Result<T, FactoryError>) -> String {
    match made {
        Ok(_) => panic!("a store or a reader was made of what was to be refused"),
        Err(refused) => refused.to_string(),
    }
}

#[tokio::test]
async fn the_kind_memory_makes_a_store_in_memory_that_holds_what_it_is_handed() {
    let Ok(store @ GraphStoreDriver::Memory(_)) = create_graph_database(&memory(), None) else {
        panic!("the kind memory made no store in memory");
    };
    store.connect().await.expect("connected");
    let stored = store.create_resource(&resource()).await.expect("stored");
    let read = store.get_resource(&stored.id).await.expect("read");
    assert_eq!(read.map(|read| read.id), Some(stored.id));
}

#[tokio::test]
async fn the_kind_memory_makes_a_reader_of_a_graph_of_its_own_that_nothing_writes_to() {
    let store = create_graph_database(&memory(), None).expect("a store in memory");
    store.connect().await.expect("connected");
    let stored = store.create_resource(&resource()).await.expect("stored");
    let reader = create_graph_reader(&memory(), None).expect("a reader in memory");
    reader.connect().await.expect("connected");
    assert_eq!(reader.get_resource(&stored.id).await.expect("read"), None);
    let listing = reader.list_resources(&everything()).await.expect("listed");
    assert_eq!((listing.resources.len(), listing.total), (0, 0));
}

fn neo4j(uri: &str) -> GraphConfig {
    config(json!({
        "type": "neo4j",
        "uri": uri,
        "username": "neo4j",
        "passwordEnv": "NEO4J_PASSWORD",
        "database": "neo4j",
    }))
}

#[cfg(not(feature = "neo4j"))]
#[test]
fn a_neo4j_graph_is_refused_by_the_feature_this_build_was_made_without() {
    let neo4j = neo4j("bolt://neo4j:7687");
    for said in [
        refused(create_graph_database(&neo4j, Some("secret"))),
        refused(create_graph_reader(&neo4j, Some("secret"))),
    ] {
        assert!(said.contains("`neo4j`"), "{said}");
    }
}

/// Nothing listens on port 1 of the loopback, so a connection to it is
/// refused at once.
#[cfg(feature = "neo4j")]
const NOTHING_THERE: [&str; 2] = ["bolt://127.0.0.1:1", "http://127.0.0.1:1"];

#[cfg(feature = "neo4j")]
#[tokio::test]
async fn a_neo4j_graph_is_made_without_dialling_and_reached_when_it_is_connected() {
    // reqwest's TLS takes the process's provider, which a binary installs.
    let _ = rustls::crypto::ring::default_provider().install_default();
    for uri in NOTHING_THERE {
        let Ok(store @ GraphStoreDriver::Neo4j(_)) =
            create_graph_database(&neo4j(uri), Some("secret"))
        else {
            panic!("{uri}: the kind neo4j made no Neo4j store");
        };
        let reader = create_graph_reader(&neo4j(uri), Some("secret")).expect("a Neo4j reader");
        for unreached in [store.connect().await, reader.connect().await] {
            let Err(GraphError::Unreached(said)) = unreached else {
                panic!("{uri}: connecting to nothing answered {unreached:?}");
            };
            assert!(!said.is_empty(), "{uri}");
        }
    }
}

#[cfg(feature = "neo4j")]
#[test]
fn a_neo4j_graph_without_a_password_is_refused() {
    let neo4j = neo4j("bolt://neo4j:7687");
    for password in [None, Some("")] {
        for said in [
            refused(create_graph_database(&neo4j, password)),
            refused(create_graph_reader(&neo4j, password)),
        ] {
            assert_eq!(said, "a password is required for the neo4j store");
        }
    }
}

#[cfg(feature = "neo4j")]
#[test]
fn a_neo4j_uri_that_holds_a_password_is_refused_by_its_member_and_the_password_is_not_said() {
    let neo4j = neo4j("bolt://ada:hunter2@graphbox:7687");
    for said in [
        refused(create_graph_database(&neo4j, Some("secret"))),
        refused(create_graph_reader(&neo4j, Some("secret"))),
    ] {
        assert!(
            said.starts_with("graph.uri holds a user or a password"),
            "{said}"
        );
        for written in ["ada", "hunter2", "graphbox", "bolt", "7687"] {
            assert!(!said.contains(written), "{written}: {said}");
        }
    }
}

fn janusgraph(host: &str, port: u16) -> GraphConfig {
    config(json!({"type": "janusgraph", "host": host, "port": port}))
}

#[cfg(feature = "janusgraph")]
#[tokio::test]
async fn a_janusgraph_graph_is_made_without_dialling_and_reached_when_it_is_connected() {
    // reqwest's TLS, where the neo4j feature links it, takes the process's
    // provider, which a binary installs.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let nothing_there = janusgraph("127.0.0.1", 1);
    let Ok(store @ GraphStoreDriver::JanusGraph(_)) = create_graph_database(&nothing_there, None)
    else {
        panic!("the kind janusgraph made no JanusGraph store");
    };
    let reader = create_graph_reader(&nothing_there, None).expect("a JanusGraph reader");
    for unreached in [store.connect().await, reader.connect().await] {
        let Err(GraphError::Unreached(said)) = unreached else {
            panic!("connecting to nothing answered {unreached:?}");
        };
        assert!(
            said.starts_with("JanusGraph at http://127.0.0.1:1/gremlin could not be reached"),
            "{said}"
        );
    }
}

#[cfg(feature = "janusgraph")]
#[test]
fn a_janusgraph_host_that_is_no_host_is_refused_by_its_member_and_not_said() {
    let nowhere = janusgraph("hunter2@graphbox", 8182);
    for said in [
        refused(create_graph_database(&nowhere, None)),
        refused(create_graph_reader(&nowhere, None)),
    ] {
        assert_eq!(said, "graph.host is no host's name or address");
    }
}

#[cfg(feature = "janusgraph")]
#[test]
fn a_janusgraph_host_that_holds_a_port_is_refused_by_its_member_and_not_said() {
    let with_a_port = janusgraph("graphbox:9999", 8182);
    for said in [
        refused(create_graph_database(&with_a_port, None)),
        refused(create_graph_reader(&with_a_port, None)),
    ] {
        assert!(said.starts_with("graph.host holds a colon"), "{said}");
        for written in ["graphbox", "9999"] {
            assert!(!said.contains(written), "{written}: {said}");
        }
    }
}

#[cfg(not(feature = "janusgraph"))]
#[test]
fn a_janusgraph_graph_is_refused_by_the_feature_this_build_was_made_without() {
    let janusgraph = janusgraph("janusgraph", 8182);
    for said in [
        refused(create_graph_database(&janusgraph, None)),
        refused(create_graph_reader(&janusgraph, None)),
    ] {
        assert!(said.contains("`janusgraph`"), "{said}");
    }
}
