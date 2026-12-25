//! What a Librarian asks its stores and its models through: how many
//! generations at once, and what is kept of each thing asked
//! (protocol/contract/LIBRARIAN.md § Order and § Health).

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::sync::Semaphore;
use xynolog::types::{
    InferenceProvider, LibrarianHealthActorsItem, LibrarianModelAsked, LibrarianStoreAsked,
};
use xynolog_graph::store::{GraphReader, ResourceListing, ResourceQuery};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, StructuredReadError, StructuredUnsupportedError};
use xynolog_librarian_answers::asked::{
    AskedEmbedding, AskedGraph, AskedModel, AskedVectors, LastAsked,
};
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{SearchOptions, VectorReader};

use crate::doubles::{Embedding, Graph, Index, IndexFailure, Model};
use crate::table::wire;

/// A model that keeps each prompt it is given, and answers it when a test
/// lets it.
#[derive(Clone)]
struct Slow {
    at_once: usize,
    begun: Arc<Mutex<Vec<String>>>,
    let_go: Arc<Semaphore>,
}

impl Slow {
    fn taking(at_once: usize) -> Slow {
        Slow {
            at_once,
            begun: Arc::default(),
            let_go: Arc::new(Semaphore::new(0)),
        }
    }

    /// What has begun since this was last asked, in order.
    async fn begun(&self) -> Vec<String> {
        for _ in 0..50 {
            tokio::task::yield_now().await;
        }
        std::mem::take(&mut *self.begun.lock().expect("held"))
    }

    async fn answers(&self, prompt: &str) {
        self.begun.lock().expect("held").push(prompt.to_owned());
        self.let_go.acquire().await.expect("open").forget();
    }
}

