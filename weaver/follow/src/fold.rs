//! The fold: what each recorded event asks of the graph
//! (protocol/contract/WEAVER.md § The fold). Protocol's
//! `specs/src/weaver/fold-cases.json` holds it to every rule, and
//! `tests/fold_cases.rs` runs it.
//!
//! The fold reads no store and writes none. Of one event it answers what the
//! graph must become: a write, in the terms the store takes it
//! (`xynolog_graph::store::GraphDatabase`); or, where that turns on what the
//! graph holds already, the one thing it must see first (the annotation or
//! the resource the event names), and what the graph must become given it.
//! Whoever holds the store reads that thing, and writes what the fold
//! answers.
//!
//! The graph says what the record says. A resource is dated when its event
//! was recorded and is by whom the event records; an annotation is by the
//! creator its event records; a changed annotation is dated as changed when
//! the change was recorded. Nothing here reads a clock (`clippy.toml`), and
//! nothing derives who a thing is by from who sent its event
//! (`tests/census.rs`): for work a person asked a worker for, the sender is
//! the worker.
//!
//! Every event is folded so that folding it again changes nothing. A frame
//! can be delivered twice, and a history is replayed from its beginning
//! whenever a resource is rebuilt.

use serde_json::{Map, Value};
use xynolog::types::{
    Annotation, AnnotationId, BodyOperation, ResourceDescriptor, ResourceId, StoredEventResponse,
};
use xynolog_graph::store::ResourceChange;

/// What an event asks of the graph, before the graph is read.
#[derive(Debug, Clone, PartialEq)]
pub enum Fold {
    /// What the graph must become, whatever it holds.
    Now(Become),
    /// What the graph must become turns on the annotation of this id it
    /// holds: `Annotated::given` says what.
    OnAnnotation(AnnotationId, Annotated),
    /// What the graph must become turns on the resource of this id it holds:
    /// `Tagged::given` says what.
    OnResource(ResourceId, Tagged),
}

/// What the graph must become for an event.
#[derive(Debug, Clone, PartialEq)]
pub enum Become {
    /// Written so.
    Written(Write),
    /// As it is: it says what the event says already, or the event is of a
    /// type the fold has no use for.
    AsItIs,
    /// As it is, for a body update of an annotation the graph does not hold:
    /// the update is passed by, and counted as applied.
    PassedBy,
}

/// A write of the graph, as the store takes it: each is one of
/// `GraphDatabase`'s writes, by the arguments it takes.
#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    /// `create_resource`: stored, in place of any resource of its id.
    StoreResource(Box<ResourceDescriptor>),
    /// `update_resource`.
    ChangeResource(ResourceId, ResourceChange),
    /// `create_annotation`.
    StoreAnnotation(Box<Annotation>),
    /// `update_annotation`: the fields named replaced, by the names the wire
    /// gives them.
    UpdateAnnotation(AnnotationId, Map<String, Value>),
    /// `delete_annotation`: one the graph does not hold is no failure.
    DeleteAnnotation(AnnotationId),
}

/// An event on an annotation, which the fold answers once it has seen what
/// the graph holds of that annotation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Annotated {
    /// `mark:added`, with the annotation as the record holds it.
    Added(Box<Annotation>),
    /// `mark:body-updated`: its operations, in order, and when the record
    /// says the body changed.
    BodyUpdated {
        operations: Vec<BodyOperation>,
        modified: String,
    },
}

impl Annotated {
    /// What the graph must become, given the annotation it holds of this
    /// one's id. Refused for an annotation the graph cannot take as it is
    /// recorded.
    pub fn given(self, _held: Option<&Annotation>) -> Result<Become, Refused> {
        Ok(Become::AsItIs)
    }
}

/// An entity tag added to a resource or taken from it, which the fold
/// answers once it has seen the tags the graph holds of that resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tagged {
    /// `mark:entity-tag-added`.
    Added(String),
    /// `mark:entity-tag-removed`.
    Removed(String),
}

impl Tagged {
    /// What the graph must become, given the resource it holds.
    pub fn given(self, _held: Option<&ResourceDescriptor>) -> Become {
        Become::AsItIs
    }
}

/// Why the fold answers nothing of an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfolded {
    /// The event is recorded as the graph cannot take it. It is taken as
    /// nothing, and counted (WEAVER.md § What it has applied).
    Refused(Refused),
    /// The event's payload is not its type's, as its reader says. Nothing is
    /// decided of it: it is not taken.
    Unread(String),
}

/// What an event the graph cannot take as it is recorded lacks. The graph
/// makes none of it up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// An event of a resource's that names no resource.
    NoResource,
    /// A `yield:created` that records no `wasAttributedTo`.
    NoAttribution,
    /// A `mark:added` whose annotation, this one, records no creator.
    NoCreator(AnnotationId),
}

/// What one recorded event asks of the graph. An event of a type the fold
/// has no use for leaves it as it is: a resource's history holds events that
/// are the views' alone.
pub fn fold(_event: &StoredEventResponse) -> Result<Fold, Unfolded> {
    Ok(Fold::Now(Become::AsItIs))
}
