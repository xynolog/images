//! What no case of the search table states.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use xynolog::types::MatchResourcesRequest;
use xynolog_graph::store::{GraphDatabase, ResourceListing};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_librarian_answers::text_search::{Unsearched, search_resources, with_previews};
use xynolog_service::content::Content;
use xynolog_vectors::store::{EmbeddingChunk, VectorStore};
use xynolog_vectors_drivers::memory::MemoryVectorStore;

use crate::doubles::{Embedding, Graph, HeldRecord, Index, IndexFailure, Served, described, id};
use crate::table::{read, wire};

/// A request as a caller that does not hold it to its schema states it.
fn request(search: &str, limit: Option<u16>) -> MatchResourcesRequest {
    MatchResourcesRequest {
        limit,
        ..read(&json!({ "search": search }))
    }
}

#[tokio::test]
async fn a_text_the_graph_matches_nothing_by_is_answered_from_the_stores_by_meaning() {
    let graph = MemoryGraphDatabase::new();
    let vectors = MemoryVectorStore::new();
    for (resource, vector) in [("res-rock", [1.0, 0.0]), ("res-fort", [0.6, 0.8])] {
        let resource = described(resource, json!({}));
        graph
            .create_resource(&resource)
            .await
            .expect("the store takes a resource");
        let chunk = EmbeddingChunk {
            chunk_index: 0,
            text: format!("the passage of {}", resource.id),
            embedding: vector.to_vec(),
        };
        vectors
            .upsert_resource_vectors(
                &resource.id,
                &[chunk],
                "sha256:1",
                "text/markdown",
                &[],
                false,
            )
            .await
            .expect("the index takes a chunk");
    }

    let page = search_resources(
        &request("a war leader", None),
        &graph,
        &HeldRecord::default(),
        &vectors,
        &Embedding::of(Some(vec![1.0, 0.0])),
        0.5,
    )
    .await
    .expect("the stores answer");

    let found: Vec<(&str, &Value)> = page
        .resources
        .iter()
        .map(|resource| (resource.id.as_str(), &resource.rest["content"]))
        .collect();
    assert_eq!(
        found,
        [
            ("res-rock", &json!("the passage of res-rock")),
            ("res-fort", &json!("the passage of res-fort")),
        ]
    );
    assert_eq!(wire(&page.match_kind), "semantic");
}

#[tokio::test]
async fn a_limit_below_1_is_refused_and_no_store_is_asked() {
    let graph = Graph::default();

    let refused = search_resources(
        &request("rock", Some(0)),
        &graph,
        &HeldRecord::default(),
        &Index::default(),
        &Embedding::of(None),
        0.5,
    )
    .await
    .expect_err("the limit is too low");

    assert_eq!(refused.to_string(), "limit must be at least 1");
    assert_eq!(graph.listed.all(), []);
}

#[tokio::test]
async fn a_text_of_unicode_s_white_space_alone_finds_nothing_and_no_store_is_asked() {
    for blank in ["\u{85}", "\u{3000}\u{85}", "\t\n \u{a0}"] {
        let graph = Graph::default();
        let embedding = Embedding::of(None);

        let page = search_resources(
            &request(blank, None),
            &graph,
            &HeldRecord::default(),
            &Index::default(),
            &embedding,
            0.5,
        )
        .await
        .expect("a blank text finds nothing");

        assert_eq!((page.resources.len(), page.total), (0, 0));
        assert_eq!(wire(&page.match_kind), "lexical");
        assert_eq!(graph.listed.all(), []);
        assert_eq!(embedding.asked.all(), Vec::<String>::new());
    }
}

#[tokio::test]
async fn a_character_that_is_not_unicode_s_white_space_is_searched_for() {
    for mark in ["\u{feff}", "\u{1f}"] {
        for (text, sought) in [
            (
                format!(" {mark}hawk{mark}\u{85}"),
                format!("{mark}hawk{mark}"),
            ),
            (mark.to_owned(), mark.to_owned()),
        ] {
            let graph = Graph {
                by_name: Some(Ok(ResourceListing {
                    resources: Vec::new(),
                    total: 2,
                })),
                ..Graph::default()
            };

            search_resources(
                &request(&text, None),
                &graph,
                &HeldRecord::default(),
                &Index::default(),
                &Embedding::of(None),
                0.5,
            )
            .await
            .expect("the graph answers");

            let asked: Vec<Option<String>> = graph
                .listed
                .all()
                .into_iter()
                .map(|query| query.search)
                .collect();
            assert_eq!(asked, [Some(sought)]);
        }
    }
}

#[tokio::test]
async fn an_index_with_no_such_collection_fails_the_search() {
    let index = Index {
        answer: Some(Err(IndexFailure::CollectionAbsent)),
        ..Index::default()
    };

    let failed = search_resources(
        &request("rock", None),
        &MemoryGraphDatabase::new(),
        &HeldRecord::default(),
        &index,
        &Embedding::of(Some(vec![1.0])),
        0.5,
    )
    .await;

    assert!(matches!(failed, Err(Unsearched::Index(_))), "{failed:?}");
}

#[tokio::test]
async fn a_preview_is_decoded_as_it_was_served_and_cut_by_code_points() {
    let stored = |media_type: &str| json!({"representations": [{"mediaType": media_type, "storageUri": "file://a", "checksum": "sha256:1"}]});
    let served = |data: Vec<u8>, content_type: &str| Content {
        data,
        content_type: content_type.to_owned(),
    };
    let content = Served {
        held: BTreeMap::from([
            (
                id("res-faces"),
                served("😀".repeat(201).into_bytes(), "text/plain; charset=utf-8"),
            ),
            (
                id("res-latin"),
                served(b"caf\xe9".to_vec(), "text/plain; charset=windows-1252"),
            ),
        ]),
        ..Served::default()
    };

    let given = with_previews(
        vec![
            described("res-faces", stored("text/plain")),
            described("res-latin", stored("text/plain")),
        ],
        &content,
    )
    .await;

    let previews: Vec<&Value> = given
        .iter()
        .map(|resource| &resource.rest["content"])
        .collect();
    assert_eq!(previews, [&json!("😀".repeat(200)), &json!("café")]);
}
