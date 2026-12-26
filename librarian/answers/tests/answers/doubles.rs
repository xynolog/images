//! What stands in for what a Librarian reads, where a test states what each
//! answers: each gives what it was made with, keeps what it was asked, and
//! fails a read nothing was stated of.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value, json};
use xynolog::errors::{TransportError, TransportErrorCode};
use xynolog::types::{
    AnchoredTextAnswer, Annotation, AnnotationId, ConversationId, InferenceLimits,
    InferenceProvider, Motivation, Profile, ResourceDescriptor, ResourceId, SmeltSettledOutcome,
    UserId,
};
use xynolog_graph::store::{
    EntityTypeCount, GraphConnection, GraphError, GraphReader, Reference, ResourceListing,
    ResourceQuery,
};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, StructuredReadError, StructuredUnsupportedError};
use xynolog_librarian_answers::prompts::Prompt;
use xynolog_librarian_answers::reads::{
    AnchoredText, Degraded, Described, Profiles, ProfilesUnread, Projection, Record, SearchSource,
    SearchesDegraded, SmeltWaits, Unsignalled, WeaveWaits,
};
use xynolog_service::content::{Content, ContentReads, ContentUnread};
use xynolog_service::follower::RecordUnread;
use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider};
use xynolog_vectors::store::{
    Declined, ResourceStamp, SearchOptions, StoreError, VectorReader, VectorSearchResult,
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

pub fn conversation_id(conversation: &str) -> ConversationId {
    ConversationId::new(conversation).expect("a test names a conversation by its id")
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
            "creator": {"@type": "Person", "@id": ADA, "name": "Ada"},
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
            "representations": [{"mediaType": "text/markdown", "checksum": "sha256:1", "rel": "display"}],
            "dateCreated": "2025-06-01T00:00:00.000Z",
            "wasAttributedTo": {"@type": "Person", "@id": ADA, "name": "Ada"},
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

/// What a graph answers of what is around a resource.
#[derive(Clone, Default)]
pub struct Around {
    pub connections: Vec<GraphConnection>,
    pub referenced_by: Vec<Reference>,
    pub annotations: Vec<Annotation>,
}

/// A graph that answers what a test states, and fails every other read.
#[derive(Default)]
pub struct Graph {
    /// What the listing by name answers, and the listing by entity type.
    pub by_name: Option<Result<ResourceListing, String>>,
    pub by_entity_type: Option<Result<ResourceListing, String>>,
    pub by_id: BTreeMap<ResourceId, ById>,
    pub around: BTreeMap<ResourceId, Around>,
    pub entity_types: Option<Vec<EntityTypeCount>>,
    pub listed: Asked<ResourceQuery>,
    pub read: Asked<ResourceId>,
    /// Each resource asked what it links to.
    pub asked_connections: Asked<ResourceId>,
    /// Each resource asked what refers to it, and of which motivation.
    pub asked_referring: Asked<(ResourceId, Option<Motivation>)>,
}

impl Graph {
    fn around(&self, resource_id: &ResourceId) -> Result<&Around, GraphError> {
        self.around
            .get(resource_id)
            .ok_or_else(|| unstated(resource_id.as_str()))
    }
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
        Ok(self.around(resource_id)?.annotations.clone())
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Reference>, GraphError> {
        self.asked_referring
            .of((resource_id.clone(), motivation))
            .await;
        Ok(self.around(resource_id)?.referenced_by.clone())
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        self.asked_connections.of(resource_id.clone()).await;
        Ok(self.around(resource_id)?.connections.clone())
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        self.entity_types
            .clone()
            .ok_or_else(|| unstated("the counts of entity types"))
    }
}

/// A record that holds what it was made with, and cannot be read of the
/// resources `unread`, nor of any conversation where `titles_unread`.
#[derive(Default)]
pub struct HeldRecord {
    pub held: BTreeMap<ResourceId, Described>,
    /// The annotations it holds, each on the resource beside it.
    pub annotations: Vec<(ResourceId, Annotation)>,
    /// What each conversation it holds is called.
    pub titles: BTreeMap<ConversationId, String>,
    pub unread: Vec<ResourceId>,
    pub titles_unread: bool,
    pub asked: Asked<ResourceId>,
    pub asked_annotations: Asked<(ResourceId, AnnotationId)>,
    /// The conversations each question for titles named.
    pub asked_titles: Asked<Vec<ConversationId>>,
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

    async fn titles(
        &self,
        conversation_ids: &[ConversationId],
    ) -> Result<BTreeMap<ConversationId, String>, RecordUnread> {
        self.asked_titles.of(conversation_ids.to_vec()).await;
        if self.titles_unread {
            return Err(RecordUnread("the Archivist did not answer".into()));
        }
        let mut titles = self.titles.clone();
        titles.retain(|held, _| conversation_ids.contains(held));
        Ok(titles)
    }
}

/// The person every resource a test describes is attributed to.
pub const ADA: &str = "did:web:kb.example:users:ada";

/// The profiles a knowledge base holds. They cannot be read where `unread`
/// says why.
#[derive(Default)]
pub struct HeldProfiles {
    pub held: BTreeMap<String, Profile>,
    pub unread: Option<&'static str>,
    pub asked: Asked<Vec<UserId>>,
}

impl HeldProfiles {
    /// Ada has a profile, and nobody else has.
    pub fn of_ada() -> HeldProfiles {
        HeldProfiles {
            held: BTreeMap::from([(ADA.to_owned(), called("Ada Lovelace"))]),
            ..HeldProfiles::default()
        }
    }
}

/// The profile of a principal that gave this name.
pub fn called(name: &str) -> Profile {
    read(&json!({"name": name, "since": "2026-01-01T00:00:00.000Z"}))
}

impl Profiles for HeldProfiles {
    async fn of(&self, dids: &[UserId]) -> Result<BTreeMap<String, Profile>, ProfilesUnread> {
        self.asked.of(dids.to_vec()).await;
        if let Some(why) = self.unread {
            return Err(ProfilesUnread(why.to_owned()));
        }
        let held = dids.iter().filter_map(|did| {
            let profile = self.held.get(did.as_str())?;
            Some((did.to_string(), profile.clone()))
        });
        Ok(held.collect())
    }
}

/// What an index answers a search, where it answers.
pub type Hits = Result<Vec<VectorSearchResult>, IndexFailure>;

/// An index that answers what a test states, and fails every other read.
#[derive(Default)]
pub struct Index {
    /// What a search of the resources' chunks answers.
    pub answer: Option<Hits>,
    pub asked: Asked<(Vec<f64>, SearchOptions)>,
    /// What a search of the annotations answers.
    pub annotations: Option<Hits>,
    pub asked_annotations: Asked<(Vec<f64>, SearchOptions)>,
    /// What each search by a resource answers, in turn.
    pub alike: Vec<Hits>,
    pub asked_alike: Asked<(ResourceId, SearchOptions)>,
    pub stamp: Option<Result<Option<ResourceStamp>, IndexFailure>>,
    pub asked_stamps: Asked<ResourceId>,
    /// What is remembered of the resource's skip.
    pub declined: Option<Result<Option<Declined>, IndexFailure>>,
    pub asked_declined: Asked<ResourceId>,
}

#[derive(Debug, Clone, Copy)]
pub enum IndexFailure {
    Unreached,
    CollectionAbsent,
}

fn answered<T: Clone>(stated: Option<&Result<T, IndexFailure>>) -> Result<T, StoreError> {
    match stated {
        Some(Ok(answer)) => Ok(answer.clone()),
        Some(Err(IndexFailure::CollectionAbsent)) => Err(StoreError::CollectionAbsent(
            "the index has no such collection".into(),
        )),
        Some(Err(IndexFailure::Unreached)) | None => {
            Err(StoreError::Unreached("the index did not answer".into()))
        }
    }
}

impl VectorReader for Index {
    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.asked.of((embedding.to_vec(), options.clone())).await;
        answered(self.answer.as_ref())
    }

    async fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.asked_annotations
            .of((embedding.to_vec(), options.clone()))
            .await;
        answered(self.annotations.as_ref())
    }

    async fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        let turn = self.asked_alike.all().len();
        self.asked_alike
            .of((resource_id.clone(), options.clone()))
            .await;
        answered(self.alike.get(turn))
    }

    async fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        self.asked_stamps.of(resource_id.clone()).await;
        answered(self.stamp.as_ref())
    }

    async fn get_declined(&self, resource_id: &ResourceId) -> Result<Option<Declined>, StoreError> {
        self.asked_declined.of(resource_id.clone()).await;
        answered(self.declined.as_ref())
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

/// One call of a model, as it was made: for elements where it states what
/// one is, and for a text where it does not.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub prompt: String,
    pub max_tokens: u64,
    pub temperature: f64,
    pub element: Option<Map<String, Value>>,
}

