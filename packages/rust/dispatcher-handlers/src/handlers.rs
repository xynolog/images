//! The ten channels the dispatcher answers (JOBS.md § Channels): each frame
//! decoded as its channel's command, acted on through the queue, and answered
//! with the replies it owes — the operation's result or failure, carrying the
//! request's correlation id, for a claim the dispatcher's own record of it,
//! and for a job it cancels its word that it did. Frames are not serialized:
//! each is handled as it comes, and the queue's atomic transitions settle any
//! race between two.

use crate::admission::{Refusal, Vocabulary, admit};
use crate::conclusion;
use crate::queue::{CancelRequest, Checkpoint, Claim, FailOutcome, JobQueue, QueueError};
use crate::record::{as_answered, params_of, place_of};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use xynolog::bus::heard;
use xynolog::channels::{
    Channel, JobAnnounce, JobAssign, JobCancel, JobCancelRequested, JobCheckpoint, JobClaim,
    JobComplete, JobConclude, JobCreate, JobFail, JobListRequested, JobReportProgress,
    JobStatusRequested, Request, Response,
};
use xynolog::roles::XYNOLOG_WORKER_ROLE;
use xynolog::service_texts::{
    dispatcher_messages_refusals_cancel_without_user,
    dispatcher_messages_refusals_claim_without_user, dispatcher_messages_refusals_job_not_found,
    dispatcher_messages_refusals_list_not_sent, dispatcher_messages_refusals_none_pending,
    dispatcher_messages_refusals_not_a_worker,
};
use xynolog::transport::Frame;
use xynolog::types::{
    BusEmitRequest, BusFrame, CommandError, CommandErrorCode, Fault, FrameRefusal, Job,
    JobAnnouncement, JobAssignCommand, JobCancelCommand, JobCancelRequest, JobCancelResult,
    JobCheckpointCommand, JobClaimCommand, JobClaimedResult, JobCompleteCommand, JobConclusion,
    JobCreatedResult, JobCreatedResultResponse, JobFailCommand, JobId, JobListRequest,
    JobListResponse, JobListResult, JobPosition, JobProgress, JobReportProgressCommand, JobResult,
    JobStatusRequest, JobStatusResult, JobStoredProgress, JobStoredResult, MarkJobResult,
    YieldJobResult,
};

/// The channels the dispatcher subscribes to and answers. Each is named, here
/// and in `handle`, by its type, which exists only for a channel the bus
/// registry declares.
pub const COMMANDS: [&str; 10] = [
    JobCreate::NAME,
    JobClaim::NAME,
    JobComplete::NAME,
    JobFail::NAME,
    JobReportProgress::NAME,
    JobCheckpoint::NAME,
    JobCancelRequested::NAME,
    JobCancel::NAME,
    JobStatusRequested::NAME,
    JobListRequested::NAME,
];

/// A frame the dispatcher sends: on `channel`, correlated when it answers a
/// request.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub channel: &'static str,
    pub payload: Map<String, Value>,
    pub correlation_id: Option<String>,
    /// The job it is about, for the log to name when it cannot be sent.
    pub job_id: Option<JobId>,
}

impl Reply {
    /// The dispatcher's word that it concluded a job, which answers nobody.
    pub fn concluding(conclusion: &JobConclusion) -> Reply {
        let job_id = match conclusion {
            JobConclusion::CancelledJobConclusion(cancelled) => &cancelled.job_id,
            JobConclusion::FailedJobConclusion(failed) => &failed.job_id,
        };
        Reply {
            channel: JobConclude::NAME,
            payload: object(conclusion),
            correlation_id: None,
            job_id: Some(job_id.clone()),
        }
    }

    /// How a job stands, told to everyone.
    pub fn announcing(announcement: &JobAnnouncement) -> Reply {
        Reply {
            channel: JobAnnounce::NAME,
            payload: object(announcement),
            correlation_id: None,
            job_id: Some(announcement.job_id.clone()),
        }
    }

    /// Whether a message of `largest` bytes can carry it.
    pub fn fits(&self, largest: usize) -> bool {
        message(self.channel, &self.payload, self.correlation_id.as_deref()) <= largest
    }

