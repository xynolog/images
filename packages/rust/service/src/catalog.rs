//! The catalog of a knowledge base's resources, and the list of its
//! conversations, each read whole from the Archivist, over the bus.
//!
//! A service that follows the record reads them when it starts, to find what
//! it missed. It asks for each a page at a time, and asks for a page again
//! while the Archivist is not there to answer: a service that signs in
//! before the Archivist has subscribed asks a channel nobody answers yet.

use std::collections::BTreeSet;
use std::future::Future;

use crate::until_answered;
use tokio_util::sync::CancellationToken;
use xynolog::bus::Bus;
use xynolog::channels::{BrowseConversationsRequested, BrowseResourcesRequested};
use xynolog::errors::RequestFailure;
use xynolog::types::{
    BrowseConversationsRequest, BrowseResourcesRequest, ConversationId, ResourceDescriptor,
};

/// How many resources, or conversations, are asked for at once.
const PAGE: u16 = 200;

/// Every resource of the catalog, in the order the Archivist lists them.
///
/// `archived` says which are asked for: `Some(false)` those that are not
/// archived, `Some(true)` those that are, and `None` every one, with nothing
/// said of it in the request.
///
/// Once `stopping` is cancelled, a page nobody answers is not asked for
/// again. Any other failure of a page is answered as it was.
pub async fn resources(
    bus: &Bus,
    stopping: &CancellationToken,
    archived: Option<bool>,
) -> Result<Vec<ResourceDescriptor>, RequestFailure> {
    every(stopping, |offset| async move {
        let asked = BrowseResourcesRequest {
            archived,
            entity_type: None,
            made_for_conversation: None,
            offset: Some(offset),
            limit: Some(u64::from(PAGE)),
        };
        let answered = bus
            .request::<BrowseResourcesRequested>(&asked, None)
            .await?
            .response;
        Ok((answered.resources, answered.total))
    })
    .await
    .map(|(resources, _)| resources)
}

/// Every conversation, each once, asked for as `resources` asks for the
/// catalog. The Archivist lists first the one a turn was added to last, so one
/// that is added to while the list is read moves to a page already answered:
/// it can be on two of the pages read, or on none. While fewer are read than
/// the list has, it is read again from its start, where such a one is.
pub async fn conversations(
    bus: &Bus,
    stopping: &CancellationToken,
) -> Result<BTreeSet<ConversationId>, RequestFailure> {
    let mut read = BTreeSet::new();
    loop {
        let (listed, total) = every(stopping, |offset| async move {
            let asked = BrowseConversationsRequest {
                conversation_ids: None,
                offset: Some(offset),
                limit: Some(PAGE),
            };
            let answered = bus
                .request::<BrowseConversationsRequested>(&asked, None)
                .await?
                .response;
            Ok((answered.conversations, answered.total))
        })
        .await?;
        let before = read.len();
        read.extend(
            listed
                .into_iter()
                .map(|conversation| conversation.conversation_id),
        );
        // A total that no page ever reaches is not asked after for ever.
        if read.len() as u64 >= total || read.len() == before {
            return Ok(read);
        }
    }
}

/// Every one of a list that is answered a page at a time, and how many the
/// last page said the list has. `page` asks for the page that starts at a
/// place in it, and answers it with how many the list has.
///
/// Each page is asked for again while the Archivist is not there: asking for
/// the whole list again would ask again for every page already answered.
async fn every<T, F>(
    stopping: &CancellationToken,
    page: impl Fn(u64) -> F,
) -> Result<(Vec<T>, u64), RequestFailure>
where
    F: Future<Output = Result<(Vec<T>, u64), RequestFailure>>,
{
    let mut every: Vec<T> = Vec::new();
    loop {
        let offset = every.len() as u64;
        let (listed, total) = until_answered::asked(stopping, || page(offset)).await?;
        let none = listed.is_empty();
        every.extend(listed);
        if none || every.len() as u64 >= total {
            return Ok((every, total));
        }
    }
}
