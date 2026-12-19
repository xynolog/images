//! A resource read by its id from the graph, and from the record where the
//! graph has none: one read that does not wait.
//!
//! A resource is in the record before the Weaver has put it in the graph.
//! Where a read needs only a resource's description, the record has it
//! whole, so nothing waits. The knowledge graph is not built this way: a
//! description from the record has no edges.

use serde_json::json;
use xynolog::types::{ResourceDescriptor, ResourceId};
use xynolog_graph::store::GraphReader;

use crate::reads::{Described, Record};

/// Who answered a resource's description.
#[derive(Debug, Clone, PartialEq)]
pub enum Graced {
    Graph(ResourceDescriptor),
    /// The record, the graph having none or its read having failed.
    Record(ResourceDescriptor),
    /// Neither holds the resource, or the record could not be read.
    Neither,
}

/// A resource as the record describes it, where that only adds to an answer:
/// `None` where the record holds none, and where the read fails, which is
/// logged. A read an answer cannot be made without is `Record::described`,
/// whose failure is the request's.
pub async fn described_if_readable(
    record: &impl Record,
    resource_id: &ResourceId,
) -> Option<Described> {
    match record.described(resource_id).await {
        Ok(described) => described,
        Err(unread) => {
            xynolog_logging::warn(
                "A resource's view could not be read: the answer is made without it",
                json!({"resourceId": resource_id, "error": unread.to_string()}),
            );
            None
        }
    }
}

/// A resource's description from the graph, or from the record where the
/// graph has none or its read fails. The record is not read where the graph
/// answers.
pub async fn resource_with_view_grace(
    graph: &impl GraphReader,
    record: &impl Record,
    resource_id: &ResourceId,
) -> Graced {
    if let Ok(Some(resource)) = graph.get_resource(resource_id).await {
        return Graced::Graph(resource);
    }
    match described_if_readable(record, resource_id).await {
        Some(described) => Graced::Record(described.resource),
        None => Graced::Neither,
    }
}
