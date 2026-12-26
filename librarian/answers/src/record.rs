//! The record, and the profiles of the knowledge base's principals, as a
//! Librarian reads them: each asked of the Archivist, over the bus.

use std::collections::BTreeMap;

use xynolog::bounds_of;
use xynolog::bus::Bus;
use xynolog::channels::{
    BrowseAnnotationRequested, BrowseConversationsRequested, BrowseProfilesRequested,
    BrowseResourceRequested, Channel,
};
use xynolog::errors::{BusRequestErrorCode, RequestFailure};
use xynolog::types::{
    Annotation, AnnotationId, BrowseAnnotationRequest, BrowseConversationsRequest,
    BrowseProfilesRequest, BrowseResourceRequest, ConversationId, Profile, ResourceId, UserId,
};
use xynolog_service::follower::RecordUnread;

use crate::reads::{Described, Profiles, ProfilesUnread, Record};

/// The operations `BusRecord` and `BusProfiles` await: the stream of the bus
/// they are given names their replies.
pub const AWAITED: [&str; 4] = [
    BrowseResourceRequested::NAME,
    BrowseAnnotationRequested::NAME,
    BrowseConversationsRequested::NAME,
    BrowseProfilesRequested::NAME,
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
fn held<T>(read: Result<T, RequestFailure>) -> Result<Option<T>, RecordUnread> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(RequestFailure::Bus(failure)) if failure.code == BusRequestErrorCode::NotFound => {
            Ok(None)
        }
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
        Ok(held(read)?.map(|answered| Described {
            resource: answered.response.resource,
            last_sequence: answered.response.last_sequence,
        }))
    }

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
        Ok(held(read)?.map(|answered| answered.response.annotation))
    }

    async fn titles(
        &self,
        conversation_ids: &[ConversationId],
    ) -> Result<BTreeMap<ConversationId, String>, RecordUnread> {
        // Each named is to be answered, and a request that states no limit is answered with 50 at most.
        let limit = u16::try_from(conversation_ids.len())
            .expect("a page has no more entries than its limit, which is a u16");
        let asking = BrowseConversationsRequest {
            conversation_ids: Some(conversation_ids.to_vec()),
            limit: Some(limit),
            offset: None,
        };
        let answered = self
            .bus
            .request::<BrowseConversationsRequested>(&asking, None)
            .await
            .map_err(|failure| RecordUnread(failure.to_string()))?;
        let named = answered.response.conversations.into_iter();
        Ok(named
            .map(|conversation| (conversation.conversation_id, conversation.title))
            .collect())
    }
}

/// The profiles, read over the bus.
pub struct BusProfiles {
    bus: Bus,
    /// How many principals one request may ask after, as its schema states.
    asked_at_once: usize,
}

impl BusProfiles {
    pub fn new(bus: Bus) -> BusProfiles {
        let asked_at_once = bounds_of::<BrowseProfilesRequest>("dids")
            .and_then(|dids| dids.max_items)
            .expect("BrowseProfilesRequest states how many principals it asks after at most");
        BusProfiles { bus, asked_at_once }
    }
}

impl Profiles for BusProfiles {
    /// More principals than one request may ask after are asked after in
    /// parts, in order.
    async fn of(&self, dids: &[UserId]) -> Result<BTreeMap<String, Profile>, ProfilesUnread> {
        let mut profiles = BTreeMap::new();
        for part in dids.chunks(self.asked_at_once) {
            let asking = BrowseProfilesRequest {
                dids: part.to_vec(),
            };
            let answered = self
                .bus
                .request::<BrowseProfilesRequested>(&asking, None)
                .await
                .map_err(|failure| ProfilesUnread(failure.to_string()))?;
            profiles.extend(answered.response.profiles);
        }
        Ok(profiles)
    }
}
