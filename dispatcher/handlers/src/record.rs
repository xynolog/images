//! A job's record as every state of it has one (JOBS.md § The job record),
//! and as a client is given it.

use xynolog::types::{Job, JobMetadata, JobParams, JobType};

pub fn metadata_of(job: &Job) -> &JobMetadata {
    match job {
        Job::JobPending(j) => &j.metadata,
        Job::JobRunning(j) => &j.metadata,
        Job::JobComplete(j) => &j.metadata,
        Job::JobFailed(j) => &j.metadata,
        Job::JobCancelled(j) => &j.metadata,
    }
}

pub fn params_of(job: &Job) -> &JobParams {
    match job {
        Job::JobPending(j) => &j.params,
        Job::JobRunning(j) => &j.params,
        Job::JobComplete(j) => &j.params,
        Job::JobFailed(j) => &j.params,
        Job::JobCancelled(j) => &j.params,
    }
}

/// The job as its status is answered, and as a list has it: as the queue
/// holds it, but that a `yield` job's parameters are without their `context`.
/// That is what the job reads to make what it was asked to, which can be
/// large, and not what it was asked to make.
pub fn as_answered(mut job: Job) -> Job {
    let (metadata, params) = match &mut job {
        Job::JobPending(j) => (&j.metadata, &mut j.params),
        Job::JobRunning(j) => (&j.metadata, &mut j.params),
        Job::JobComplete(j) => (&j.metadata, &mut j.params),
        Job::JobFailed(j) => (&j.metadata, &mut j.params),
        Job::JobCancelled(j) => (&j.metadata, &mut j.params),
    };
    if metadata.r#type == JobType::Yield {
        params.rest.remove("context");
    }
    job
}
