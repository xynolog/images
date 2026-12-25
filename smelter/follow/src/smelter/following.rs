//! What is done with what the follower hands over: a frame delivered, a run of a
//! resource's events taken, and each event applied.

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use xynolog::channels::{self, Channel};
use xynolog::transport::Frame;
use xynolog::types::{
    AnnotationAddedPayload, AnnotationBodyUpdatedPayload, AnnotationRemovedPayload,
    RepresentationAddedPayload, RepresentationRel, ResourceId, StoredEventResponse,
};
use xynolog::{Held, read_as};
use xynolog_core::streams::StreamName;
use xynolog_service::follower::{self, Unfinished};
use xynolog_vectors::store::VectorStore;

use super::{Inner, Kit};
use crate::applied::Applied;
use crate::failed::Failed;
use crate::reconcile::quotes_text;
use crate::said;

/// What taking one turn of a run came to: how many of its events were
/// applied, and how many refused as recorded. An event of a kind the Smelter
/// does nothing with is neither: it is taken as nothing.
struct Took {
    applied: u64,
    refused: u64,
}

impl<K: Kit> Inner<K> {
    /// A frame of a channel of the record is a hint for the follower.
    pub(super) fn delivered(&self, frame: &Frame) {
        match follower::recorded(frame) {
            None => {}
            Some(Ok(event)) => self.following.delivered(event),
            Some(Err(unread)) => Inner::<K>::unrecorded(&frame.bus_frame.channel, &unread),
        }
    }

    /// Say that a frame on a channel of the record carries no recorded event,
    /// and pass it by. The record holds the event: the follower reads it
    /// there if a later one shows it was missed.
    pub(super) fn unrecorded(channel: &str, unread: &str) {
        xynolog_logging::error(
            "A frame on a channel of the record carries no recorded event",
            json!({"channel": channel, "error": unread}),
        );
    }

