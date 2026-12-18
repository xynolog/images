//! The store and the reader a configuration names: one case for each kind
//! of `GraphConfig`, and for each kind this build was made without.
//!
//! Every configuration is read from JSON, as a service reads its document.

use serde_json::{Value, json};
use xynolog::read_as;
use xynolog::types::{GraphConfig, ResourceDescriptor};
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
    let Ok(store @ GraphStoreDriver::Memory(_)) = create_graph_database(&memory()) else {
        panic!("the kind memory made no store in memory");
    };
    store.connect().await.expect("connected");
    let stored = store.create_resource(&resource()).await.expect("stored");
    let read = store.get_resource(&stored.id).await.expect("read");
    assert_eq!(read.map(|read| read.id), Some(stored.id));
}

#[tokio::test]
async fn the_kind_memory_makes_a_reader_of_a_graph_of_its_own_that_nothing_writes_to() {
    let store = create_graph_database(&memory()).expect("a store in memory");
    store.connect().await.expect("connected");
    let stored = store.create_resource(&resource()).await.expect("stored");
    let reader = create_graph_reader(&memory()).expect("a reader in memory");
    reader.connect().await.expect("connected");
    assert_eq!(reader.get_resource(&stored.id).await.expect("read"), None);
    let listing = reader.list_resources(&everything()).await.expect("listed");
    assert_eq!((listing.resources.len(), listing.total), (0, 0));
}

#[test]
fn a_neo4j_graph_is_refused_by_the_feature_this_build_was_made_without() {
    let neo4j = config(json!({
        "type": "neo4j",
        "uri": "bolt://neo4j:7687",
        "username": "neo4j",
        "passwordEnv": "NEO4J_PASSWORD",
        "database": "neo4j",
    }));
    for said in [
        refused(create_graph_database(&neo4j)),
        refused(create_graph_reader(&neo4j)),
    ] {
        assert!(said.contains("`neo4j`"), "{said}");
    }
}

#[test]
fn a_janusgraph_graph_is_refused_by_the_feature_this_build_was_made_without() {
    let janusgraph = config(json!({"type": "janusgraph", "host": "janusgraph", "port": 8182}));
    for said in [
        refused(create_graph_database(&janusgraph)),
        refused(create_graph_reader(&janusgraph)),
    ] {
        assert!(said.contains("`janusgraph`"), "{said}");
    }
}
