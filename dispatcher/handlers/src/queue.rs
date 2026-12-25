//! The job queue the handlers drive, as a contract any broker can keep.
//!
//! A queue holds one record per job (`xynolog::types::Job`) and moves it
//! through the states protocol/contract/JOBS.md gives it. What a queue must
//! provide, whatever holds it:
//!
//! - **An atomic claim by filter.** A claim takes a pending job that matches
//!   any of its filters. Of any number of simultaneous claims, one wins each
//!   pending job; the rest are declined, never errors.
//! - **Safe transitions.** Each transition reads the record, checks the state
//!   it needs and writes only if nothing wrote in between; one of two racing
//!   transitions wins and the other finds the job no longer in that state.
//!   What each makes of the record is one rule for every queue
//!   (`crate::transitions`).
//! - **Redelivery of abandoned work.** A job the dispatcher was holding when
//!   it stopped reaches the next dispatcher, which wakes workers for it if it
//!   is pending, and announces it.
//! - **Announcements.** Everyone is told how a job stands (`job:announce`)
//!   once each change of it but a checkpoint is written, and when a
//!   dispatcher receives one it has not announced as it stands. What is not
//!   taken is said again. A job that ended is held until its end has been
//!   announced, and that the queue has let go of a job is the last said of it
//!   (`Announcement`).
//! - **Notices.** Workers are woken for a pending job (`job:queued`) when it
//!   is delivered to the dispatcher, and again at every tick while it waits.
//!   That the sweep concluded a job is said (`job:conclude`) once that is
//!   written, and before the job is redelivered (`Notice`).
//! - **The periodic work.** The tick wakes workers again and sweeps running
//!   jobs a worker abandoned. Retention lets go of jobs that ended longer ago
//!   than the queue keeps them (`crate::record::is_kept`), and of records
//!   that do not decode once that long has passed since each was written: it
//!   announces that, then deletes the record.
//!
//! What is private to a queue: how it stores and revisions a record, how it
//! delivers and leases a job, what it names things on its broker, and how it
//! schedules its clocks. Nothing here names a broker, and the handlers see
//! nothing else.

use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use tokio::sync::oneshot;
use xynolog::types::{
    FailureClass, Job, JobAnnouncement, JobCancelled, JobConclusion, JobFilter, JobId, JobPending,
    JobQueuedEvent, JobRunning, JobStoredProgress, JobStoredResult, UnitCursor, UserId,
};

/// A queue operation that failed: the queue's own message, which a refusal carries.
#[derive(Debug)]
pub struct QueueError(pub String);

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QueueError {}

/// What a claim got.
#[derive(Debug)]
pub enum Claim {
    /// A pending job the claim's filters match, now running for the claimant.
    Claimed(Box<JobRunning>),
    /// No pending job matches.
    Declined,
}

/// What a request to cancel a job did.
#[derive(Debug, Clone, PartialEq)]
pub enum CancelRequest {
    /// The job was pending, and is cancelled.
    Cancelled(Box<JobCancelled>),
    /// The job is running, which is its worker's to stop: its record keeps
    /// who asked first.
    Accepted,
    /// The queue holds no such job, or the job had ended.
    NotOpen,
}

/// What a queue has the dispatcher say once, in the order it says it.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// A job is pending (`job:queued`).
    Queued(JobQueuedEvent),
    /// The dead-worker sweep concluded a running job (`job:conclude`).
    Concluded(JobConclusion),
}

/// How a job stands, for everyone to be told (`job:announce`).
#[derive(Debug)]
pub struct Announcement {
    pub said: JobAnnouncement,
    /// Answered with whether that is done: the gateway took it, or no message
    /// can carry it. One that is not is said again, with the job as it stands
    /// by then.
    pub is_done: oneshot::Sender<bool>,
}

/// What a failure did to a running job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailOutcome {
    /// Pending again, one retry counted.
    Retried,
    /// Failed for good.
    Failed,
}

/// How many jobs the queue holds, by status. The terminal counts are of the
/// jobs retention has yet to delete, not totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub pending: u64,
    pub running: u64,
    pub complete: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// A checkpoint: units finished, and the furthest each unit begun got.
#[derive(Debug, Clone, Default)]
pub struct Checkpoint {
    pub completed_units: Vec<String>,
    pub unit_cursors: Option<BTreeMap<String, UnitCursor>>,
}

pub trait JobQueue: Send + Sync + 'static {
    /// Store a new pending job and make it deliverable. Fails if the id exists.
    fn create_job(&self, job: JobPending) -> impl Future<Output = Result<(), QueueError>> + Send;

    /// The job as its record states it, if the queue has it: until it has been
    /// ended for as long as the queue keeps one (`crate::record::is_kept`).
    fn get_job(&self, id: &JobId) -> impl Future<Output = Result<Option<Job>, QueueError>> + Send;

    /// Move one pending job that matches any of `accepts` to running,
    /// atomically.
    fn claim_next_job(
        &self,
        accepts: &[JobFilter],
    ) -> impl Future<Output = Result<Claim, QueueError>> + Send;

    /// A running job completes with its result; `false` when it was not running.
    fn complete_job(
        &self,
        id: &JobId,
        result: JobStoredResult,
    ) -> impl Future<Output = Result<bool, QueueError>> + Send;

    /// A running job's attempt failed: its checkpoint merged, then retried or
    /// failed by the retry rule (`xynolog::claims::will_retry_after`), which
    /// reads the failure's class; `None` when it was not running.
    fn fail_job(
        &self,
        id: &JobId,
        error: String,
        checkpoint: Checkpoint,
        failure_class: Option<FailureClass>,
    ) -> impl Future<Output = Result<Option<FailOutcome>, QueueError>> + Send;

    /// Merge a running job's checkpoint, refreshing its liveness; nothing when it is not running.
    fn checkpoint_units(
        &self,
        id: &JobId,
        checkpoint: Checkpoint,
    ) -> impl Future<Output = Result<(), QueueError>> + Send;

    /// Replace a running job's progress, which refreshes its liveness. A
    /// report that comes sooner after the last one written than the queue
    /// writes them waits, in place of any that waits already, and is written
    /// once that long has passed, unless the job stops running first.
    fn record_progress(
        &self,
        id: &JobId,
        progress: JobStoredProgress,
    ) -> impl Future<Output = Result<(), QueueError>> + Send;

    /// `by` asks for the job to be cancelled: a pending job is, and a running
    /// one's record keeps who asked first, which does not refresh its
    /// liveness. The state decided by is the one written over, so a job that
    /// is claimed as it is asked about is a running one.
    fn request_cancel(
        &self,
        id: &JobId,
        by: &UserId,
    ) -> impl Future<Output = Result<CancelRequest, QueueError>> + Send;

    /// Cancel a pending or running job, by whoever its record says asked, and
    /// answer it; `None` when it was neither.
    fn cancel_job(
        &self,
        id: &JobId,
    ) -> impl Future<Output = Result<Option<Box<JobCancelled>>, QueueError>> + Send;

    /// Every job the queue has (`get_job`), in one pass over the records and in
    /// no particular order: each is given to `keep` as it is read, and what
    /// that makes of it is what is held.
    fn jobs<T: Send>(
        &self,
        keep: impl FnMut(Job) -> Option<T> + Send,
    ) -> impl Future<Output = Result<Vec<T>, QueueError>> + Send;

    /// How many jobs the queue holds, by status.
    fn stats(&self) -> impl Future<Output = Result<Stats, QueueError>> + Send;
}
