//! The stamp an index is held to when a Smelter starts: what it states, and
//! what becomes of an index that states another or none, and of the cursors
//! kept beside it.
//!
//! What it logs as it does so is not read here: the logging writes to
//! stdout, and no test of the workspace captures it.

mod rig;

use std::collections::BTreeMap;

use rig::{Index, directory};
use serde_json::{Value, json};
use xynolog::types::{EmbeddingConfig, ResourceId, SmelterChunking, SmelterHealthIndexStamp};
use xynolog_core::streams::StreamName;
use xynolog_service::follower::Cursors;
use xynolog_smelter_follow::index_stamp::{NotHeld, hold_to, stamp_of, written};
use xynolog_vectors::store::{EmbeddingChunk, VectorStore};
use xynolog_vectors_drivers::memory::MemoryVectorStore;

fn stamp(model: &str, chunk_size: u64) -> SmelterHealthIndexStamp {
    serde_json::from_value(json!({
        "embedding": {"type": "ollama", "model": model},
        "chunking": {"chunkSize": chunk_size, "overlap": 64},
    }))
    .expect("a stamp as the schema states one")
}

fn the_stamp() -> SmelterHealthIndexStamp {
    stamp("nomic-embed-text", 512)
}

fn other_model() -> SmelterHealthIndexStamp {
    stamp("all-minilm", 512)
}

fn other_cut() -> SmelterHealthIndexStamp {
    stamp("nomic-embed-text", 256)
}

/// The stamp of a Smelter configured with this embedding provider and these
/// two numbers.
fn configured(embedding: Value, chunk_size: u64, overlap: u64) -> SmelterHealthIndexStamp {
    let embedding: EmbeddingConfig =
        serde_json::from_value(embedding).expect("an embedding provider as the schema states one");
    let chunking: SmelterChunking =
        serde_json::from_value(json!({"chunkSize": chunk_size, "overlap": overlap}))
            .expect("a cut as the schema states one");
    stamp_of(&embedding, &chunking)
}

/// An index that holds one resource's point, made anew with `stamp` first
/// where one is given.
async fn with_a_point(stamp: Option<&SmelterHealthIndexStamp>) -> MemoryVectorStore {
    let index = MemoryVectorStore::new();
    if let Some(stamp) = stamp {
        index.make_anew(&written(stamp)).await.expect("made anew");
    }
    let chunk = EmbeddingChunk {
        chunk_index: 0,
        text: "a text".to_owned(),
        embedding: vec![1.0, 0.0],
    };
    index
        .upsert_resource_vectors(
            &ResourceId::new("res-1").expect("an id"),
            &[chunk],
            &"5f".repeat(32),
            "text/markdown",
            &[],
            false,
        )
        .await
        .expect("written");
    index
}

/// What a Smelter had taken, as its cursors say.
fn taken() -> BTreeMap<StreamName, u64> {
    let id = ResourceId::new("res-1").expect("a resource's id");
    BTreeMap::from([(StreamName::Resource(id), 2)])
}

/// The cursors of a Smelter that had taken `taken`.
fn cursors() -> Cursors {
    let cursors = Cursors::new(directory().join("cursors.json"));
    cursors.keep(&taken()).expect("the cursors are written");
    cursors
}

async fn stated(index: &MemoryVectorStore) -> Option<BTreeMap<String, Value>> {
    index.index_stamp().await.expect("read")
}

#[test]
fn a_stamp_states_the_provider_s_type_its_model_and_the_two_numbers_a_text_is_cut_by() {
    let ollama =
        json!({"type": "ollama", "model": "nomic-embed-text", "baseUrl": "http://127.0.0.1:1"});
    assert_eq!(configured(ollama.clone(), 512, 64), the_stamp());
    // Where the model is served is no part of it: the same model served elsewhere makes the same vectors.
    let mut elsewhere = ollama.clone();
    elsewhere["baseUrl"] = json!("http://ollama.example:11434");
    assert_eq!(configured(elsewhere, 512, 64), the_stamp());
    let mut minilm = ollama.clone();
    minilm["model"] = json!("all-minilm");
    assert_eq!(configured(minilm, 512, 64), other_model());
    assert_eq!(configured(ollama, 256, 64), other_cut());
    // A model of the same name from another provider is another model.
    let voyage = json!({
        "type": "voyage",
        "model": "nomic-embed-text",
        "endpoint": "http://127.0.0.1:1/v1/embeddings",
        "apiKeyEnv": "VOYAGE_API_KEY",
    });
    assert_ne!(configured(voyage, 512, 64), the_stamp());
}

