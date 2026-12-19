//! A `mark` job: a resource's text asked about a piece at a time, and an
//! annotation of each span the model proposes.
//!
//! A job is of one or more units, each its own walk over the whole text
//! ([`unit`]). A highlighting, a commenting and an assessing job have one,
//! named by the motivation ([`passages`]); a linking job has one for each
//! entity type ([`linking`]), and a tagging job one for each category
//! ([`tagging`]). Each piece is committed as it lands, and where that leaves
//! its unit is stated at once, so a later attempt takes the unit up there.
//!
//! A cancellation stops a job after the piece it is on, between its units,
//! or before its first: never inside a piece, and never a call to a model
//! that is under way. Nothing is reported after that piece's commit, and no
//! end.

mod linking;
mod passages;
mod tagging;
mod unit;

use xynolog::claims::HeldMarkJob;
use xynolog::service_texts::{worker_messages_errors_no_processor, worker_messages_job_mark};
use xynolog::types::{
    Annotation, AnnotationBody, BodyPurpose, JobDeclined, JobProgress, JobProgressMessage,
    MarkJobDone, MarkJobParams, MarkJobResult, TextualBody, UnitCursor,
};
use xynolog_inference::client::InferenceClient;

use crate::failure::{DeterministicJobError, WorkError};
use crate::languages::ENGLISH;
use crate::reports::{Reports, reported, reports};
use crate::source::{Source, read};
use crate::work::{AtWork, Ended, Stood};

/// Does `job`, and answers how its work ended: with its counts, with why its
/// resource had nothing to read, or stopped by a cancellation.
///
/// `stood` is told where the job stands each time that is stated to the
/// gateway. Every report made has been taken by the time this answers.
pub async fn mark<Model: InferenceClient>(
    at: &AtWork<'_, Model>,
    job: &HeldMarkJob,
    stood: &Stood,
) -> Result<Ended<MarkJobResult>, WorkError> {
    let what = worker_messages_job_mark(motivation_of(job.description()));
    let source = match read(at, &job.record().resource_id, &what).await? {
        Ok(source) => source,
        Err(reason) => {
            let declined = JobDeclined::new(reason);
            return Ok(Ended::Completed(MarkJobResult::JobDeclined(declined)));
        }
    };
    if *job.cancelled().borrow() {
        return Ok(Ended::Cancelled(Vec::new()));
    }
    let (reports, told) = reports();
    let marking = Marking {
        at,
        job,
        stood,
        source: &source,
        reports,
    };
    let ended = reported(job, told, marking.done(&what)).await?;
    Ok(match ended {
        Ended::Completed(done) => Ended::Completed(MarkJobResult::MarkJobDone(done)),
        Ended::Cancelled(units) => Ended::Cancelled(units),
    })
}

/// The motivation of a `mark` job, as its description states it.
pub fn motivation_of(description: &MarkJobParams) -> &'static str {
    match description {
        MarkJobParams::HighlightingJobParams(params) => params.motivation.as_str(),
        MarkJobParams::CommentingJobParams(params) => params.motivation.as_str(),
        MarkJobParams::AssessingJobParams(params) => params.motivation.as_str(),
        MarkJobParams::LinkingJobParams(params) => params.motivation.as_str(),
        MarkJobParams::TaggingJobParams(params) => params.motivation.as_str(),
    }
}

/// A job being done over a text there is.
struct Marking<'a, Model> {
    at: &'a AtWork<'a, Model>,
    job: &'a HeldMarkJob,
    stood: &'a Stood,
    source: &'a Source<'a>,
    reports: Reports,
}

impl<Model: InferenceClient> Marking<'_, Model> {
    /// Does it, and with that makes no more reports.
    async fn done(self, what: &str) -> Result<Ended<MarkJobDone>, WorkError> {
        match self.job.description() {
            MarkJobParams::HighlightingJobParams(params) => self.highlighted(params).await,
            MarkJobParams::CommentingJobParams(params) => self.commented(params).await,
            MarkJobParams::AssessingJobParams(params) => self.assessed(params).await,
            MarkJobParams::LinkingJobParams(params) => self.linked(params).await,
            MarkJobParams::TaggingJobParams(params) => {
                // The dispatcher hands a tagging job over with the schema its `schemaId` names. One without it cannot be
                // run, and a second attempt would be handed the same job.
                let Some(schema) = &self.job.record().params.schema else {
                    return Err(WorkError::Refused(DeterministicJobError::new(
                        worker_messages_errors_no_processor(what),
                    )));
                };
                self.tagged(params, schema).await
            }
        }
    }

    /// Whether a cancellation has named the job by now. It is asked afresh at
    /// each place a job may stop.
    fn cancelled(&self) -> bool {
        *self.job.cancelled().borrow()
    }

    /// The cursor an earlier attempt left `unit` at.
    fn left(&self, unit: &str) -> Option<&UnitCursor> {
        self.job.record().unit_cursors.get(unit)
    }

    /// Commit a piece's annotations, then state where that leaves its unit:
    /// one step, so that a cursor never states more than the record holds. A
    /// piece with no annotations commits nothing, and moves its unit's cursor
    /// all the same.
    async fn commit(
        &self,
        unit: &str,
        annotations: Vec<Annotation>,
        cursor: UnitCursor,
    ) -> Result<(), WorkError> {
        let resource_id = &self.job.record().resource_id;
        self.job.commit(resource_id, annotations).await?;
        let checkpoint = self.stood.committed(unit, cursor);
        Ok(self.job.checkpoint(checkpoint).await?)
    }
}

/// A report of `percentage` that says `message`.
fn report(percentage: f64, message: JobProgressMessage) -> JobProgress {
    JobProgress {
        message: Some(message),
        ..JobProgress::new(percentage)
    }
}

/// A body of plain text, in the job's language, or in English where the job
/// states none.
fn textual(value: &str, purpose: BodyPurpose, language: Option<&str>) -> AnnotationBody {
    AnnotationBody::TextualBody(TextualBody {
        language: Some(language.unwrap_or(ENGLISH).to_owned()),
        ..plain(value, purpose)
    })
}

/// A body of plain text, in no language it states.
fn plain(value: &str, purpose: BodyPurpose) -> TextualBody {
    TextualBody {
        purpose: Some(purpose),
        format: Some("text/plain".to_owned()),
        ..TextualBody::new(value)
    }
}

/// What is stated of a count: nothing of one of none, which is the one way a
/// result says so.
fn any(count: u64) -> Option<u64> {
    (count > 0).then_some(count)
}
