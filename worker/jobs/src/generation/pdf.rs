//! The PDF of a `yield` job: the Typst its model writes, compiled.
//!
//! A source that does not compile is handed back to the model with what the
//! compiler said, a bounded number of times. One that cites is compiled once
//! more, with the end of each claim marked, and that compile is the PDF: the
//! compiler's points are of its layout.

use xynolog_inference::client::InferenceClient;
use xynolog_worker_typst::{Landed, Refused, read_escapes};

use super::prompt::Repair;
use super::{Cites, Document, Generating, Made, PdfCitation, document, within_budget};
use crate::citations::GenerationCitation;
use crate::failure::{GenerationFailed, WorkError};
use crate::said;

/// How many times a source that does not compile is handed back to its model.
const MAX_COMPILE_REPAIRS: usize = 2;

impl<Model: InferenceClient> Generating<'_, Model> {
    /// The PDF the job uploads, or none where a cancellation stopped it.
    pub(super) async fn pdf(&self) -> Result<Option<Made>, WorkError> {
        let Some((document, unmarked)) = self.compiled().await? else {
            return Ok(None);
        };
        let Document {
            text,
            citations,
            citations_written,
            truncated,
        } = document;
        let (bytes, citations) = if citations.is_empty() {
            (unmarked, Vec::new())
        } else {
            let ends: Vec<usize> = citations
                .iter()
                .map(|citation| {
                    usize::try_from(citation.end).expect("an offset of a text there is room for")
                })
                .collect();
            let landing = self.compiler.compile_landing(&text, &ends).await?;
            if self.cancelled() {
                return Ok(None);
            }
            match landing {
                Ok(landing) => (landing.pdf, placed(citations, landing.landed)),
                // The marks broke it, so no citation can be placed. The document is whole without them.
                Err(Refused(said)) => {
                    said::marks_refused(citations.len(), &said).write();
                    (unmarked, Vec::new())
                }
            }
        };
        within_budget(bytes.len())?;
        self.say_creating();
        self.say_complete(truncated);
        Ok(Some(Made {
            bytes,
            cites: Cites::InPdf(citations),
            citations_written,
            truncated,
        }))
    }

    /// The document whose source compiles, the model's first or a repair, and
    /// its PDF; or none where a cancellation stopped the job.
    async fn compiled(&self) -> Result<Option<(Document, Vec<u8>)>, WorkError> {
        let Some(mut document) = self.document(None).await? else {
            return Ok(None);
        };
        let mut repairs = 0;
        loop {
            let compiled = self.compiler.compile(&document.text).await?;
            if self.cancelled() {
                return Ok(None);
            }
            let said = match compiled {
                Ok(pdf) => return Ok(Some((document, pdf))),
                Err(Refused(said)) => said,
            };
            // A source that was cut off and does not compile is not wrong, it is unfinished: every repair is asked for at
            // the same length, and none restores what was never written.
            if document.truncated {
                let max_tokens = document::tokens_asked(self.job.description());
                return Err(GenerationFailed::CutOff { max_tokens, said }.into());
            }
            if repairs == MAX_COMPILE_REPAIRS {
                return Err(GenerationFailed::Uncompiled { said }.into());
            }
            repairs += 1;
            said::repairing(repairs, &said).write();
            let repair = Repair {
                source: document.text,
                error: said,
            };
            let Some(repaired) = self.document(Some(&repair)).await? else {
                return Ok(None);
            };
            document = repaired;
        }
    }
}

/// Each citation with where the compiler says its claim ended. One the
/// compiler gives no point for is dropped.
fn placed(citations: Vec<GenerationCitation>, landed: Vec<Option<Landed>>) -> Vec<PdfCitation> {
    citations
        .into_iter()
        .zip(landed)
        .filter_map(|(citation, landed)| {
            let Some(landed) = landed else {
                said::claim_not_landed(&citation).write();
                return None;
            };
            Some(PdfCitation {
                // The claim is looked for in the PDF's text, which has what the compiler rendered: a name the worker put
                // in, or a model's escaped character, without its backslash.
                exact: read_escapes(&citation.exact),
                resource_id: citation.resource_id,
                annotation_id: citation.annotation_id,
                landed,
            })
        })
        .collect()
}
