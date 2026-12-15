//! The catalog of a knowledge base's resources, read whole from the
//! Archivist, over the bus.
//!
//! A service that follows the record reads the catalog when it starts, to
//! find what it missed. It asks for it a page at a time, and asks for a page
//! again while the Archivist is not there to answer: a service that signs in
//! before the Archivist has subscribed asks a channel nobody answers yet.

use crate::until_answered;
use tokio_util::sync::CancellationToken;
use xynolog::bus::Bus;
use xynolog::channels::BrowseResourcesRequested;
use xynolog::errors::RequestFailure;
use xynolog::types::{BrowseResourcesRequest, ResourceDescriptor};

/// How many resources of the catalog are asked for at once.
pub(crate) const PAGE: u64 = 200;

/// Every resource of the catalog, in the order the Archivist lists them.
///
/// `archived` says which are asked for: `Some(false)` those that are not
/// archived, `Some(true)` those that are, and `None` every one, with nothing
/// said of it in the request.
///
/// Each page is asked for again while the Archivist is not there: asking for
/// the whole catalog again would ask again for every page already answered.
/// Once `stopping` is cancelled, a page nobody answers is not asked for
/// again. Any other failure of a page is answered as it was.
pub async fn resources(
    bus: &Bus,
    stopping: &CancellationToken,
    archived: Option<bool>,
) -> Result<Vec<ResourceDescriptor>, RequestFailure> {
    let mut every: Vec<ResourceDescriptor> = Vec::new();
    loop {
        let asked = BrowseResourcesRequest {
            archived,
            entity_type: None,
            offset: Some(every.len() as u64),
            limit: Some(PAGE),
        };
        let answered = until_answered::asked(stopping, || {
            bus.request::<BrowseResourcesRequested>(&asked, None)
        })
        .await?
        .response;
        let none = answered.resources.is_empty();
        every.extend(answered.resources);
        if none || every.len() as u64 >= answered.total {
            return Ok(every);
        }
    }
}
