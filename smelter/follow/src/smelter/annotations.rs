//! The point of an annotation that quotes text: made, restamped, and taken out.

use serde_json::json;
use xynolog::types::{Annotation, AnnotationId, ResourceId};
use xynolog_vectors::store::{AnnotationPayload, VectorReader, VectorStore};

use super::{Inner, Kit};
use crate::failed::Failed;
use crate::reconcile::quotes_text;

impl<K: Kit> Inner<K> {
    /// Make the point of each annotation of one resource that quotes text.
    /// One that quotes none, or only white space, has no point.
    ///
    /// The quotes are embedded in one batch, and so in as few requests as the
    /// provider makes of them. Each point carries the mark of text read from
    /// pixels its resource's points carry now: an annotation quotes its
    /// resource's text, and the mark is not worked out again.
    pub(super) async fn index_annotations(
        &self,
        resource: &ResourceId,
        annotations: &[Annotation],
    ) -> Result<(), Failed> {
        let quoting: Vec<&Annotation> = annotations
            .iter()
            .filter(|annotation| quotes_text(annotation))
            .collect();
        if quoting.is_empty() {
            return Ok(());
        }
        let quotes: Vec<String> = quoting
            .iter()
            .map(|annotation| xynolog::annotations::annotation_exact_text(annotation).to_owned())
            .collect();
        let embeddings = self.embedded(&quotes).await?;
        let machine_read = self
            .index
            .get_resource_stamp(resource)
            .await?
            .is_some_and(|stamp| stamp.machine_read);
        for ((annotation, quote), embedding) in quoting.into_iter().zip(quotes).zip(embeddings) {
            let payload = AnnotationPayload {
                annotation_id: annotation.id.clone(),
                resource_id: resource.clone(),
                motivation: annotation.motivation,
                entity_types: entity_types_of(annotation),
                exact_text: quote,
                machine_read,
            };
            self.index
                .upsert_annotation_vector(&embedding, &payload)
                .await?;
            xynolog_logging::info(
                "Indexed annotation",
                json!({"annotationId": annotation.id.as_str()}),
            );
        }
        Ok(())
    }

    /// Rewrite the entity types on the points of these annotations of one
    /// resource to those each one's body states now. Nothing is embedded: a
    /// body changes nothing an annotation quotes. An annotation the Archivist
    /// no longer answers is passed by, and one that has no point is left with
    /// none.
    pub(super) async fn restamp_annotations(
        &self,
        resource: &ResourceId,
        wanted: &[AnnotationId],
    ) -> Result<(), Failed> {
        for annotation in self.reads.annotations(resource).await? {
            if wanted.contains(&annotation.id) {
                let types = entity_types_of(&annotation);
                self.index
                    .update_annotation_entity_types(&annotation.id, &types)
                    .await?;
                xynolog_logging::info(
                    "Restamped annotation entity types",
                    json!({"annotationId": annotation.id.as_str(), "entityTypes": types}),
                );
            }
        }
        Ok(())
    }

    /// Take an annotation's point out. Taking out one that is not there
    /// changes nothing.
    pub(super) async fn unindex_annotation(&self, annotation: &AnnotationId) -> Result<(), Failed> {
        self.index.delete_annotation_vector(annotation).await?;
        xynolog_logging::info(
            "Deleted annotation vector",
            json!({"annotationId": annotation.as_str()}),
        );
        Ok(())
    }
}

/// The entity types an annotation's body states.
fn entity_types_of(annotation: &Annotation) -> Vec<String> {
    xynolog::annotations::entity_types(annotation)
        .into_iter()
        .map(str::to_owned)
        .collect()
}
