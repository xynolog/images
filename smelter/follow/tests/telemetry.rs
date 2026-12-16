//! How a Smelter reads the number of points its index holds, for the gauge
//! that reports it (protocol/contract/SMELTER.md § Telemetry).
//!
//! That a count which fails is logged is not read here: the logging writes
//! to stdout, and no test of the workspace captures it.

mod rig;

use rig::{Index, id};
use xynolog::types::{AnnotationId, Motivation};
use xynolog_smelter_follow::smelter::points_held;
use xynolog_vectors::store::{AnnotationPayload, EmbeddingChunk, VectorStore};

#[tokio::test]
async fn the_points_its_index_holds_are_read_as_the_index_counts_them_of_resources_and_of_annotations_together()
 {
    let index = Index::default();
    let chunks: Vec<EmbeddingChunk> = (0..2)
        .map(|at| EmbeddingChunk {
            chunk_index: at,
            text: format!("chunk {at}"),
            embedding: vec![1.0, 0.0],
        })
        .collect();
    index
        .upsert_resource_vectors(
            &id("res-1"),
            &chunks,
            "a-checksum",
            "text/plain",
            &[],
            false,
        )
        .await
        .expect("written");
    let quoted = AnnotationPayload {
        annotation_id: AnnotationId::new("ann-1").expect("an id"),
        resource_id: id("res-1"),
        motivation: Motivation::Highlighting,
        entity_types: Vec::new(),
        exact_text: "chunk".to_owned(),
        machine_read: false,
    };
    index
        .upsert_annotation_vector(&[0.0, 1.0], &quoted)
        .await
        .expect("written");

    assert_eq!(points_held(&index).await, Some(3));
}

#[tokio::test]
async fn a_count_the_index_fails_to_give_is_no_number() {
    let index = Index::default();
    index.refuse_counting();

    assert_eq!(points_held(&index).await, None);
}
