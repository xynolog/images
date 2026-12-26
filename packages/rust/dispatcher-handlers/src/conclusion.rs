//! The dispatcher's word that it concluded a job itself (JOBS.md
//! § `job:conclude`), where no worker's `job:complete` or `job:fail` says so.

use xynolog::types::{
    CancelledJobConclusion, FailedJobConclusion, FailureClass, JobCancelled, JobConclusion,
    JobRunning,
};

/// `job` is cancelled: by whom, when its record says.
pub fn cancelled(job: &JobCancelled) -> JobConclusion {
    JobConclusion::CancelledJobConclusion(CancelledJobConclusion {
        cancelled_by: job.cancelled_by.clone(),
        ..CancelledJobConclusion::new(
            job.metadata.id.clone(),
            job.metadata.r#type,
            job.params.resource_id.clone(),
            job.metadata.user_id.clone(),
        )
    })
}

/// The attempt `job` was running failed with `error`, and is retried or not.
/// Attempts are counted from 1.
pub fn failed(
    job: &JobRunning,
    error: &str,
    failure_class: FailureClass,
    will_retry: bool,
) -> JobConclusion {
    JobConclusion::FailedJobConclusion(FailedJobConclusion::new(
        job.metadata.id.clone(),
        job.metadata.r#type,
        job.params.resource_id.clone(),
        job.metadata.user_id.clone(),
        job.metadata.retry_count + 1,
        error,
        failure_class,
        will_retry,
    ))
}
