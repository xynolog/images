//! What the Qdrant store and the Qdrant reader ask a Qdrant, held offline against a stand-in that
//! keeps every request: the names of a knowledge base's collections as the
//! token table and the payload table state them, the collections it makes
//! and the payload members it indexes as the payload table's `collections`
//! states them, the points it writes as the payload table's stored cases
//! state them, the token every request presents, that an index whose two
//! searched collections state different stamps, or one states none, states
//! none, and that a reader makes nothing.
//!
//! What a Qdrant then does with those requests (what it keeps, what it
//! answers, what a token is allowed) is held against a real one by
//! `examples/qdrant_live.rs`, which `make test-qdrant-live` runs, in CI's
//! `qdrant-live` job.

#![cfg(feature = "qdrant")]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use xynolog::protocol_data::{
    VectorsPayloadCasesCasesItem as PayloadCase, VectorsPayloadCasesMotivation,
    vectors_payload_cases, vectors_token_cases,
};
use xynolog::types::{AnnotationId, KbDid, Motivation, ResourceId};
use xynolog_vectors::store::{
    AnnotationPayload, Declined, Dimensions, EmbeddingChunk, SearchOptions, StoreError,
    VectorReader, VectorStore,
};
use xynolog_vectors_drivers::qdrant::{
    CollectionNames, QdrantVectorReader, QdrantVectorStore, collection_names,
};

/// The token the stand-in takes.
const TOKEN: &str = "a-token";

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

fn kb(did: &str) -> KbDid {
    KbDid::new(did).expect("the tables name knowledge bases by their DIDs")
}

fn resource(id: &str) -> ResourceId {
    ResourceId::new(id).expect("a resource's id")
}

fn motivation(stated: VectorsPayloadCasesMotivation) -> Motivation {
    serde_json::from_value(json!(stated.as_str())).expect("the table's motivations are the SDK's")
}

/// How wide the provider's vectors are, as a store is told it.
fn answering(width: usize) -> Dimensions {
    Arc::new(move || Box::pin(async move { Ok(width) }))
}

/// One request, as it arrived.
#[derive(Debug, Clone)]
struct Asked {
    method: Method,
    path: String,
    headers: HeaderMap,
    body: Value,
}

/// A Qdrant, played: it keeps every request, and answers each with a
/// success of every shape the store reads one in. A collection is there
/// once it was made, and states the metadata it was made with. Asked
/// anything of one that is not there, it answers 404, as a Qdrant does. A request
/// that does not carry `TOKEN` in its `api-key` header is answered 401, as a
/// Qdrant run with an API key answers one that carries neither the key nor
/// a token.
#[derive(Debug, Clone, Default)]
struct Played {
    asked: Arc<Mutex<Vec<Asked>>>,
    made: Arc<Mutex<BTreeMap<String, Value>>>,
}

impl Played {
    async fn listening() -> (Played, u16) {
        let played = Played::default();
        let app = Router::new().fallback(answer).with_state(played.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port of this machine");
        let port = listener.local_addr().expect("its address").port();
        tokio::spawn(async move { axum::serve(listener, app).await });
        (played, port)
    }

    fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("the stand-in's requests").clone()
    }

    /// The bodies of the requests made with `method` at `path`, in order.
    fn bodies(&self, method: Method, path: &str) -> Vec<Value> {
        self.asked()
            .into_iter()
            .filter(|asked| asked.method == method && asked.path == path)
            .map(|asked| asked.body)
            .collect()
    }
}

