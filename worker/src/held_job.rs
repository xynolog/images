//! One held job, from the claim that handed it over to its settle.
//!
//! The SDK's claiming is the worker's side of the queue: a held job says its
//! own lifecycle and settles once (WORKER-CONTRACT.md). What is done of it is
//! `xynolog_worker_jobs`'. This starts it, does it, and says how it went:
//! completed, with its result; cancelled, with the units it finished; or
//! failed, with the failure's class and where the job stood.
//!
//! What the worker is told meanwhile, that it is to stop or that the job has
//! stalled, ends the work where it stands: the worker's claims fail the job,
//! and nothing more is said of it. It does not end the settle. Work that is
//! done is said to be done, where a settle given up would have the queue hand
//! the job out again.

use std::convert::Infallible;
use std::ops::ControlFlow;
use std::pin::Pin;

use serde_json::json;
use tokio::sync::watch;
use xynolog::claims::{Claims, Held, HeldJob, HeldMarkJob, HeldYieldJob};
use xynolog::errors::XynologError;
use xynolog::service_texts::{worker_messages_errors_not_served, worker_messages_job_mark};
use xynolog::trace::continuing;
use xynolog::types::{JobFailure, JobId, JobReached, JobType};
use xynolog_inference::client::InferenceClient;
use xynolog_worker_jobs::failure::{DeterministicJobError, WorkError};
use xynolog_worker_jobs::generation::generate;
use xynolog_worker_jobs::mark::{mark, motivation_of};
use xynolog_worker_jobs::work::{AtWork, Ended, Stood};
use xynolog_worker_typst::TypstCompiler;

use crate::telemetry::{JobOutcome, NamedJob};

/// How a held job was left.
enum Left<Why> {
    Settled(JobOutcome),
    Interrupted(Why),
}

/// Do `job`, handed over by `claims`, and settle it.
///
/// A failure of the work is the job's, and is not answered here. What
/// `interrupted` says is answered once the job is failed for it.
pub(crate) async fn hold<Model: InferenceClient, Why>(
    at: &AtWork<'_, Model>,
    compiler: &TypstCompiler,
    claims: &Claims,
    job: HeldJob,
    interrupted: Pin<&mut impl Future<Output = Why>>,
) -> ControlFlow<Why> {
    let record = job.record();
    let job_id = record.job_id.clone();
    xynolog_logging::info(
        "Processing job",
        json!({ "jobId": job_id, "type": record.job_type, "resourceId": record.resource_id }),
    );
    let named = NamedJob::of(at.kb, &job);
    let counting = named.counting();
    let trace = job.trace().clone();
    let stood = Stood::of(record);
    let mut holding = Holding {
        claims,
        interrupted,
        job_id: &job_id,
        stood: &stood,
    };
    let held = async {
        // A future given to an async function is kept in its own twice over, and the work goes through several: held
        // by its address, it does not fill the stack of the thread that does it.
        match job {
            HeldJob::Mark(job) => {
                let called = worker_messages_job_mark(motivation_of(job.description()));
                let work = Box::pin(mark(at, &job, &stood));
                let worked = holding.worked(&job, &called, work).await;
                holding.settled(job, worked, HeldMarkJob::complete).await
            }
            HeldJob::Yield(job) => {
                let work = Box::pin(generate(at, &job, compiler));
                let worked = holding.worked(&job, JobType::Yield.as_str(), work).await;
                holding.settled(job, worked, HeldYieldJob::complete).await
            }
        }
    };
    let left = continuing(Some(&trace), named.in_its_span(held)).await;
    match left {
        Ok(Left::Settled(outcome)) => {
            counting.ended(outcome);
            ControlFlow::Continue(())
        }
        Ok(Left::Interrupted(why)) => ControlFlow::Break(why),
        // Said by now, of the job and in the log.
        Err(_) => ControlFlow::Continue(()),
    }
}

/// A job while it is held: whose claims handed it over, and what may
/// interrupt its work.
struct Holding<'a, Interrupted> {
    claims: &'a Claims,
    interrupted: Pin<&'a mut Interrupted>,
    job_id: &'a JobId,
    /// Where the job stands, as its work states it.
    stood: &'a Stood,
}