    /// What is sent in this reply's place when it could not be, for `why`: of
    /// a page of jobs, the failure that says so (JOBS.md
    /// § `job:list-requested`). Nothing is for any other.
    pub fn unsent(&self, why: &str) -> Option<Reply> {
        (self.channel == PAGE).then(|| Reply {
            channel: <<JobListRequested as Request>::Failure as Channel>::NAME,
            payload: failure(dispatcher_messages_refusals_list_not_sent(why), None),
            correlation_id: self.correlation_id.clone(),
            job_id: None,
        })
    }
}

fn object(value: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(value) {
        Ok(Value::Object(fields)) => fields,
        _ => unreachable!("a reply payload serializes as an object"),
    }
}

/// How many bytes `value` is, written as a message's JSON is.
fn written(value: &impl Serialize) -> usize {
    xynolog::json_number::to_string(value)
        .expect("a message holds only finite numbers")
        .len()
}

/// How many bytes the message is that carries `payload`: the body the SDK's
/// transport sends the gateway, whose client id is a UUID.
fn message(channel: &str, payload: &impl Serialize, correlation_id: Option<&str>) -> usize {
    let empty = Map::new();
    let around = written(&BusEmitRequest {
        channel: channel.to_owned(),
        payload: empty.clone(),
        scope: None,
        client_id: Some(uuid::Uuid::nil().to_string()),
        correlation_id: correlation_id.map(str::to_owned),
    }) - written(&empty);
    around + written(payload)
}

fn failure(message: impl Into<String>, code: Option<CommandErrorCode>) -> Map<String, Value> {
    object(&CommandError {
        code,
        message: message.into(),
        details: None,
    })
}

fn component() -> Value {
    json!({ "component": "handlers" })
}

fn fields(extra: Value) -> Value {
    let mut all = component();
    if let (Some(all), Some(extra)) = (all.as_object_mut(), extra.as_object()) {
        all.extend(extra.clone());
    }
    all
}

/// A one-way command, decoded. One that does not decode is dropped.
fn command<C: DeserializeOwned>(payload: Value, channel: &str) -> Option<C> {
    match serde_json::from_value(payload) {
        Ok(command) => Some(command),
        Err(error) => {
            xynolog_logging::warn(
                "A command that does not decode",
                fields(json!({ "channel": channel, "error": error.to_string() })),
            );
            None
        }
    }
}

pub struct Handlers<Q: JobQueue, V: Vocabulary> {
    queue: Arc<Q>,
    reads: Arc<V>,
    /// The most bytes a frame sent on the bus may be.
    largest_message: usize,
}

impl<Q: JobQueue, V: Vocabulary> Handlers<Q, V> {
    pub fn new(queue: Arc<Q>, reads: Arc<V>, largest_message: usize) -> Handlers<Q, V> {
        Handlers {
            queue,
            reads,
            largest_message,
        }
    }

    /// Handle one frame of a channel in `COMMANDS`; answer the replies it owes, in order.
    pub async fn handle(&self, frame: Frame) -> Vec<Reply> {
        if frame.bus_frame.channel == JobListRequested::NAME {
            return self.list(frame).await;
        }
        let BusFrame {
            channel,
            payload,
            correlation_id,
            ..
        } = frame.bus_frame;
        let channel = channel.as_str();
        let payload = Value::Object(payload);
        match channel {
            JobCreate::NAME => self.create(payload, correlation_id).await,
            JobClaim::NAME => self.claim(payload, correlation_id).await,
            JobComplete::NAME => self.signal(payload, channel, |c| self.complete(c)).await,
            JobFail::NAME => self.signal(payload, channel, |c| self.fail(c)).await,
            JobReportProgress::NAME => {
                self.signal(payload, channel, |c| self.report_progress(c))
                    .await
            }
            JobCheckpoint::NAME => self.signal(payload, channel, |c| self.checkpoint(c)).await,
            JobCancelRequested::NAME => self.cancel_requested(payload, correlation_id).await,
            JobCancel::NAME => match command(payload, channel) {
                Some(command) => self.cancel(command).await,
                None => Vec::new(),
            },
            JobStatusRequested::NAME => self.status(payload, correlation_id).await,
            other => {
                xynolog_logging::warn(
                    "A frame on a channel the dispatcher does not answer",
                    fields(json!({ "channel": other })),
                );
                Vec::new()
            }
        }
    }