async fn answer(
    State(played): State<Played>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_owned();
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).expect("every body the store sends is JSON")
    };
    played
        .asked
        .lock()
        .expect("the stand-in's requests")
        .push(Asked {
            method: method.clone(),
            path: path.clone(),
            headers: headers.clone(),
            body: body.clone(),
        });
    if headers.get("api-key").and_then(|key| key.to_str().ok()) != Some(TOKEN) {
        // As a Qdrant says it: in plain text, and in no envelope.
        let refused = "Must provide an API key or an Authorization bearer token";
        return (StatusCode::UNAUTHORIZED, refused).into_response();
    }
    let segments: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let not_there = |name: &str| {
        let gone =
            json!({"status": {"error": format!("Not found: Collection `{name}` doesn't exist!")}});
        (StatusCode::NOT_FOUND, axum::Json(gone)).into_response()
    };
    let answered = match (&method, segments.as_slice()) {
        (&Method::GET, ["collections", name]) => {
            let made = played.made.lock().expect("the collections made");
            match made.get(*name) {
                Some(metadata) => json!({"config": {"metadata": metadata}}),
                None => return not_there(name),
            }
        }
        (&Method::PUT, ["collections", name]) => {
            let metadata = body.get("metadata").cloned().unwrap_or(Value::Null);
            let mut made = played.made.lock().expect("the collections made");
            made.insert((*name).to_owned(), metadata);
            json!(true)
        }
        (&Method::DELETE, ["collections", name]) => {
            played
                .made
                .lock()
                .expect("the collections made")
                .remove(*name);
            json!(true)
        }
        (_, ["collections", name, _, ..])
            if !played
                .made
                .lock()
                .expect("the collections made")
                .contains_key(*name) =>
        {
            return not_there(name);
        }
        _ => json!({
            "status": "completed",
            "operation_id": 1,
            "collections": [],
            "points": [],
            "groups": [],
            "count": 0,
            "next_page_offset": null,
        }),
    };
    axum::Json(json!({"result": answered, "status": "ok", "time": 0.0})).into_response()
}

fn tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

async fn connected(port: u16, of: &KbDid, width: usize) -> QdrantVectorStore {
    tls();
    QdrantVectorStore::connect("127.0.0.1", port, of, TOKEN, answering(width))
        .await
        .expect("the stand-in is reached")
}

async fn reading(port: u16, of: &KbDid) -> QdrantVectorReader {
    tls();
    QdrantVectorReader::connect("127.0.0.1", port, of, TOKEN)
        .await
        .expect("the stand-in is reached")
}

fn in_order(names: &CollectionNames) -> [String; 3] {
    [
        names.resources.clone(),
        names.annotations.clone(),
        names.declined.clone(),
    ]
}

#[test]
fn the_librarians_token_reads_exactly_the_collections_the_store_keeps() {
    let table = vectors_token_cases(&protocol()).expect("the token table reads as its type");
    assert!(!table.cases.is_empty(), "a table of no cases holds nothing");
    for case in table.cases {
        let readable: Vec<String> = case
            .claims
            .librarian
            .access
            .iter()
            .map(|access| access.collection.clone())
            .collect();
        assert_eq!(
            readable,
            in_order(&collection_names(&kb(&case.kb))),
            "{}",
            case.why
        );
    }
}

#[test]
fn a_knowledge_bases_collections_are_named_as_the_payload_table_states() {
    let table = vectors_payload_cases(&protocol()).expect("the payload table reads as its type");
    let mut named = 0;
    for case in table.cases {
        match case {
            PayloadCase::CollectionsNamed(case) => {
                named += 1;
                let names = case.collections_named.names;
                let stated = [names.resources, names.annotations, names.declined];
                let of = kb(&case.collections_named.kb);
                assert_eq!(in_order(&collection_names(&of)), stated, "{}", case.why);
            }
            PayloadCase::ResourceStored(_)
            | PayloadCase::AnnotationStored(_)
            | PayloadCase::DeclineStored(_)
            | PayloadCase::StampRead(_)
            | PayloadCase::AnnotationStampRead(_)
            | PayloadCase::ResultRead(_) => {}
        }
    }
    assert!(named > 0, "the table names no knowledge base's collections");
}

