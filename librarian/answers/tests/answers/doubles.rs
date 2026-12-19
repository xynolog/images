//! What stands in for what a Librarian reads, where a test states what each
//! answers: each gives what it was made with, keeps what it was asked, and
//! fails a read nothing was stated of.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value, json};
use xynolog::types::{
    Annotation, AnnotationId, InferenceProvider, Motivation, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphError, GraphReader, ResourceListing, ResourceQuery,
};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, StructuredReadError};
use xynolog_librarian_answers::reads::{
    Degraded, Described, Projection, Record, Unsignalled, WeaveWaits,
};
use xynolog_service::content::{Content, ContentReads, ContentUnread};
use xynolog_service::follower::RecordUnread;
use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};
use xynolog_vectors::store::{
    ResourceStamp, SearchOptions, StoreError, VectorReader, VectorSearchResult,
};

use crate::table::read;

/// What was asked of a double, in order.
pub struct Asked<T>(Mutex<Vec<T>>);

impl<T> Default for Asked<T> {
    fn default() -> Self {
        Asked(Mutex::new(Vec::new()))
    }
}

impl<T: Clone> Asked<T> {
    fn held(&self) -> MutexGuard<'_, Vec<T>> {
        self.0.lock().expect("no holder of the lock panicked")
    }

    /// Keep what is asked, and let whatever else is under way go on: a store
    /// is never asked and answered in one turn.
    pub async fn of(&self, asked: T) {
        self.held().push(asked);
        tokio::task::yield_now().await;
    }

    pub fn all(&self) -> Vec<T> {
        self.held().clone()
    }
}

pub fn id(resource: &str) -> ResourceId {
    ResourceId::new(resource).expect("a test names a resource by its id")
}

pub fn annotation_id(annotation: &str) -> AnnotationId {
    AnnotationId::new(annotation).expect("a test names an annotation by its id")
}

/// A reference on a resource, which quotes `some words` of it, with `more`
/// of its members.
pub fn reference(annotation: &str, on: &str, more: Value) -> Annotation {
    read(&with(
        json!({
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": annotation,
            "motivation": "linking",
            "target": {"source": on, "selector": {"type": "TextQuoteSelector", "exact": "some words"}},
            "creator": {"@type": "Person", "@id": "did:web:kb.example:users:ada", "name": "Ada"},
            "created": "2026-03-30T12:00:00.000Z",
        }),
        more,
    ))
}

/// An object with `more` members, each over the one it has.
fn with(mut stated: Value, more: Value) -> Value {
    let (Value::Object(members), Value::Object(more)) = (&mut stated, more) else {
        panic!("what a test states more of is an object");
    };
    members.extend(more);
    stated
}

/// A resource as the stores describe one, with `more` of its members.
pub fn described(resource: &str, more: Value) -> ResourceDescriptor {
    read(&with(
        json!({
            "@context": "https://schema.org/",
            "@id": resource,
            "name": resource,
            "representations": [{"mediaType": "text/markdown", "checksum": "sha256:1", "rel": "original"}],
            "dateCreated": "2025-06-01T00:00:00.000Z",
            "wasAttributedTo": {"@type": "Person", "@id": "did:web:kb.example:users:ada", "name": "Ada"},
        }),
        more,
    ))
}

/// What a graph answers of a resource by its id.
#[derive(Clone)]
pub enum ById {
    Holds(Box<ResourceDescriptor>),
    HoldsNone,
    Fails,
}

/// A graph that answers a listing and a read by id, and nothing else.
#[derive(Default)]
pub struct Graph {
    /// What the listing by name answers, and the listing by entity type.
    pub by_name: Option<Result<ResourceListing, String>>,
    pub by_entity_type: Option<Result<ResourceListing, String>>,
    pub by_id: BTreeMap<ResourceId, ById>,
    pub listed: Asked<ResourceQuery>,
    pub read: Asked<ResourceId>,
}

fn unstated(what: &str) -> GraphError {
    GraphError::Answered(format!("the graph was asked what nothing states: {what}"))
}

impl GraphReader for Graph {
    async fn connect(&self) -> Result<(), GraphError> {
        Err(unstated("to connect"))
    }

