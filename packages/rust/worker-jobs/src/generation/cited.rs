//! What a generated resource cites: each claim as a linking annotation on the
//! resource, the claim its target and the cited resource its body.
//!
//! Where a token named an annotation too, the body names the passage the
//! model was shown: the selector of that annotation's target, as the record
//! has it. The annotations are read just before the citations are committed.
//! A citation of one that cannot be read names its resource alone, and is
//! dropped only where its claim cites that resource alone already.
//!
//! A text is anchored by offsets into it. A PDF is anchored by where its words
//! are on a page, so each claim is found again in the PDF's own text, which
//! the job gives it, at the place the compiler says it ended. A claim that is
//! at no place there is dropped, and so is every claim of a PDF whose text is
//! not to be had: a citation is never made in the wrong place.

use std::collections::{BTreeMap, BTreeSet};

use bytes::Bytes;
use futures::future::join_all;
use xynolog::annotations::{Spanned, annotation_of_span, target_selector};
use xynolog::channels::BrowseAnnotationRequested;
use xynolog::prelude::BrowseNamespace;
use xynolog::resources::primary_representation;
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    AnchoredText, AnchoredTextAnswer, Annotation, AnnotationId, AnnotationSelector,
    BrowseAnnotationRequest, ExtractionOutcome, Motivation, ResourceId, TextSpan,
};
use xynolog_inference::client::InferenceClient;
use xynolog_logging::chain;
use xynolog_pdf_text::extraction::Awaiting;
use xynolog_typst::Landed;

use super::{Cites, Generating, linking_to};
use crate::claim_search::find_landed_claim;
use crate::failure::WorkError;
use crate::said;
use crate::source::described;
use crate::text::{Content, Given, Giving, NotGiven};

/// One claim of a generated PDF, and the source it cites.
pub(crate) struct PdfCitation {
    pub(crate) resource_id: ResourceId,
    /// The annotation the cited passage came from, where the token named one.
    pub(crate) annotation_id: Option<AnnotationId>,
    /// The claim, as the PDF's text has it but for its line breaks.
    pub(crate) exact: String,
    /// Where the compiler says it ended.
    pub(crate) landed: Landed,
}

/// A citation to be made: where its claim is in the new resource's text, and
/// what it cites.
struct Placed<'c> {
    span: TextSpan,
    resource_id: &'c ResourceId,
    annotation_id: Option<&'c AnnotationId>,
}

/// What an annotation is of, on its resource: none where it is of the
/// resource as a whole; or why the annotation could not be read.
type Passage = Result<Option<AnnotationSelector>, String>;

