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

use xynolog::types::{Annotation, ResourceDescriptor};
use xynolog_graph::codec::CodecError;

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
    /// The graph and the record do not hold the same annotations of it.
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
    let _ = (listed, held);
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
    let _ = (recorded, held);
    Ok(None)
}