    async fn disconnect(&self) -> Result<(), GraphError> {
        Err(unstated("to disconnect"))
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        self.read.of(resource_id.clone()).await;
        match self.by_id.get(resource_id) {
            Some(ById::Holds(resource)) => Ok(Some((**resource).clone())),
            Some(ById::HoldsNone) => Ok(None),
            Some(ById::Fails) => Err(GraphError::Unreached("the read failed".into())),
            None => Err(unstated(resource_id.as_str())),
        }
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        self.listed.of(query.clone()).await;
        // The listing by name is the one asked with a search, whatever the search is.
        let answer = if query.search.is_some() {
            &self.by_name
        } else {
            &self.by_entity_type
        };
        match answer {
            Some(Ok(listing)) => Ok(listing.clone()),
            Some(Err(said)) => Err(GraphError::Answered(said.clone())),
            None => Err(unstated("a listing")),
        }
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        Err(unstated(resource_id.as_str()))
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        _motivation: Option<Motivation>,
    ) -> Result<Vec<Annotation>, GraphError> {
        Err(unstated(resource_id.as_str()))
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        Err(unstated(resource_id.as_str()))
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        Err(unstated("the counts of entity types"))
    }
}

/// A record that holds what it was made with, and cannot be read of the
/// resources `unread`.
#[derive(Default)]
pub struct HeldRecord {
    pub held: BTreeMap<ResourceId, Described>,
    /// The annotations it holds, each on the resource beside it.
    pub annotations: Vec<(ResourceId, Annotation)>,
    pub unread: Vec<ResourceId>,
    pub asked: Asked<ResourceId>,
    pub asked_annotations: Asked<(ResourceId, AnnotationId)>,
}

impl HeldRecord {
    pub fn of(resources: impl IntoIterator<Item = (ResourceDescriptor, u64)>) -> HeldRecord {
        HeldRecord {
            held: resources
                .into_iter()
                .map(|(resource, last_sequence)| {
                    (
                        resource.id.clone(),
                        Described {
                            resource,
                            last_sequence,
                        },
                    )
                })
                .collect(),
            ..HeldRecord::default()
        }
    }
}

impl Record for HeldRecord {
    async fn described(&self, resource_id: &ResourceId) -> Result<Option<Described>, RecordUnread> {
        self.asked.of(resource_id.clone()).await;
        if self.unread.contains(resource_id) {
            return Err(RecordUnread("the Archivist did not answer".into()));
        }
        Ok(self.held.get(resource_id).cloned())
    }

    async fn annotation(
        &self,
        resource_id: &ResourceId,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, RecordUnread> {
        self.asked_annotations
            .of((resource_id.clone(), annotation_id.clone()))
            .await;
        assert!(
            self.held.contains_key(resource_id),
            "an annotation was asked of {resource_id}, which the record does not hold"
        );
        Ok(self
            .annotations
            .iter()
            .find(|(on, held)| on == resource_id && held.id == *annotation_id)
            .map(|(_, held)| held.clone()))
    }
}

/// An index that answers a search of the resources' chunks, and nothing
/// else. `None` is one nothing was stated of.
#[derive(Default)]
pub struct Index {
    pub answer: Option<Result<Vec<VectorSearchResult>, IndexFailure>>,
    pub asked: Asked<(Vec<f64>, SearchOptions)>,
}

#[derive(Clone, Copy)]
pub enum IndexFailure {
    Unreached,
    CollectionAbsent,
}

impl VectorReader for Index {
    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.asked.of((embedding.to_vec(), options.clone())).await;
        match &self.answer {
            Some(Ok(hits)) => Ok(hits.clone()),
            Some(Err(IndexFailure::CollectionAbsent)) => Err(StoreError::CollectionAbsent(
                "the index has no such collection".into(),
            )),
            Some(Err(IndexFailure::Unreached)) | None => {
                Err(StoreError::Unreached("the index did not answer".into()))
            }
        }
    }

    async fn search_annotations(
        &self,
        _embedding: &[f64],
        _options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        Err(StoreError::Answered(
            "nothing states the annotations".into(),
        ))
    }

    async fn search_by_resource(
        &self,
        _resource_id: &ResourceId,
        _options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        Err(StoreError::Answered("nothing states what is alike".into()))
    }

    async fn get_resource_stamp(
        &self,
        _resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        Err(StoreError::Answered("nothing states a stamp".into()))
    }
}

