//! What a store answers in an order or a count its database does not
//! express: a listing of resources, filtered, ordered and paged; the order
//! annotations and conversations are answered in; and how many resources have each entity
//! type. The memory store and the Gremlin stores answer each from here, so
//! they cannot drift apart; Neo4j's store says the same in Cypher, of the
//! words and the phrase read here.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use jiff::Timestamp;
use xynolog::resources::{primary_representation, resource_entity_types};
use xynolog::types::{Annotation, ConversationId, ResourceDescriptor};

use crate::store::{EntityTypeCount, GraphError, Reference, ResourceListing, ResourceQuery};

/// The words every match must have, in lower case. None for a search of
/// only white space, which is then no search at all.
pub fn search_terms(search: &str) -> Vec<String> {
    search
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect()
}

/// The search as a name that answers it exactly or begins with it is
/// compared to: in lower case, without the white space around it.
pub fn search_phrase(search: &str) -> String {
    search.trim().to_lowercase()
}

/// How directly a resource answers a search: 0 named exactly that, 1 its
/// name begins with it, 2 its name has every word, 3 the rest. The rest are
/// those whose storage location or entity types had to supply a word, and
/// they rank last on purpose: whoever searches for "Marathon" wants the
/// document called Marathon before every file under a folder of that name.
fn search_rank(resource: &ResourceDescriptor, search: &str, terms: &[String]) -> u8 {
    let whole = search_phrase(search);
    let name = resource.name.to_lowercase();
    if name == whole {
        0
    } else if name.starts_with(&whole) {
        1
    } else if terms.iter().all(|term| name.contains(term.as_str())) {
        2
    } else {
        3
    }
}

/// Whether every word appears, each in the name, the storage location or
/// an entity type.
fn matches(resource: &ResourceDescriptor, terms: &[String]) -> bool {
    let name = resource.name.to_lowercase();
    let location = primary_representation(resource)
        .and_then(|representation| representation.storage_uri.as_deref())
        .map(str::to_lowercase);
    let types: Vec<String> = resource_entity_types(resource)
        .iter()
        .map(|entity_type| entity_type.to_lowercase())
        .collect();
    terms.iter().all(|term| {
        name.contains(term.as_str())
            || location
                .as_deref()
                .is_some_and(|location| location.contains(term.as_str()))
            || types
                .iter()
                .any(|entity_type| entity_type.contains(term.as_str()))
    })
}

/// When a resource was created; `None` for one that states no date, which
/// is earlier than any. A date that is no time is refused: a listing cannot
/// place it.
fn created(resource: &ResourceDescriptor) -> Result<Option<Timestamp>, GraphError> {
    match resource.date_created.as_deref() {
        None | Some("") => Ok(None),
        Some(stated) => {
            stated
                .parse::<Timestamp>()
                .map(Some)
                .map_err(|_| GraphError::ResourceUndated {
                    resource_id: resource.id.clone(),
                    created: stated.to_owned(),
                })
        }
    }
}

/// The page of `resources` a query answers, as `ResourceQuery` says.
/// Filters run before paging, so the total is of every match and not of the
/// page.
pub fn query_resources(
    resources: impl IntoIterator<Item = ResourceDescriptor>,
    query: &ResourceQuery,
) -> Result<ResourceListing, GraphError> {
    let terms = query
        .search
        .as_deref()
        .map(search_terms)
        .unwrap_or_default();
    let search = query.search.as_deref().filter(|_| !terms.is_empty());
    let mut placed = Vec::new();
    for resource in resources {
        let typed = query.entity_types.is_empty()
            || query
                .entity_types
                .iter()
                .any(|wanted| resource_entity_types(&resource).contains(wanted));
        let found = terms.is_empty() || matches(&resource, &terms);
        let filed = query
            .archived
            .is_none_or(|archived| resource.archived.unwrap_or(false) == archived);
        if typed && found && filed {
            let rank = search.map_or(0, |search| search_rank(&resource, search, &terms));
            placed.push(((rank, Reverse(created(&resource)?)), resource));
        }
    }
    placed.sort_by(|(one, first), (other, second)| {
        one.cmp(other)
            .then_with(|| first.id.as_str().cmp(second.id.as_str()))
    });
    let total = placed.len();
    let resources = placed
        .into_iter()
        .map(|(_, resource)| resource)
        .skip(query.offset)
        .take(query.limit)
        .collect();
    Ok(ResourceListing { resources, total })
}

/// When an annotation was made. A date that is no time is refused: it has no
/// place in an order.
fn made(annotation: &Annotation) -> Result<Timestamp, GraphError> {
    annotation
        .created
        .parse()
        .map_err(|_| GraphError::AnnotationUndated {
            annotation_id: annotation.id.clone(),
            created: annotation.created.clone(),
        })
}

/// Annotations in the one order a store answers them: newest first by the
/// moment each was made at, and by id where two were made at one.
pub fn newest_first(annotations: Vec<Annotation>) -> Result<Vec<Annotation>, GraphError> {
    let mut placed = annotations
        .into_iter()
        .map(|annotation| Ok((Reverse(made(&annotation)?), annotation)))
        .collect::<Result<Vec<_>, GraphError>>()?;
    placed.sort_by(|(one, first), (other, second)| {
        one.cmp(other)
            .then_with(|| first.id.as_str().cmp(second.id.as_str()))
    });
    Ok(placed
        .into_iter()
        .map(|(_, annotation)| annotation)
        .collect())
}

/// What refers to a resource, `annotations` and `conversations`, each
/// conversation with when it began, in the one order a store answers them.
pub fn references_newest_first(
    annotations: Vec<Annotation>,
    conversations: BTreeMap<ConversationId, String>,
) -> Result<Vec<Reference>, GraphError> {
    let mut placed = Vec::with_capacity(annotations.len() + conversations.len());
    for annotation in annotations {
        let at = made(&annotation)?;
        let id = annotation.id.to_string();
        placed.push((
            (Reverse(at), id),
            Reference::Annotation(Box::new(annotation)),
        ));
    }
    for (conversation_id, created) in conversations {
        let Ok(at) = created.parse::<Timestamp>() else {
            return Err(GraphError::ConversationUndated {
                conversation_id,
                created,
            });
        };
        let id = conversation_id.to_string();
        placed.push(((Reverse(at), id), Reference::Conversation(conversation_id)));
    }
    placed.sort_by(|(one, _), (other, _)| one.cmp(other));
    Ok(placed.into_iter().map(|(_, reference)| reference).collect())
}

/// How many of `resources` have each entity type: the most first, and by
/// name where two have as many.
pub fn entity_type_counts<'r>(
    resources: impl IntoIterator<Item = &'r ResourceDescriptor>,
) -> Vec<EntityTypeCount> {
    let mut counts: BTreeMap<&str, u64> = BTreeMap::new();
    for resource in resources {
        for entity_type in resource_entity_types(resource) {
            *counts.entry(entity_type).or_default() += 1;
        }
    }
    let mut counted: Vec<EntityTypeCount> = counts
        .into_iter()
        .map(|(entity_type, count)| EntityTypeCount {
            entity_type: entity_type.to_owned(),
            count,
        })
        .collect();
    // A stable sort keeps the names in order where two have as many.
    counted.sort_by_key(|counted| Reverse(counted.count));
    counted
}
