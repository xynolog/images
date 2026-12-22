//! The answer to `smelt:rebuild-anchors`: anchored text derived again where the
//! store has none.

use std::sync::Arc;

use serde_json::json;
use xynolog::bus::{HandlerError, heard};
use xynolog::channels::{Empty, SmeltRebuildAnchors};
use xynolog::transport::Frame;
use xynolog::types::{CommandError, FrameRefusal, ResourceId, SmeltRebuildAnchorsCommand};

use super::planned::{Came, Piece};
use super::{Inner, Kit};
use crate::reconcile::classify_embeddable;
use crate::said;

impl<K: Kit> Inner<K> {
    /// Answer a `smelt:rebuild-anchors` (protocol/contract/SMELTER.md §
    /// Rebuild): derive anchored text again where the store has none, and
    /// answer. Nothing is deleted first, so a rebuild that fails part way has
    /// lost nothing. One that could not do every resource answers that it
    /// failed, and says how many of how many: the ones that could be done
    /// are done.
    pub(super) async fn answer_rebuild(
        self: &Arc<Self>,
        carried: Result<Frame, FrameRefusal>,
    ) {
        let asked = match heard::<SmeltRebuildAnchors>(carried) {
            Ok(asked) => asked,
            Err(misread) => {
                xynolog_logging::error(
                    "A frame was taken for a rebuild command that is none",
                    json!({"error": said::words_of(&misread)}),
                );
                return;
            }
        };
        let answered = self
            .reads
            .bus()
            .answer::<SmeltRebuildAnchors, _>(asked, |request| self.rebuild(request.payload))
            .await;
        if let Err(unsent) = answered {
            xynolog_logging::error(
                "The rebuild could not be answered",
                json!({"error": said::words_of(&unsent)}),
            );
        }
    }

    async fn rebuild(
        self: &Arc<Self>,
        command: SmeltRebuildAnchorsCommand,
    ) -> Result<Empty, HandlerError> {
        let scoped = command.resource_id.as_ref().map(ResourceId::as_str);
        let resources = match &command.resource_id {
            Some(resource) => vec![resource.clone()],
            None => match self.reads.resources().await {
                Ok(catalog) => classify_embeddable(&catalog)
                    .into_iter()
                    .filter(|(_, said)| said.yields_geometry)
                    .map(|(resource, _)| resource)
                    .collect(),
                Err(failure) => {
                    xynolog_logging::error(
                        "Anchored-text rebuild failed",
                        json!({"resourceId": scoped, "error": said::words_of(&failure)}),
                    );
                    return Err(HandlerError::Other(Box::new(failure)));
                }
            },
        };
        let total = resources.len();
        xynolog_logging::info(
            "Anchored-text rebuild started",
            json!({"scoped": scoped, "resources": total}),
        );
        let came = self
            .drain(resources.into_iter().map(Piece::Reanchor).collect())
            .await;
        let failed = came
            .iter()
            .filter(|came| matches!(came, Came::Failed))
            .count();
        if failed > 0 {
            return Err(HandlerError::Command(CommandError {
                code: None,
                message: said::rebuild_incomplete(failed, total),
                details: None,
            }));
        }
        xynolog_logging::info(
            "Anchored-text rebuild complete",
            json!({"scoped": scoped, "resources": total}),
        );
        Ok(Empty {})
    }
}