impl InferenceClient for Slow {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "slow"
    }

    fn max_concurrency(&self) -> usize {
        self.at_once
    }

    fn verify_detection_yield(&self) -> bool {
        false
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Err(StructuredReadError::new("nothing states the limits", "end_turn").into())
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Ok(())
    }

    async fn generate_text(
        &self,
        prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        self.answers(prompt).await;
        Ok(InferenceResponse {
            text: String::new(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        self.answers(prompt).await;
        Ok(StructuredResponse {
            items: Vec::new(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }
}

/// Ask for a text, or for elements, beside whatever else is asked.
fn ask<M: InferenceClient + 'static>(
    model: &Arc<AskedModel<M>>,
    prompt: &'static str,
    elements: bool,
) -> tokio::task::JoinHandle<()> {
    let model = model.clone();
    tokio::spawn(async move {
        if elements {
            let _ = model
                .generate_structured(prompt, 100, 0.0, &Map::new())
                .await;
        } else {
            let _ = model.generate_text(prompt, 100, 0.0).await;
        }
    })
}

#[tokio::test]
async fn a_model_is_asked_for_no_more_at_once_than_its_provider_says_and_the_next_in_turn() {
    for (said, at_once) in [(1, 1), (2, 2), (0, 1)] {
        let slow = Slow::taking(said);
        let model = Arc::new(AskedModel::new(
            slow.clone(),
            LibrarianHealthActorsItem::Matcher,
            Arc::new(LastAsked::default()),
        ));
        let prompts = ["a", "b", "c", "d"];
        for (place, prompt) in prompts.into_iter().enumerate() {
            ask(&model, prompt, place % 2 == 1);
        }
        assert_eq!(slow.begun().await, prompts[..at_once], "{said}");
        for prompt in &prompts[at_once..] {
            slow.let_go.add_permits(1);
            assert_eq!(slow.begun().await, [*prompt], "{said}");
        }
    }
}

#[tokio::test]
async fn a_generation_that_is_given_up_leaves_its_room_and_the_last_result_as_it_was() {
    let slow = Slow::taking(1);
    let last = Arc::new(LastAsked::default());
    let model = Arc::new(AskedModel::new(
        slow.clone(),
        LibrarianHealthActorsItem::Matcher,
        last.clone(),
    ));
    let first = ask(&model, "a", false);
    ask(&model, "b", false);
    assert_eq!(slow.begun().await, ["a"]);

    first.abort();

    assert_eq!(slow.begun().await, ["b"]);
    assert_eq!(last.models().matcher, LibrarianModelAsked::Unasked);
}

#[tokio::test]
async fn the_limits_of_a_model_are_asked_while_its_room_is_taken_and_are_no_generation() {
    let slow = Slow::taking(1);
    let last = Arc::new(LastAsked::default());
    let model = Arc::new(AskedModel::new(
        slow.clone(),
        LibrarianHealthActorsItem::Matcher,
        last.clone(),
    ));
    ask(&model, "a", false);
    assert_eq!(slow.begun().await, ["a"]);

    model.limits().await.expect_err("nothing states them");

    assert_eq!(last.models().matcher, LibrarianModelAsked::Unasked);
}

#[tokio::test]
async fn a_librarian_begins_with_both_stores_reached_and_no_model_asked() {
    let last = LastAsked::default();
    assert_eq!(
        wire(&last.stores()),
        json!({"graph": "answered", "vectors": "answered"})
    );
    assert_eq!(
        wire(&last.models()),
        json!({"embedding": "unasked", "matcher": "unasked", "gatherer": "unasked"})
    );
}

#[tokio::test]
async fn the_last_generation_of_each_actor_is_kept_and_one_cut_off_is_a_failure() {
    let last = Arc::new(LastAsked::default());
    let scored = |elements, stop_reason| {
        let model = Model {
            stop_reason,
            ..Model::of(elements)
        };
        AskedModel::new(model, LibrarianHealthActorsItem::Matcher, last.clone())
    };
    for (elements, stop_reason, kept) in [
        (Some(Vec::new()), "end_turn", LibrarianModelAsked::Answered),
        (Some(Vec::new()), "max_tokens", LibrarianModelAsked::Failed),
        (Some(Vec::new()), "end_turn", LibrarianModelAsked::Answered),
        (None, "end_turn", LibrarianModelAsked::Failed),
    ] {
        let _ = scored(elements, stop_reason)
            .generate_structured("score", 100, 0.0, &Map::new())
            .await;
        assert_eq!(last.models().matcher, kept, "{stop_reason}");
        assert_eq!(last.models().gatherer, LibrarianModelAsked::Unasked);
    }

    let gatherer = Model {
        texts: vec![Some("a summary"), None],
        ..Model::of(None)
    };
    let gatherer = AskedModel::new(gatherer, LibrarianHealthActorsItem::Gatherer, last.clone());
    for kept in [LibrarianModelAsked::Answered, LibrarianModelAsked::Failed] {
        let _ = gatherer.generate_text("summarize", 100, 0.0).await;
        assert_eq!(last.models().gatherer, kept);
    }
}

#[tokio::test]
async fn a_generation_the_driver_never_asked_for_says_nothing_of_the_model() {
    let last = Arc::new(LastAsked::default());
    let model = Model {
        unsupported: true,
        ..Model::of(Some(Vec::new()))
    };
    let refused = AskedModel::new(model, LibrarianHealthActorsItem::Matcher, last.clone())
        .generate_structured("score", 100, 0.0, &Map::new())
        .await
        .expect_err("the model holds no schema");
    assert!(matches!(
        refused,
        InferenceError::StructuredUnsupported(StructuredUnsupportedError { .. })
    ));
    assert_eq!(last.models().matcher, LibrarianModelAsked::Unasked);
}

#[tokio::test]
async fn the_last_embedding_is_kept() {
    let last = Arc::new(LastAsked::default());
    for (answer, kept) in [
        (Some(vec![1.0]), LibrarianModelAsked::Answered),
        (None, LibrarianModelAsked::Failed),
    ] {
        let embedding = AskedEmbedding::new(Embedding::of(answer), last.clone());
        let _ = embedding.embed_query("black hawk").await;
        assert_eq!(last.models().embedding, kept);
    }
}

#[tokio::test]
async fn the_last_read_of_the_graph_is_kept() {
    let last = Arc::new(LastAsked::default());
    let query = ResourceQuery {
        entity_types: Vec::new(),
        search: Some("black hawk".to_owned()),
        archived: None,
        offset: 0,
        limit: 1,
    };
    let nothing = ResourceListing {
        resources: Vec::new(),
        total: 0,
    };
    for (by_name, kept) in [
        (
            Err("the graph is away".to_owned()),
            LibrarianStoreAsked::Failed,
        ),
        (Ok(nothing), LibrarianStoreAsked::Answered),
    ] {
        let graph = Graph {
            by_name: Some(by_name),
            ..Graph::default()
        };
        let graph = AskedGraph::new(Arc::new(graph), last.clone());
        let _ = graph.list_resources(&query).await;
        assert_eq!(last.stores().graph, kept);
        assert_eq!(last.stores().vectors, LibrarianStoreAsked::Answered);
    }
}

#[tokio::test]
async fn the_last_read_of_the_index_is_kept_and_one_with_no_such_collection_answered() {
    let last = Arc::new(LastAsked::default());
    let options = SearchOptions {
        limit: 1,
        score_threshold: None,
        filter: None,
    };
    for (answer, kept) in [
        (Err(IndexFailure::Unreached), LibrarianStoreAsked::Failed),
        (
            Err(IndexFailure::CollectionAbsent),
            LibrarianStoreAsked::Answered,
        ),
        (Err(IndexFailure::Unreached), LibrarianStoreAsked::Failed),
        (Ok(Vec::new()), LibrarianStoreAsked::Answered),
    ] {
        let index = Index {
            answer: Some(answer),
            ..Index::default()
        };
        let index = AskedVectors::new(index, last.clone());
        let _ = index.search_resources(&[1.0], &options).await;
        assert_eq!(last.stores().vectors, kept);
        assert_eq!(last.stores().graph, LibrarianStoreAsked::Answered);
    }
}

/// What a generation of [`Weighty`]'s keeps while it waits.
const WEIGHT: usize = 64 * 1024;

/// A model whose every generation is big, as a provider's grows with what
/// its driver does.
struct Weighty;

impl Weighty {
    async fn held<Answer>(&self) -> Result<Answer, InferenceError> {
        let kept = [0_u8; WEIGHT];
        std::future::pending::<()>().await;
        std::hint::black_box(kept);
        unreachable!("it waits forever")
    }
}

impl InferenceClient for Weighty {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "weighty"
    }

    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        false
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        self.held().await
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        self.held().await
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        self.held().await
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        self.held().await
    }
}

#[test]
fn what_is_asked_of_a_model_is_no_bigger_for_what_its_client_keeps_while_it_waits() {
    let schema = Map::new();
    assert!(size_of_val(&Weighty.generate_text("p", 100, 0.1)) >= WEIGHT);

    let last = Arc::new(LastAsked::default());
    let asked = AskedModel::new(Weighty, LibrarianHealthActorsItem::Matcher, last);
    let sizes = [
        size_of_val(&asked.limits()),
        size_of_val(&asked.holds_to_a_schema()),
        size_of_val(&asked.generate_text("p", 100, 0.1)),
        size_of_val(&asked.generate_structured("p", 100, 0.0, &schema)),
    ];
    assert!(sizes.iter().all(|size| *size < WEIGHT), "{sizes:?}");
}