impl<Model: InferenceClient> Generating<'_, Model> {
    /// The citations of the resource `new`, which this job has just made of
    /// `bytes`: an annotation for each claim that is placed in it and each
    /// source of that claim, in the document's order. A PDF is given its text
    /// first, whether or not it cites.
    pub(super) async fn cited(
        &self,
        cites: Cites,
        bytes: Bytes,
        new: &ResourceId,
    ) -> Result<Vec<Annotation>, WorkError> {
        match cites {
            Cites::InText { text, citations } => {
                let placed = citations
                    .iter()
                    .map(|citation| Placed {
                        span: TextSpan::new(citation.start, citation.end, citation.exact.clone()),
                        resource_id: &citation.resource_id,
                        annotation_id: citation.annotation_id.as_ref(),
                    })
                    .collect();
                self.linked((&text).into(), placed, new).await
            }
            Cites::InPdf(citations) => {
                let given = self
                    .reports
                    .while_awaiting(self.given_text(new, bytes))
                    .await;
                match given {
                    Ok(text) => {
                        let placed = self.placed_in(&text, &citations, new);
                        self.linked((&text).into(), placed, new).await
                    }
                    Err(reason) => {
                        let job_id = &self.job.record().job_id;
                        if citations.is_empty() {
                            said::no_text(job_id, new, &reason);
                        } else {
                            said::no_text_to_cite_in(job_id, new, citations.len(), &reason).write();
                        }
                        Ok(Vec::new())
                    }
                }
            }
        }
    }

    /// Those of `citations` whose claim is in `text`, that of the PDF `new`,
    /// where the compiler says it ended.
    fn placed_in<'c>(
        &self,
        text: &AnchoredText,
        citations: &'c [PdfCitation],
        new: &ResourceId,
    ) -> Vec<Placed<'c>> {
        let offsets = Offsets::of(&text.text);
        let mut placed = Vec::new();
        for citation in citations {
            let Some(place) = find_landed_claim(text, &citation.exact, &citation.landed) else {
                said::claim_not_found(&self.job.record().job_id, new, citation).write();
                continue;
            };
            // The quote is the text under the span as the PDF has it, and not the claim as the source wrote it: a word
            // broken at a line's end has lost its hyphen.
            let quote = offsets
                .between(place.start as usize, place.end as usize)
                .expect("a place found in a text is of its offsets");
            placed.push(Placed {
                span: TextSpan::new(place.start, place.end, quote),
                resource_id: &citation.resource_id,
                annotation_id: citation.annotation_id.as_ref(),
            });
        }
        placed
    }

    /// The annotations that `placed` come to on `new`, which has `text`. What
    /// an annotation is decides its id, so two that are one citation come to
    /// one id: the first is made, and the other is dropped.
    async fn linked(
        &self,
        text: Spanned<'_>,
        placed: Vec<Placed<'_>>,
        new: &ResourceId,
    ) -> Result<Vec<Annotation>, WorkError> {
        let passages = self.passages(&placed).await;
        let mut made = BTreeSet::new();
        let mut linked = Vec::new();
        for Placed {
            span,
            resource_id,
            annotation_id,
        } in placed
        {
            let passage = match annotation_id {
                Some(annotation_id) => match &passages[&(resource_id, annotation_id)] {
                    Ok(passage) => passage.clone(),
                    Err(reason) => {
                        said::passage_unread(resource_id, annotation_id, reason).write();
                        None
                    }
                },
                None => None,
            };
            let citation = annotation_of_span(
                text,
                &span,
                new,
                Motivation::Linking,
                Some(linking_to(resource_id, passage)),
            )?;
            if made.insert(citation.id.clone()) {
                linked.push(citation);
            } else {
                said::citation_repeated(resource_id).write();
            }
        }
        Ok(linked)
    }

    /// What each annotation that `placed` names is of, by its resource and
    /// its own id: each is asked for once, and all of them together.
    async fn passages<'c>(
        &self,
        placed: &[Placed<'c>],
    ) -> BTreeMap<(&'c ResourceId, &'c AnnotationId), Passage> {
        let named: BTreeSet<(&ResourceId, &AnnotationId)> = placed
            .iter()
            .filter_map(|citation| Some((citation.resource_id, citation.annotation_id?)))
            .collect();
        let read = named.iter().map(|(resource_id, annotation_id)| {
            let asking = BrowseAnnotationRequest {
                resource_id: (*resource_id).clone(),
                annotation_id: (*annotation_id).clone(),
            };
            async move {
                let wire = self.at.client.wire();
                match wire
                    .request::<BrowseAnnotationRequested>(&asking, None)
                    .await
                {
                    Ok(read) => Ok(target_selector(&read.response.annotation.target).cloned()),
                    Err(failure) => Err(chain(&failure)),
                }
            }
        });
        let read = join_all(read).await;
        named.into_iter().zip(read).collect()
    }

    /// Gives `pdf`, which this job has just made of `bytes`, its text, and
    /// answers with the text it then has, or with why there is none.
    ///
    /// Nothing that fails here fails the job. The resource exists by now, and
    /// is whole without its text and its citations: failing the job would tell
    /// whoever asked for it that there is none.
    async fn given_text(&self, pdf: &ResourceId, bytes: Bytes) -> Result<AnchoredText, String> {
        let giving = Giving {
            client: self.at.client,
            readers: self.readers,
            record: self.job.record(),
            stood: self.stood,
            resource_id: pdf,
        };
        let content = Content::of(&bytes).await;
        let content = content.map_err(|error| giving.unwritten(error).to_string())?;
        // It is in its file from here on.
        drop(bytes);
        let made_of = content.checksum.clone();
        let language = self.params.language.as_deref();
        let to_its_end = ToItsEnd(&giving);
        let made = giving.text(content, language, None, &to_its_end);
        match made.await {
            Ok(Given::Added(ExtractionOutcome::ExtractedText(extracted))) => Ok(AnchoredText {
                text: extracted.text,
                items: extracted.items,
            }),
            Ok(Given::Added(ExtractionOutcome::ExtractionDeclined(extraction))) => {
                Err(extraction.declined.as_str().to_owned())
            }
            Ok(Given::AlreadyThere) => self.text_there(pdf, &made_of).await,
            Ok(Given::LeftOff) => unreachable!("the text of a made PDF is awaited to its end"),
            Err(NotGiven::Unread(failed)) => Err(failed.to_string()),
            Err(NotGiven::Unadded(refused)) => Err(chain(&refused)),
        }
    }

    /// The text somebody else gave `pdf`, where that still has the content
    /// whose checksum is `made_of`; or why it is not to be had.
    async fn text_there(&self, pdf: &ResourceId, made_of: &str) -> Result<AnchoredText, String> {
        let client = &self.at.client;
        let there = client.browse.resource_anchored_text(pdf).await;
        let there = there.map_err(|failure| chain(&failure))?;
        // A text is read as that of the content the resource has by then. Which that is, is asked once it is read.
        let resource = described(client, pdf).await;
        let resource = resource.map_err(|failure| chain(&failure))?;
        let display = primary_representation(&resource);
        if display.is_none_or(|display| display.checksum != made_of) {
            return Err("other-content".to_owned());
        }
        match there {
            AnchoredTextAnswer::ExtractedText(extracted) => Ok(AnchoredText {
                text: extracted.text,
                items: extracted.items,
            }),
            AnchoredTextAnswer::ExtractionDeclined(extraction) => {
                Err(extraction.declined.as_str().to_owned())
            }
            AnchoredTextAnswer::AnchoredTextAbsent(absent) => Err(absent.kind.as_str().to_owned()),
        }
    }
}

/// The text of a made PDF is awaited to its end. How far it is read is no
/// report of a generation's.
struct ToItsEnd<'a>(&'a Giving<'a>);

impl Awaiting for ToItsEnd<'_> {
    fn still_waits(&self) -> bool {
        true
    }

    fn page_read(&self, _: u64, _: u64) {}

    fn ended_early(&self, program: &str, why: &str) {
        self.0.say_ended_early(program, why);
    }
}
