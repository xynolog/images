//! What a generated resource cites: each claim as a linking annotation on the
//! resource, the claim its target and the cited resource its body.
//!
//! A text is anchored by offsets into it. A PDF is anchored by where its words
//! are on a page, so each claim is found again in the PDF's own text, which is
//! the Smelter's, at the place the compiler says it ended. A claim that is at
//! no place there is dropped, and so is every claim of a PDF whose text is not
//! to be had: a citation is never made in the wrong place.

use xynolog::annotations::annotation_of_span;
use xynolog::prelude::BrowseNamespace;
use xynolog::text_offsets::Offsets;
use xynolog::timing::GENERATED_TEXT_ASKS_COUNT;
use xynolog::types::{
    AnchoredText, AnchoredTextAbsentKind, AnchoredTextAnswer, Annotation, Motivation, ResourceId,
    TextSpan,
};
use xynolog_inference::client::InferenceClient;
use xynolog_logging::chain;
use xynolog_worker_typst::Landed;

use super::{Cites, Generating, linking_to};
use crate::citations::GenerationCitation;
use crate::claim_search::find_landed_claim;
use crate::failure::WorkError;
use crate::said;

/// One claim of a generated PDF, and the source it cites.
pub(crate) struct PdfCitation {
    pub(crate) resource_id: ResourceId,
    /// The claim, as the PDF's text has it but for its line breaks.
    pub(crate) exact: String,
    /// Where the compiler says it ended.
    pub(crate) landed: Landed,
}

impl<Model: InferenceClient> Generating<'_, Model> {
    /// The claims of the resource `new`, which this job has just made, whole
    /// or `truncated`.
    pub(super) async fn cited(
        &self,
        cites: &Cites,
        truncated: bool,
        new: &ResourceId,
    ) -> Result<Vec<Annotation>, WorkError> {
        match cites {
            Cites::InText { text, citations } => self.cited_in_text(text, citations, new),
            Cites::InPdf(citations) if citations.is_empty() => Ok(Vec::new()),
            Cites::InPdf(citations) => match self.text_of(new, truncated).await {
                Ok(text) => self.cited_in_pdf(&text, citations, new),
                Err(reason) => {
                    let job_id = &self.job.record().job_id;
                    said::no_text_to_cite_in(job_id, new, citations.len(), &reason).write();
                    Ok(Vec::new())
                }
            },
        }
    }

    fn cited_in_text(
        &self,
        text: &str,
        citations: &[GenerationCitation],
        new: &ResourceId,
    ) -> Result<Vec<Annotation>, WorkError> {
        citations
            .iter()
            .map(|citation| {
                let span = TextSpan::new(citation.start, citation.end, citation.exact.clone());
                Ok(annotation_of_span(
                    text,
                    &span,
                    new,
                    Motivation::Linking,
                    self.at.generator,
                    Some(linking_to(&citation.resource_id)),
                )?)
            })
            .collect()
    }

    fn cited_in_pdf(
        &self,
        text: &AnchoredText,
        citations: &[PdfCitation],
        new: &ResourceId,
    ) -> Result<Vec<Annotation>, WorkError> {
        let offsets = Offsets::of(&text.text);
        let mut cited = Vec::new();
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
            cited.push(annotation_of_span(
                text,
                &TextSpan::new(place.start, place.end, quote),
                new,
                Motivation::Linking,
                self.at.generator,
                Some(linking_to(&citation.resource_id)),
            )?);
        }
        Ok(cited)
    }

    /// The text of `pdf`, which this job has just made, or why it is not to be
    /// had.
    ///
    /// It is not there the moment the resource is. An ask is answered at once
    /// when the text is stored, and is otherwise held until the Smelter has
    /// settled the resource, and then answered `not-yet`. So `not-yet` is
    /// asked again, as many times as the timing table states, and what the
    /// job last said is said again before each further ask: the wait is no
    /// stage of its own, and a long silence reads as a stall.
    ///
    /// A failure to ask is a reason too, and fails nothing. The resource
    /// exists by now, and is whole without its citations: failing the job
    /// would tell whoever asked for it that there is none.
    async fn text_of(&self, pdf: &ResourceId, truncated: bool) -> Result<AnchoredText, String> {
        for ask in 0..GENERATED_TEXT_ASKS_COUNT {
            if ask > 0 {
                self.say_complete(truncated);
            }
            let asked = self.at.client.browse.resource_anchored_text(pdf).await;
            match asked.map_err(|failure| chain(&failure))? {
                AnchoredTextAnswer::ExtractedText(extracted) => {
                    return Ok(AnchoredText {
                        text: extracted.text,
                        items: extracted.items,
                    });
                }
                AnchoredTextAnswer::ExtractionDeclined(extraction) => {
                    return Err(extraction.declined.as_str().to_owned());
                }
                AnchoredTextAnswer::AnchoredTextAbsent(absent) => match absent.kind {
                    AnchoredTextAbsentKind::NotYet => {}
                    kind @ (AnchoredTextAbsentKind::NoMap | AnchoredTextAbsentKind::Unknown) => {
                        return Err(kind.as_str().to_owned());
                    }
                },
            }
        }
        Err(AnchoredTextAbsentKind::NotYet.as_str().to_owned())
    }
}
