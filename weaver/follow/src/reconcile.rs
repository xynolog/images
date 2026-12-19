//! Reconcile's question of one resource: does the graph hold what it is to
//! hold of what the record says? (protocol/contract/WEAVER.md § Reconcile)
//!
//! Nothing here reads a store or the record. `crate::weaver` asks it of each
//! resource of the catalog, in the resource's own turn, and heals the ones
//! it answers a reason for.
//!
//! The graph is no copy of a view. An annotation in it is held to what
//! `xynolog-graph`'s codec says the graph is to hold of the record's, so
//! that storing more of an annotation, or less, changes what is compared
//! with no second list to keep.

use std::collections::{BTreeMap, BTreeSet};

use xynolog::resources::resource_entity_types;
use xynolog::types::{Annotation, AnnotationId, ResourceDescriptor};
use xynolog_graph::codec::{CodecError, intended_graph_annotation};

/// How the graph differs from the record in what it holds of a resource. One
/// that differs in several ways is given the first of them, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Divergence {
    /// The graph has no such resource.
    MissingNode,
    /// Its archived flag differs.
    ArchivedMismatch,
    /// Its entity types differ.
    EntityTypesMismatch,
    /// The graph and the record do not hold the same annotations of it. One
    /// the record states no creator of, and the graph does not hold, is no
    /// such difference.
    AnnotationSetMismatch,
    /// The record states no creator of an annotation in the graph.
    AnnotationCreatorUnrecorded,
    /// An annotation in the graph is not what the graph is to hold of the
    /// record's.
    AnnotationContentMismatch,
}

impl Divergence {
    /// The word WEAVER.md names it by.
    pub fn as_str(self) -> &'static str {
        match self {
            Divergence::MissingNode => "missing-node",
            Divergence::ArchivedMismatch => "archived-mismatch",
            Divergence::EntityTypesMismatch => "entity-types-mismatch",
            Divergence::AnnotationSetMismatch => "annotation-set-mismatch",
            Divergence::AnnotationCreatorUnrecorded => "annotation-creator-unrecorded",
            Divergence::AnnotationContentMismatch => "annotation-content-mismatch",
        }
    }
}

/// How the resource the graph holds differs from the one the catalog lists.
/// Nothing is asked here of the annotations on it.
pub fn of_resource(
    listed: &ResourceDescriptor,
    held: Option<&ResourceDescriptor>,
) -> Option<Divergence> {
    let Some(held) = held else {
        return Some(Divergence::MissingNode);
    };
    // A resource that states nothing of it is not archived.
    if (held.archived == Some(true)) != (listed.archived == Some(true)) {
        return Some(Divergence::ArchivedMismatch);
    }
    // A resource's entity types are a set.
    let entity_types =
        |resource| -> BTreeSet<&String> { resource_entity_types(resource).iter().collect() };
    if entity_types(held) != entity_types(listed) {
        return Some(Divergence::EntityTypesMismatch);
    }
    None
}

/// How the annotations the graph holds on a resource differ from the ones
/// the record's view holds on it. It fails where the codec says the graph
/// can hold nothing of an annotation, for another reason than that the
/// record states no creator of it.
pub fn of_annotations(
    recorded: &[Annotation],
    held: &[Annotation],
) -> Result<Option<Divergence>, CodecError> {
    let held: BTreeMap<&AnnotationId, &Annotation> = held
        .iter()
        .map(|annotation| (&annotation.id, annotation))
        .collect();
    // One the record states no creator of, the fold refuses: a graph without
    // it is as the record leaves it.
    let recorded: BTreeMap<&AnnotationId, &Annotation> = recorded
        .iter()
        .map(|annotation| (&annotation.id, annotation))
        .filter(|(id, annotation)| annotation.creator.is_some() || held.contains_key(id))
        .collect();
    if !held.keys().eq(recorded.keys()) {
        return Ok(Some(Divergence::AnnotationSetMismatch));
    }
    for (in_graph, of_record) in held.values().zip(recorded.values()) {
        // One the graph cannot hold at all. It is named as that, and is no
        // failure of the pass.
        if of_record.creator.is_none() {
            return Ok(Some(Divergence::AnnotationCreatorUnrecorded));
        }
        if **in_graph != intended_graph_annotation(of_record)? {
            return Ok(Some(Divergence::AnnotationContentMismatch));
        }
    }
    Ok(None)
}
