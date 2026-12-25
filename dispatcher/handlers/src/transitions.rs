//! What each change makes of a job's record (JOBS.md § The state machine),
//! whatever queue holds it. Each reads the record as it stands and says what
//! is to be written over it, so a queue that writes only if nothing wrote in
//! between applies it as one step, and one that reads the record again asks
//! it again.

use crate::checkpoint;
use crate::clock::{age_of, now};
use crate::conclusion;
use crate::queue::{CancelRequest, Checkpoint, FailOutcome};
use crate::record::metadata_mut;
use std::time::Duration;
use xynolog::claims::will_retry_after;
use xynolog::types::{
    FailureClass, Job, JobCancelled, JobComplete, JobCompleteStatus, JobConclusion, JobFailed,
    JobFailedStatus, JobMetadata, JobPending, JobPendingStatus, JobRecord, JobRunning,
    JobStoredProgress, JobStoredResult, UserId,
};

/// What a transition does with the record it read.
#[derive(Debug, Clone, PartialEq)]
pub enum Transition<T> {
    /// Write this job, with its liveness now, and answer `T`.
    Write(Box<Job>, T),
    /// Write this job, with its liveness as it was, and answer `T`: what is
    /// written is no sign that the job's worker lives.
    Note(Box<Job>, T),
    /// Write this job, with its liveness now, and answer `T`, and tell nobody
    /// how the job stands: what is written is a checkpoint, which the next
    /// change that is announced says too.
    Checkpoint(Box<Job>, T),
    /// Leave the record as it is and answer `T`.
    Keep(T),
}

/// What a transition writes over a record.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub record: JobRecord,
    /// Whether everyone is told how the job stands once this is written
    /// (`job:announce`).
    pub announced: bool,
}

/// What `transition` writes over `record`, when anything, and its answer. It
/// is given the job as the next write numbers it (`metadata.revision`), so
/// whatever it writes, and whatever it answers of that, is one revision on.
pub fn written_over<T>(
    mut record: JobRecord,
    transition: impl FnOnce(&JobRecord) -> Transition<T>,
) -> (Option<Change>, T) {
    metadata_mut(&mut record.job).revision += 1;
    let (job, last_progress_at, announced, answer) = match transition(&record) {
        Transition::Write(job, answer) => (job, now(), true, answer),
        Transition::Note(job, answer) => (job, record.last_progress_at, true, answer),
        Transition::Checkpoint(job, answer) => (job, now(), false, answer),
        Transition::Keep(answer) => return (None, answer),
    };
    let record = JobRecord {
        job: *job,
        last_progress_at,
    };
    (Some(Change { record, announced }), answer)
}

/// A worker's claim takes the job (`job:claim`): a pending one runs.
pub fn claimed(job: &Job) -> Transition<Option<JobRunning>> {
    let Job::JobPending(pending) = job else {
        return Transition::Keep(None);
    };
    let running = JobRunning::new(
        pending.metadata.clone(),
        pending.params.clone(),
        now(),
        JobStoredProgress::Empty(Default::default()),
    );
    Transition::Write(Box::new(Job::JobRunning(running.clone())), Some(running))
}

/// A running job completed with `result` (`job:complete`).
pub fn completed(job: &Job, result: &JobStoredResult) -> Transition<bool> {
    let Job::JobRunning(running) = job else {
        return Transition::Keep(false);
    };
    Transition::Write(
        Box::new(Job::JobComplete(JobComplete {
            status: JobCompleteStatus::Complete,
            metadata: running.metadata.clone(),
            params: running.params.clone(),
            started_at: running.started_at.clone(),
            completed_at: now(),
            result: result.clone(),
        })),
        true,
    )
}

/// How far a running job is (`job:report-progress`), in place of what its
/// record says.
pub fn progressed(job: &Job, progress: &JobStoredProgress) -> Transition<()> {
    let Job::JobRunning(running) = job else {
        return Transition::Keep(());
    };
    Transition::Write(
        Box::new(Job::JobRunning(JobRunning {
            progress: progress.clone(),
            ..running.clone()
        })),
        (),
    )
}

/// How much of a running job is done (`job:checkpoint`), merged into its
/// record.
pub fn checkpointed(job: &Job, checkpoint: &Checkpoint) -> Transition<()> {
    let Job::JobRunning(running) = job else {
        return Transition::Keep(());
    };
    let metadata = checkpoint::checkpointed(
        &running.metadata,
        &checkpoint.completed_units,
        checkpoint.unit_cursors.as_ref(),
    );
    Transition::Checkpoint(
        Box::new(Job::JobRunning(JobRunning {
            metadata,
            ..running.clone()
        })),
        (),
    )
}