#[tokio::test]
async fn an_index_that_states_the_smelter_s_stamp_is_left_as_it_is() {
    let index = with_a_point(Some(&the_stamp())).await;
    let cursors = cursors();

    assert!(!hold_to(&index, &the_stamp(), &cursors).await.expect("held"));

    assert_eq!(index.count().await.expect("counted"), 1);
    assert_eq!(stated(&index).await, Some(written(&the_stamp())));
    assert_eq!(cursors.held(), taken());
}

async fn an_index_that_states_another_stamp_or_none_is_made_again_empty(
    stamp: Option<&SmelterHealthIndexStamp>,
) {
    let index = with_a_point(stamp).await;
    let cursors = cursors();

    assert!(hold_to(&index, &the_stamp(), &cursors).await.expect("held"));

    // Every point it held was of another model, another cut, or of nobody knows what.
    assert_eq!(index.count().await.expect("counted"), 0);
    assert_eq!(stated(&index).await, Some(written(&the_stamp())));
    assert_eq!(cursors.held(), BTreeMap::new());
}

#[tokio::test]
async fn an_index_that_states_another_model_is_made_again_empty() {
    an_index_that_states_another_stamp_or_none_is_made_again_empty(Some(&other_model())).await;
}

#[tokio::test]
async fn an_index_that_states_another_cut_is_made_again_empty() {
    an_index_that_states_another_stamp_or_none_is_made_again_empty(Some(&other_cut())).await;
}

#[tokio::test]
async fn an_index_that_states_no_stamp_is_made_again_empty() {
    an_index_that_states_another_stamp_or_none_is_made_again_empty(None).await;
}

#[tokio::test]
async fn an_index_that_holds_nothing_and_states_nothing_is_stamped() {
    let index = MemoryVectorStore::new();
    let cursors = cursors();

    assert!(hold_to(&index, &the_stamp(), &cursors).await.expect("held"));

    assert_eq!(stated(&index).await, Some(written(&the_stamp())));
    assert_eq!(cursors.held(), BTreeMap::new());
}

#[tokio::test]
async fn where_an_index_made_anew_fails_once_it_states_its_stamp_the_cursors_are_forgotten() {
    let index = Index::default();
    index.refuse_once_made_anew();
    let cursors = cursors();

    let failed = hold_to(&index, &the_stamp(), &cursors)
        .await
        .expect_err("the index does not do the last it is asked");

    assert!(matches!(failed, NotHeld::Index(_)), "{failed}");
    // The next start finds the stamp it expects on an index that holds nothing: the cursors are all that has it
    // start every resource by a reconcile.
    assert_eq!(stated(&index.memory).await, Some(written(&the_stamp())));
    assert_eq!(index.memory.count().await.expect("counted"), 0);
    assert_eq!(cursors.held(), BTreeMap::new());
}

#[tokio::test]
async fn where_the_cursors_cannot_be_forgotten_the_index_is_left_as_it_was() {
    let index = with_a_point(Some(&other_model())).await;
    let no_directory = directory().join("a-file");
    std::fs::write(&no_directory, "").expect("a file");
    let path = no_directory.join("cursors.json");

    let failed = hold_to(&index, &the_stamp(), &Cursors::new(path.clone()))
        .await
        .expect_err("no file is kept under a file");

    assert!(
        failed.to_string().starts_with(&format!(
            "cannot forget the cursors at {}: ",
            path.display()
        )),
        "{failed}"
    );
    assert_eq!(index.count().await.expect("counted"), 1);
    assert_eq!(stated(&index).await, Some(written(&other_model())));
}
