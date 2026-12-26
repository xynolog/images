//! Reconcile's question of one resource, or of one conversation: does the
//! graph hold what it is to hold of what the record says?
//! (protocol/contract/WEAVER.md § Reconcile)
//!
//! Nothing here reads a store or the record. `crate::weaver` asks it of each
//! resource of the catalog and of each conversation, in its own turn, and
//! heals the ones it answers a reason for.
//!
//! The graph is no copy of a view. An annotation in it is held to what
//! `xynolog-graph`'s codec says the graph is to hold of the record's, so
//! that storing more of an annotation, or less, changes what is compared
//! with no second list to keep. A conversation has no view, and is held to
//! what the fold makes of its log.

use std::collections::{BTreeMap, BTreeSet};

use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, AnnotationId, ResourceDescriptor, ResourceId, StoredEventResponse, TurnId,
};
use xynolog_graph::codec::{CodecError, intended_graph_annotation};
use xynolog_graph::store::{GraphConversation, GraphTurn};

use crate::fold::{Become, Fold, Unfolded, Write, fold};

/// How the graph differs from the record in what it holds of a resource, or
/// of a conversation. One that differs in several ways is given the first of
/// them, in this order.
/// The word for each is its row's in `weaver/messages` (`crate::said`).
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
    /// The graph has no such conversation.
    MissingConversation,
    /// The graph and its log do not hold the same turns of it, each after the
    /// same one and with the same message.
    ConversationTurnsMismatch,
    /// They do not say a model was given the same texts in it.
    ConversationGivenMismatch,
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

/// What a conversation's log has the graph hold of it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Logged {
    turns: BTreeMap<TurnId, GraphTurn>,
    given: BTreeSet<ResourceId>,
}

impl Logged {
    /// Take in the next event of its log, by the fold the graph was built by.
    pub fn take(&mut self, event: &StoredEventResponse) -> Result<(), Unfolded> {
        if let Fold::Now(Become::Written(write)) = fold(event)? {
            match write {
                Write::StoreTurn(added) => {
                    self.turns.insert(added.turn_id, added.turn);
                }
                Write::GiveTexts(_, given) => self.given.extend(given),
                // No conversation's log holds an event that asks for another.
                Write::StoreResource(_)
                | Write::ChangeResource(..)
                | Write::StoreAnnotation(_)
                | Write::UpdateAnnotation(..)
                | Write::DeleteAnnotation(_) => {}
            }
        }
        Ok(())
    }
}

/// How the conversation the graph holds differs from what its log has it
/// hold.
pub fn of_conversation(logged: &Logged, held: Option<&GraphConversation>) -> Option<Divergence> {
    let Some(held) = held else {
        return Some(Divergence::MissingConversation);
    };
    if held.turns != logged.turns {
        return Some(Divergence::ConversationTurnsMismatch);
    }
    if held.given != logged.given {
        return Some(Divergence::ConversationGivenMismatch);
    }
    None
}