/// `by` asks for the job to be cancelled (`job:cancel-requested`). A pending
/// job is cancelled. A running one is its worker's to stop, and its record
/// keeps who asked first.
pub fn cancel_requested(job: &Job, by: &UserId) -> Transition<CancelRequest> {
    match job {
        Job::JobPending(pending) => {
            let cancelled = JobCancelled {
                cancelled_by: Some(by.clone()),
                ..JobCancelled::new(pending.metadata.clone(), pending.params.clone(), now())
            };
            Transition::Write(
                Box::new(Job::JobCancelled(cancelled.clone())),
                CancelRequest::Cancelled(Box::new(cancelled)),
            )
        }
        Job::JobRunning(running) if running.cancel_requested_by.is_none() => Transition::Note(
            Box::new(Job::JobRunning(JobRunning {
                cancel_requested_by: Some(by.clone()),
                ..running.clone()
            })),
            CancelRequest::Accepted,
        ),
        Job::JobRunning(_) => Transition::Keep(CancelRequest::Accepted),
        Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_) => {
            Transition::Keep(CancelRequest::NotOpen)
        }
    }
}

/// A worker says it stopped the job (`job:cancel`), and a pending or running
/// one is cancelled. Who cancelled it is who its record says asked. Where it
/// says nobody did, nor does the cancelled job's: the worker stopped it,
/// which does not say who asked for that.
pub fn cancelled(job: &Job) -> Transition<Option<Box<JobCancelled>>> {
    let cancelled = match job {
        Job::JobPending(pending) => {
            JobCancelled::new(pending.metadata.clone(), pending.params.clone(), now())
        }
        Job::JobRunning(running) => JobCancelled {
            started_at: Some(running.started_at.clone()),
            cancelled_by: running.cancel_requested_by.clone(),
            ..JobCancelled::new(running.metadata.clone(), running.params.clone(), now())
        },
        Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_) => {
            return Transition::Keep(None);
        }
    };
    Transition::Write(
        Box::new(Job::JobCancelled(cancelled.clone())),
        Some(Box::new(cancelled)),
    )
}

/// A running job's attempt failed (`job:fail`): its checkpoint is merged,
/// then the job is retried or failed.
pub fn failed(
    job: &Job,
    error: &str,
    checkpoint: &Checkpoint,
    failure_class: Option<FailureClass>,
) -> Transition<Option<FailOutcome>> {
    let Job::JobRunning(running) = job else {
        return Transition::Keep(None);
    };
    let (job, outcome) = after_failure(running, error, checkpoint, failure_class);
    Transition::Write(Box::new(job), Some(outcome))
}

/// Whether the job is running and its worker has said nothing for `stale`.
pub fn is_silent(record: &JobRecord, stale: Duration) -> bool {
    matches!(record.job, Job::JobRunning(_))
        && age_of(&record.last_progress_at).is_some_and(|age| age >= stale)
}

/// The dead-worker sweep's (JOBS.md § Periodic work): a job whose worker is
/// silent is failed as a `job:fail` would fail it, with `error`, and the
/// dispatcher says so itself, since no worker will. Nothing about what was
/// asked was judged, so the failure is transient.
pub fn swept(
    record: &JobRecord,
    stale: Duration,
    error: &str,
) -> Transition<Option<(FailOutcome, JobConclusion)>> {
    let Job::JobRunning(running) = &record.job else {
        return Transition::Keep(None);
    };
    if !is_silent(record, stale) {
        return Transition::Keep(None);
    }
    let failure_class = FailureClass::Transient;
    let (job, outcome) = after_failure(running, error, &Checkpoint::default(), Some(failure_class));
    let conclusion = conclusion::failed(
        running,
        error,
        failure_class,
        outcome == FailOutcome::Retried,
    );
    Transition::Write(Box::new(job), Some((outcome, conclusion)))
}

/// What a running job is once its attempt failed: pending again, one retry
/// counted, or failed for good, as the retry rule says (`will_retry_after`).
fn after_failure(
    job: &JobRunning,
    error: &str,
    checkpoint: &Checkpoint,
    failure_class: Option<FailureClass>,
) -> (Job, FailOutcome) {
    let metadata = checkpoint::failed_with(
        &job.metadata,
        &checkpoint.completed_units,
        checkpoint.unit_cursors.as_ref(),
    );
    if will_retry_after(&job.metadata, failure_class) {
        let retried = JobPending {
            status: JobPendingStatus::Pending,
            metadata: JobMetadata {
                retry_count: job.metadata.retry_count + 1,
                ..metadata
            },
            params: job.params.clone(),
        };
        return (Job::JobPending(retried), FailOutcome::Retried);
    }
    let failed = JobFailed {
        status: JobFailedStatus::Failed,
        metadata,
        params: job.params.clone(),
        started_at: Some(job.started_at.clone()),
        completed_at: now(),
        error: error.to_owned(),
        failure_class,
    };
    (Job::JobFailed(failed), FailOutcome::Failed)
}