    /// A one-way command that nothing is sent for: decoded and acted on.
    async fn signal<C: DeserializeOwned, F: Future<Output = ()>>(
        &self,
        payload: Value,
        channel: &str,
        act: impl FnOnce(C) -> F,
    ) -> Vec<Reply> {
        if let Some(command) = command(payload, channel) {
            act(command).await;
        }
        Vec::new()
    }

    async fn create(&self, payload: Value, correlation_id: Option<String>) -> Vec<Reply> {
        let refused = |refusal: Refusal| {
            xynolog_logging::error(
                "job:create failed",
                fields(json!({ "correlationId": correlation_id, "error": refusal.message })),
            );
            vec![Reply {
                channel: <<JobCreate as Request>::Failure as Channel>::NAME,
                payload: failure(refusal.message, refusal.code),
                correlation_id: correlation_id.clone(),
                job_id: None,
            }]
        };
        let job = match admit(payload, self.reads.as_ref()).await {
            Ok(job) => job,
            Err(refusal) => return refused(refusal),
        };
        let id = job.metadata.id.clone();
        let job_type = job.metadata.r#type;
        if let Err(error) = self.queue.create_job(job).await {
            return refused(Refusal::new(error.0));
        }
        xynolog_logging::info(
            "Job created via bus",
            fields(
                json!({ "jobId": id, "jobType": job_type.as_str(), "correlationId": correlation_id }),
            ),
        );
        vec![Reply {
            channel: <<JobCreate as Request>::Result as Channel>::NAME,
            payload: object(&JobCreatedResult {
                response: JobCreatedResultResponse { job_id: id.clone() },
            }),
            correlation_id,
            job_id: Some(id),
        }]
    }

    async fn claim(&self, payload: Value, correlation_id: Option<String>) -> Vec<Reply> {
        let refused = |message: String, code: Option<CommandErrorCode>| {
            vec![Reply {
                channel: <<JobClaim as Request>::Failure as Channel>::NAME,
                payload: failure(message, code),
                correlation_id: correlation_id.clone(),
                job_id: None,
            }]
        };
        let command: JobClaimCommand = match serde_json::from_value(payload) {
            Ok(command) => command,
            Err(error) => {
                return refused(
                    format!("a job:claim that is not a JobClaimCommand: {error}"),
                    None,
                );
            }
        };
        let worker = command
            ._roles
            .as_deref()
            .is_some_and(|roles| roles.iter().any(|r| r == XYNOLOG_WORKER_ROLE));
        if !worker {
            return refused(
                dispatcher_messages_refusals_not_a_worker(),
                Some(CommandErrorCode::Unauthorized),
            );
        }
        let job = match self.queue.claim_next_job(&command.accepts).await {
            Ok(Claim::Claimed(job)) => job,
            Ok(Claim::Declined) => {
                return refused(
                    dispatcher_messages_refusals_none_pending(),
                    Some(CommandErrorCode::NonePending),
                );
            }
            Err(error) => return refused(error.0, None),
        };
        let Some(holder) = command._user_id else {
            return refused(dispatcher_messages_refusals_claim_without_user(), None);
        };
        let assignment = JobAssignCommand {
            _user_id: None,
            job_id: job.metadata.id.clone(),
            job_type: job.metadata.r#type,
            resource_id: job.params.resource_id.clone(),
            holder,
            requester: job.metadata.user_id.clone(),
        };
        let job_id = Some(job.metadata.id.clone());
        vec![
            Reply {
                channel: <<JobClaim as Request>::Result as Channel>::NAME,
                payload: object(&JobClaimedResult { response: *job }),
                correlation_id,
                job_id: job_id.clone(),
            },
            Reply {
                channel: JobAssign::NAME,
                payload: object(&assignment),
                correlation_id: None,
                job_id,
            },
        ]
    }

