//! The indexes a JanusGraph store keeps, derived from Protocol's graph
//! schema table (`xynolog_graph::schema`), and how the graph is held to
//! them when the store connects. A reader makes none of them.
//!
//! Under server-assigned ids a vertex is found by its kind's key, which
//! scans every vertex unless an index serves it, and is kept one of its key
//! only by a unique index that takes a lock. So each kind of node's key gets
//! a unique composite index, scoped to its label, with
//! `ConsistencyModifier.LOCK`; and each lookup a read finds vertices by a
//! value equal to gets a plain composite index, the only kind of read a
//! composite index serves. Which lookups those are is decided here, for
//! each by name, and a lookup the table gains fails the census below until
//! it is decided.
//!
//! JanusGraph indexes only what is written after an index is made: data
//! written before it is not found by it until it is reindexed, which a
//! store does not do. So the store makes its indexes only in a graph that
//! holds nothing, and refuses a graph that holds data without them, naming
//! each it lacks. Every index it keeps must be enabled, or the store is
//! refused, naming it.
//!
//! A JanusGraph takes in a change of its schema after the change is made:
//! it logs which elements changed, and a thread of its own reads that log
//! every few seconds and renews each in every transaction open by then.
//! JanusGraph 1.2.0 leaks there: where a request's transaction closes while
//! the thread renews an element in it, the thread is given a transaction of
//! its own, which nothing closes. It holds its read locks until the server
//! stops, and an index made later on a key the graph already has is never
//! registered, and so never enabled. Giving an index its lock is logged so,
//! even where the index is new. So making the indexes ends once the server
//! has taken them in, and the store has nothing open while it does. Another
//! client of the server can still have.

use serde::Deserialize;
use xynolog_graph::schema::nodes;
use xynolog_graph::store::GraphError;

use super::spelled;

/// An index the store keeps: its name, the label it is scoped to, its one
/// key as it is kept, and whether it keeps that key unique among its
/// label's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Index {
    pub(crate) name: String,
    pub(crate) label: String,
    pub(crate) key: String,
    pub(crate) unique: bool,
}

/// An index as JanusGraph's management shows it (`statements::indexes`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct Held {
    name: String,
    label: Option<String>,
    keys: Vec<String>,
    unique: bool,
    composite: bool,
    consistency: String,
    statuses: Vec<String>,
}

/// Whether a read finds vertices of `label` by a value equal to its
/// `lookup`, for each lookup the table names; `None` for one not decided.
fn found_by_its_value(label: &str, lookup: &str) -> Option<bool> {
    match (label, lookup) {
        // The annotations on a resource.
        ("Annotation", "resourceId") => Some(true),
        // The turns a conversation takes with it.
        ("Turn", "conversationId") => Some(true),
        // A listing searches within a name, and filters within the entity
        // types, which are kept as their JSON text: no read asks for one
        // equal to a value.
        ("Resource", "name" | "entityTypes") => Some(false),
        _ => None,
    }
}

/// Every index the store keeps, each kind of node's key's first.
pub(crate) fn derived() -> Vec<Index> {
    let keys = nodes().into_iter().map(|node| Index {
        name: format!("{}_{}", node.label, node.key),
        label: node.label.clone(),
        key: spelled(&node.key).to_owned(),
        unique: true,
    });
    let lookups = nodes().into_iter().flat_map(|node| {
        node.lookups.iter().filter_map(|lookup| {
            match found_by_its_value(&node.label, lookup) {
                Some(true) => Some(Index {
                    name: format!("{}_{lookup}", node.label),
                    label: node.label.clone(),
                    key: spelled(lookup).to_owned(),
                    unique: false,
                }),
                Some(false) => None,
                None => panic!(
                    "the graph schema's lookup {}.{lookup} is not decided: say in found_by_its_value whether a read finds by its value",
                    node.label
                ),
            }
        })
    });
    keys.chain(lookups).collect()
}

/// Each index the store keeps that the graph does not hold.
pub(crate) fn lacking(held: &[Held]) -> Vec<Index> {
    derived()
        .into_iter()
        .filter(|index| !held.iter().any(|held| held.name == index.name))
        .collect()
}

