//! Folding the chunks a search found to one entry for each resource.
//!
//! A search of the index answers chunks, and a resource may be answered by
//! several of its own. Whoever wants resources folds them here. A resource
//! scores as the one chunk of it that scored best, and is answered with that
//! chunk's text, which is the passage that matched. The mean of its chunks'
//! scores would rank a resource of many subjects below one that is near none
//! of them, and the first chunk seen would make the answer depend on the
//! order the chunks came in.
//!
//! The fold cuts to no limit: each caller cuts to its own.

use crate::store::VectorSearchResult;

/// One result for each resource among `hits`, best first: the one of its
/// results that scored best, as it is. Of two results of one resource that
/// score the same, the earlier is kept. Two resources whose best results
/// score the same are answered in the order they were first seen.
pub fn merge_by_resource(hits: Vec<VectorSearchResult>) -> Vec<VectorSearchResult> {
    let mut best: Vec<VectorSearchResult> = Vec::new();
    for hit in hits {
        match best
            .iter_mut()
            .find(|held| held.resource_id == hit.resource_id)
        {
            Some(held) if hit.score > held.score => *held = hit,
            Some(_) => {}
            None => best.push(hit),
        }
    }
    // A stable sort: results that score the same stay in the order first seen.
    best.sort_by(|one, other| other.score.total_cmp(&one.score));
    best
}
