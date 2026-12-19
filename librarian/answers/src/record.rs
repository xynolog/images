//! The record, as a Librarian reads it: asked of the Archivist, over the
//! bus.

use xynolog::bus::Bus;
use xynolog::channels::{BrowseAnnotationRequested, BrowseResourceRequested, Channel};
use xynolog::errors::{BusRequestErrorCode, RequestFailure};
use xynolog::types::{
    Annotation, AnnotationId, BrowseAnnotationRequest, BrowseResourceRequest, ResourceId,
};
use xynolog_service::follower::RecordUnread;

use crate::reads::{Described, Record};

/// The operations `BusRecord` awaits: the stream of the bus it is given
/// names their replies.
pub const AWAITED: [&str; 2] = [
    BrowseResourceRequested::NAME,
    BrowseAnnotationRequested::NAME,
];

/// The record, read over the bus.
pub struct BusRecord {
    bus: Bus,
}

impl BusRecord {
    pub fn new(bus: Bus) -> BusRecord {
        BusRecord { bus }
    }
}

/// What was read, and `None` for the one failure that says the record does
/// not hold it.
fn held<T>(
    read: Result<T, RequestFailure>,
    absent: BusRequestErrorCode,
) -> Result<Option<T>, RecordUnread> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(RequestFailure::Bus(failure)) if failure.code == absent => Ok(None),
        Err(failure) => Err(RecordUnread(failure.to_string())),
    }
}

impl Record for BusRecord {
    async fn described(&self, resource_id: &ResourceId) -> Result<Option<Described>, RecordUnread> {
        let asking = BrowseResourceRequest {
            resource_id: resource_id.clone(),
        };
        let read = self
            .bus
            .request::<BrowseResourceRequested>(&asking, None)
            .await;
        Ok(
            held(read, BusRequestErrorCode::NotFound)?.map(|answered| Described {
                resource: answered.response.resource,
                last_sequence: answered.response.last_sequence,
            }),
        )
    }

    /// Of a resource the record holds, the Archivist's one refusal is that
    /// the annotation is not in it. It states no code, so it is `Rejected`.
    async fn annotation(
        &self,
        resource_id: &ResourceId,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, RecordUnread> {
        let asking = BrowseAnnotationRequest {
            resource_id: resource_id.clone(),
            annotation_id: annotation_id.clone(),
        };
        let read = self
            .bus
            .request::<BrowseAnnotationRequested>(&asking, None)
            .await;
        Ok(held(read, BusRequestErrorCode::Rejected)?.map(|answered| answered.response.annotation))
    }
}
