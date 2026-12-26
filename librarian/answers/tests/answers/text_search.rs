//! What no case of the search table states.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use xynolog::types::{MatchResourcesRequest, MatchResourcesResult};
use xynolog_graph::store::{GraphDatabase, ResourceListing, ResourceQuery};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_librarian_answers::reads::SearchSource;
use xynolog_librarian_answers::searching::Sources;
use xynolog_librarian_answers::text_search::{Unsearched, answer, search_resources, with_previews};
use xynolog_logging::testing::logging;
use xynolog_service::content::Content;
use xynolog_vectors::store::{EmbeddingChunk, VectorSearchResult, VectorStore};
use xynolog_vectors_drivers::memory::MemoryVectorStore;

use crate::doubles::{
    ADA, ById, Counted, Embedding, Graph, HeldProfiles, HeldRecord, Index, IndexFailure, Served,
    described, hit, id,
};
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
        &Counted::default(),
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
async fn a_message_is_found_as_any_resource_and_says_that_it_is_one_from_the_graph_and_from_its_view()
 {
    logging();
    let message = described("res-rock", json!({"madeAs": "message"}));
    let listing = |resources: Vec<_>| ResourceListing {
        total: resources.len(),
        resources,
    };
    for by_name in [listing(vec![message.clone()]), listing(Vec::new())] {
        let graph = Graph {
            by_name: Some(Ok(by_name)),
            by_id: BTreeMap::from([(message.id.clone(), ById::HoldsNone)]),
            ..Graph::default()
        };
        let index = Index {
            answer: Some(Ok(vec![hit("res-rock", 0.75, "the rock")])),
            ..Index::default()
        };

        let page = search_resources(
            &request("the rock", None),
            &graph,
            &HeldRecord::of([(message.clone(), 1)]),
            &index,
            &Embedding::of(Some(vec![1.0])),
            &Counted::default(),
            0.5,
        )
        .await
        .expect("the search is answered");

        let [found] = page.resources.as_slice() else {
            panic!("one resource is found: {:?}", page.resources);
        };
        assert_eq!(wire(found)["madeAs"], "message", "{:?}", page.match_kind);
    }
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
        &Counted::default(),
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
            &Counted::default(),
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
                &Counted::default(),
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
        &Counted::default(),
        0.5,
    )
    .await;

    assert!(matches!(failed, Err(Unsearched::Index(_))), "{failed:?}");
}

/// A search for `a war leader`, which no resource's name answers, of an index
/// that answers `hits`, to a floor of 0.5.
/// Beside what is found is what the search is counted as having gone without.
async fn by_meaning(hits: Option<Vec<VectorSearchResult>>) -> (Vec<String>, Vec<SearchSource>) {
    let degraded = Counted::default();
    let rock = described("res-rock", json!({}));
    let nothing = ResourceListing {
        resources: Vec::new(),
        total: 0,
    };
    let graph = Graph {
        by_name: Some(Ok(nothing)),
        by_id: BTreeMap::from([(rock.id.clone(), ById::HoldsNone)]),
        ..Graph::default()
    };
    let index = Index {
        answer: Some(hits.ok_or(IndexFailure::Unreached)),
        ..Index::default()
    };
    let page = search_resources(
        &request("a war leader", None),
        &graph,
        &HeldRecord::of([(rock, 1)]),
        &index,
        &Embedding::of(Some(vec![1.0])),
        &degraded,
        0.5,
    )
    .await
    .expect("the search is answered");
    let found = page
        .resources
        .iter()
        .map(|resource| resource.id.to_string())
        .collect();
    (found, degraded.all())
}

#[tokio::test]
async fn a_search_by_meaning_keeps_what_scores_the_floor_and_reads_it_from_its_view() {
    logging();
    let found = by_meaning(Some(vec![
        hit("res-rock", 0.75, "the rock"),
        hit("res-rock", 0.625, "the rock again"),
        hit("res-fort", 0.25, "the fort"),
    ]));
    assert_eq!(found.await, (vec!["res-rock".to_owned()], Vec::new()));
    assert_eq!(by_meaning(Some(Vec::new())).await, (Vec::new(), Vec::new()));
}

#[tokio::test]
async fn an_index_that_fails_is_a_search_by_meaning_that_found_nothing() {
    logging();
    assert_eq!(
        by_meaning(None).await,
        (Vec::new(), vec![SearchSource::Vectors])
    );
}