/// That the graph holds every index the store keeps, as the store makes
/// it, and enabled: refused naming each it holds otherwise.
pub(crate) fn kept(held: &[Held]) -> Result<(), GraphError> {
    let otherwise: Vec<String> = derived()
        .into_iter()
        .filter_map(|index| {
            let wanted = Held {
                name: index.name.clone(),
                label: Some(index.label.clone()),
                keys: vec![index.key.clone()],
                unique: index.unique,
                composite: true,
                consistency: if index.unique { "LOCK" } else { "DEFAULT" }.to_owned(),
                statuses: vec!["ENABLED".to_owned()],
            };
            match held.iter().find(|held| held.name == index.name) {
                Some(held) if *held == wanted => None,
                Some(held) => Some(format!(
                    "{} is {held:?}, where the store keeps {wanted:?}",
                    index.name
                )),
                None => Some(format!("{} is not there", index.name)),
            }
        })
        .collect();
    if otherwise.is_empty() {
        Ok(())
    } else {
        Err(GraphError::Answered(format!(
            "the JanusGraph does not hold the store's indexes as the store keeps them: {}",
            otherwise.join("; ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use xynolog_graph::schema::nodes;

    use super::{Held, Index, derived, found_by_its_value, kept, lacking};

    fn held(index: &Index) -> Held {
        Held {
            name: index.name.clone(),
            label: Some(index.label.clone()),
            keys: vec![index.key.clone()],
            unique: index.unique,
            composite: true,
            consistency: if index.unique { "LOCK" } else { "DEFAULT" }.to_owned(),
            statuses: vec!["ENABLED".to_owned()],
        }
    }

    #[test]
    fn every_lookup_of_the_table_is_decided() {
        for node in nodes() {
            for lookup in &node.lookups {
                assert!(
                    found_by_its_value(&node.label, lookup).is_some(),
                    "{}.{lookup}",
                    node.label
                );
            }
        }
    }

    #[test]
    fn each_kind_of_node_is_kept_one_of_its_key_and_found_by_the_lookups_a_read_asks_for() {
        let named: Vec<(String, String, String, bool)> = derived()
            .into_iter()
            .map(|index| (index.name, index.label, index.key, index.unique))
            .collect();
        let owned = |name: &str, label: &str, key: &str, unique| {
            (name.to_owned(), label.to_owned(), key.to_owned(), unique)
        };
        assert_eq!(
            named,
            [
                owned("Resource_id", "Resource", "identifier", true),
                owned("Annotation_id", "Annotation", "identifier", true),
                owned("EntityType_name", "EntityType", "name", true),
                owned("Conversation_id", "Conversation", "identifier", true),
                owned("Turn_id", "Turn", "identifier", true),
                owned("Annotation_resourceId", "Annotation", "resourceId", false),
                owned("Turn_conversationId", "Turn", "conversationId", false),
            ]
        );
    }

    #[test]
    fn a_graph_that_holds_every_index_enabled_is_kept() {
        let held: Vec<Held> = derived().iter().map(held).collect();
        assert!(lacking(&held).is_empty());
        kept(&held).expect("kept");
    }

    #[test]
    fn an_index_that_is_not_enabled_or_not_as_the_store_makes_it_is_refused_by_name() {
        let mut held: Vec<Held> = derived().iter().map(held).collect();
        let at = |held: &[Held], name: &str| {
            let at = held.iter().position(|index| index.name == name);
            at.expect("the store keeps it")
        };
        let (key, lookup) = (at(&held, "Resource_id"), at(&held, "Annotation_resourceId"));
        held[key].statuses = vec!["INSTALLED".to_owned()];
        held[lookup].unique = true;
        let said = kept(&held).expect_err("refused").to_string();
        assert!(said.contains("Resource_id is Held"), "{said}");
        assert!(said.contains("Annotation_resourceId is Held"), "{said}");
        assert!(!said.contains("Annotation_id is"), "{said}");
        held.remove(at(&held, "EntityType_name"));
        assert_eq!(
            lacking(&held)
                .into_iter()
                .map(|index| index.name)
                .collect::<Vec<_>>(),
            ["EntityType_name"]
        );
    }
}
