//! The preview a search gives of a resource's text.

use serde_json::json;
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::resources::{decode_representation, primary_representation};
use xynolog::types::ResourceDescriptor;
use xynolog_service::content::ContentReads;

use crate::cut::first;

/// How much of a resource's text a preview is, at most.
const PREVIEW_LENGTH: usize = 200;

/// The media type of a resource's stored bytes. `None` where its description
/// does not say where they are stored.
fn stored_media_type(resource: &ResourceDescriptor) -> Option<&str> {
    let primary = primary_representation(resource)?;
    let stored = primary
        .storage_uri
        .as_ref()
        .is_some_and(|uri| !uri.is_empty());
    stored.then_some(primary.media_type.as_str())
}

/// The start of the text of a resource whose bytes are its text, which are
/// read once.
///
/// The empty string for every other resource, whose bytes are not read. It
/// is the empty string too where the read or the decoding fails, which is
/// logged: a preview is beside an answer, and the resource is still found.
pub async fn preview_of(resource: &ResourceDescriptor, content: &impl ContentReads) -> String {
    match stored_media_type(resource).map(text_source_of) {
        Some(TextSource::Decode) => {}
        Some(TextSource::PdfTextLayer | TextSource::None) | None => return String::new(),
    }
    let text = match content.read(&resource.id).await {
        Ok(served) => decode_representation(&served.data, &served.content_type)
            .map_err(|undecoded| undecoded.to_string()),
        Err(unread) => Err(unread.to_string()),
    };
    match text {
        Ok(text) => first(&text, PREVIEW_LENGTH).to_owned(),
        Err(error) => {
            xynolog_logging::warn(
                "A resource's text could not be read: it is found without a preview",
                json!({"resourceId": resource.id, "error": error}),
            );
            String::new()
        }
    }
}