    /// Take a run of one resource's events, in order, and answer how many it
    /// refused as recorded. A turn that fails is logged once for each of its
    /// events, and stops the run where it is: what was taken before it stays
    /// taken, and the resource's later events wait for the next sweep.
    pub(super) async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let Some(resource) = run.first().and_then(|event| event.resource_id.clone()) else {
            return Err(Unfinished {
                taken: 0,
                refused: 0,
                cause: Box::new(Failed::NoResource),
            });
        };
        if let Some(moved) = self.state().moved.as_mut() {
            moved.insert(resource.clone());
        }
        let (mut taken, mut refused) = (0, 0);
        for turn in turns(run) {
            match self.apply(&resource, turn).await {
                Ok(took) => {
                    taken += turn.len();
                    refused += took.refused;
                    self.state().events_processed += took.applied;
                }
                Err(failure) => {
                    for event in turn {
                        said::event_failed(&resource, event, &failure).write();
                    }
                    return Err(Unfinished {
                        taken,
                        refused,
                        cause: Box::new(failure),
                    });
                }
            }
        }
        Ok(refused)
    }

    /// Take out every point of a resource and of the annotations on it,
    /// before its record is taken again from its first event.
    pub(super) async fn forget(&self, log: &StreamName) -> Result<(), Failed> {
        let StreamName::Resource(resource) = log else {
            return Err(Failed::NoResource);
        };
        self.index.delete_resource_vectors(resource).await?;
        self.index
            .delete_annotation_vectors_for_resource(resource)
            .await?;
        xynolog_logging::info(
            "Took out a resource's points, to take its record again from its first event",
            json!({"resourceId": resource.as_str()}),
        );
        Ok(())
    }

    /// Say that a recorded event was refused: its payload is not its
    /// event's. It is taken as nothing.
    fn refused(event: &StoredEventResponse, unread: &str) {
        xynolog_logging::error(
            "A recorded event was refused: its payload is not its event's",
            json!({
                "type": event.r#type,
                "resourceId": event.resource_id.as_ref().map(ResourceId::as_str),
                "sequenceNumber": event.metadata.sequence_number,
                "error": unread,
            }),
        );
    }

    /// Do what an event does (protocol/contract/SMELTER.md § What each event
    /// does). `turn` is one event, or the `mark:added` events that follow one
    /// another. Which resource or annotation changed, and whether an added
    /// representation is the display, is all that is taken from an event: what
    /// a resource's points are made of is read afresh.
    async fn apply(
        &self,
        resource: &ResourceId,
        turn: &[StoredEventResponse],
    ) -> Result<Took, Failed> {
        let event = &turn[0];
        let Some(applied) = Applied::of(&event.r#type) else {
            // The record holds more kinds of event than an index is made of.
            return Ok(Took {
                applied: 0,
                refused: 0,
            });
        };
        match applied {
            Applied::Created | Applied::Cloned | Applied::Updated => {
                self.index_resource(resource).await?;
            }
            Applied::RepresentationAdded => match own::<RepresentationAddedPayload>(event) {
                // A file beside the display is no text of the resource's.
                Ok(payload) => {
                    if payload.representation.rel == Some(RepresentationRel::Display) {
                        self.index_resource(resource).await?;
                    }
                }
                Err(unread) => {
                    Inner::<K>::refused(event, &unread);
                    return Ok(Took {
                        applied: 0,
                        refused: 1,
                    });
                }
            },
            Applied::Archived => {
                self.index.delete_resource_vectors(resource).await?;
                // The annotations on an archived resource are not to be found either, and a start takes
                // their points out: taken out here, what is followed and what a start plans come to the same.
                self.index
                    .delete_annotation_vectors_for_resource(resource)
                    .await?;
                xynolog_logging::info(
                    "Deleted vectors for archived resource",
                    json!({"resourceId": resource.as_str()}),
                );
            }
            Applied::Unarchived => {
                // What the archiving took out, made again from what the record holds now. The resource comes
                // first: an annotation's point reads the mark of text read from pixels off the resource's
                // points.
                self.index_resource(resource).await?;
                let annotations = self.reads.annotations(resource).await?;
                self.index_annotations(resource, &annotations).await?;
            }
            Applied::MarkAdded => {
                let mut annotations = Vec::new();
                for added in turn {
                    match own::<AnnotationAddedPayload>(added) {
                        Ok(payload) => annotations.push(payload.annotation),
                        Err(unread) => Inner::<K>::refused(added, &unread),
                    }
                }
                // An annotation has a point only on a resource of the catalog, which an archived one is not: a
                // start takes such a point out, so none is made here. One that quotes no text has no point
                // whatever its resource is, and nothing is asked for it.
                if annotations.iter().any(quotes_text) && !self.reads.archived(resource).await? {
                    self.index_annotations(resource, &annotations).await?;
                }
                let applied = annotations.len() as u64;
                return Ok(Took {
                    applied,
                    refused: turn.len() as u64 - applied,
                });
            }
            Applied::BodyUpdated => match own::<AnnotationBodyUpdatedPayload>(event) {
                Ok(payload) => {
                    self.restamp_annotations(resource, &[payload.annotation_id])
                        .await?;
                }
                Err(unread) => {
                    Inner::<K>::refused(event, &unread);
                    return Ok(Took {
                        applied: 0,
                        refused: 1,
                    });
                }
            },
            Applied::MarkRemoved => match own::<AnnotationRemovedPayload>(event) {
                Ok(payload) => self.unindex_annotation(&payload.annotation_id).await?,
                Err(unread) => {
                    Inner::<K>::refused(event, &unread);
                    return Ok(Took {
                        applied: 0,
                        refused: 1,
                    });
                }
            },
            Applied::EntityTagAdded | Applied::EntityTagRemoved => self.restamp(resource).await?,
        }
        Ok(Took {
            applied: 1,
            refused: 0,
        })
    }
}

/// A run's events by turn, in order: the `mark:added` events that follow one
/// another have one, and every other event one of its own.
fn turns(run: &[StoredEventResponse]) -> Vec<&[StoredEventResponse]> {
    run.chunk_by(|one, next| {
        one.r#type == channels::MarkAdded::NAME && next.r#type == channels::MarkAdded::NAME
    })
    .collect()
}

/// A recorded event's own payload, read as its type's.
fn own<E: Held + DeserializeOwned>(event: &StoredEventResponse) -> Result<E, String> {
    read_as(Value::Object(event.payload.clone()))
}
