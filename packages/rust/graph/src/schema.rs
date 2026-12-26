//! The shape of the graph every store keeps, by its names: each kind of
//! node by its label, the property it is one of its kind by and the ones a
//! reader finds one by; each kind of relationship by its type and the kinds
//! of node it joins; and what marks a stub. They are Protocol's table
//! (`specs/src/graph/schema.json`), which the SDK embeds, and nothing here
//! restates them.
//!
//! What a node holds is its codec's row (`codec`). A store keeps a node's
//! key unique among its label's, and may index its lookups; how it spells a
//! node, a list, a property or an index is its own dialect.

use std::sync::LazyLock;

use xynolog::service_tables;
use xynolog::types::{GraphSchema, GraphSchemaNodes, GraphSchemaNodesResource};

/// The graph's shape, as Protocol's table states it.
pub fn schema() -> &'static GraphSchema {
    static SCHEMA: LazyLock<GraphSchema> = LazyLock::new(|| {
        service_tables::graph_schema()
            .expect("the SDK embeds Protocol's graph schema, which reads as its type")
    });
    &SCHEMA
}

/// Every kind of node the graph holds, each with its label, key and lookups.
pub fn nodes() -> [&'static GraphSchemaNodesResource; 5] {
    let GraphSchemaNodes {
        resource,
        annotation,
        entity_type,
        conversation,
        turn,
    } = &schema().nodes;
    [resource, annotation, entity_type, conversation, turn]
}
