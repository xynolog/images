//! The work a Smelter plans when it starts.

use std::collections::{BTreeMap, BTreeSet};

use xynolog::types::{AnnotationId, ResourceDescriptor, ResourceId};
use xynolog_vectors::store::{AnnotationStamp, Declined, ResourceStamp};

pub use xynolog::types::Annotation;

/// What the catalog says of a resource whose media type has text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embeddable {
    pub checksum: Option<String>,
    pub media_type: String,
    pub entity_types: BTreeSet<String>,
    pub yields_geometry: bool,
}

/// One item of planned work.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    Embed(ResourceId),
    Restamp(ResourceId),
    Reanchor(ResourceId),
    Purge(ResourceId),
    EmbedAnnotation {
        resource: ResourceId,
        annotation: Box<Annotation>,
    },
    RestampAnnotation {
        resource: ResourceId,
        annotation: AnnotationId,
    },
    PurgeAnnotation(AnnotationId),
}

/// What the index and the anchored-text store hold when a start reads them.
#[derive(Debug, Clone, Default)]
pub struct Held {
    pub resources: BTreeMap<ResourceId, ResourceStamp>,
    pub declined: BTreeMap<ResourceId, Declined>,
    pub annotations: BTreeMap<AnnotationId, AnnotationStamp>,
    pub anchored: BTreeSet<String>,
}

pub fn quotes_text(annotation: &Annotation) -> bool {
    let _ = annotation;
    false
}

pub fn classify_embeddable(resources: &[ResourceDescriptor]) -> BTreeMap<ResourceId, Embeddable> {
    let _ = resources;
    BTreeMap::new()
}

pub fn plan_reconcile(
    held: &Held,
    embeddable: &BTreeMap<ResourceId, Embeddable>,
    live: &[(ResourceId, Annotation)],
) -> Vec<Work> {
    let _ = (held, embeddable, live);
    Vec::new()
}