/// A call of a model for a text.
pub fn for_a_text(prompt: &Prompt) -> Call {
    Call {
        prompt: prompt.text.clone(),
        max_tokens: prompt.max_tokens,
        temperature: prompt.temperature,
        element: None,
    }
}

/// A model that answers elements, or fails as one whose reply is no array,
/// and answers each call for a text in turn, or fails at it. One that is
/// `unsupported` is asked for no elements. Its limits cannot be learned
/// where none are stated.
pub struct Model {
    pub named: &'static str,
    pub limits: Option<InferenceLimits>,
    pub elements: Option<Vec<Value>>,
    pub texts: Vec<Option<&'static str>>,
    pub stop_reason: &'static str,
    pub unsupported: bool,
    pub asked: Asked<Call>,
}

impl Model {
    pub fn of(elements: Option<Vec<Value>>) -> Model {
        Model {
            named: "stated",
            limits: None,
            elements,
            texts: Vec::new(),
            stop_reason: "end_turn",
            unsupported: false,
            asked: Asked::default(),
        }
    }
}

impl InferenceClient for Model {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        self.named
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
        match &self.limits {
            Some(wire) => Ok(Limits {
                wire: wire.clone(),
                output_tokens_per_hour: None,
            }),
            None => Err(StructuredReadError::new("nothing states the limits", "end_turn").into()),
        }
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Ok(())
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let calls = self.asked.all();
        let turn = calls.iter().filter(|call| call.element.is_none()).count();
        self.asked
            .of(Call {
                prompt: prompt.to_owned(),
                max_tokens,
                temperature,
                element: None,
            })
            .await;
        match self.texts.get(turn) {
            Some(Some(text)) => Ok(InferenceResponse {
                text: (*text).to_owned(),
                stop_reason: self.stop_reason.to_owned(),
                usage: None,
            }),
            Some(None) | None => {
                Err(StructuredReadError::new("the model is away", self.stop_reason).into())
            }
        }
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        if self.unsupported {
            let refused = StructuredUnsupportedError::new("the model holds no schema".to_owned());
            return Err(refused.into());
        }
        self.asked
            .of(Call {
                prompt: prompt.to_owned(),
                max_tokens,
                temperature,
                element: Some(element_schema.clone()),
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

/// A gateway that answers the anchored texts it was made with, and fails to
/// read any other.
#[derive(Default)]
pub struct Anchored {
    pub held: BTreeMap<ResourceId, AnchoredTextAnswer>,
    pub asked: Asked<ResourceId>,
}

impl AnchoredText for Anchored {
    async fn ask(&self, resource_id: &ResourceId) -> Result<AnchoredTextAnswer, TransportError> {
        self.asked.of(resource_id.clone()).await;
        self.held.get(resource_id).cloned().ok_or_else(|| {
            TransportError::without_response("the gateway is away", TransportErrorCode::Error)
        })
    }
}

/// What a wait for the index comes to, where a test states it.
#[derive(Default)]
pub struct Smelt {
    pub settled: Option<Result<Option<SmeltSettledOutcome>, Unsignalled>>,
    pub asked: Asked<(ResourceId, String, Duration)>,
}

impl SmeltWaits for Smelt {
    async fn when_settled(
        &self,
        resource_id: &ResourceId,
        checksum: &str,
        within: Duration,
    ) -> Result<Option<SmeltSettledOutcome>, Unsignalled> {
        self.asked
            .of((resource_id.clone(), checksum.to_owned(), within))
            .await;
        self.settled
            .clone()
            .unwrap_or_else(|| Err(Unsignalled::Failed("nothing states a decision".into())))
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

/// What keeps each thing that was gone without, in order.
pub struct Counted<T>(Asked<T>);

impl<T> Default for Counted<T> {
    fn default() -> Self {
        Counted(Asked::default())
    }
}

impl<T: Clone> Counted<T> {
    pub fn all(&self) -> Vec<T> {
        self.0.all()
    }
}

impl Degraded for Counted<Projection> {
    fn note(&self, projection: Projection) {
        self.0.held().push(projection);
    }
}

impl SearchesDegraded for Counted<SearchSource> {
    fn note(&self, source: SearchSource) {
        self.0.held().push(source);
    }
}
