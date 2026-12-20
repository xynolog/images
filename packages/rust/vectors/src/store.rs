//! The index, as a service asks it: what is written to it, what a search
//! answers, and the errors.
//!
//! A resource's text is kept as chunks, a point for each, and an annotation's
//! quote as one point. A resource whose bytes gave no text is declined: what
//! is remembered of it is no point, and nothing searches it. The index states
//! what made its points once, for all of them, by its stamp.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use serde_json::Value;
use xynolog::types::{AnnotationId, Motivation, ResourceId};

use crate::embedding::EmbeddingError;

/// One chunk of a resource's text, and its vector.
#[derive(Debug, Clone, PartialEq)]
pub struct EmbeddingChunk {
    /// Where the chunk is among its resource's, counted from 0.
    pub chunk_index: u32,
    pub text: String,
    pub embedding: Vec<f64>,
}

/// What a point of an annotation says, besides its vector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationPayload {
    pub annotation_id: AnnotationId,
    pub resource_id: ResourceId,
    pub motivation: Motivation,
    pub entity_types: Vec<String>,
    /// The text the annotation quotes.
    pub exact_text: String,
    /// Whether the quoted text was read from pixels.
    pub machine_read: bool,
}

/// What a resource's points say of it as a whole: the bytes they were made
/// of, its entity types, and whether its text was read from pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceStamp {
    pub content_checksum: Option<String>,
    pub media_type: Option<String>,
    pub entity_types: Vec<String>,
    pub machine_read: bool,
}

/// What the index remembers of a resource whose bytes gave no text to index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declined {
    pub content_checksum: String,
    pub media_type: String,
    /// Why no text was read.
    pub reason: String,
}

/// What an annotation's point says of it, without its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationStamp {
    /// The resource it is on; `None` for a point that names none.
    pub resource_id: Option<ResourceId>,
    pub entity_types: Vec<String>,
}

/// What a search answers of one point.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorSearchResult {
    pub score: f64,
    pub resource_id: ResourceId,
    pub text: String,
    /// The annotation the point is of; `None` for a chunk's.
    pub annotation_id: Option<AnnotationId>,
    /// `None` for a point that states none.
    pub entity_types: Option<Vec<String>>,
    pub machine_read: bool,
}

/// Which points a search may answer: every member that is stated holds of
/// each one it answers. An entity type matches a point that lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchFilter {
    /// A point lists at least one of these; none stated filters nothing.
    pub entity_types: Vec<String>,
    /// A point lists none of these.
    pub exclude_entity_types: Vec<String>,
    pub resource_id: Option<ResourceId>,
    pub exclude_resource_id: Option<ResourceId>,
    pub motivation: Option<Motivation>,
}

/// How much a search answers, and of what.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchOptions {
    pub limit: usize,
    /// The least score a point answered has.
    pub score_threshold: Option<f64>,
    pub filter: Option<SearchFilter>,
}

/// What a store asks when it makes a collection of the provider's vectors:
/// how wide they are. A store holds it as it was handed, and asks it then
/// alone.
pub type Dimensions = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<usize, EmbeddingError>> + Send>> + Send + Sync,
>;

/// What went wrong asking the index.
#[derive(Debug)]
pub enum StoreError {
    /// The index has no collection the store was asked to read: no store
    /// has made it yet.
    CollectionAbsent(String),
    /// Two vectors that are not as wide as each other, which no search
    /// compares.
    Widths { one: usize, other: usize },
    /// A point says what no store writes: an id that is no id, or a member
    /// of another type.
    Payload(String),
    /// The index's server answered with what the store could not take.
    Answered(String),
    /// The index's server could not be reached, or broke off.
    Unreached(String),
    /// The store could not be made ready to ask its server: a token no
    /// request can carry, or no client to carry it.
    Setup(String),
    /// How wide the provider's vectors are could not be measured, for a
    /// collection the store was to make.
    Width(EmbeddingError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::CollectionAbsent(said) => f.write_str(said),
            StoreError::Widths { one, other } => write!(
                f,
                "a vector of {one} numbers cannot be compared with one of {other}"
            ),
            StoreError::Payload(said)
            | StoreError::Answered(said)
            | StoreError::Unreached(said)
            | StoreError::Setup(said) => f.write_str(said),
            StoreError::Width(failed) => {
                write!(f, "the provider's vectors were not measured: {failed}")
            }
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            StoreError::Width(failed) => Some(failed),
            _ => None,
        }
    }
}

