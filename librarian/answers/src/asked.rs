//! What a Librarian asks its stores and its models through: each is asked
//! as it would be itself, how the last thing asked of it ended is kept for
//! the Librarian's health, and an actor asks its model for no more
//! generations at once than the model's provider says to
//! (protocol/contract/LIBRARIAN.md § Health and § Order).

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Map, Value};
use tokio::sync::{Semaphore, SemaphorePermit};
use xynolog::types::{
    Annotation, InferenceProvider, LibrarianHealthActorsItem, LibrarianHealthModels,
    LibrarianHealthStores, LibrarianModelAsked, LibrarianStoreAsked, Motivation,
    ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphError, GraphReader, Reference, ResourceListing,
    ResourceQuery,
};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};
use xynolog_vectors::store::{
    Declined, ResourceStamp, SearchOptions, StoreError, VectorReader, VectorSearchResult,
};

use crate::replies::cut_off;

/// How the last thing a Librarian asked of each of its stores and its
/// models ended. It starts with both stores reached, and no model asked.
pub struct LastAsked(Mutex<(LibrarianHealthStores, LibrarianHealthModels)>);

impl Default for LastAsked {
    fn default() -> LastAsked {
        LastAsked(Mutex::new((
            LibrarianHealthStores {
                graph: LibrarianStoreAsked::Answered,
                vectors: LibrarianStoreAsked::Answered,
            },
            LibrarianHealthModels {
                embedding: LibrarianModelAsked::Unasked,
                matcher: LibrarianModelAsked::Unasked,
                gatherer: LibrarianModelAsked::Unasked,
            },
        )))
    }
}

impl LastAsked {
    fn held(&self) -> MutexGuard<'_, (LibrarianHealthStores, LibrarianHealthModels)> {
        self.0.lock().expect("no holder of the lock panicked")
    }

    pub fn stores(&self) -> LibrarianHealthStores {
        self.held().0.clone()
    }

    pub fn models(&self) -> LibrarianHealthModels {
        self.held().1.clone()
    }
}

fn store_asked(answered: bool) -> LibrarianStoreAsked {
    if answered {
        LibrarianStoreAsked::Answered
    } else {
        LibrarianStoreAsked::Failed
    }
}

fn model_asked(answered: bool) -> LibrarianModelAsked {
    if answered {
        LibrarianModelAsked::Answered
    } else {
        LibrarianModelAsked::Failed
    }
}

/// The graph database.
pub struct AskedGraph<G> {
    graph: Arc<G>,
    last: Arc<LastAsked>,
}

impl<G> AskedGraph<G> {
    pub fn new(graph: Arc<G>, last: Arc<LastAsked>) -> Self {
        AskedGraph { graph, last }
    }

    async fn noted<T>(
        &self,
        asking: impl Future<Output = Result<T, GraphError>>,
    ) -> Result<T, GraphError> {
        let answer = asking.await;
        self.last.held().0.graph = store_asked(answer.is_ok());
        answer
    }
}

impl<G: GraphReader> GraphReader for AskedGraph<G> {
    async fn connect(&self) -> Result<(), GraphError> {
        self.noted(self.graph.connect()).await
    }

    async fn disconnect(&self) -> Result<(), GraphError> {
        self.graph.disconnect().await
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        self.noted(self.graph.get_resource(resource_id)).await
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        self.noted(self.graph.list_resources(query)).await
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        self.noted(self.graph.get_resource_annotations(resource_id))
            .await
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Reference>, GraphError> {
        self.noted(
            self.graph
                .get_resource_referenced_by(resource_id, motivation),
        )
        .await
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        self.noted(self.graph.get_resource_connections(resource_id))
            .await
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        self.noted(self.graph.get_entity_type_stats()).await
    }
}

/// The vector index. One that says it has no such collection answered.
pub struct AskedVectors<V> {
    vectors: V,
    last: Arc<LastAsked>,
}

impl<V> AskedVectors<V> {
    pub fn new(vectors: V, last: Arc<LastAsked>) -> Self {
        AskedVectors { vectors, last }
    }

    async fn noted<T>(
        &self,
        asking: impl Future<Output = Result<T, StoreError>>,
    ) -> Result<T, StoreError> {
        let answer = asking.await;
        let answered = matches!(&answer, Ok(_) | Err(StoreError::CollectionAbsent(_)));
        self.last.held().0.vectors = store_asked(answered);
        answer
    }
}

impl<V: VectorReader> VectorReader for AskedVectors<V> {
    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.noted(self.vectors.search_resources(embedding, options))
            .await
    }

