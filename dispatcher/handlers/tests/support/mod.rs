//! What the handlers' tests below the bus share: a queue that records what
//! it was asked, a knowledge base with no vocabulary, and a frame handled
//! over them.

use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use xynolog::transport::Frame;
use xynolog::types::{
    BusFrame, FailureClass, Job, JobCancelled, JobFilter, JobId, JobPending, JobRunning,
    JobStoredProgress, JobStoredResult, TagSchema, UserId,
};
use xynolog_dispatcher_handlers::admission::{Refusal, Vocabulary};
use xynolog_dispatcher_handlers::clock::now;
use xynolog_dispatcher_handlers::handlers::{Handlers, Reply};
use xynolog_dispatcher_handlers::queue::{
    CancelRequest, Checkpoint, Claim, FailOutcome, JobQueue, QueueError, Stats,
};
use xynolog_dispatcher_handlers::record::metadata_of;
use xynolog_dispatcher_handlers::transitions::{self, Transition};

/// The most bytes a frame the handlers answer with may be.
pub const LARGEST_MESSAGE: usize = 4096;

/// The jobs a queue holds, or what it says when they cannot be read.
pub type Held = Result<Vec<Job>, &'static str>;

/// A queue that records what it was asked. It answers with what a transition
/// makes of the job it holds, and goes on holding the job as it was.
struct AskedQueue {
    held: Held,
    asked: Mutex<Vec<String>>,
}

impl AskedQueue {
    fn note(&self, asked: String) {
        self.asked.lock().unwrap().push(asked);
    }

    fn held(&self) -> Result<Vec<Job>, QueueError> {
        self.held
            .clone()
            .map_err(|error| QueueError(error.to_owned()))
    }

    fn job(&self, id: &JobId) -> Result<Option<Job>, QueueError> {
        Ok(self
            .held()?
            .into_iter()
            .find(|job| metadata_of(job).id == *id))
    }

    /// What `transition` answers for the job `id` names, and `missing` when
    /// none is held.
    fn answered<T>(
        &self,
        id: &JobId,
        missing: T,
        transition: impl FnOnce(&Job) -> Transition<T>,
    ) -> Result<T, QueueError> {
        Ok(match self.job(id)?.as_ref().map(transition) {
            Some(
                Transition::Write(_, answer)
                | Transition::Note(_, answer)
                | Transition::Checkpoint(_, answer)
                | Transition::Keep(answer),
            ) => answer,
            None => missing,
        })
    }
}

impl JobQueue for AskedQueue {
    async fn create_job(&self, job: JobPending) -> Result<(), QueueError> {
        self.note(format!("create for {}", job.params.resource_id));
        Ok(())
    }

    async fn get_job(&self, id: &JobId) -> Result<Option<Job>, QueueError> {
        self.note(format!("get {id}"));
        self.job(id)
    }

    /// Whatever a claim accepts, it is given the first pending job held.
    async fn claim_next_job(&self, accepts: &[JobFilter]) -> Result<Claim, QueueError> {
        self.note(format!("claim {}", json!(accepts)));
        let pending = self.held()?.into_iter().find_map(|job| match job {
            Job::JobPending(job) => Some(job),
            _ => None,
        });
        Ok(match pending {
            Some(job) => Claim::Claimed(Box::new(JobRunning::new(
                job.metadata,
                job.params,
                now(),
                JobStoredProgress::Empty(Default::default()),
            ))),
            None => Claim::Declined,
        })
    }

    async fn complete_job(&self, id: &JobId, result: JobStoredResult) -> Result<bool, QueueError> {
        self.note(format!("complete {id} with {}", json!(result)));
        Ok(true)
    }

    async fn fail_job(
        &self,
        id: &JobId,
        _error: String,
        _checkpoint: Checkpoint,
        _failure_class: Option<FailureClass>,
    ) -> Result<Option<FailOutcome>, QueueError> {
        self.note(format!("fail {id}"));
        Ok(Some(FailOutcome::Failed))
    }

    async fn checkpoint_units(
        &self,
        id: &JobId,
        _checkpoint: Checkpoint,
    ) -> Result<(), QueueError> {
        self.note(format!("checkpoint {id}"));
        Ok(())
    }

    async fn record_progress(
        &self,
        id: &JobId,
        _progress: JobStoredProgress,
    ) -> Result<(), QueueError> {
        self.note(format!("progress {id}"));
        Ok(())
    }

    async fn request_cancel(&self, id: &JobId, by: &UserId) -> Result<CancelRequest, QueueError> {
        self.note(format!("cancel {id} for {by}"));
        self.answered(id, CancelRequest::NotOpen, |job| {
            transitions::cancel_requested(job, by)
        })
    }

    async fn cancel_job(&self, id: &JobId) -> Result<Option<Box<JobCancelled>>, QueueError> {
        self.note(format!("cancel {id}"));
        self.answered(id, None, transitions::cancelled)
    }

    async fn jobs<T: Send>(
        &self,
        keep: impl FnMut(Job) -> Option<T> + Send,
    ) -> Result<Vec<T>, QueueError> {
        self.note("the jobs".to_owned());
        Ok(self.held()?.into_iter().filter_map(keep).collect())
    }

    async fn stats(&self) -> Result<Stats, QueueError> {
        self.note("stats".to_owned());
        Ok(Stats::default())
    }
}

/// A knowledge base with no vocabulary; none of these jobs reads it.
struct NoVocabulary;

impl Vocabulary for NoVocabulary {
    async fn entity_types(&self) -> Result<Vec<String>, Refusal> {
        Ok(Vec::new())
    }

    async fn tag_schemas(&self) -> Result<Vec<TagSchema>, Refusal> {
        Ok(Vec::new())
    }
}

/// What the handlers answer to `payload` on `channel` over a queue holding
/// `held`, and what they asked that queue.
pub async fn handled(held: Held, channel: &str, payload: Value) -> (Vec<Reply>, Vec<String>) {
    let queue = Arc::new(AskedQueue {
        held,
        asked: Mutex::new(Vec::new()),
    });
    let handlers = Handlers::new(queue.clone(), Arc::new(NoVocabulary), LARGEST_MESSAGE);
    let Value::Object(payload) = payload else {
        panic!("a payload is an object");
    };
    let replies = handlers
        .handle(Frame {
            bus_frame: BusFrame {
                channel: channel.to_owned(),
                correlation_id: Some("c1".to_owned()),
                payload,
                scope: None,
            },
            trace: None,
            stream_id: None,
        })
        .await;
    let asked = queue.asked.lock().unwrap().clone();
    (replies, asked)
}