impl<Interrupted: Future> Holding<'_, Interrupted> {
    /// Start `job`, which a failure calls `called`, and do its `work`:
    /// answers how that ended, or what interrupted it.
    async fn worked<V, Done>(
        &mut self,
        job: &Held<V>,
        called: &str,
        work: impl Future<Output = Result<Ended<Done>, WorkError>>,
    ) -> Result<Result<Ended<Done>, WorkError>, Interrupted::Output> {
        let from_its_start = async {
            job.start().await?;
            if !job.accepted() {
                // The dispatcher hands out what the claim accepts, so the two disagree about this job. No further
                // attempt changes the jobs this engine is claimed for.
                let not_served = worker_messages_errors_not_served(called);
                return Err(WorkError::Refused(DeterministicJobError::new(not_served)));
            }
            work.await
        };
        tokio::select! {
            biased;
            why = self.interrupted.as_mut() => Err(why),
            never = note_a_cancellation(job.cancelled(), self.job_id) => match never {},
            worked = from_its_start => Ok(worked),
        }
    }

    /// Settle `job`, whose work ended as `worked` says: `complete` it, cancel
    /// it, or fail it. A failure is said by now, of the job and in the log.
    async fn settled<V, Done>(
        &self,
        job: Held<V>,
        worked: Result<Result<Ended<Done>, WorkError>, Interrupted::Output>,
        complete: impl AsyncFnOnce(Held<V>, Done) -> Result<(), XynologError>,
    ) -> Result<Left<Interrupted::Output>, WorkError> {
        let (settling, outcome) = match worked {
            Ok(Ok(Ended::Completed(done))) => (complete(job, done).await, JobOutcome::Completed),
            Ok(Ok(Ended::Cancelled(units))) => {
                let reached = JobReached {
                    completed_units: (!units.is_empty()).then_some(units),
                    unit_cursors: None,
                };
                (job.cancel(Some(reached)).await, JobOutcome::Cancelled)
            }
            Ok(Err(failure)) => {
                self.note_the(&failure);
                self.fail(job, &failure).await;
                return Err(failure);
            }
            Err(why) => {
                // The claims fail it while it is held. Let go of first, it would be failed for that instead.
                self.claims.stop().await;
                return Ok(Left::Interrupted(why));
            }
        };
        settling.map(|()| Left::Settled(outcome)).map_err(|unsaid| {
            // The job is released all the same, so there is nothing more to say of it.
            let failure = WorkError::from(unsaid);
            self.note_the(&failure);
            failure
        })
    }

    /// Say that `job` failed: how, in which class where it has one, and what
    /// this attempt stated of where the job stands.
    async fn fail<V>(&self, job: Held<V>, failure: &WorkError) {
        let JobReached {
            completed_units,
            unit_cursors,
        } = self.stood.reached();
        let reported = JobFailure {
            completed_units,
            unit_cursors,
            failure_class: failure.class(),
        };
        if let Err(unsaid) = job.fail(failure.words(), reported).await {
            // The job is released, and the dispatcher's sweep concludes it.
            xynolog_logging::error(
                "Job failure could not be reported",
                json!({ "jobId": self.job_id, "error": xynolog_logging::chain(&unsaid) }),
            );
        }
    }

    fn note_the(&self, failure: &WorkError) {
        xynolog_logging::error(
            "Job failed",
            json!({
                "jobId": self.job_id,
                "error": failure.words(),
                "failureClass": failure.class(),
            }),
        );
    }
}

/// Say in the log that a cancellation has named the job, once one does. The
/// work stops where it can: nothing is ended here.
async fn note_a_cancellation(mut cancelled: watch::Receiver<bool>, job_id: &JobId) -> Infallible {
    if cancelled.wait_for(|cancelled| *cancelled).await.is_ok() {
        xynolog_logging::info(
            "Cancel requested for active job \u{2014} stopping at its next stopping place",
            json!({ "jobId": job_id }),
        );
    }
    std::future::pending().await
}
