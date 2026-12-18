//! The graph in a Gremlin server: one set of statements, written for what
//! JanusGraph and Neptune both take, and the store and the reader that send
//! them. JanusGraph is the one server today; its connection is
//! `crate::janusgraph`.
//!
//! | Module | What it is |
//! |---|---|
//! | `literal` | The one writer of a value into a script |
//! | `statements` | One function for each statement a store sends |
//! | `answers` | What a server answers, read into what the graph holds |
//! | `indexes` | The indexes a JanusGraph store keeps, derived from the graph schema |
//! | `store` | The store and the reader |
//!
//! Every statement is `gremlin-lang`, with its values written in, since
//! Neptune takes no bindings, and every property `single`, but the two that
//! read and make a JanusGraph's indexes: its management is Groovy. A vertex
//! is found by its kind's key, as Protocol's graph schema names it, never by
//! the id the server gives it: no server id leaves the store.

pub(crate) mod answers;
pub(crate) mod indexes;
pub(crate) mod literal;
pub(crate) mod statements;
pub mod store;

/// The name a property of the codec's is kept under. The codec's `id` is
/// kept as `identifier`: a Gremlin server has an `id` of its own for every
/// element, and a property of that name is read as that.
pub(crate) fn spelled(property: &str) -> &str {
    match property {
        "id" => "identifier",
        other => other,
    }
}

/// The codec's name for a property kept under `kept`.
pub(crate) fn unspelled(kept: &str) -> &str {
    match kept {
        "identifier" => "id",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use xynolog_graph::schema::nodes;

    use super::{spelled, unspelled};

    #[test]
    fn the_codecs_id_is_kept_as_identifier_and_read_back_as_id() {
        assert_eq!(spelled("id"), "identifier");
        assert_eq!(unspelled("identifier"), "id");
    }

    #[test]
    fn every_key_and_lookup_reads_back_as_itself() {
        for node in nodes() {
            for property in std::iter::once(&node.key).chain(&node.lookups) {
                assert_eq!(unspelled(spelled(property)), property);
                assert_ne!(spelled(property), "id", "{}.{property}", node.label);
            }
        }
    }
}
