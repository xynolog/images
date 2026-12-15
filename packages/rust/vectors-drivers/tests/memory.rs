//! The in-memory store, held to the contract every store is, and to what is
//! its own.
//!
//! Its own is what the tables leave to each store, and what a store with no
//! database under it says for itself: a point that scores exactly its
//! threshold, a limit of 0, points that score the same, a vector of zeros,
//! vectors of two widths, two chunks of one index, and a search by a
//! resource's own vectors that compares with every point.

mod store_contract;

use xynolog::types::ResourceId;
use xynolog_vectors::store::{
    EmbeddingChunk, SearchOptions, StoreError, VectorReader, VectorSearchResult, VectorStore,
};
use xynolog_vectors_drivers::memory::MemoryVectorStore;

#[tokio::test]
async fn the_memory_store_answers_every_case_of_both_tables() {
    // It makes no collection, and so is told no width: it holds vectors as wide as it is handed.
    store_contract::hold_every_case(|_width| async { MemoryVectorStore::new() }).await;
}

fn resource(id: &str) -> ResourceId {
    ResourceId::new(id).expect("a resource's id")
}

fn options(limit: usize) -> SearchOptions {
    SearchOptions {
        limit,
        score_threshold: None,
        filter: None,
    }
}

/// Give a resource one chunk for each of `embeddings`, in their order.
/// Chunk 2 of `res-a` says `res-a 2`.
async fn put(store: &MemoryVectorStore, id: &str, embeddings: &[&[f64]]) {
    let chunks: Vec<EmbeddingChunk> = embeddings
        .iter()
        .enumerate()
        .map(|(at, embedding)| EmbeddingChunk {
            chunk_index: u32::try_from(at).expect("a chunk's index"),
            text: format!("{id} {at}"),
            embedding: embedding.to_vec(),
        })
        .collect();
    let checksum = format!("checksum-of-{id}");
    store
        .upsert_resource_vectors(&resource(id), &chunks, &checksum, "text/plain", &[], false)
        .await
        .expect("the put is written");
}

/// The resource of each result, in the results' order.
fn resources(found: &[VectorSearchResult]) -> Vec<&str> {
    found.iter().map(|each| each.resource_id.as_str()).collect()
}

#[tokio::test]
async fn a_point_that_scores_exactly_the_threshold_is_answered() {
    // The store table has no score equal to its threshold: whether such a point is answered is each store's to say.
    let store = MemoryVectorStore::new();
    put(&store, "ahead", &[&[1.0, 0.0]]).await;
    put(&store, "across", &[&[0.0, 1.0]]).await;
    put(&store, "behind", &[&[-1.0, 0.0]]).await;
    let at_least_0 = SearchOptions {
        score_threshold: Some(0.0),
        ..options(5)
    };
    let found = store
        .search_resources(&[1.0, 0.0], &at_least_0)
        .await
        .expect("answered");
    assert_eq!(resources(&found), ["ahead", "across"]);
    let scores: Vec<f64> = found.iter().map(|each| each.score).collect();
    assert_eq!(scores, [1.0, 0.0]);
}

#[tokio::test]
async fn a_limit_of_0_answers_nothing() {
    // No case of the store table has such a limit either.
    let store = MemoryVectorStore::new();
    put(&store, "res-a", &[&[1.0, 0.0]]).await;
    put(&store, "res-b", &[&[1.0, 1.0]]).await;
    let none = options(0);
    let found = store
        .search_resources(&[1.0, 0.0], &none)
        .await
        .expect("answered");
    assert!(found.is_empty());
    let alike = store
        .search_by_resource(&resource("res-a"), &none)
        .await
        .expect("answered");
    assert!(alike.is_empty());
}

