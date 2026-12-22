//! A reconcile: what the index and the anchored-text store hold is read against
//! the catalog, and the work the plan (`crate::reconcile`) names is done.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::json;
use xynolog::types::{
    Annotation, ResourceId, SmelterHealthReconcile, SmelterHealthReconcilePhase,
    SmelterReconcileSummary,
};
use xynolog_vectors::store::VectorStore;

use super::planned::{Came, Piece, pieces_of};
use super::{Inner, Kit};
use crate::anchored::AnchoredTexts;
use crate::failed::Failed;
use crate::reconcile::{Held, Work, classify_embeddable, plan_reconcile};
use crate::said;

impl<K: Kit> Inner<K> {
    /// See `Smelter::reconcile`. Run once it is following, so that nothing
    /// falls between what this reads and what is taken. What it plans is done
    /// in the lanes, in turn with what is taken, and a resource's bytes are
    /// read afresh when its turn comes: what was planned from an old read
    /// never puts back bytes a later event replaced.
    pub(super) async fn reconcile(self: &Arc<Self>) -> Result<SmelterReconcileSummary, Failed> {
        let _one = self.reconciling.lock().await;
        {
            let mut state = self.state();
            state.reconcile = SmelterHealthReconcile::new(SmelterHealthReconcilePhase::Running);
            // Before anything is read: an event taken from here on may be one the reads did not see.
            state.moved = Some(BTreeSet::new());
        }
        let reconciled = self.reconciled().await;
        let mut state = self.state();
        state.moved = None;
        match reconciled {
            Err(failure) => {
                state.reconcile = SmelterHealthReconcile {
                    phase: SmelterHealthReconcilePhase::Failed,
                    summary: None,
                    error: Some(failure.to_string()),
                };
                xynolog_logging::error(
                    "Reconcile failed",
                    json!({"error": said::words_of(&failure)}),
                );
                Err(failure)
            }
            Ok(summary) => {
                state.reconcile = SmelterHealthReconcile {
                    phase: SmelterHealthReconcilePhase::Done,
                    summary: Some(summary.clone()),
                    error: None,
                };
                xynolog_logging::info("Reconcile complete", json!(summary));
                Ok(summary)
            }
        }
    }

    async fn reconciled(self: &Arc<Self>) -> Result<SmelterReconcileSummary, Failed> {
        // The index is read before the catalog: a resource indexed while this runs is then never taken for
        // one that should not be there. The store's keys are one read, and no entry is opened.
        let (resources_held, declined, annotations_held, anchored) = tokio::try_join!(
            async {
                self.index
                    .list_resource_stamps()
                    .await
                    .map_err(Failed::from)
            },
            async { self.index.list_declined().await.map_err(Failed::from) },
            async {
                self.index
                    .list_annotation_stamps()
                    .await
                    .map_err(Failed::from)
            },
            async { self.anchored.list().await.map_err(Failed::from) },
        )?;
        let resources = self.reads.resources().await?;
        xynolog_logging::info(
            "Reconcile started",
            json!({
                "indexedResources": resources_held.len(),
                "declinedResources": declined.len(),
                "indexedAnnotations": annotations_held.len(),
                "anchoredEntries": anchored.len(),
                "liveResources": resources.len(),
            }),
        );
        let embeddable = classify_embeddable(&resources);
        // Every resource of the catalog is asked for its annotations, and not only those with text: a point
        // is taken out when its annotation is on none of them.
        let mut live: Vec<(ResourceId, Annotation)> = Vec::new();
        for resource in &resources {
            let on_it = self.reads.annotations(&resource.id).await?;
            live.extend(
                on_it
                    .into_iter()
                    .map(|annotation| (resource.id.clone(), annotation)),
            );
        }
        let held = Held {
            resources: resources_held,
            declined,
            annotations: annotations_held,
            anchored: anchored.into_iter().collect(),
        };
        let work = plan_reconcile(&held, &embeddable, &live);
        let pieces = pieces_of(&work, &held.annotations);
        let indexing: Vec<bool> = pieces
            .iter()
            .map(|piece| matches!(piece, Piece::Index(_)))
            .collect();
        let came = self.drain(pieces).await;

        let (mut embedded, mut unavailable, mut failed) = (0, 0, 0);
        let mut skipped: BTreeMap<String, u64> = BTreeMap::new();
        for (indexes, came) in indexing.into_iter().zip(came) {
            // A piece that was not wanted when its turn came was not done, and is counted nowhere.
            if !indexes {
                continue;
            }
            match came {
                Came::Done => embedded += 1,
                Came::Failed => failed += 1,
                Came::Unwanted => {}
                Came::Concluded(concluded) => match concluded.reason() {
                    None => unavailable += 1,
                    Some(reason) => *skipped.entry(reason.as_str().to_owned()).or_default() += 1,
                },
            }
        }
        let count = |kind: fn(&Work) -> bool| work.iter().filter(|item| kind(item)).count() as u64;
        Ok(SmelterReconcileSummary {
            resources_embedded: embedded,
            resources_skipped: skipped,
            resources_unavailable: unavailable,
            resources_failed: failed,
            resources_restamped: count(|item| matches!(item, Work::Restamp(_))),
            resources_reanchored: count(|item| matches!(item, Work::Reanchor(_))),
            resource_vectors_deleted: count(|item| matches!(item, Work::Purge(_))),
            annotations_embedded: count(|item| matches!(item, Work::EmbedAnnotation { .. })),
            annotations_restamped: count(|item| matches!(item, Work::RestampAnnotation { .. })),
            annotation_vectors_deleted: count(|item| matches!(item, Work::PurgeAnnotation(_))),
            resources_eligible: embeddable.len() as u64,
            resources_indexed: self.index.list_resource_stamps().await?.len() as u64,
        })
    }
}
