//! A listing of resources, filtered, ordered and paged, for a store whose
//! database does not express it. The memory store and the Gremlin stores
//! answer a listing from here, so they cannot drift apart; Neo4j's store
//! says the same in Cypher.

use xynolog::types::ResourceDescriptor;

use crate::store::{GraphError, ResourceListing, ResourceQuery};

/// The page of `resources` a query answers, as `ResourceQuery` says.
pub fn query_resources(
    resources: impl IntoIterator<Item = ResourceDescriptor>,
    query: &ResourceQuery,
) -> Result<ResourceListing, GraphError> {
    todo!("{query:?} {}", resources.into_iter().count())
}
