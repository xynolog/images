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
//! `crate::apply` reads that thing from the store, and writes there what the
//! fold answers.
//!
//! The graph says what the record says. A resource is dated when its event
//! was recorded and is by whom the event records; an annotation is by the
//! creator its event records, and was made with what that event says it was;
//! a changed annotation is dated as changed when the change was recorded, and
//! what it was changed with is not the graph's. A conversation is dated at
//! its first turn, and what is its is said by its events alone: they name no
//! resource whose log they are of. Nothing here reads a clock
//! (`clippy.toml`), and nothing derives who a thing is by from who sent its
//! event (`tests/census.rs`): for work a person asked a worker for, the
//! sender is the worker.
//!
//! Every event is folded so that folding it again changes nothing. A frame
//! can be delivered twice, and a history is replayed from its beginning
//! whenever a resource or a conversation is rebuilt.

use std::fmt;

use serde_json::{Map, Value};
use xynolog::channels::{
    ConversationRunStarted, MarkAdded, MarkBodyUpdated, MarkEntityTagAdded, MarkEntityTagRemoved,
    MarkRemoved, Recorded, YieldCreated, YieldTurnAdded,
};
use xynolog::read_as;
use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, AnnotationBodies, AnnotationBody, AnnotationId, BodyOperation, ConversationId,
    Representation, RepresentationRel, ResourceCreatedPayload, ResourceDescriptor,
    ResourceDescriptorContext, ResourceDescriptorRepresentations, ResourceId, StoredEventResponse,
};
use xynolog_graph::store::{AddedTurn, GraphTurn, ResourceChange};

use crate::folded::Folded;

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
    /// `store_turn`: stored, in place of any turn of its id in its
    /// conversation.
    StoreTurn(AddedTurn),
    /// `give_texts`: the conversation refers to each of them, once.
    GiveTexts(ConversationId, Vec<ResourceId>),
}

/// An event on an annotation, which the fold answers once it has seen what
/// the graph holds of that annotation.
#[derive(Debug, Clone, PartialEq)]
pub enum Annotated {
    /// `mark:added`: the annotation as the record holds it, with what the
    /// event says it was made with on it.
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
    pub fn given(self, held: Option<&Annotation>) -> Result<Become, Refused> {
        match (self, held) {
            // Made once: an annotation added again would lose every change
            // made to its body since.
            (Annotated::Added(_), Some(_)) => Ok(Become::AsItIs),
            // The record's creator is the party that asked. The graph makes
            // none up.
            (Annotated::Added(annotation), None) if annotation.creator.is_none() => {
                Err(Refused::NoCreator(annotation.id))
            }
            (Annotated::Added(annotation), None) => {
                Ok(Become::Written(Write::StoreAnnotation(annotation)))
            }
            (Annotated::BodyUpdated { .. }, None) => Ok(Become::PassedBy),
            (
                Annotated::BodyUpdated {
                    operations,
                    modified,
                },
                Some(held),
            ) => {
                let body = operated(items_of(held), operations);
                let mut updates = Map::new();
                updates.insert(
                    "body".to_owned(),
                    serde_json::to_value(body).expect("a body is written as JSON"),
                );
                // The moment the record says the body changed, which is what
                // the record's view stamps on the annotation.
                updates.insert("modified".to_owned(), Value::from(modified));
                Ok(Become::Written(Write::UpdateAnnotation(
                    held.id.clone(),
                    updates,
                )))
            }
        }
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
    pub fn given(self, held: Option<&ResourceDescriptor>) -> Become {
        let Some(resource) = held else {
            return Become::AsItIs;
        };
        // A resource's entity types are a set: one added twice is there once.
        let held = resource_entity_types(resource);
        let kept = match self {
            Tagged::Added(tag) if held.contains(&tag) => return Become::AsItIs,
            Tagged::Added(tag) => held.iter().cloned().chain([tag]).collect(),
            Tagged::Removed(tag) if !held.contains(&tag) => return Become::AsItIs,
            Tagged::Removed(tag) => held.iter().filter(|kept| **kept != tag).cloned().collect(),
        };
        Become::Written(Write::ChangeResource(
            resource.id.clone(),
            ResourceChange::EntityTypes(kept),
        ))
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
    /// A `mark:added` whose annotation, this one, records no creator.
    NoCreator(AnnotationId),
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refused::NoResource => f.write_str("it names no resource"),
            Refused::NoCreator(annotation_id) => {
                write!(f, "it records annotation {annotation_id} with no creator")
            }
        }
    }
}

impl std::error::Error for Refused {}

