//! What a resource that was to be indexed and was not is owed, done in one
//! place: `conclude` is the only maker of a `Concluded`, so nothing can
//! decide not to index a resource and say nothing.

use xynolog::types::{ResourceId, SmeltSettled, SmeltSettledOutcome, SmeltSettledReason};
use xynolog_vectors::store::{Declined as DeclinedPoints, VectorStore};

use super::{Inner, Kit, Unindexed};
use crate::failed::Failed;
use crate::said;

/// That what is owed a resource that was not indexed was done: why it was
/// not, where that was decided, and nothing where its bytes were unread.
pub(super) struct Concluded {
    reason: Option<SmeltSettledReason>,
}

impl Concluded {
    /// Why the resource was not indexed; `None` where its bytes were not read.
    pub(super) fn reason(&self) -> Option<SmeltSettledReason> {
        self.reason
    }
}

impl<K: Kit> Inner<K> {
    /// Do what is owed for a resource that is not indexed.
    ///
    /// The line of the log is written first, so that a step that then fails
    /// still leaves the decision readable.
    pub(super) async fn conclude(
        &self,
        resource: &ResourceId,
        unindexed: Unindexed,
    ) -> Result<Concluded, Failed> {
        match unindexed {
            Unindexed::Declined(declined) => {
                said::not_indexed(
                    resource,
                    declined.reason,
                    &declined.content_type,
                    &declined.checksum,
                )
                .write();
                // A decline is a decision, and the index is made to agree with it: a resource whose bytes give
                // no text keeps no points made from bytes it had before.
                if declined.reason == SmeltSettledReason::NoExtractor {
                    // A type that has no text: the catalog says as much, and a start plans nothing of it.
                    self.index.delete_resource_vectors(resource).await?;
                } else {
                    // A type that has text, and bytes that gave none: remembered by their checksum, so that a
                    // start does not read them again to learn the same.
                    let remembered = DeclinedPoints {
                        content_checksum: declined.checksum.clone(),
                        media_type: declined.content_type.clone(),
                        reason: declined.reason.as_str().to_owned(),
                    };
                    self.index.decline_resource(resource, &remembered).await?;
                }
                self.settle(SmeltSettled {
                    resource_id: resource.clone(),
                    content_checksum: declined.checksum,
                    outcome: SmeltSettledOutcome::Skipped,
                    reason: Some(declined.reason),
                })
                .await;
                Ok(Concluded {
                    reason: Some(declined.reason),
                })
            }
            Unindexed::Unread(unread) => {
                // No decision: nothing is signalled and the index is not changed. A signal of `skipped` would
                // tell whoever waits that the resource will never have text, which is not known.
                said::content_unread(resource, &unread).write();
                Ok(Concluded { reason: None })
            }
        }
    }
}