/// A chunk of a resource, as an index answers one.
pub fn hit(resource: &str, score: f64, text: &str) -> VectorSearchResult {
    VectorSearchResult {
        score,
        resource_id: id(resource),
        text: text.to_owned(),
        annotation_id: None,
        entity_types: None,
        machine_read: false,
    }
}

/// A provider that makes one vector of any text, or fails.
pub struct Embedding {
    pub answer: Option<Vec<f64>>,
    pub asked: Asked<String>,
}

impl Embedding {
    pub fn of(answer: Option<Vec<f64>>) -> Embedding {
        Embedding {
            answer,
            asked: Asked::default(),
        }
    }
}

impl EmbeddingProvider for Embedding {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        self.asked.of(text.to_owned()).await;
        self.answer
            .clone()
            .ok_or_else(|| EmbeddingError::Setup("the provider did not answer".into()))
    }

    async fn embed_documents(&self, _texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        Err(EmbeddingError::Setup(
            "a Librarian embeds no document".into(),
        ))
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        Err(EmbeddingError::Setup(
            "a Librarian makes no collection".into(),
        ))
    }
}

/// One structured call of a model, as it was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub prompt: String,
    pub max_tokens: u64,
    pub temperature: f64,
    pub element: Map<String, Value>,
}

/// A model that answers elements, or fails as one whose reply is no array.
pub struct Model {
    pub elements: Option<Vec<Value>>,
    pub stop_reason: &'static str,
    pub asked: Asked<Call>,
}

impl Model {
    pub fn of(elements: Option<Vec<Value>>) -> Model {
        Model {
            elements,
            stop_reason: "end_turn",
            asked: Asked::default(),
        }
    }
}

impl InferenceClient for Model {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "stated"
    }

    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        false
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Err(StructuredReadError::new("nothing states the limits", "end_turn").into())
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        Err(StructuredReadError::new("nothing states a text", "end_turn").into())
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        self.asked
            .of(Call {
                prompt: prompt.to_owned(),
                max_tokens,
                temperature,
                element: element_schema.clone(),
            })
            .await;
        match &self.elements {
            Some(items) => Ok(StructuredResponse {
                items: items.clone(),
                stop_reason: self.stop_reason.to_owned(),
                usage: None,
            }),
            None => Err(StructuredReadError::new("no array", self.stop_reason).into()),
        }
    }
}

/// What serves the bytes of the resources it was made with, and fails to
/// read any other.
#[derive(Default)]
pub struct Served {
    pub held: BTreeMap<ResourceId, Content>,
    pub asked: Asked<ResourceId>,
}

impl ContentReads for Served {
    async fn read(&self, resource_id: &ResourceId) -> Result<Content, ContentUnread> {
        self.asked.of(resource_id.clone()).await;
        self.held
            .get(resource_id)
            .cloned()
            .ok_or_else(|| ContentUnread("the bytes could not be read".into()))
    }
}

/// How a wait for the graph ends.
#[derive(Clone)]
pub enum Signal {
    Applied,
    /// It does not come, and the whole bound passes.
    Never,
    Fails(&'static str),
}

pub struct Weave {
    pub signal: Signal,
    pub asked: Asked<(ResourceId, u64, Duration)>,
}

impl Weave {
    pub fn of(signal: Signal) -> Weave {
        Weave {
            signal,
            asked: Asked::default(),
        }
    }
}

impl WeaveWaits for Weave {
    async fn when_applied(
        &self,
        resource_id: &ResourceId,
        sequence: u64,
        within: Duration,
    ) -> Result<(), Unsignalled> {
        self.asked.of((resource_id.clone(), sequence, within)).await;
        match self.signal {
            Signal::Applied => Ok(()),
            Signal::Never => {
                tokio::time::sleep(within).await;
                Err(Unsignalled::TimedOut)
            }
            Signal::Fails(said) => Err(Unsignalled::Failed(said.to_owned())),
        }
    }
}

/// What counts the gathers that went without something.
#[derive(Default)]
pub struct Counted(Mutex<Vec<Projection>>);

impl Counted {
    pub fn all(&self) -> Vec<Projection> {
        self.0
            .lock()
            .expect("no holder of the lock panicked")
            .clone()
    }
}

impl Degraded for Counted {
    fn note(&self, projection: Projection) {
        self.0
            .lock()
            .expect("no holder of the lock panicked")
            .push(projection);
    }
}