/// The index, as a service that searches it asks it.
pub trait VectorReader: Send + Sync {
    /// The resources' points nearest `embedding`, best first.
    fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> impl Future<Output = Result<Vec<VectorSearchResult>, StoreError>> + Send;

    /// The annotations' points nearest `embedding`, best first.
    fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> impl Future<Output = Result<Vec<VectorSearchResult>, StoreError>> + Send;

    /// The resources most like one, by its own chunks' vectors, best first:
    /// one result for each resource, cut to the limit in resources. The
    /// resource itself is never answered.
    fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> impl Future<Output = Result<Vec<VectorSearchResult>, StoreError>> + Send;

    /// What a resource's points say of it; `None` for a resource with no
    /// points.
    fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Option<ResourceStamp>, StoreError>> + Send;

    /// What is remembered of a resource's decline; `None` for a resource
    /// nothing is remembered of.
    fn get_declined(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<Option<Declined>, StoreError>> + Send;
}

/// The index, as the service that writes it asks it.
pub trait VectorStore: VectorReader {
    /// Put a resource's chunks, in place of every point it had and of what
    /// was remembered of a decline of it.
    fn upsert_resource_vectors(
        &self,
        resource_id: &ResourceId,
        chunks: &[EmbeddingChunk],
        content_checksum: &str,
        media_type: &str,
        entity_types: &[String],
        machine_read: bool,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Set the entity types every point of a resource says.
    fn update_resource_entity_types(
        &self,
        resource_id: &ResourceId,
        entity_types: &[String],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Put an annotation's point, in place of the one it had.
    fn upsert_annotation_vector(
        &self,
        embedding: &[f64],
        payload: &AnnotationPayload,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Set the entity types an annotation's point says.
    fn update_annotation_entity_types(
        &self,
        annotation_id: &AnnotationId,
        entity_types: &[String],
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Take every point of a resource, and what was remembered of a decline
    /// of it.
    fn delete_resource_vectors(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Take an annotation's point.
    fn delete_annotation_vector(
        &self,
        annotation_id: &AnnotationId,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Take the point of every annotation on a resource.
    fn delete_annotation_vectors_for_resource(
        &self,
        resource_id: &ResourceId,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Take a resource's points, and remember why it has none.
    fn decline_resource(
        &self,
        resource_id: &ResourceId,
        declined: &Declined,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// Take everything the index holds, and state `stamp` as what made it.
    fn make_anew(
        &self,
        stamp: &BTreeMap<String, Value>,
    ) -> impl Future<Output = Result<(), StoreError>> + Send;

    /// How many points the index holds: the resources' and the
    /// annotations'. What is remembered of a decline is no point.
    fn count(&self) -> impl Future<Output = Result<u64, StoreError>> + Send;

    /// Each resource's stamp.
    fn list_resource_stamps(
        &self,
    ) -> impl Future<Output = Result<BTreeMap<ResourceId, ResourceStamp>, StoreError>> + Send;

    /// Each annotation's stamp.
    fn list_annotation_stamps(
        &self,
    ) -> impl Future<Output = Result<BTreeMap<AnnotationId, AnnotationStamp>, StoreError>> + Send;

    /// What is remembered of each declined resource.
    fn list_declined(
        &self,
    ) -> impl Future<Output = Result<BTreeMap<ResourceId, Declined>, StoreError>> + Send;

    /// What the index states made it; `None` for an index that states
    /// nothing.
    fn index_stamp(
        &self,
    ) -> impl Future<Output = Result<Option<BTreeMap<String, Value>>, StoreError>> + Send;
}
