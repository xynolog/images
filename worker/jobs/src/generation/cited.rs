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
//! are on a page, so each claim is found again in the PDF's own text, which is
//! the Smelter's, at the place the compiler says it ended. A claim that is at
//! no place there is dropped, and so is every claim of a PDF whose text is not
//! to be had: a citation is never made in the wrong place.

use std::collections::{BTreeMap, BTreeSet};

use futures::future::join_all;
use xynolog::annotations::{Spanned, annotation_of_span, target_selector};
use xynolog::channels::BrowseAnnotationRequested;
use xynolog::prelude::BrowseNamespace;
use xynolog::text_offsets::Offsets;
use xynolog::timing::GENERATED_TEXT_ASKS_COUNT;
use xynolog::types::{
    AnchoredText, AnchoredTextAbsentKind, AnchoredTextAnswer, Annotation, AnnotationId,
    AnnotationSelector, BrowseAnnotationRequest, Motivation, ResourceId, TextSpan,
};
use xynolog_inference::client::InferenceClient;
use xynolog_logging::chain;
use xynolog_worker_typst::Landed;

use super::{Cites, Generating, linking_to};
use crate::claim_search::find_landed_claim;
use crate::failure::WorkError;
use crate::said;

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
    /// The citations of the resource `new`, which this job has just made,
    /// whole or `truncated`: an annotation for each claim that is placed in
    /// it and each source of that claim, in the document's order.
    pub(super) async fn cited(
        &self,
        cites: &Cites,
        truncated: bool,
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
                self.linked(text.into(), placed, new).await
            }
            Cites::InPdf(citations) if citations.is_empty() => Ok(Vec::new()),
            Cites::InPdf(citations) => match self.text_of(new, truncated).await {
                Ok(text) => {
                    let placed = self.placed_in(&text, citations, new);
                    self.linked((&text).into(), placed, new).await
                }
                Err(reason) => {
                    let job_id = &self.job.record().job_id;
                    said::no_text_to_cite_in(job_id, new, citations.len(), &reason).write();
                    Ok(Vec::new())
                }
            },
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
                self.at.generator,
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
