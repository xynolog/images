//! One recorded event, applied to the graph: what the fold asks to see is
//! read from the store, and what it answers is written there.
//!
//! This is the one mapping from what the fold answers to what a store is
//! called with. The follower applies each event by it, and
//! `tests/fold_cases.rs` each event of Protocol's fold table.

use std::fmt;

use xynolog::types::StoredEventResponse;
use xynolog_graph::store::{GraphDatabase, GraphError};

use crate::fold::{Become, Fold, Refused, Unfolded, Write, fold};

/// Why an event was not applied.
#[derive(Debug)]
pub enum Unapplied {
    /// It is recorded as the graph cannot take it. It is taken as nothing,
    /// and counted (WEAVER.md § What it has applied).
    Refused(Refused),
    /// Its payload is not its type's, as its reader says. Nothing is decided
    /// of it: its log stops there.
    Unread(String),
    /// The store did not answer what the fold asked to see, or did not take
    /// what it answered: its log stops there.
    Graph(GraphError),
}

impl fmt::Display for Unapplied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unapplied::Refused(refused) => refused.fmt(f),
            Unapplied::Unread(fault) => write!(f, "its payload is not its type's: {fault}"),
            Unapplied::Graph(failed) => failed.fmt(f),
        }
    }
}

impl std::error::Error for Unapplied {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            // Each is said whole by this error: what it says has a source of
            // its own where it has one.
            Unapplied::Refused(refused) => refused.source(),
            Unapplied::Unread(_) => None,
            Unapplied::Graph(failed) => failed.source(),
        }
    }
}

impl From<Unfolded> for Unapplied {
    fn from(unfolded: Unfolded) -> Unapplied {
        match unfolded {
            Unfolded::Refused(refused) => Unapplied::Refused(refused),
            Unfolded::Unread(fault) => Unapplied::Unread(fault),
        }
    }
}

impl From<Refused> for Unapplied {
    fn from(refused: Refused) -> Unapplied {
        Unapplied::Refused(refused)
    }
}

impl From<GraphError> for Unapplied {
    fn from(failed: GraphError) -> Unapplied {
        Unapplied::Graph(failed)
    }
}

/// Apply one recorded event to the graph. An event that asks nothing of it
/// is applied, and leaves it as it was.
pub async fn apply<G: GraphDatabase>(
    graph: &G,
    event: &StoredEventResponse,
) -> Result<(), Unapplied> {
    let answered = match fold(event)? {
        Fold::Now(answered) => answered,
        Fold::OnAnnotation(annotation_id, annotated) => {
            let held = graph.get_annotation(&annotation_id).await?;
            annotated.given(held.as_ref())?
        }
        Fold::OnResource(resource_id, tagged) => {
            let held = graph.get_resource(&resource_id).await?;
            tagged.given(held.as_ref())
        }
    };
    match answered {
        Become::Written(answer) => Ok(write(graph, answer).await?),
        Become::AsItIs | Become::PassedBy => Ok(()),
    }
}

/// Write what the fold answers, in the store's own terms.
async fn write<G: GraphDatabase>(graph: &G, write: Write) -> Result<(), GraphError> {
    match write {
        Write::StoreResource(resource) => graph.create_resource(&resource).await.map(drop),
        Write::ChangeResource(resource_id, change) => {
            graph.update_resource(&resource_id, &change).await.map(drop)
        }
        Write::StoreAnnotation(annotation) => graph.create_annotation(&annotation).await.map(drop),
        Write::UpdateAnnotation(annotation_id, updates) => graph
            .update_annotation(&annotation_id, &updates)
            .await
            .map(drop),
        Write::DeleteAnnotation(annotation_id) => graph.delete_annotation(&annotation_id).await,
        Write::StoreTurn(turn) => graph.store_turn(&turn).await,
        Write::GiveTexts(conversation_id, given) => {
            graph.give_texts(&conversation_id, &given).await
        }
    }
}