#[tokio::test]
async fn connecting_makes_each_collection_and_index_the_payload_table_states() {
    let (played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    let _store = connected(port, &of, 3).await;
    let names = collection_names(&of);
    let table = vectors_payload_cases(&protocol()).expect("the payload table reads as its type");
    let stated = serde_json::to_value(&table.collections).expect("the collections write as JSON");
    for (word, name) in [
        ("resources", &names.resources),
        ("annotations", &names.annotations),
        ("declined", &names.declined),
    ] {
        let kind = &stated[word];
        // A collection of the provider's vectors is as wide as the provider says; the table states the others' size.
        let size = kind.get("size").cloned().unwrap_or(json!(3));
        let made = json!({"vectors": {"size": size, "distance": kind["distance"]}});
        let path = format!("/collections/{name}");
        assert_eq!(played.bodies(Method::PUT, &path), [made], "{word}");
        let indexed: BTreeMap<String, Value> = played
            .bodies(Method::PUT, &format!("{path}/index"))
            .into_iter()
            .map(|body| {
                let member = body["field_name"].as_str().expect("a member").to_owned();
                (member, body["field_schema"].clone())
            })
            .collect();
        let indexes: BTreeMap<String, Value> = kind["indexes"]
            .as_object()
            .expect("a kind states its indexes")
            .iter()
            .map(|(member, schema)| (member.clone(), schema.clone()))
            .collect();
        assert_eq!(indexed, indexes, "{word}");
    }
}

#[tokio::test]
async fn connecting_to_collections_that_are_there_asks_nobody_how_wide_a_vector_is() {
    let (_played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    // The first store made them.
    connected(port, &of, 3).await;
    let never_asked: Dimensions = Arc::new(|| {
        Box::pin(async { panic!("a store whose collections are there asks nobody their width") })
    });
    QdrantVectorStore::connect("127.0.0.1", port, &of, TOKEN, never_asked)
        .await
        .expect("the stand-in is reached");
}

#[tokio::test]
async fn an_index_whose_two_searched_collections_state_different_stamps_states_none() {
    let stamp: BTreeMap<String, Value> = BTreeMap::from([("model".to_owned(), json!("a-model"))]);
    let another = json!({"stamp": {"model": "another-model"}});
    let of = kb("did:web:example.org:test-kb");
    let names = collection_names(&of);
    for (collection, stated) in [
        (&names.annotations, another.clone()),
        (&names.resources, another),
        (&names.annotations, Value::Null),
        (&names.resources, Value::Null),
    ] {
        let (played, port) = Played::listening().await;
        let store = connected(port, &of, 3).await;
        store.make_anew(&stamp).await.expect("made anew");
        assert_eq!(
            store.index_stamp().await.expect("the stamp is read"),
            Some(stamp.clone()),
            "both collections state the stamp they were made with"
        );
        played
            .made
            .lock()
            .expect("the collections made")
            .insert(collection.clone(), stated.clone());
        assert_eq!(
            store.index_stamp().await.expect("the stamp is read"),
            None,
            "{collection} states {stated}"
        );
    }
}

#[tokio::test]
async fn each_point_is_written_under_its_id_with_exactly_its_payload_as_the_payload_table_states() {
    let table = vectors_payload_cases(&protocol()).expect("the payload table reads as its type");
    let mut stored = BTreeSet::new();
    for case in table.cases {
        let (played, port) = Played::listening().await;
        let of = kb("did:web:example.org:test-kb");
        let names = collection_names(&of);
        match case {
            PayloadCase::ResourceStored(case) => {
                stored.insert("resourceStored");
                let given = case.resource_stored;
                let width = given.chunks[0].embedding.len();
                let store = connected(port, &of, width).await;
                let chunks: Vec<EmbeddingChunk> = given
                    .chunks
                    .iter()
                    .map(|chunk| EmbeddingChunk {
                        chunk_index: u32::try_from(chunk.index).expect("a chunk's index"),
                        text: chunk.text.clone(),
                        embedding: chunk.embedding.clone(),
                    })
                    .collect();
                store
                    .upsert_resource_vectors(
                        &resource(&given.resource_id),
                        &chunks,
                        &given.content_checksum,
                        &given.media_type,
                        &given.entity_types,
                        given.machine_read == Some(true),
                    )
                    .await
                    .expect("the put is written");
                let points: Vec<Value> = given
                    .chunks
                    .iter()
                    .zip(&given.points)
                    .map(|(chunk, point)| {
                        json!({"id": point.qdrant_id, "vector": chunk.embedding, "payload": point.payload})
                    })
                    .collect();
                let path = format!("/collections/{}/points", names.resources);
                let written = played.bodies(Method::PUT, &path);
                assert_eq!(written, [json!({"points": points})], "{}", case.why);
            }
            PayloadCase::AnnotationStored(case) => {
                stored.insert("annotationStored");
                let given = case.annotation_stored;
                let store = connected(port, &of, given.embedding.len()).await;
                let annotated = AnnotationPayload {
                    annotation_id: AnnotationId::new(&given.annotation_id).expect("an id"),
                    resource_id: resource(&given.resource_id),
                    motivation: motivation(given.motivation),
                    entity_types: given.entity_types.clone(),
                    exact_text: given.text.clone(),
                    machine_read: given.machine_read == Some(true),
                };
                store
                    .upsert_annotation_vector(&given.embedding, &annotated)
                    .await
                    .expect("the put is written");
                let point = json!({
                    "id": given.point.qdrant_id,
                    "vector": given.embedding,
                    "payload": given.point.payload,
                });
                let path = format!("/collections/{}/points", names.annotations);
                let written = played.bodies(Method::PUT, &path);
                assert_eq!(written, [json!({"points": [point]})], "{}", case.why);
            }
            PayloadCase::DeclineStored(case) => {
                stored.insert("declineStored");
                let given = case.decline_stored;
                let store = connected(port, &of, 2).await;
                let declined = Declined {
                    content_checksum: given.content_checksum.clone(),
                    media_type: given.media_type.clone(),
                    reason: given.reason.clone(),
                };
                store
                    .decline_resource(&resource(&given.resource_id), &declined)
                    .await
                    .expect("the decline is written");
                // Kept under its resource's id, with the vector of one 0 that says nothing.
                let point = json!({
                    "id": given.point.qdrant_id,
                    "vector": [0.0],
                    "payload": given.point.payload,
                });
                let path = format!("/collections/{}/points", names.declined);
                let written = played.bodies(Method::PUT, &path);
                assert_eq!(written, [json!({"points": [point]})], "{}", case.why);
            }
            PayloadCase::StampRead(_)
            | PayloadCase::AnnotationStampRead(_)
            | PayloadCase::ResultRead(_)
            | PayloadCase::CollectionsNamed(_) => {}
        }
    }
    let every = BTreeSet::from(["resourceStored", "annotationStored", "declineStored"]);
    assert_eq!(stored, every);
}

#[tokio::test]
async fn every_request_a_store_makes_presents_its_token_in_the_api_key_header_alone() {
    let (played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    let store = connected(port, &of, 2).await;
    let one = SearchOptions {
        limit: 1,
        score_threshold: None,
        filter: None,
    };
    let res = resource("res-1");
    let ann = AnnotationId::new("ann-1").expect("an id");
    let quoted = AnnotationPayload {
        annotation_id: ann.clone(),
        resource_id: res.clone(),
        motivation: Motivation::Highlighting,
        entity_types: Vec::new(),
        exact_text: "some words".into(),
        machine_read: false,
    };
    let declined = Declined {
        content_checksum: "checksum".into(),
        media_type: "image/png".into(),
        reason: "no text was read from the image".into(),
    };
    let chunk = EmbeddingChunk {
        chunk_index: 0,
        text: "a passage".into(),
        embedding: vec![1.0, 0.0],
    };
    // Every member of the store that asks the index something, each with what it takes.
    store
        .upsert_resource_vectors(&res, &[chunk], "checksum", "text/plain", &[], false)
        .await
        .expect("upsert_resource_vectors");
    store
        .update_resource_entity_types(&res, &[])
        .await
        .expect("update_resource_entity_types");
    store
        .upsert_annotation_vector(&[1.0, 0.0], &quoted)
        .await
        .expect("upsert_annotation_vector");
    store
        .update_annotation_entity_types(&ann, &[])
        .await
        .expect("update_annotation_entity_types");
    store
        .delete_resource_vectors(&res)
        .await
        .expect("delete_resource_vectors");
    store
        .delete_annotation_vector(&ann)
        .await
        .expect("delete_annotation_vector");
    store
        .delete_annotation_vectors_for_resource(&res)
        .await
        .expect("delete_annotation_vectors_for_resource");
    store
        .decline_resource(&res, &declined)
        .await
        .expect("decline_resource");
    store.make_anew(&BTreeMap::new()).await.expect("make_anew");
    store
        .search_resources(&[1.0, 0.0], &one)
        .await
        .expect("search_resources");
    store
        .search_annotations(&[1.0, 0.0], &one)
        .await
        .expect("search_annotations");
    store
        .search_by_resource(&res, &one)
        .await
        .expect("search_by_resource");
    store.count().await.expect("count");
    store
        .list_resource_stamps()
        .await
        .expect("list_resource_stamps");
    store
        .get_resource_stamp(&res)
        .await
        .expect("get_resource_stamp");
    store.get_declined(&res).await.expect("get_declined");
    store
        .list_annotation_stamps()
        .await
        .expect("list_annotation_stamps");
    store.list_declined().await.expect("list_declined");
    store.index_stamp().await.expect("index_stamp");

    let asked = played.asked();
    assert!(!asked.is_empty(), "nothing was asked");
    for each in asked {
        let presented = each
            .headers
            .get("api-key")
            .and_then(|key| key.to_str().ok());
        assert_eq!(
            presented,
            Some(TOKEN),
            "{} {} carries no token",
            each.method,
            each.path
        );
        assert!(
            !each.headers.contains_key("authorization"),
            "{} {} carries an authorization header",
            each.method,
            each.path
        );
    }
}

#[tokio::test]
async fn a_store_that_cannot_reach_its_qdrant_is_not_made() {
    tls();
    // Nothing listens on port 1 of this machine.
    let of = kb("did:web:example.org:test-kb");
    let unreached = QdrantVectorStore::connect("127.0.0.1", 1, &of, TOKEN, answering(2)).await;
    assert!(
        matches!(unreached, Err(StoreError::Unreached(_))),
        "{:?}",
        unreached.err()
    );
}

#[tokio::test]
async fn a_store_whose_token_the_qdrant_refuses_is_not_made_and_says_what_it_answered() {
    tls();
    let (_played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    let refused = QdrantVectorStore::connect("127.0.0.1", port, &of, "another-token", answering(2))
        .await
        .err()
        .expect("a refused token makes no store");
    let path = format!("/collections/{}", collection_names(&of).resources);
    assert_eq!(
        refused.to_string(),
        format!(
            "Qdrant answered 401 to GET {path}: Must provide an API key or an Authorization bearer token"
        )
    );
}

#[tokio::test]
async fn a_reader_connects_to_an_empty_qdrant_and_makes_nothing() {
    let (played, port) = Played::listening().await;
    let _reader = reading(port, &kb("did:web:example.org:test-kb")).await;
    let asked: Vec<(Method, String)> = played
        .asked()
        .into_iter()
        .map(|asked| (asked.method, asked.path))
        .collect();
    assert_eq!(asked, [(Method::GET, "/collections".to_owned())]);
    let made = played.made.lock().expect("the collections made").clone();
    assert!(made.is_empty(), "{made:?}");
}

#[tokio::test]
async fn a_read_of_a_collection_that_is_not_there_says_so_and_makes_nothing() {
    let (played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    let reader = reading(port, &of).await;
    let one = SearchOptions {
        limit: 1,
        score_threshold: None,
        filter: None,
    };
    let res = resource("res-1");
    let names = collection_names(&of);
    for (read, refused, path) in [
        (
            "search_resources",
            reader.search_resources(&[1.0, 0.0], &one).await.err(),
            format!("/collections/{}/points/query", names.resources),
        ),
        (
            "search_annotations",
            reader.search_annotations(&[1.0, 0.0], &one).await.err(),
            format!("/collections/{}/points/query", names.annotations),
        ),
        (
            "search_by_resource",
            reader.search_by_resource(&res, &one).await.err(),
            format!("/collections/{}/points/scroll", names.resources),
        ),
        (
            "get_resource_stamp",
            reader.get_resource_stamp(&res).await.err(),
            format!("/collections/{}/points/scroll", names.resources),
        ),
        (
            "get_declined",
            reader.get_declined(&res).await.err(),
            format!("/collections/{}/points/scroll", names.declined),
        ),
    ] {
        let Some(StoreError::CollectionAbsent(said)) = refused else {
            panic!("{read} of a collection that is not there: {refused:?}");
        };
        assert_eq!(
            said,
            format!(
                "Qdrant has no such collection (it answered 404 to POST {path}): no store has made it yet"
            ),
            "{read}"
        );
    }
    let made = played.made.lock().expect("the collections made").clone();
    assert!(made.is_empty(), "{made:?}");
}

#[tokio::test]
async fn every_request_a_reader_makes_presents_its_token_in_the_api_key_header_alone() {
    let (played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    connected(port, &of, 2).await;
    let before = played.asked().len();
    let reader = reading(port, &of).await;
    let one = SearchOptions {
        limit: 1,
        score_threshold: None,
        filter: None,
    };
    let res = resource("res-1");
    // Every member of the reader.
    reader
        .search_resources(&[1.0, 0.0], &one)
        .await
        .expect("search_resources");
    reader
        .search_annotations(&[1.0, 0.0], &one)
        .await
        .expect("search_annotations");
    reader
        .search_by_resource(&res, &one)
        .await
        .expect("search_by_resource");
    reader
        .get_resource_stamp(&res)
        .await
        .expect("get_resource_stamp");
    reader.get_declined(&res).await.expect("get_declined");

    let asked = played.asked().split_off(before);
    assert_eq!(asked.len(), 6, "{asked:?}");
    for each in asked {
        assert_eq!(
            each.headers
                .get("api-key")
                .and_then(|key| key.to_str().ok()),
            Some(TOKEN),
            "{} {} carries no token",
            each.method,
            each.path
        );
        assert!(
            !each.headers.contains_key("authorization"),
            "{} {} carries an authorization header",
            each.method,
            each.path
        );
    }
}

#[tokio::test]
async fn a_reader_that_cannot_reach_its_qdrant_is_not_made() {
    tls();
    // Nothing listens on port 1 of this machine.
    let of = kb("did:web:example.org:test-kb");
    let unreached = QdrantVectorReader::connect("127.0.0.1", 1, &of, TOKEN).await;
    assert!(
        matches!(unreached, Err(StoreError::Unreached(_))),
        "{:?}",
        unreached.err()
    );
}

#[tokio::test]
async fn a_reader_whose_token_the_qdrant_refuses_is_not_made_and_says_what_it_answered() {
    tls();
    let (_played, port) = Played::listening().await;
    let of = kb("did:web:example.org:test-kb");
    let refused = QdrantVectorReader::connect("127.0.0.1", port, &of, "another-token")
        .await
        .err()
        .expect("a refused token makes no reader");
    assert_eq!(
        refused.to_string(),
        "Qdrant answered 401 to GET /collections: Must provide an API key or an Authorization bearer token"
    );
}
