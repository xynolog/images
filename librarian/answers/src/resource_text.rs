//! A resource's text, read where its media type says the text is, and the
//! preview a search gives of it.

use std::fmt;

use serde_json::json;
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::resources::{decode_representation, primary_representation};
use xynolog::types::{AnchoredTextAnswer, ResourceDescriptor};
use xynolog_service::content::ContentReads;

use crate::cut::first;
use crate::reads::AnchoredText;

/// How much of a resource's text a preview is, at most.
const PREVIEW_LENGTH: usize = 200;

/// A resource's text could not be read: its bytes, or its anchored text,
/// were not answered, or its bytes are not the text they were served as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextUnread(pub String);

impl fmt::Display for TextUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TextUnread {}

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

/// Whether a resource's description says where its bytes are stored.
pub fn has_stored_bytes(resource: &ResourceDescriptor) -> bool {
    stored_media_type(resource).is_some()
}

/// The bytes of a resource, read once and decoded as the content type they
/// were served with says.
async fn decoded(
    resource: &ResourceDescriptor,
    content: &impl ContentReads,
) -> Result<String, TextUnread> {
    let served = content
        .read(&resource.id)
        .await
        .map_err(|unread| TextUnread(unread.to_string()))?;
    decode_representation(&served.data, &served.content_type)
        .map_err(|undecoded| TextUnread(undecoded.to_string()))
}

/// A resource's text: its bytes, where its media type says they are its
/// text, and its anchored text, where its text is derived.
///
/// `None` where its media type has no text, where it has no stored bytes,
/// and where its derived text is not there: one the Smelter has not derived
/// yet, or declined to. That is never the empty text.
pub async fn text_of(
    resource: &ResourceDescriptor,
    content: &impl ContentReads,
    anchored: &impl AnchoredText,
) -> Result<Option<String>, TextUnread> {
    match stored_media_type(resource).map(text_source_of) {
        Some(TextSource::Decode) => decoded(resource, content).await.map(Some),
        Some(TextSource::PdfTextLayer) => match anchored.ask(&resource.id).await {
            Ok(AnchoredTextAnswer::ExtractedText(extracted)) => Ok(Some(extracted.text)),
            Ok(
                AnchoredTextAnswer::ExtractionDeclined(_)
                | AnchoredTextAnswer::AnchoredTextAbsent(_),
            ) => Ok(None),
            Err(unanswered) => Err(TextUnread(unanswered.to_string())),
        },
        Some(TextSource::None) | None => Ok(None),
    }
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
    match decoded(resource, content).await {
        Ok(text) => first(&text, PREVIEW_LENGTH).to_owned(),
        Err(unread) => {
            xynolog_logging::warn(
                "A resource's text could not be read: it is found without a preview",
                json!({"resourceId": resource.id, "error": unread.to_string()}),
            );
            String::new()
        }
    }
}
