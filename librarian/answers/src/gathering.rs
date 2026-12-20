//! What both gathers, and an annotation's summary, have in common: what they
//! read by, why one is not answered, and the members of a gathered context
//! that both state.

use std::fmt;

use serde_json::json;
use xynolog::annotations::target_source;
use xynolog::resources::primary_representation;
use xynolog::types::{
    Annotation, GatheredContextMetadata, InvalidIdentifier, ResourceDescriptor, ResourceId,
    SemanticMatch,
};
use xynolog_graph::store::GraphError;
use xynolog_inference::error::InferenceError;
use xynolog_service::follower::RecordUnread;
use xynolog_vectors::store::{StoreError, VectorSearchResult};

use crate::grace::described_if_readable;
use crate::knowledge_graph::{DepthRefused, Unbuilt};
use crate::reads::Record;
use crate::resource_text::TextUnread;
use crate::window::{Unplaced, WindowRefused};

/// What a gather reads by: each a reference to what the binary hands over.
pub struct Sources<'a, R, C, A, G, W, V, I, D> {
    pub record: &'a R,
    pub content: &'a C,
    pub anchored: &'a A,
    pub graph: &'a G,
    pub weave: &'a W,
    pub vectors: &'a V,
    /// The Gatherer's model.
    pub model: &'a I,
    pub degraded: &'a D,
}

/// Why a gather, or a summary, is not answered. Its words are what the
/// failure channel carries.
#[derive(Debug)]
pub enum Ungathered {
    Window(WindowRefused),
    Depth(DepthRefused),
    /// What was asked about is not there, or is not what the request says
    /// it is.
    Absent(String),
    Unplaced(Unplaced),
    Record(RecordUnread),
    Text(TextUnread),
    Graph(Unbuilt),
    /// The graph failed at a read that builds no graph: of how many resources
    /// have each entity type, or of what refers to a resource.
    GraphUnread(GraphError),
    /// The graph's lists name what is no resource's id.
    Views(InvalidIdentifier),
    /// The index has no such collection.
    Index(StoreError),
    /// The wait for the index failed, and did not run out.
    Wait(String),
    /// The model failed at what the answer cannot be made without.
    Model(InferenceError),
}

impl fmt::Display for Ungathered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ungathered::Window(refused) => refused.fmt(f),
            Ungathered::Depth(refused) => refused.fmt(f),
            Ungathered::Absent(said) | Ungathered::Wait(said) => f.write_str(said),
            Ungathered::Unplaced(unplaced) => unplaced.fmt(f),
            Ungathered::Record(unread) => unread.fmt(f),
            Ungathered::Text(unread) => unread.fmt(f),
            Ungathered::Graph(unbuilt) => unbuilt.fmt(f),
            Ungathered::GraphUnread(failed) => failed.fmt(f),
            Ungathered::Views(invalid) => invalid.fmt(f),
            Ungathered::Index(failed) => failed.fmt(f),
            Ungathered::Model(failed) => failed.fmt(f),
        }
    }
}

impl std::error::Error for Ungathered {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Ungathered::Graph(unbuilt) => unbuilt.source(),
            Ungathered::GraphUnread(failed) => failed.source(),
            Ungathered::Index(failed) => failed.source(),
            Ungathered::Model(failed) => failed.source(),
            _ => None,
        }
    }
}

impl From<WindowRefused> for Ungathered {
    fn from(failed: WindowRefused) -> Self {
        Ungathered::Window(failed)
    }
}

impl From<DepthRefused> for Ungathered {
    fn from(failed: DepthRefused) -> Self {
        Ungathered::Depth(failed)
    }
}

impl From<Unplaced> for Ungathered {
    fn from(failed: Unplaced) -> Self {
        Ungathered::Unplaced(failed)
    }
}

impl From<RecordUnread> for Ungathered {
    fn from(failed: RecordUnread) -> Self {
        Ungathered::Record(failed)
    }
}

impl From<TextUnread> for Ungathered {
    fn from(failed: TextUnread) -> Self {
        Ungathered::Text(failed)
    }
}

impl From<Unbuilt> for Ungathered {
    fn from(failed: Unbuilt) -> Self {
        Ungathered::Graph(failed)
    }
}

impl From<InvalidIdentifier> for Ungathered {
    fn from(failed: InvalidIdentifier) -> Self {
        Ungathered::Views(failed)
    }
}

impl From<InferenceError> for Ungathered {
    fn from(failed: InferenceError) -> Self {
        Ungathered::Model(failed)
    }
}

/// The least score at which a passage is like another: what either gather
/// asks the index for.
pub(crate) const LIKE_ENOUGH: f64 = 0.5;

/// Refuse an annotation whose target names another resource than the one a
/// request says it is on.
pub(crate) fn refuse_on_another_resource(
    annotation: &Annotation,
    resource_id: &ResourceId,
) -> Result<(), Ungathered> {
    let on = target_source(&annotation.target);
    if on == resource_id {
        return Ok(());
    }
    Err(Ungathered::Absent(format!(
        "Annotation target resource ID ({on}) does not match expected resource ID ({resource_id})"
    )))
}

/// What the metadata of either context states of its resource: that it is a
/// document, and the language its primary representation states.
pub(crate) fn metadata_of(resource: &ResourceDescriptor) -> GatheredContextMetadata {
    GatheredContextMetadata {
        resource_type: Some("document".to_owned()),
        language: primary_representation(resource)
            .and_then(|primary| primary.language.clone())
            .filter(|language| !language.is_empty()),
        ..GatheredContextMetadata::default()
    }
}

/// What a search found, each named as the record names its resource, in the
/// order found. A match must say where it is from, so one whose resource the
/// record does not hold, cannot be read of, or names with nothing is left
/// out.
pub(crate) async fn similar_of(
    found: Vec<VectorSearchResult>,
    record: &impl Record,
) -> Vec<SemanticMatch> {
    let mut similar = Vec::new();
    for hit in found {
        let held = described_if_readable(record, &hit.resource_id).await;
        let Some(name) = held
            .map(|held| held.resource.name)
            .filter(|name| !name.is_empty())
        else {
            xynolog_logging::debug(
                "Semantic match dropped: the record holds no name for its resource",
                json!({"resourceId": hit.resource_id}),
            );
            continue;
        };
        similar.push(SemanticMatch {
            annotation_id: hit.annotation_id,
            entity_types: hit.entity_types,
            machine_read: hit.machine_read.then_some(true),
            ..SemanticMatch::new(hit.text, hit.resource_id, name, hit.score)
        });
    }
    similar
}