    async fn complete(&self, command: JobCompleteCommand) {
        let (job_id, completed_as, result) = concluded(command);
        let unsynced = |error: QueueError| {
            xynolog_logging::error(
                "Failed to sync job completion to queue",
                fields(json!({ "jobId": job_id, "error": error.0 })),
            );
        };
        // A completion is its verb's. One of another verb than the running
        // job's is not that job's completion, and the job stays running.
        match self.queue.get_job(&job_id).await {
            Ok(Some(Job::JobRunning(job))) if job.metadata.r#type.as_str() != completed_as => {
                return xynolog_logging::warn(
                    "job:complete of another verb than the job's",
                    fields(json!({
                        "jobId": job_id,
                        "jobType": job.metadata.r#type.as_str(),
                        "completedAs": completed_as,
                    })),
                );
            }
            Ok(_) => {}
            Err(error) => return unsynced(error),
        }
        match self.queue.complete_job(&job_id, result).await {
            Ok(true) => {}
            Ok(false) => xynolog_logging::warn(
                "job:complete for a job not in running",
                fields(json!({ "jobId": job_id })),
            ),
            Err(error) => unsynced(error),
        }
    }

    async fn fail(&self, command: JobFailCommand) {
        let checkpoint = Checkpoint {
            completed_units: command.completed_units.unwrap_or_default(),
            unit_cursors: command.unit_cursors,
        };
        match self
            .queue
            .fail_job(
                &command.job_id,
                command.error,
                checkpoint,
                command.failure_class,
            )
            .await
        {
            Ok(Some(FailOutcome::Retried)) => {
                xynolog_logging::info(
                    "Job re-queued for retry",
                    fields(json!({ "jobId": command.job_id })),
                );
            }
            Ok(Some(FailOutcome::Failed)) => {}
            Ok(None) => xynolog_logging::warn(
                "job:fail for a job not in running",
                fields(json!({ "jobId": command.job_id })),
            ),
            Err(error) => xynolog_logging::error(
                "Failed to sync job failure to queue",
                fields(json!({ "jobId": command.job_id, "error": error.0 })),
            ),
        }
    }

    async fn report_progress(&self, command: JobReportProgressCommand) {
        let progress = command
            .progress
            .unwrap_or_else(|| JobProgress::new(command.percentage));
        if let Err(error) = self
            .queue
            .record_progress(&command.job_id, JobStoredProgress::JobProgress(progress))
            .await
        {
            xynolog_logging::error(
                "Failed to record job progress",
                fields(json!({ "jobId": command.job_id, "error": error.0 })),
            );
        }
    }

    async fn checkpoint(&self, command: JobCheckpointCommand) {
        let checkpoint = Checkpoint {
            completed_units: command.completed_units,
            unit_cursors: command.unit_cursors,
        };
        if let Err(error) = self
            .queue
            .checkpoint_units(&command.job_id, checkpoint)
            .await
        {
            xynolog_logging::error(
                "Failed to checkpoint job units",
                fields(json!({ "jobId": command.job_id, "error": error.0 })),
            );
        }
    }

    /// A worker's word that it stopped a job. It is not answered; that the
    /// job is cancelled is said.
    async fn cancel(&self, command: JobCancelCommand) -> Vec<Reply> {
        match self.queue.cancel_job(&command.job_id).await {
            Ok(Some(job)) => {
                xynolog_logging::info(
                    "Job cancelled by its worker",
                    fields(json!({ "jobId": command.job_id })),
                );
                vec![Reply::concluding(&conclusion::cancelled(&job))]
            }
            Ok(None) => {
                xynolog_logging::warn(
                    "job:cancel for a job neither pending nor running",
                    fields(json!({ "jobId": command.job_id })),
                );
                Vec::new()
            }
            Err(error) => {
                xynolog_logging::error(
                    "Failed to cancel job",
                    fields(json!({ "jobId": command.job_id, "error": error.0 })),
                );
                Vec::new()
            }
        }
    }

    /// Answer whether the queue acted on the job: a pending job is cancelled
    /// now, and that is said; a running one is its worker's to stop, which is
    /// accepted and not stopped.
    async fn cancel_requested(&self, payload: Value, correlation_id: Option<String>) -> Vec<Reply> {
        let answer = |job_id: Option<&JobId>, cancelled: Result<bool, String>| {
            let (channel, payload) = match cancelled {
                Ok(cancelled) => (
                    <<JobCancelRequested as Request>::Result as Channel>::NAME,
                    object(&Response {
                        response: JobCancelResult { cancelled },
                    }),
                ),
                Err(message) => (
                    <<JobCancelRequested as Request>::Failure as Channel>::NAME,
                    failure(message, None),
                ),
            };
            Reply {
                channel,
                payload,
                correlation_id: correlation_id.clone(),
                job_id: job_id.cloned(),
            }
        };
        let request: JobCancelRequest = match serde_json::from_value(payload) {
            Ok(request) => request,
            Err(error) => {
                return vec![answer(
                    None,
                    Err(format!(
                        "a job:cancel-requested that is not a JobCancelRequest: {error}"
                    )),
                )];
            }
        };
        let id = request.job_id;
        let Some(by) = request._user_id else {
            return vec![answer(
                Some(&id),
                Err(dispatcher_messages_refusals_cancel_without_user()),
            )];
        };
        let done = match self.queue.request_cancel(&id, &by).await {
            Ok(done) => done,
            Err(error) => {
                xynolog_logging::error(
                    "Failed to cancel the job a request named",
                    fields(json!({ "jobId": id, "error": error.0 })),
                );
                return vec![answer(Some(&id), Err(error.0))];
            }
        };
        if done == CancelRequest::Accepted {
            xynolog_logging::info(
                "Cancel of running job delegated to its worker",
                fields(json!({ "jobId": id })),
            );
        }
        let acted = done != CancelRequest::NotOpen;
        xynolog_logging::info(
            "Cancel requested",
            fields(json!({ "jobId": id, "cancelled": acted })),
        );
        let mut replies = vec![answer(Some(&id), Ok(acted))];
        if let CancelRequest::Cancelled(job) = done {
            replies.push(Reply::concluding(&conclusion::cancelled(&job)));
        }
        replies
    }

    async fn status(&self, payload: Value, correlation_id: Option<String>) -> Vec<Reply> {
        let refused = |job_id: Option<JobId>, message: String, code: Option<CommandErrorCode>| {
            vec![Reply {
                channel: <<JobStatusRequested as Request>::Failure as Channel>::NAME,
                payload: failure(message, code),
                correlation_id: correlation_id.clone(),
                job_id,
            }]
        };
        let JobStatusRequest { job_id, .. } = match serde_json::from_value(payload) {
            Ok(request) => request,
            Err(error) => {
                return refused(
                    None,
                    format!("a job:status-requested that is not a JobStatusRequest: {error}"),
                    None,
                );
            }
        };
        match self.queue.get_job(&job_id).await {
            Ok(Some(job)) => vec![Reply {
                channel: <<JobStatusRequested as Request>::Result as Channel>::NAME,
                payload: object(&JobStatusResult {
                    response: as_answered(job),
                }),
                correlation_id,
                job_id: Some(job_id),
            }],
            Ok(None) => refused(
                Some(job_id),
                dispatcher_messages_refusals_job_not_found(),
                Some(CommandErrorCode::NotFound),
            ),
            Err(error) => refused(Some(job_id), error.0, None),
        }
    }

    /// One page of the jobs the queue has, in the order they were asked for.
    async fn list(&self, frame: Frame) -> Vec<Reply> {
        let correlation_id = frame.bus_frame.correlation_id.clone();
        let refused = |message: String| {
            vec![Reply {
                channel: <<JobListRequested as Request>::Failure as Channel>::NAME,
                payload: failure(message, None),
                correlation_id: correlation_id.clone(),
                job_id: None,
            }]
        };
        // Read as the SDK reads a frame. A JobListRequest is closed, and the
        // gateway writes who asks on every payload, which is no part of it.
        let request = match heard::<JobListRequested>(Ok(frame))
            .expect("the frame is on job:list-requested")
        {
            Ok(request) => request.payload,
            Err(FrameRefusal { member, reason, .. }) => {
                return refused(format!(
                    "a job:list-requested that is not a JobListRequest: {}",
                    Fault { member, reason }
                ));
            }
        };
        let page = match self.page(request, correlation_id.as_deref()).await {
            Ok(page) => page,
            Err(error) => {
                xynolog_logging::error(
                    "Failed to list the jobs",
                    fields(json!({ "error": error.0 })),
                );
                return refused(error.0);
            }
        };
        vec![Reply {
            channel: PAGE,
            payload: object(&page),
            correlation_id,
            job_id: None,
        }]
    }

    /// The page `request` asks for, with as many jobs as the message that
    /// answers it can carry. The order is read first, of every job, and then
    /// the page's own jobs: so no more than a page of them is ever held.
    async fn page(
        &self,
        request: JobListRequest,
        correlation_id: Option<&str>,
    ) -> Result<JobListResult, QueueError> {
        let JobListRequest {
            resource_id,
            after,
            limit,
        } = request;
        let mut places = self
            .queue
            .jobs(|job| {
                resource_id
                    .as_ref()
                    .is_none_or(|id| *id == params_of(&job).resource_id)
                    .then(|| place_of(&job))
            })
            .await?;
        places.sort_unstable_by(|a, b| in_order(a).cmp(&in_order(b)));
        let empty = |next: Option<JobPosition>| JobListResult {
            response: JobListResponse {
                jobs: Vec::new(),
                total: places.len() as u64,
                limit,
                next,
            },
        };
        let mut at = after.map_or(0, |after| {
            places.partition_point(|place| in_order(place) <= in_order(&after))
        });
        let mut jobs = Vec::new();
        // The jobs' own bytes, each with the comma after it.
        let mut taken = 0;
        while jobs.len() < usize::from(limit)
            && let Some(place) = places.get(at)
        {
            // One the queue has let go of since its place was read is passed
            // over, as one no message can carry is.
            if let Some(job) = self.queue.get_job(&place.id).await?.map(as_answered) {
                let around = message(PAGE, &empty(Some(place.clone())), correlation_id);
                let room = self.largest_message.saturating_sub(around);
                let bytes = written(&job);
                if bytes <= room {
                    if taken + bytes > room {
                        break;
                    }
                    taken += bytes + 1;
                    jobs.push(job);
                }
            }
            at += 1;
        }
        let mut page = empty((at < places.len()).then(|| places[at - 1].clone()));
        page.response.jobs = jobs;
        Ok(page)
    }
}