/// What one recorded event asks of the graph. An event of a type the fold
/// has no use for leaves it as it is: a resource's history holds events that
/// are the views' alone, and a conversation's what the record alone answers.
pub fn fold(event: &StoredEventResponse) -> Result<Fold, Unfolded> {
    let Some(folded) = Folded::of(&event.r#type) else {
        return Ok(Fold::Now(Become::AsItIs));
    };
    let written = |write| Fold::Now(Become::Written(write));
    Ok(match folded {
        Folded::Created => {
            let created = own::<YieldCreated>(event)?;
            written(Write::StoreResource(Box::new(described(event, created)?)))
        }
        Folded::Archived => written(Write::ChangeResource(
            resource_of(event)?,
            ResourceChange::Archived(true),
        )),
        Folded::Unarchived => written(Write::ChangeResource(
            resource_of(event)?,
            ResourceChange::Archived(false),
        )),
        Folded::Added => {
            // What it was made with is said by the event, and never by the annotation in its payload.
            let annotation = Annotation {
                instrument: event.instrument.clone(),
                ..own::<MarkAdded>(event)?.annotation
            };
            Fold::OnAnnotation(
                annotation.id.clone(),
                Annotated::Added(Box::new(annotation)),
            )
        }
        Folded::Removed => written(Write::DeleteAnnotation(
            own::<MarkRemoved>(event)?.annotation_id,
        )),
        Folded::BodyUpdated => {
            let updated = own::<MarkBodyUpdated>(event)?;
            Fold::OnAnnotation(
                updated.annotation_id,
                Annotated::BodyUpdated {
                    operations: updated.operations,
                    modified: event.timestamp.clone(),
                },
            )
        }
        Folded::EntityTagAdded => {
            let resource_id = resource_of(event)?;
            let tag = own::<MarkEntityTagAdded>(event)?.entity_type;
            Fold::OnResource(resource_id, Tagged::Added(tag))
        }
        Folded::EntityTagRemoved => {
            let resource_id = resource_of(event)?;
            let tag = own::<MarkEntityTagRemoved>(event)?.entity_type;
            Fold::OnResource(resource_id, Tagged::Removed(tag))
        }
        Folded::TurnAdded => {
            let added = own::<YieldTurnAdded>(event)?;
            written(Write::StoreTurn(AddedTurn {
                conversation_id: added.conversation_id,
                turn_id: added.turn_id,
                turn: GraphTurn {
                    prior_turn_id: added.prior_turn_id,
                    resource_id: added.message.resource_id,
                },
                created: event.timestamp.clone(),
            }))
        }
        Folded::RunStarted => {
            let started = own::<ConversationRunStarted>(event)?;
            let given = started.given.into_iter().map(|text| text.resource_id);
            written(Write::GiveTexts(started.conversation_id, given.collect()))
        }
    })
}

/// A recorded event's own payload, read as its channel's event.
fn own<C: Recorded>(event: &StoredEventResponse) -> Result<C::Event, Unfolded> {
    read_as(Value::Object(event.payload.clone())).map_err(Unfolded::Unread)
}

/// The resource whose event it is: an event of a resource's that names none
/// is refused.
fn resource_of(event: &StoredEventResponse) -> Result<ResourceId, Unfolded> {
    event
        .resource_id
        .clone()
        .ok_or(Unfolded::Refused(Refused::NoResource))
}

/// The resource a `yield:created` records, as the graph is given it: named
/// and typed by its payload, with the one representation it was created
/// with, dated when the event was recorded, and by whom the record says. Who
/// made it and what it was made with are the views' to keep.
fn described(
    event: &StoredEventResponse,
    created: ResourceCreatedPayload,
) -> Result<ResourceDescriptor, Unfolded> {
    let mut representation = Representation::new(created.format.0);
    representation.checksum = Some(created.content_checksum);
    representation.rel = Some(RepresentationRel::Display);
    // The location lives on the representation, its one home.
    representation.storage_uri = created.storage_uri;
    let mut resource = ResourceDescriptor::new(
        ResourceDescriptorContext::Text("https://schema.org/".to_owned()),
        resource_of(event)?,
        created.name,
        ResourceDescriptorRepresentations::List(vec![representation]),
    );
    resource.entity_types = created.entity_types;
    resource.archived = Some(false);
    resource.date_created = Some(event.timestamp.clone());
    resource.was_attributed_to = Some(created.was_attributed_to);
    resource.made_as = created.made_as;
    Ok(resource)
}

/// The items of an annotation's body, in order: none where it has none.
fn items_of(annotation: &Annotation) -> Vec<AnnotationBody> {
    match &annotation.body {
        None => Vec::new(),
        Some(AnnotationBodies::AnnotationBody(item)) => vec![item.clone()],
        Some(AnnotationBodies::List(items)) => items.clone(),
    }
}

/// Whether two body items are the same item: of one type, with the same
/// `source` or the same `value`. What purpose either names is not asked: the
/// graph reads every link back as linking, and every tag as tagging.
fn same_item(one: &AnnotationBody, other: &AnnotationBody) -> bool {
    match (one, other) {
        (AnnotationBody::SpecificResource(one), AnnotationBody::SpecificResource(other)) => {
            one.source == other.source
        }
        (AnnotationBody::TextualBody(one), AnnotationBody::TextualBody(other)) => {
            one.value == other.value
        }
        _ => false,
    }
}

/// Where in a body an item is; `None` where it is not there.
fn at(body: &[AnnotationBody], item: &AnnotationBody) -> Option<usize> {
    body.iter().position(|held| same_item(held, item))
}

/// A body, with its operations applied to it in order. `add` adds an item
/// the body does not hold, and a reference holds one link: a link takes the
/// place of the one the body holds, where it was, and any other item is
/// appended. `remove` takes an item out, and `replace` puts one in another's
/// place. An operation on an item the body does not hold changes nothing.
fn operated(mut body: Vec<AnnotationBody>, operations: Vec<BodyOperation>) -> Vec<AnnotationBody> {
    for operation in operations {
        match operation {
            BodyOperation::BodyOperationAdd(add) => {
                if at(&body, &add.item).is_some() {
                    continue;
                }
                let link = body
                    .iter()
                    .position(|held| matches!(held, AnnotationBody::SpecificResource(_)));
                match (&add.item, link) {
                    (AnnotationBody::SpecificResource(_), Some(link)) => body[link] = add.item,
                    _ => body.push(add.item),
                }
            }
            BodyOperation::BodyOperationRemove(remove) => {
                if let Some(held) = at(&body, &remove.item) {
                    body.remove(held);
                }
            }
            BodyOperation::BodyOperationReplace(replace) => {
                if let Some(held) = at(&body, &replace.old_item) {
                    body[held] = replace.new_item;
                }
            }
        }
    }
    body
}
