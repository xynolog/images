//! What one request waits for the Smelter
//! (protocol/contract/LIBRARIAN.md § The waits): for the texts it reads and
//! for the index, out of one bound.

use std::time::Duration;

use tokio::time::Instant;
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::resources::primary_representation;
use xynolog::types::{ResourceDescriptor, ResourceId, SmeltSettledOutcome};

use crate::reads::{SmeltWaits, Unsignalled};

/// The checksum of a resource's bytes, where the Smelter decides something
/// of them: it has a display, of a media type that has text, and is not
/// archived.
pub(crate) fn decided_checksum(resource: &ResourceDescriptor) -> Option<&str> {
    if resource.archived == Some(true) {
        return None;
    }
    let primary = primary_representation(resource)?;
    let has_text = match text_source_of(&primary.media_type) {
        TextSource::Decode | TextSource::Derived => true,
        TextSource::None => false,
    };
    has_text.then_some(primary.checksum.as_str())
}

/// How long one request may still wait for the Smelter. Every wait of the
/// request takes from it, and nothing else the request does.
pub struct Settling<'a, S> {
    smelt: &'a S,
    left: Duration,
}

impl<'a, S: SmeltWaits> Settling<'a, S> {
    pub fn within(smelt: &'a S, bound: Duration) -> Settling<'a, S> {
        Settling { smelt, left: bound }
    }

    /// Wait for what the Smelter decides of the bytes `checksum` is of.
    /// Where nothing is left of the bound, one it has decided already is
    /// still answered.
    pub(crate) async fn decision(
        &mut self,
        resource_id: &ResourceId,
        checksum: &str,
    ) -> Result<Option<SmeltSettledOutcome>, Unsignalled> {
        let began = Instant::now();
        let decided = self
            .smelt
            .when_settled(resource_id, checksum, self.left)
            .await;
        self.left = self.left.saturating_sub(began.elapsed());
        decided
    }
}