    async fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.noted(self.vectors.search_annotations(embedding, options))
            .await
    }

    async fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.noted(self.vectors.search_by_resource(resource_id, options))
            .await
    }

    async fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        self.noted(self.vectors.get_resource_stamp(resource_id))
            .await
    }

    async fn get_declined(&self, resource_id: &ResourceId) -> Result<Option<Declined>, StoreError> {
        self.noted(self.vectors.get_declined(resource_id)).await
    }
}

/// What makes the vector of a search's words.
pub struct AskedEmbedding<E> {
    embedding: E,
    last: Arc<LastAsked>,
}

impl<E> AskedEmbedding<E> {
    pub fn new(embedding: E, last: Arc<LastAsked>) -> Self {
        AskedEmbedding { embedding, last }
    }

    async fn noted<T>(
        &self,
        asking: impl Future<Output = Result<T, EmbeddingError>>,
    ) -> Result<T, EmbeddingError> {
        let answer = asking.await;
        self.last.held().1.embedding = model_asked(answer.is_ok());
        answer
    }
}

impl<E: EmbeddingProvider> EmbeddingProvider for AskedEmbedding<E> {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        self.noted(self.embedding.embed_query(text)).await
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        self.noted(self.embedding.embed_documents(texts)).await
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        self.noted(self.embedding.dimensions()).await
    }
}

/// The model of one actor. A generation that would be one too many at once
/// waits, and is begun in the order it was asked for.
///
/// What is asked of the model is held by its address. Each async function a
/// future goes through keeps it again, and a provider's, kept in full all the
/// way up to the request it answers, comes near what a thread's stack holds in
/// a debug build.
pub struct AskedModel<M> {
    model: M,
    actor: LibrarianHealthActorsItem,
    room: Semaphore,
    last: Arc<LastAsked>,
}

impl<M: InferenceClient> AskedModel<M> {
    pub fn new(model: M, actor: LibrarianHealthActorsItem, last: Arc<LastAsked>) -> Self {
        AskedModel {
            room: Semaphore::new(model.max_concurrency().max(1)),
            model,
            actor,
            last,
        }
    }

    async fn room(&self) -> SemaphorePermit<'_> {
        self.room.acquire().await.expect("the room is never closed")
    }

    /// Keep how a generation ended. One that was not asked for, as one over
    /// the model's window is not, says nothing of the model.
    fn note<T>(&self, answer: &Result<T, InferenceError>, whole: impl FnOnce(&T) -> bool) {
        let answered = match answer {
            Ok(reply) => whole(reply),
            Err(
                InferenceError::OverWindow(_)
                | InferenceError::StructuredUnsupported(_)
                | InferenceError::LimitsUnstated(_)
                | InferenceError::ElementSchema(_),
            ) => return,
            Err(
                InferenceError::StructuredRead(_)
                | InferenceError::ProviderStatus(_)
                | InferenceError::ProviderWithheld(_)
                | InferenceError::ProviderFailed(_)
                | InferenceError::ProviderUnanswered(_),
            ) => false,
        };
        let models = &mut self.last.held().1;
        match self.actor {
            LibrarianHealthActorsItem::Matcher => models.matcher = model_asked(answered),
            LibrarianHealthActorsItem::Gatherer => models.gatherer = model_asked(answered),
        }
    }
}

impl<M: InferenceClient> InferenceClient for AskedModel<M> {
    fn provider(&self) -> InferenceProvider {
        self.model.provider()
    }

    fn model_id(&self) -> &str {
        self.model.model_id()
    }

    fn max_concurrency(&self) -> usize {
        self.model.max_concurrency()
    }

    fn verify_detection_yield(&self) -> bool {
        self.model.verify_detection_yield()
    }

    fn sends_temperature(&self) -> bool {
        self.model.sends_temperature()
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Box::pin(self.model.limits()).await
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Box::pin(self.model.holds_to_a_schema()).await
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let _room = self.room().await;
        let answer = Box::pin(self.model.generate_text(prompt, max_tokens, temperature)).await;
        self.note(&answer, |_| true);
        answer
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let _room = self.room().await;
        let asking =
            self.model
                .generate_structured(prompt, max_tokens, temperature, element_schema);
        let answer = Box::pin(asking).await;
        self.note(&answer, |reply| !cut_off(reply));
        answer
    }
}