#[tokio::test]
async fn points_that_score_the_same_are_answered_in_the_order_they_were_written() {
    let store = MemoryVectorStore::new();
    put(&store, "res-b", &[&[2.0, 0.0]]).await;
    put(&store, "res-a", &[&[1.0, 0.0]]).await;
    let found = store
        .search_resources(&[1.0, 0.0], &options(5))
        .await
        .expect("answered");
    assert_eq!(resources(&found), ["res-b", "res-a"]);
    // A resource put again is written last.
    put(&store, "res-b", &[&[2.0, 0.0]]).await;
    let found = store
        .search_resources(&[1.0, 0.0], &options(5))
        .await
        .expect("answered");
    assert_eq!(resources(&found), ["res-a", "res-b"]);
}

#[tokio::test]
async fn a_vector_of_zeros_scores_0_against_everything() {
    // It points no way, so there is no angle to it. No case of either table has one.
    let store = MemoryVectorStore::new();
    put(&store, "somewhere", &[&[1.0, 0.0]]).await;
    put(&store, "nowhere", &[&[0.0, 0.0]]).await;
    let found = store
        .search_resources(&[1.0, 0.0], &options(5))
        .await
        .expect("answered");
    let scored: Vec<(&str, f64)> = found
        .iter()
        .map(|each| (each.resource_id.as_str(), each.score))
        .collect();
    assert_eq!(scored, [("somewhere", 1.0), ("nowhere", 0.0)]);
    let from_nowhere = store
        .search_resources(&[0.0, 0.0], &options(5))
        .await
        .expect("answered");
    let scores: Vec<f64> = from_nowhere.iter().map(|each| each.score).collect();
    assert_eq!(scores, [0.0, 0.0]);
}

#[tokio::test]
async fn vectors_of_two_widths_are_not_compared() {
    // The store is told no width, so it is a search that finds the two do not agree.
    let store = MemoryVectorStore::new();
    put(&store, "res-a", &[&[1.0, 0.0]]).await;
    let refused = store
        .search_resources(&[1.0, 0.0, 0.0], &options(5))
        .await
        .expect_err("a search of another width is refused");
    assert!(matches!(refused, StoreError::Widths { .. }), "{refused:?}");
    assert_eq!(
        refused.to_string(),
        "a vector of 3 numbers cannot be compared with one of 2"
    );
}

#[tokio::test]
async fn two_chunks_of_one_index_are_one_point_the_later() {
    // A point is kept under its key, and a chunk's key is its resource's id and its index.
    let store = MemoryVectorStore::new();
    let chunks = [
        EmbeddingChunk {
            chunk_index: 0,
            text: "the earlier".into(),
            embedding: vec![1.0, 0.0],
        },
        EmbeddingChunk {
            chunk_index: 0,
            text: "the later".into(),
            embedding: vec![0.0, 1.0],
        },
    ];
    store
        .upsert_resource_vectors(
            &resource("res-a"),
            &chunks,
            "checksum-a",
            "text/plain",
            &[],
            false,
        )
        .await
        .expect("the put is written");
    assert_eq!(store.count().await.expect("counted"), 1);
    let found = store
        .search_resources(&[1.0, 0.0], &options(5))
        .await
        .expect("answered");
    let texts: Vec<&str> = found.iter().map(|each| each.text.as_str()).collect();
    assert_eq!(texts, ["the later"]);
}

#[tokio::test]
async fn a_search_by_a_resources_vectors_compares_with_every_point_of_every_other_resource() {
    // Every search of that kind in the store table finds resources of one or two chunks. Here one resource has more
    // chunks than the search is to answer results, each nearer than the other resource's one, and the other is found.
    let store = MemoryVectorStore::new();
    put(&store, "searched-by", &[&[1.0, 0.0]]).await;
    let nine: [&[f64]; 9] = [&[1.0, 0.0]; 9];
    put(&store, "of-many-chunks", &nine).await;
    put(&store, "of-one-chunk", &[&[1.0, 1.0]]).await;
    let found = store
        .search_by_resource(&resource("searched-by"), &options(2))
        .await
        .expect("answered");
    assert_eq!(resources(&found), ["of-many-chunks", "of-one-chunk"]);
    // Of the nine chunks, which score the same, the one written first is the one answered.
    assert_eq!(found[0].text, "of-many-chunks 0");
}
