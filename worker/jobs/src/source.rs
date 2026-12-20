//! What a detection works from: the text of the job's resource, and how a
//! span of it is built into an annotation of that resource.
//!
//! Where a resource's text is to be had is its media type's to say
//! (`xynolog::media_types::text_source_of`). A text's is its own bytes, and a
//! span of it is anchored by its offsets. A PDF's is the Smelter's, whose
//! runs say where the words are on a page, and a span of it is anchored
//! there. Any other type has none.

use xynolog::annotations::annotation_of_span;
use xynolog::client::XynologClient;
use xynolog::errors::{SpanRefusal, XynologError};
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::prelude::BrowseNamespace;
use xynolog::resources::primary_media_type;
use xynolog::service_texts::{
    worker_messages_errors_anchored_declined, worker_messages_errors_unextractable,
};
use xynolog::types::{
    Agent, AnchoredText, AnchoredTextAbsentKind, AnchoredTextAnswer, Annotation, AnnotationBodies,
    ExtractionDeclinedReason, JobDeclinedReason, Motivation, ResourceId, TextSpan,
};

use crate::failure::{DeterministicJobError, TextNotSettled, WorkError};
use crate::telemetry;
use crate::work::AtWork;

/// A resource's text, with whatever says where its words are.
enum Text {
    Plain(String),
    Pdf(AnchoredText),
}

impl Text {
    fn words(&self) -> &str {
        match self {
            Text::Plain(text) => text,
            Text::Pdf(anchored) => &anchored.text,
        }
    }
}

/// What a detection works from.
pub(crate) struct Source<'a> {
    text: Text,
    resource_id: &'a ResourceId,
    generator: &'a Agent,
}

impl Source<'_> {
    /// The text a model is asked about. A span's offsets are into it.
    pub(crate) fn text(&self) -> &str {
        self.text.words()
    }

    /// The annotation of `span`, with its body where its kind has one.
    pub(crate) fn annotation(
        &self,
        motivation: Motivation,
        span: &TextSpan,
        body: Option<AnnotationBodies>,
    ) -> Result<Annotation, SpanRefusal> {
        let (resource_id, generator) = (self.resource_id, self.generator);
        match &self.text {
            Text::Plain(text) => {
                annotation_of_span(text, span, resource_id, motivation, generator, body)
            }
            Text::Pdf(anchored) => {
                annotation_of_span(anchored, span, resource_id, motivation, generator, body)
            }
        }
    }
}

/// What came of reading a resource.
enum Read {
    Text(Text),
    /// It has nothing to read, and nothing went wrong.
    Nothing(JobDeclinedReason),
    /// The Smelter has no text of it.
    Absent(AnchoredTextAbsentKind),
    /// Its type is one nothing is read from.
    NoExtractor,
}

/// What `job` works from, where `job` is the words a message calls it by, or
/// why its resource has nothing to read: an answer the job completes with.
///
/// A resource that cannot be read fails the job. One whose text the Smelter
/// has not settled is asked about once, and a later attempt may find it. A
/// type with no text is as unreadable on every attempt, and nothing of it is
/// read.
pub(crate) async fn read<'a, Model>(
    at: &AtWork<'a, Model>,
    resource_id: &'a ResourceId,
    job: &str,
) -> Result<Result<Source<'a>, JobDeclinedReason>, WorkError> {
    let descriptor = at
        .client
        .browse
        .resource(resource_id)
        .fresh()
        .await
        .map_err(|failure| {
            failure
                .downcast_ref::<XynologError>()
                .expect("a client's query fails with a XynologError")
                .clone()
        })?;
    let stated = primary_media_type(&descriptor);
    let named = stated.unwrap_or("unknown");
    let reading = text_of(at.client, resource_id, stated);
    match telemetry::reading(at.kb, resource_id, named, reading).await? {
        Read::Text(text) if text.words().trim().is_empty() => Ok(Err(JobDeclinedReason::Empty)),
        Read::Text(text) => Ok(Ok(Source {
            text,
            resource_id,
            generator: at.generator,
        })),
        Read::Nothing(reason) => Ok(Err(reason)),
        Read::NoExtractor => Err(refused(worker_messages_errors_unextractable(
            job,
            resource_id.as_str(),
            named,
        ))),
        Read::Absent(AnchoredTextAbsentKind::NotYet) => {
            Err(WorkError::NotSettled(TextNotSettled {
                resource_id: resource_id.clone(),
            }))
        }
        Read::Absent(
            absent @ (AnchoredTextAbsentKind::NoMap | AnchoredTextAbsentKind::Unknown),
        ) => Err(refused(worker_messages_errors_anchored_declined(
            job,
            resource_id.as_str(),
            absent.as_str(),
        ))),
    }
}

fn refused(message: String) -> WorkError {
    WorkError::Refused(DeterministicJobError::new(message))
}

async fn text_of(
    client: &XynologClient,
    resource_id: &ResourceId,
    media_type: Option<&str>,
) -> Result<Read, XynologError> {
    let source = media_type.map_or(TextSource::None, text_source_of);
    match source {
        TextSource::None => Ok(Read::NoExtractor),
        TextSource::Decode => {
            let text = client.browse.resource_content(resource_id).await?;
            Ok(Read::Text(Text::Plain(text)))
        }
        TextSource::PdfTextLayer => {
            let answer = client.browse.resource_anchored_text(resource_id).await?;
            Ok(match answer {
                AnchoredTextAnswer::ExtractedText(extracted) => {
                    Read::Text(Text::Pdf(AnchoredText {
                        text: extracted.text,
                        items: extracted.items,
                    }))
                }
                AnchoredTextAnswer::ExtractionDeclined(extraction) => {
                    Read::Nothing(match extraction.declined {
                        ExtractionDeclinedReason::NoTextLayer => JobDeclinedReason::NoTextLayer,
                        ExtractionDeclinedReason::Encrypted => JobDeclinedReason::Encrypted,
                        ExtractionDeclinedReason::Corrupt => JobDeclinedReason::Corrupt,
                        ExtractionDeclinedReason::TooLarge => JobDeclinedReason::TooLarge,
                    })
                }
                AnchoredTextAnswer::AnchoredTextAbsent(absent) => Read::Absent(absent.kind),
            })
        }
    }
}
