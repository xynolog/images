//! The fold of chunks to resources, by itself.
//!
//! A resource is as near as its best passage, and not as its average one or
//! the first one seen: both of those are folds that look right and are not.
//! No table states the fold.

use xynolog::types::ResourceId;
use xynolog_vectors::merge::merge_by_resource;
use xynolog_vectors::store::VectorSearchResult;

/// A chunk a search found, before the fold.
fn hit(resource: &str, score: f64, text: &str) -> VectorSearchResult {
    VectorSearchResult {
        score,
        resource_id: ResourceId::new(resource).expect("a resource's id"),
        text: text.into(),
        annotation_id: None,
        entity_types: None,
        machine_read: false,
    }
}

#[test]
fn many_chunks_fold_to_one_result_for_each_resource() {
    let hits = vec![
        hit("res-a", 0.9, "a chunk 0"),
        hit("res-b", 0.7, "b chunk 0"),
        hit("res-a", 0.5, "a chunk 1"),
        hit("res-b", 0.6, "b chunk 1"),
        hit("res-a", 0.4, "a chunk 2"),
    ];
    let folded = vec![
        hit("res-a", 0.9, "a chunk 0"),
        hit("res-b", 0.7, "b chunk 0"),
    ];
    assert_eq!(merge_by_resource(hits), folded);
}

#[test]
fn a_resource_scores_as_its_best_chunk_and_not_as_the_first_or_the_mean() {
    // The first seen scores 0.2 and the mean is 0.4: only the best is 0.8.
    let hits = vec![
        hit("res-a", 0.2, "weak"),
        hit("res-a", 0.8, "strong"),
        hit("res-a", 0.2, "weak again"),
    ];
    let scores: Vec<f64> = merge_by_resource(hits)
        .iter()
        .map(|found| found.score)
        .collect();
    assert_eq!(scores, [0.8]);
}

#[test]
fn the_result_carries_the_text_of_the_chunk_that_scored_best() {
    let hits = vec![
        hit("res-a", 0.3, "a passage off the subject"),
        hit("res-a", 0.95, "the passage that matched"),
        hit("res-a", 0.5, "a passage beside the subject"),
    ];
    let texts: Vec<String> = merge_by_resource(hits)
        .into_iter()
        .map(|found| found.text)
        .collect();
    assert_eq!(texts, ["the passage that matched"]);
}

#[test]
fn the_results_are_best_first() {
    let hits = vec![
        hit("res-low", 0.1, "low"),
        hit("res-high", 0.99, "high"),
        hit("res-mid", 0.5, "mid"),
    ];
    let resources: Vec<String> = merge_by_resource(hits)
        .into_iter()
        .map(|found| found.resource_id.as_str().to_owned())
        .collect();
    assert_eq!(resources, ["res-high", "res-mid", "res-low"]);
}

#[test]
fn the_result_is_the_best_chunks_whole_and_no_blend_of_the_chunks() {
    let weak = VectorSearchResult {
        entity_types: Some(vec!["Draft".into()]),
        ..hit("res-a", 0.2, "weak")
    };
    let strong = VectorSearchResult {
        entity_types: Some(vec!["Article".into()]),
        machine_read: true,
        ..hit("res-a", 0.8, "strong")
    };
    assert_eq!(merge_by_resource(vec![weak, strong.clone()]), [strong]);
}

#[test]
fn of_chunks_that_score_the_same_the_earlier_is_kept_and_their_resources_stay_in_the_order_first_seen()
 {
    let hits = vec![
        hit("res-b", 0.5, "b first"),
        hit("res-a", 0.5, "a first"),
        hit("res-b", 0.5, "b second"),
        hit("res-a", 0.5, "a second"),
    ];
    let folded = vec![hit("res-b", 0.5, "b first"), hit("res-a", 0.5, "a first")];
    assert_eq!(merge_by_resource(hits), folded);
}

#[test]
fn no_chunks_fold_to_no_results() {
    assert!(merge_by_resource(Vec::new()).is_empty());
}

#[test]
fn the_fold_cuts_to_no_limit() {
    // Each caller cuts to its own.
    let hits = vec![
        hit("res-a", 0.9, "a"),
        hit("res-b", 0.8, "b"),
        hit("res-c", 0.7, "c"),
    ];
    assert_eq!(merge_by_resource(hits).len(), 3);
}