#[tokio::test]
async fn a_preview_is_decoded_as_it_was_served_and_cut_by_code_points() {
    let stored = |media_type: &str| json!({"representations": [{"rel": "display", "mediaType": media_type, "storageUri": "file://a", "checksum": "sha256:1"}]});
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

#[tokio::test]
async fn a_resource_whose_text_cannot_be_read_has_no_preview_and_the_others_have_theirs() {
    logging();
    let world = listing(vec!["res-lost", "res-hawk"], 2);

    let reply = world
        .answers(&request("hawk", None))
        .await
        .expect("the search answers");

    let said = wire(&reply.response);
    let found = said["resources"].as_array().expect("a page of resources");
    let previews: Vec<(&Value, Option<&Value>)> = found
        .iter()
        .map(|resource| (&resource["@id"], resource.get("content")))
        .collect();
    assert_eq!(
        previews,
        [
            (&json!("res-lost"), None),
            (
                &json!("res-hawk"),
                Some(&json!("Black Hawk was a Sauk leader."))
            ),
        ]
    );
}

/// What a whole search is handed, Ada having a profile.
struct World {
    graph: Graph,
    index: Index,
    embedding: Embedding,
    content: Served,
    profiles: HeldProfiles,
}

/// A graph that lists `resources` of `total`, and an index that is asked of
/// nothing.
fn listing(resources: Vec<&str>, total: usize) -> World {
    let resources = resources
        .into_iter()
        .map(|resource| described(resource, stored()))
        .collect();
    World {
        graph: Graph {
            by_name: Some(Ok(ResourceListing { resources, total })),
            ..Graph::default()
        },
        index: Index::default(),
        embedding: Embedding::of(None),
        content: Served {
            held: BTreeMap::from([(
                id("res-hawk"),
                Content {
                    data: b"Black Hawk was a Sauk leader.".to_vec(),
                    content_type: "text/plain".to_owned(),
                },
            )]),
            ..Served::default()
        },
        profiles: HeldProfiles::of_ada(),
    }
}

/// What says where a resource's bytes are.
fn stored() -> Value {
    json!({"representations": [{"rel": "display", "mediaType": "text/plain", "storageUri": "file://a", "checksum": "sha256:1"}]})
}

impl World {
    async fn answers(
        &self,
        request: &MatchResourcesRequest,
    ) -> Result<MatchResourcesResult, Unsearched> {
        let record = HeldRecord::default();
        let sources = Sources {
            graph: &self.graph,
            record: &record,
            vectors: &self.index,
            embedding: &self.embedding,
            profiles: &self.profiles,
            degraded: &Counted::default(),
        };
        answer(request, &sources, &self.content, 0.5).await
    }
}

fn ada_named() -> Value {
    json!({"@type": "Person", "@id": ADA, "name": "Ada Lovelace"})
}

#[tokio::test]
async fn a_lexical_reply_has_previews_the_offset_and_the_limit_and_its_principals_named() {
    let world = listing(vec!["res-hawk"], 7);

    let reply = world
        .answers(&request(" hawk ", None))
        .await
        .expect("the graph answers");

    let mut stated = wire(&described("res-hawk", stored()));
    stated["content"] = json!("Black Hawk was a Sauk leader.");
    stated["wasAttributedTo"] = ada_named();
    assert_eq!(
        wire(&reply),
        json!({"response": {"resources": [stated], "total": 7, "offset": 0, "limit": 50, "matchKind": "lexical"}})
    );
    assert_eq!(world.content.asked.all(), [id("res-hawk")]);
    assert_eq!(world.profiles.asked.all().len(), 1);
}

#[tokio::test]
async fn a_reply_states_the_offset_and_the_limit_its_request_stated() {
    let world = listing(Vec::new(), 3);
    let asked = read(
        &json!({"search": "hawk", "archived": true, "entityType": "Person", "offset": 20, "limit": 10}),
    );

    let reply = world.answers(&asked).await.expect("the graph answers");

    assert_eq!(
        wire(&reply),
        json!({"response": {"resources": [], "total": 3, "offset": 20, "limit": 10, "matchKind": "lexical"}})
    );
    let query = ResourceQuery {
        entity_types: vec!["Person".to_owned()],
        search: Some("hawk".to_owned()),
        archived: Some(true),
        offset: 20,
        limit: 10,
    };
    assert_eq!(world.graph.listed.all(), [query]);
    assert!(world.profiles.asked.all().is_empty());
}

#[tokio::test]
async fn a_semantic_reply_keeps_the_passage_reads_no_bytes_and_has_its_principals_named() {
    let mut world = listing(Vec::new(), 0);
    let hawk = described("res-hawk", stored());
    world
        .graph
        .by_id
        .insert(id("res-hawk"), ById::Holds(Box::new(hawk)));
    world.index.answer = Some(Ok(vec![hit("res-hawk", 0.75, "the passage that matched")]));
    world.embedding = Embedding::of(Some(vec![1.0]));

    let reply = world
        .answers(&request("ouranos", None))
        .await
        .expect("the index answers");

    let said = wire(&reply)["response"].take();
    assert_eq!(said["matchKind"], "semantic");
    assert_eq!(said["total"], 1);
    assert_eq!(said["resources"][0]["content"], "the passage that matched");
    assert_eq!(said["resources"][0]["wasAttributedTo"], ada_named());
    assert!(world.content.asked.all().is_empty());
}

#[tokio::test]
async fn a_reply_is_sent_as_it_is_where_the_profiles_cannot_be_read() {
    let mut world = listing(vec!["res-hawk"], 1);
    world.profiles.unread = Some("the Archivist did not answer");

    let reply = world
        .answers(&request("hawk", None))
        .await
        .expect("the graph answers");

    let said = wire(&reply)["response"]["resources"][0]["wasAttributedTo"].take();
    assert_eq!(said, json!({"@type": "Person", "@id": ADA, "name": "Ada"}));
}

#[tokio::test]
async fn a_graph_that_fails_to_list_fails_the_reply_and_no_one_is_asked_after() {
    let mut world = listing(Vec::new(), 0);
    world.graph.by_name = Some(Err("the graph is away".to_owned()));

    let failed = world.answers(&request("hawk", None)).await;

    assert!(matches!(failed, Err(Unsearched::Graph(_))), "{failed:?}");
    assert!(world.profiles.asked.all().is_empty());
}