/// The channel a page of jobs is answered on.
const PAGE: &str = <<JobListRequested as Request>::Result as Channel>::NAME;

/// What jobs are listed in the order of: when each was asked for, and its id
/// among equals.
fn in_order(place: &JobPosition) -> (&str, &JobId) {
    (&place.created, &place.id)
}

/// What the dispatcher reads of a completion, whichever verb's it is: the
/// job, the verb as the completion's own member names it, and the result as
/// a record stores one, which is not typed by verb.
fn concluded(command: JobCompleteCommand) -> (JobId, &'static str, JobStoredResult) {
    let stored = |result: Option<JobResult>| match result {
        Some(result) => result.into(),
        None => JobStoredResult::Empty(Default::default()),
    };
    match command {
        JobCompleteCommand::MarkJobCompleteCommand(done) => (
            done.job_id,
            done.job_type.as_str(),
            stored(done.result.map(|result| match result {
                MarkJobResult::MarkJobDone(counts) => counts.into(),
                MarkJobResult::JobDeclined(declined) => declined.into(),
            })),
        ),
        JobCompleteCommand::YieldJobCompleteCommand(done) => (
            done.job_id,
            done.job_type.as_str(),
            stored(done.result.map(|result| match result {
                YieldJobResult::YieldJobDone(made) => made.into(),
                YieldJobResult::JobDeclined(declined) => declined.into(),
            })),
        ),
    }
}
