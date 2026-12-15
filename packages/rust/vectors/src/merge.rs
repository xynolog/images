//! Folding the chunks a search found to one entry for each resource.

use crate::store::VectorSearchResult;

/// One result for each resource among `hits`, best first.
pub fn merge_by_resource(hits: Vec<VectorSearchResult>) -> Vec<VectorSearchResult> {
    todo!("{hits:?}")
}
