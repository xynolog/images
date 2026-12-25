//! The dispatcher's job queue on NATS JetStream, behind the handlers'
//! `JobQueue` contract. Nothing of the broker leaves this crate.
//!
//! Two primitives, one authority each (protocol/contract/JOBS.md § Storage):
//!
//! - **The key-value bucket** holds the authoritative record of every job
//!   (`JobRecord`: the job, and the liveness time the dead-worker sweep
//!   reads). Every transition is a compare-and-swap on the record's revision,
//!   which is what makes a claim atomic.
//! - **The work-queue stream** delivers jobs to the dispatcher. A delivered
//!   message is the dispatcher's lease on its job: extended while it lives,
//!   settled when the job ends, and redelivered after the acknowledgement
//!   window when the dispatcher that held it stops.
//!
//! The layout — stream, subjects, consumer, bucket — is protocol/specs/src/jobs/storage.json's,
//! as the SDK states it (`xynolog::job_storage`).

#![forbid(unsafe_code)]

use async_nats::HeaderMap;
use async_nats::jetstream::context::{PublishError, PublishErrorKind};
use async_nats::jetstream::message::{PublishMessage, StreamMessage};
use async_nats::jetstream::{self, AckKind, consumer::pull, kv, stream};
use bytes::Bytes;
use futures::StreamExt;
use jiff::Timestamp;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedSender;
use tokio::task::JoinHandle;
use uuid::Uuid;
use xynolog::job_filter::job_matches_filter;
use xynolog::job_storage::{JOBS_BUCKET, JOBS_CONSUMER, JOBS_STREAM, JOBS_SUBJECT_ROOT};
use xynolog::service_texts::dispatcher_messages_errors_presumed_dead;
use xynolog::types::{
    FailureClass, Job, JobCancelled, JobComplete, JobCompleteStatus, JobFilter, JobId, JobMetadata,
    JobParams, JobPending, JobQueuedEvent, JobRecord, JobRunning, JobStoredProgress,
    JobStoredResult, JobType, UserId,
};
use xynolog_core::nats::{self, Voice};
use xynolog_dispatcher_handlers::admission::announcement;
use xynolog_dispatcher_handlers::checkpoint::checkpointed;
use xynolog_dispatcher_handlers::clock::{now, since};
use xynolog_dispatcher_handlers::queue::{
    Announcement, CancelRequest, Checkpoint, Claim, FailOutcome, JobQueue, QueueError, Stats,
};
use xynolog_dispatcher_handlers::record::metadata_of;
use xynolog_dispatcher_handlers::transitions::{self, Transition};

/// Past this many revision conflicts on one transition, something is wrong.
const MAX_CAS_ATTEMPTS: usize = 20;

/// The header the broker keeps with a job's record: the ids of the last
/// writes to it, spaces between them and the latest last.
const WRITES: &str = "Xynolog-Writes";

/// How many ids `WRITES` holds. A call whose write went unanswered reads the
/// record again some 5 seconds later: when this many writes have followed by
/// then, its own is taken for one that never arrived.
const WRITES_KEPT: usize = 32;

/// `WRITES` for a write that follows those `earlier` has.
fn with_write(earlier: &str, write: &str) -> String {
    let mut writes: Vec<&str> = earlier.split_whitespace().collect();
    writes.push(write);
    let dropped = writes.len().saturating_sub(WRITES_KEPT);
    writes[dropped..].join(" ")
}

/// Whether the record kept with `headers` has `write` among the last writes
/// to it.
fn has_write(headers: &HeaderMap, write: &str) -> bool {
    headers
        .get(WRITES)
        .is_some_and(|writes| writes.as_str().split_whitespace().any(|id| id == write))
}

/// What became of a write to a job's record.
enum Written {
    Stored,
    /// Something wrote in between, so the broker did not store it.
    Overtaken,
    /// The broker did not say: it may have stored it, or may yet.
    Unanswered,
}

/// Whether the broker refused a write because something wrote in between. It
/// has a code of its own for that where the bucket is replicated, which the
/// client does not count as `WrongLastSequence`.
fn overtaken(error: &PublishError) -> bool {
    error.kind() == PublishErrorKind::WrongLastSequence
        || error
            .source()
            .and_then(|source| source.downcast_ref::<jetstream::Error>())
            .is_some_and(|refusal| {
                refusal.error_code() == jetstream::ErrorCode::STREAM_WRONG_LAST_SEQUENCE_CONSTANT
            })
}

/// The broker, and the queue's clocks (the dispatcher's document's `queue` and `timing`).
pub struct Settings {
    pub servers: String,
    pub user: Option<String>,
    pub password: Option<String>,
    pub tick: Duration,
    pub stale_running: Duration,
    pub ack_wait: Duration,
    pub retention: Duration,
    pub retention_sweep: Duration,
    pub progress_write_interval: Duration,
}

fn failed(what: &str, error: impl std::fmt::Display) -> QueueError {
    QueueError(format!("{what}: {error}"))
}

/// Refuses a bucket whose keys cannot be read directly, which is how `stored`
/// reads every record. One the dispatcher makes allows it, and one it finds
/// is never changed.
fn readable(bucket: &stream::Config) -> Result<(), QueueError> {
    if bucket.allow_direct {
        return Ok(());
    }
    Err(QueueError(format!(
        "the job bucket allows no direct reads, and the dispatcher reads every record so: \
         set allow_direct on the stream {}",
        bucket.name
    )))
}

/// A stored value as the record it is, or why it is not one.
fn decode(id: &str, stored: &[u8]) -> Result<JobRecord, QueueError> {
    serde_json::from_slice(stored).map_err(|e| failed(&format!("job {id}'s record"), e))
}

/// What a pass over every job makes of one stored value: its record, or
/// nothing for a value that does not decode. That one is reported and passed
/// over, at every pass until retention deletes it (`expired`), and is never
/// claimed, counted, listed or swept: were it the pass's failure instead, one
/// bad record would stop every claim and every sweep of the jobs listed after
/// it.
fn scanned(id: &str, stored: &[u8]) -> Option<JobRecord> {
    match decode(id, stored) {
        Ok(record) => Some(record),
        Err(error) => {
            xynolog_logging::error(
                "A stored job record that does not decode",
                json!({ "component": "job-queue", "jobId": id, "error": error.0 }),
            );
            None
        }
    }
}

/// Whether retention deletes the value the bucket holds under `id`, last
/// written at `written`: a job that ended longer ago than `retention`, or at
/// a time that cannot be read. A record that does not decode says neither
/// what state its job is in nor since when, and goes by its last write.
fn expired(id: &str, stored: &[u8], written: Timestamp, retention: Duration) -> bool {
    let ended: Option<Timestamp> = match scanned(id, stored).map(|record| record.job) {
        Some(Job::JobPending(_) | Job::JobRunning(_)) => return false,
        Some(Job::JobComplete(job)) => job.completed_at.parse().ok(),
        Some(Job::JobFailed(job)) => job.completed_at.parse().ok(),
        Some(Job::JobCancelled(job)) => job.completed_at.parse().ok(),
        None => Some(written),
    };
    ended.is_none_or(|ended| since(ended) > retention)
}

/// The subject a job of this type is published on.
fn subject(job_type: JobType) -> String {
    format!("{JOBS_SUBJECT_ROOT}.{}", job_type.as_str())
}

/// What an announcement of a job carries, which is what a claim is matched
/// against; nothing for a job whose parameters are not its type's. That one
/// is reported and passed over, as a record that does not decode is: it is
/// never announced and never claimed.
fn announced(metadata: &JobMetadata, params: &JobParams) -> Option<JobQueuedEvent> {
    match announcement(metadata, params) {
        Ok(announcement) => Some(announcement),
        Err(error) => {
            xynolog_logging::error(
                "A job whose parameters are not its type's",
                json!({ "component": "job-queue", "jobId": metadata.id, "error": error.to_string() }),
            );
            None
        }
    }
}

/// Whether a claim naming `accepts` takes the job announced so.
fn taken_by(accepts: &[JobFilter], announced: &JobQueuedEvent) -> bool {
    accepts
        .iter()
        .any(|filter| job_matches_filter(filter, announced))
}

fn is_terminal(job: &Job) -> bool {
    matches!(
        job,
        Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_)
    )
}

/// A delivery this dispatcher holds: the lease, and the job as it is
/// announced, so a claim can walk them without a read.
struct Held {
    message: jetstream::Message,
    announced: JobQueuedEvent,
}

impl Held {
    /// Its place among the deliveries made to the dispatcher, the first first.
    fn received(&self) -> u64 {
        self.message
            .info()
            .expect("a consumer's delivery says which of them it is")
            .consumer_sequence
    }
}

struct Inner {
    client: async_nats::Client,
    context: jetstream::Context,
    kv: kv::Store,
    held: Mutex<HashMap<String, Held>>,
    last_progress_write: Mutex<HashMap<String, Instant>>,
    announce: UnboundedSender<Announcement>,
    settings: Settings,
}

pub struct JetStreamQueue {
    inner: Arc<Inner>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for JetStreamQueue {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl JetStreamQueue {
    /// Connect to the broker, make the stream, consumer and bucket if they are
    /// missing, and start taking deliveries and running the clocks. Each
    /// pending job delivered, and each job the sweep concludes, is announced
    /// on `announce`.
    pub async fn connect(
        settings: Settings,
        announce: UnboundedSender<Announcement>,
    ) -> Result<JetStreamQueue, QueueError> {
        let client = nats::connect(
            &settings.servers,
            settings.user.clone(),
            settings.password.clone(),
            Voice {
                tag: "jobs",
                while_down: "queue operations fail until reconnect",
                refused: "the dispatcher",
            },
        )
        .await
        .map_err(|e| QueueError(e.to_string()))?;
        let context = jetstream::new(client.clone());
        let kv = match context.get_key_value(JOBS_BUCKET).await {
            Ok(kv) => kv,
            Err(_) => context
                .create_key_value(kv::Config {
                    bucket: JOBS_BUCKET.to_owned(),
                    history: 1,
                    ..Default::default()
                })
                .await
                .map_err(|e| failed("opening the job bucket", e))?,
        };
        readable(&kv.stream.cached_info().config)?;
        let stream = context
            .get_or_create_stream(stream::Config {
                name: JOBS_STREAM.to_owned(),
                subjects: vec![format!("{JOBS_SUBJECT_ROOT}.>")],
                retention: stream::RetentionPolicy::WorkQueue,
                ..Default::default()
            })
            .await
            .map_err(|e| failed("opening the job stream", e))?;
        let consumer = stream
            .get_or_create_consumer(
                JOBS_CONSUMER,
                pull::Config {
                    durable_name: Some(JOBS_CONSUMER.to_owned()),
                    ack_policy: jetstream::consumer::AckPolicy::Explicit,
                    deliver_policy: jetstream::consumer::DeliverPolicy::All,
                    ack_wait: settings.ack_wait,
                    // One retry authority: the retry rule decides; the stream
                    // never gives up a message on its own count.
                    max_deliver: -1,
                    ..Default::default()
                },
            )
            .await
            .map_err(|e| failed("opening the job consumer", e))?;
        let mut messages = consumer
            .messages()
            .await
            .map_err(|e| failed("taking job deliveries", e))?;

        let inner = Arc::new(Inner {
            client,
            context,
            kv,
            held: Mutex::new(HashMap::new()),
            last_progress_write: Mutex::new(HashMap::new()),
            announce,
            settings,
        });
        let mut tasks = Vec::new();
        let deliveries = inner.clone();
        tasks.push(tokio::spawn(async move {
            while let Some(message) = messages.next().await {
                match message {
                    Ok(message) => {
                        let inner = deliveries.clone();
                        tokio::spawn(async move { inner.on_delivery(message).await });
                    }
                    Err(error) => xynolog_logging::warn(
                        "Job delivery failed",
                        json!({ "component": "job-queue", "error": error.to_string() }),
                    ),
                }
            }
        }));
        let heartbeat = inner.clone();
        let beat = (heartbeat.settings.ack_wait / 4).max(Duration::from_millis(250));
        tasks.push(tokio::spawn(async move {
            let mut every = tokio::time::interval(beat);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                every.tick().await;
                heartbeat.reconcile_held().await;
            }
        }));
        let tick = inner.clone();
        tasks.push(tokio::spawn(async move {
            let mut every = tokio::time::interval(tick.settings.tick);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            every.tick().await;
            loop {
                every.tick().await;
                if let Err(error) = tick.tick().await {
                    xynolog_logging::warn(
                        "Job-queue tick failed",
                        json!({ "component": "job-queue", "error": error.0 }),
                    );
                }
            }
        }));
        let retention = inner.clone();
        tasks.push(tokio::spawn(async move {
            let mut every = tokio::time::interval(retention.settings.retention_sweep);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            every.tick().await;
            loop {
                every.tick().await;
                if let Err(error) = retention.prune_expired_jobs().await {
                    xynolog_logging::warn(
                        "Job retention cleanup failed",
                        json!({ "component": "job-queue", "error": error.0 }),
                    );
                }
            }
        }));
        Ok(JetStreamQueue { inner, tasks })
    }
}

impl Inner {
    /// Refuse at once while the broker is away, rather than wait out a
    /// request the client holds until it reconnects.
    fn connected(&self) -> Result<(), QueueError> {
        match self.client.connection_state() {
            async_nats::connection::State::Connected => Ok(()),
            _ => Err(QueueError(format!(
                "the job queue's broker at {} is not connected",
                self.settings.servers
            ))),
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, Held>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The message the broker holds under `id`: the value, its revision (the
    /// message's sequence), when it was written, and `WRITES`. The client's
    /// own read of a key, `kv::Store::entry`, answers no headers.
    async fn stored(&self, id: &str) -> Result<Option<StreamMessage>, QueueError> {
        self.connected()?;
        let subject = format!("{}{id}", self.kv.prefix);
        match self.kv.stream.direct_get_last_for_subject(subject).await {
            // A deleted key's message has nothing in it, and a record has.
            Ok(message) => Ok(Some(message).filter(|message| !message.payload.is_empty())),
            Err(error) if error.kind() == stream::DirectGetErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed("reading a job", error)),
        }
    }

    /// A named job's record. One that does not decode is the failure.
    async fn read(&self, id: &str) -> Result<Option<JobRecord>, QueueError> {
        self.stored(id)
            .await?
            .map(|stored| decode(id, &stored.payload))
            .transpose()
    }

    /// One record of a pass over every job. One that does not decode is
    /// reported and passed over (`scanned`).
    async fn scan(&self, id: &str) -> Result<Option<JobRecord>, QueueError> {
        Ok(self
            .stored(id)
            .await?
            .and_then(|stored| scanned(id, &stored.payload)))
    }

    fn encode(record: &JobRecord) -> Bytes {
        Bytes::from(serde_json::to_vec(record).expect("a job record serializes"))
    }

    /// Write a job's record over the one `stored` holds, or its first where
    /// there is none, unless something wrote in between. The write goes under
    /// an id of its own, `write`.
    async fn write(
        &self,
        id: &str,
        record: &JobRecord,
        stored: Option<&StreamMessage>,
        write: &str,
    ) -> Result<Written, QueueError> {
        let earlier = stored
            .and_then(|stored| stored.headers.get(WRITES))
            .map_or("", |writes| writes.as_str());
        let message = PublishMessage::build()
            .payload(Self::encode(record))
            .header(WRITES, with_write(earlier, write).as_str())
            .expected_last_subject_sequence(stored.map_or(0, |stored| stored.sequence));
        let subject = format!("{}{id}", self.kv.prefix);
        let answered = match self.context.send_publish(subject, message).await {
            Ok(sent) => sent.await,
            Err(error) => Err(error),
        };
        match answered {
            Ok(_) => Ok(Written::Stored),
            Err(error) if overtaken(&error) => Ok(Written::Overtaken),
            Err(error)
                if matches!(
                    error.kind(),
                    PublishErrorKind::TimedOut | PublishErrorKind::BrokenPipe
                ) =>
            {
                xynolog_logging::warn(
                    "The broker did not answer a write to a job's record",
                    json!({ "component": "job-queue", "jobId": id, "error": error.to_string() }),
                );
                Ok(Written::Unanswered)
            }
            Err(error) => Err(failed("writing a job's record", error)),
        }
    }

    /// Write the first record of a job. Fails if its id has one.
    async fn admit(&self, id: &str, record: &JobRecord) -> Result<(), QueueError> {
        let write = Uuid::new_v4().simple().to_string();
        let why = match self.write(id, record, None, &write).await? {
            Written::Stored => return Ok(()),
            Written::Overtaken => "its id has a record",
            Written::Unanswered => {
                if let Some(stored) = self.stored(id).await?
                    && has_write(&stored.headers, &write)
                {
                    return Ok(());
                }
                "the broker did not answer"
            }
        };
        Err(QueueError(format!("admitting job {id}: {why}")))
    }

    /// Read, transform, and write only if nothing wrote in between; read again
    /// on a conflict. `missing` answers for a job with no record.
    ///
    /// The broker can store a write and its word of that be late or lost. Such
    /// a write is known by its id when the record is read again, though others
    /// have followed it, and its answer is the call's. Taken for one that never
    /// arrived, a job would be cancelled and nobody told, or claimed and nobody
    /// given it, or one failure counted against two attempts. What it wrote
    /// does not tell, since two claims of one job made in the same millisecond
    /// write the same. A broker that is still away then cannot be asked: the
    /// call fails, and its write may be stored all the same.
    async fn cas<T>(
        &self,
        id: &str,
        missing: T,
        mut transform: impl FnMut(&JobRecord) -> Transition<T>,
    ) -> Result<T, QueueError> {
        let mut unanswered: Vec<(String, T)> = Vec::new();
        for _ in 0..MAX_CAS_ATTEMPTS {
            let Some(stored) = self.stored(id).await? else {
                return Ok(missing);
            };
            if let Some(own) = unanswered
                .iter()
                .position(|(write, _)| has_write(&stored.headers, write))
            {
                return Ok(unanswered.swap_remove(own).1);
            }
            let record = decode(id, &stored.payload)?;
            let (written, answer) = transform(&record).over(record);
            let Some(written) = written else {
                return Ok(answer);
            };
            let write = Uuid::new_v4().simple().to_string();
            match self.write(id, &written, Some(&stored), &write).await? {
                Written::Stored => return Ok(answer),
                Written::Overtaken => {}
                Written::Unanswered => unanswered.push((write, answer)),
            }
        }
        Err(QueueError(format!(
            "Job {id} transition failed after {MAX_CAS_ATTEMPTS} CAS attempts"
        )))
    }

    /// Every key in the bucket, each once and in no order, gathered before any
    /// is read: the subjects of the bucket's stream. The client asks for them
    /// until an answer holds none, up to 100,000 at a time, and a key made
    /// between two answers can have the second repeat one of the first, hence a
    /// set. `kv::Store::keys` walks the records, so one written meanwhile can
    /// come twice or not at all. It also leaves the broker a consumer for 30
    /// seconds each time, and a stream has 1,000 at most by default: a client
    /// that lists the jobs often would stop every pass here.
    async fn all_keys(&self) -> Result<HashSet<String>, QueueError> {
        self.connected()?;
        let prefix = &self.kv.prefix;
        let mut subjects = self
            .kv
            .stream
            .info_with_subjects(format!("{prefix}>"))
            .await
            .map_err(|e| failed("listing jobs", e))?;
        let mut all = HashSet::new();
        while let Some(subject) = subjects.next().await {
            let (subject, _) = subject.map_err(|e| failed("listing jobs", e))?;
            let key = subject
                .strip_prefix(prefix)
                .expect("the broker answers only subjects under the prefix asked for");
            all.insert(key.to_owned());
        }
        Ok(all)
    }

    /// A delivery: held and announced when the job is pending, held silently
    /// when it is running, consumed when it is concluded, terminated when the
    /// queue has no record of it.
    async fn on_delivery(&self, message: jetstream::Message) {
        let id = serde_json::from_slice::<serde_json::Value>(&message.payload)
            .ok()
            .and_then(|v| v["jobId"].as_str().map(str::to_owned));
        let Some(id) = id else {
            let _ = message.ack_with(AckKind::Term).await;
            return;
        };
        let record = match self.read(&id).await {
            Ok(record) => record,
            Err(error) => {
                xynolog_logging::warn(
                    "Job delivery handling failed",
                    json!({ "component": "job-queue", "error": error.0 }),
                );
                return;
            }
        };
        let Some(record) = record else {
            let _ = message.ack_with(AckKind::Term).await;
            return;
        };
        match &record.job {
            Job::JobPending(job) => {
                let Some(announced) = announced(&job.metadata, &job.params) else {
                    return;
                };
                let held = Held {
                    message,
                    announced: announced.clone(),
                };
                self.held().insert(id, held);
                let _ = self.announce.send(Announcement::Queued(announced));
            }
            Job::JobRunning(job) => {
                let Some(announced) = announced(&job.metadata, &job.params) else {
                    return;
                };
                self.held().insert(id, Held { message, announced });
            }
            _ => {
                self.held().remove(&id);
                let _ = message.ack().await;
            }
        }
    }

    /// Conclude this dispatcher's lease on a job, if it holds one.
    async fn settle(&self, id: &str, how: AckKind) {
        let held = self.held().remove(id);
        if let Some(held) = held {
            let _ = held.message.ack_with(how).await;
        }
    }

    /// Extend every live lease; settle the ones whose jobs concluded.
    async fn reconcile_held(&self) {
        let ids: Vec<String> = self.held().keys().cloned().collect();
        for id in ids {
            let Ok(record) = self.read(&id).await else {
                continue;
            };
            let concluded = record.as_ref().is_none_or(|r| is_terminal(&r.job));
            let held = if concluded {
                self.held().remove(&id)
            } else {
                None
            };
            match held {
                Some(held) => {
                    let _ = held.message.ack().await;
                }
                None if !concluded => {
                    let message = self.held().get(&id).map(|h| h.message.clone());
                    if let Some(message) = message {
                        let _ = message.ack_with(AckKind::Progress).await;
                    }
                }
                None => {}
            }
        }
    }

    /// The tick: re-announce the pending jobs this dispatcher holds, then sweep
    /// for running jobs whose worker went silent.
    async fn tick(&self) -> Result<(), QueueError> {
        let held: Vec<(String, JobQueuedEvent)> = self
            .held()
            .iter()
            .map(|(id, held)| (id.clone(), held.announced.clone()))
            .collect();
        for (id, announced) in held {
            if let Some(record) = self.scan(&id).await?
                && matches!(record.job, Job::JobPending(_))
            {
                let _ = self.announce.send(Announcement::Queued(announced));
            }
        }
        self.recover_stale_running_jobs().await
    }

    async fn recover_stale_running_jobs(&self) -> Result<(), QueueError> {
        let stale = self.settings.stale_running;
        let error = dispatcher_messages_errors_presumed_dead(
            &(stale.as_millis() as f64 / 60_000.0).to_string(),
        );
        for id in self.all_keys().await? {
            let Some(record) = self.scan(&id).await? else {
                continue;
            };
            if !transitions::is_silent(&record, stale) {
                continue;
            }
            let swept = self
                .cas(&id, None, |record| {
                    transitions::swept(record, stale, &error)
                })
                .await?;
            let Some((outcome, conclusion)) = swept else {
                continue;
            };
            // Said before the job is redelivered, which announces it as queued.
            let _ = self.announce.send(Announcement::Concluded(conclusion));
            self.settle_failed(&id, outcome).await?;
            xynolog_logging::warn(
                "Recovered stale running job",
                json!({ "component": "job-queue", "jobId": id, "outcome": format!("{outcome:?}") }),
            );
        }
        Ok(())
    }

    /// Retention: delete every record that has `expired`, leaving no marker on
    /// the bucket (a purge of the bucket's own stream, by subject).
    async fn prune_expired_jobs(&self) -> Result<(), QueueError> {
        let retention = self.settings.retention;
        let mut pruned = 0;
        let bucket = self
            .context
            .get_stream(format!("KV_{JOBS_BUCKET}"))
            .await
            .map_err(|e| failed("opening the job bucket's stream", e))?;
        for id in self.all_keys().await? {
            let Some(stored) = self.stored(&id).await? else {
                continue;
            };
            let written = Timestamp::from_nanosecond(stored.time.unix_timestamp_nanos())
                .map_err(|e| failed("reading when a job was last written", e))?;
            if !expired(&id, &stored.payload, written, retention) {
                continue;
            }
            bucket
                .purge()
                .filter(format!("$KV.{JOBS_BUCKET}.{id}"))
                .await
                .map_err(|e| failed("deleting an expired job", e))?;
            self.last_progress_write
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&id);
            pruned += 1;
        }
        if pruned > 0 {
            xynolog_logging::info(
                "Jobs cleaned up",
                json!({ "component": "job-queue", "deletedCount": pruned }),
            );
        }
        Ok(())
    }

    async fn try_claim(&self, id: &str) -> Result<Option<JobRunning>, QueueError> {
        self.cas(id, None, |record| match &record.job {
            Job::JobPending(job) => {
                let running = JobRunning::new(
                    job.metadata.clone(),
                    job.params.clone(),
                    now(),
                    JobStoredProgress::Empty(Default::default()),
                );
                Transition::Write(Box::new(Job::JobRunning(running.clone())), Some(running))
            }
            _ => Transition::Keep(None),
        })
        .await
    }

    /// Settle this dispatcher's lease on a job whose attempt failed.
    async fn settle_failed(&self, id: &str, outcome: FailOutcome) -> Result<(), QueueError> {
        match outcome {
            FailOutcome::Retried => {
                // A retry is a redelivery: the held message goes back at once;
                // one another dispatcher holds is published anew.
                let held = self.held().remove(id);
                match held {
                    Some(held) => {
                        let _ = held.message.ack_with(AckKind::Nak(None)).await;
                    }
                    None => {
                        if let Some(record) = self.read(id).await? {
                            self.publish(metadata_of(&record.job).r#type, id).await?;
                        }
                    }
                }
            }
            FailOutcome::Failed => self.settle(id, AckKind::Term).await,
        }
        Ok(())
    }

    async fn publish(&self, job_type: JobType, id: &str) -> Result<(), QueueError> {
        self.connected()?;
        let payload = Bytes::from(
            serde_json::to_vec(&json!({ "jobId": id })).expect("a delivery serializes"),
        );
        self.context
            .publish(subject(job_type), payload)
            .await
            .map_err(|e| failed("publishing a job", e))?
            .await
            .map_err(|e| failed("publishing a job", e))?;
        Ok(())
    }
}

impl JobQueue for JetStreamQueue {
    async fn create_job(&self, job: JobPending) -> Result<(), QueueError> {
        self.inner.connected()?;
        let id = job.metadata.id.clone();
        let job_type = job.metadata.r#type;
        let admitted = JobRecord {
            job: Job::JobPending(job),
            last_progress_at: now(),
        };
        self.inner.admit(id.as_str(), &admitted).await?;
        self.inner.publish(job_type, id.as_str()).await
    }

    async fn get_job(&self, id: &JobId) -> Result<Option<Job>, QueueError> {
        Ok(self.inner.read(id.as_str()).await?.map(|record| record.job))
    }

    async fn claim_next_job(&self, accepts: &[JobFilter]) -> Result<Claim, QueueError> {
        // First come, first served, in both passes. Neither the map nor the
        // bucket's keys are in that order, and in theirs new jobs go ahead of
        // old ones for as long as a backlog lasts.
        let mut held: Vec<(u64, String)> = self
            .inner
            .held()
            .iter()
            .filter(|(_, held)| taken_by(accepts, &held.announced))
            .map(|(id, held)| (held.received(), id.clone()))
            .collect();
        held.sort_unstable();
        for (_, id) in held {
            if let Some(job) = self.inner.try_claim(&id).await? {
                return Ok(Claim::Claimed(Box::new(job)));
            }
        }
        let mut waiting = Vec::new();
        for id in self.inner.all_keys().await? {
            if let Some(record) = self.inner.scan(&id).await?
                && let Job::JobPending(job) = record.job
                && announced(&job.metadata, &job.params)
                    .is_some_and(|announced| taken_by(accepts, &announced))
            {
                waiting.push((job.metadata.created, id));
            }
        }
        waiting.sort_unstable();
        for (_, id) in waiting {
            if let Some(job) = self.inner.try_claim(&id).await? {
                return Ok(Claim::Claimed(Box::new(job)));
            }
        }
        Ok(Claim::Declined)
    }

    async fn complete_job(&self, id: &JobId, result: JobStoredResult) -> Result<bool, QueueError> {
        let moved = self
            .inner
            .cas(id.as_str(), false, |record| match &record.job {
                Job::JobRunning(job) => Transition::Write(
                    Box::new(Job::JobComplete(JobComplete {
                        status: JobCompleteStatus::Complete,
                        metadata: job.metadata.clone(),
                        params: job.params.clone(),
                        started_at: job.started_at.clone(),
                        completed_at: now(),
                        result: result.clone(),
                    })),
                    true,
                ),
                _ => Transition::Keep(false),
            })
            .await?;
        if moved {
            self.inner.settle(id.as_str(), AckKind::Ack).await;
        }
        Ok(moved)
    }

    async fn fail_job(
        &self,
        id: &JobId,
        error: String,
        checkpoint: Checkpoint,
        failure_class: Option<FailureClass>,
    ) -> Result<Option<FailOutcome>, QueueError> {
        let outcome = self
            .inner
            .cas(id.as_str(), None, |record| {
                transitions::failed(&record.job, &error, &checkpoint, failure_class)
            })
            .await?;
        if let Some(outcome) = outcome {
            self.inner.settle_failed(id.as_str(), outcome).await?;
        }
        Ok(outcome)
    }

    async fn checkpoint_units(&self, id: &JobId, checkpoint: Checkpoint) -> Result<(), QueueError> {
        self.inner
            .cas(id.as_str(), (), |record| match &record.job {
                Job::JobRunning(job) => {
                    let metadata = checkpointed(
                        &job.metadata,
                        &checkpoint.completed_units,
                        checkpoint.unit_cursors.as_ref(),
                    );
                    Transition::Write(
                        Box::new(Job::JobRunning(JobRunning {
                            metadata,
                            ..job.clone()
                        })),
                        (),
                    )
                }
                _ => Transition::Keep(()),
            })
            .await
    }

    async fn record_progress(
        &self,
        id: &JobId,
        progress: JobStoredProgress,
    ) -> Result<(), QueueError> {
        let interval = self.inner.settings.progress_write_interval;
        {
            let mut writes = self
                .inner
                .last_progress_write
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if writes
                .get(id.as_str())
                .is_some_and(|last| last.elapsed() < interval)
            {
                return Ok(());
            }
            writes.insert(id.as_str().to_owned(), Instant::now());
        }
        let message = self
            .inner
            .held()
            .get(id.as_str())
            .map(|h| h.message.clone());
        if let Some(message) = message {
            let _ = message.ack_with(AckKind::Progress).await;
        }
        self.inner
            .cas(id.as_str(), (), |record| match &record.job {
                Job::JobRunning(job) => Transition::Write(
                    Box::new(Job::JobRunning(JobRunning {
                        progress: progress.clone(),
                        ..job.clone()
                    })),
                    (),
                ),
                _ => Transition::Keep(()),
            })
            .await
    }

    async fn request_cancel(&self, id: &JobId, by: &UserId) -> Result<CancelRequest, QueueError> {
        let done = self
            .inner
            .cas(id.as_str(), CancelRequest::NotOpen, |record| {
                transitions::cancel_requested(&record.job, by)
            })
            .await?;
        if matches!(done, CancelRequest::Cancelled(_)) {
            self.inner.settle(id.as_str(), AckKind::Term).await;
        }
        Ok(done)
    }

    async fn cancel_job(&self, id: &JobId) -> Result<Option<Box<JobCancelled>>, QueueError> {
        let cancelled = self
            .inner
            .cas(id.as_str(), None, |record| {
                transitions::cancelled(&record.job)
            })
            .await?;
        if cancelled.is_some() {
            self.inner.settle(id.as_str(), AckKind::Term).await;
        }
        Ok(cancelled)
    }

    async fn open_jobs<T: Send>(
        &self,
        mut keep: impl FnMut(Job) -> Option<T> + Send,
    ) -> Result<Vec<T>, QueueError> {
        let mut open = Vec::new();
        for id in self.inner.all_keys().await? {
            if let Some(record) = self.inner.scan(&id).await?
                && !is_terminal(&record.job)
            {
                open.extend(keep(record.job));
            }
        }
        Ok(open)
    }

    async fn stats(&self) -> Result<Stats, QueueError> {
        let mut stats = Stats::default();
        for id in self.inner.all_keys().await? {
            let Some(record) = self.inner.scan(&id).await? else {
                continue;
            };
            match record.job {
                Job::JobPending(_) => stats.pending += 1,
                Job::JobRunning(_) => stats.running += 1,
                Job::JobComplete(_) => stats.complete += 1,
                Job::JobFailed(_) => stats.failed += 1,
                Job::JobCancelled(_) => stats.cancelled += 1,
            }
        }
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(job_id: &str, resource_id: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "job": {
                "status": "pending",
                "metadata": {
                    "id": job_id,
                    "type": "mark",
                    "userId": "did:web:example.org:users:alice",
                    "created": "2026-10-02T00:00:00.000Z",
                    "retryCount": 0,
                    "maxRetries": 1,
                },
                "params": { "resourceId": resource_id, "motivation": "highlighting" },
            },
            "lastProgressAt": "2026-10-02T00:00:00.000Z",
        }))
        .expect("JSON")
    }

    #[test]
    fn a_bucket_that_allows_no_direct_reads_is_refused_and_what_to_set_is_named() {
        let bucket = |allow_direct| stream::Config {
            name: "KV_jobs".to_owned(),
            allow_direct,
            ..Default::default()
        };
        assert!(readable(&bucket(true)).is_ok());
        let refusal = readable(&bucket(false)).expect_err("a refusal").0;
        assert!(
            refusal.ends_with("set allow_direct on the stream KV_jobs"),
            "{refusal}"
        );
    }

    #[test]
    fn a_pass_over_every_job_goes_on_past_a_record_that_does_not_decode() {
        let bucket = [
            ("job-1", stored("job-1", "r1")),
            ("job-2", stored("job-2", "..")),
            ("job-3", b"not a record".to_vec()),
            ("job-4", stored("job-4", "r4")),
        ];
        let passed: Vec<String> = bucket
            .iter()
            .filter_map(|(id, stored)| scanned(id, stored))
            .map(|record| metadata_of(&record.job).id.to_string())
            .collect();
        assert_eq!(passed, ["job-1", "job-4"]);
    }

    /// A tagging job's record as the bucket holds it: its resource and its
    /// schema beside the parameters it was created with, in whatever order
    /// they were written. It reads as a job with that schema, and written
    /// again it says what it said.
    #[test]
    fn a_stored_tagging_jobs_record_reads_with_its_schema_and_is_written_as_it_was_read() {
        let schema = json!({
            "id": "irac", "name": "IRAC", "description": "Issue, rule, application, conclusion",
            "domain": "legal",
            "tags": [{ "name": "Issue", "description": "The question", "examples": ["Whether"] }],
        });
        let sent = json!({
            "motivation": "tagging", "schemaId": "irac", "categories": ["Issue"], "language": "en",
        });
        let mut params = sent.clone();
        params["schema"] = schema.clone();
        params["resourceId"] = json!("r1");
        let stored = json!({
            "job": {
                "status": "pending",
                "metadata": {
                    "id": "job-1",
                    "type": "mark",
                    "userId": "did:web:example.org:users:alice",
                    "created": "2026-10-02T00:00:00.000Z",
                    "retryCount": 0,
                    "maxRetries": 1,
                },
                "params": params,
            },
            "lastProgressAt": "2026-10-02T00:00:00.000Z",
        });

        let record = decode("job-1", &serde_json::to_vec(&stored).expect("JSON"))
            .expect("the record decodes");
        let Job::JobPending(job) = &record.job else {
            panic!("a pending job decoded as another state");
        };
        assert_eq!(job.params.resource_id, "r1");
        assert_eq!(
            job.params.schema,
            Some(serde_json::from_value(schema).expect("a tag schema"))
        );
        assert_eq!(serde_json::Value::Object(job.params.rest.clone()), sent);

        // Nothing is added, dropped or rewritten: only the order of a job's
        // parameters is the writer's.
        let written = serde_json::to_vec(&record).expect("a record serializes");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&written).expect("JSON"),
            stored
        );
        // And what it writes it reads back the same, to the byte.
        let again = decode("job-1", &written).expect("it decodes again");
        assert_eq!(
            serde_json::to_vec(&again).expect("a record serializes"),
            written
        );
    }

    /// What retention deletes: a job that ended longer ago than its window,
    /// or at no time that can be read, and a record that does not decode once
    /// it was last written that long ago. An open job stays, however old.
    #[test]
    fn retention_deletes_what_ended_and_what_does_not_decode_once_that_is_long_enough_ago() {
        let window = Duration::from_secs(60 * 60);
        let ago = |hours| Timestamp::now() - jiff::SignedDuration::from_hours(hours);
        let (recent, old) = (ago(0), ago(2));
        let ended = |status: &str, completed_at: &str| {
            let mut record: serde_json::Value =
                serde_json::from_slice(&stored("job-1", "r1")).expect("JSON");
            let job = &mut record["job"];
            job["status"] = json!(status);
            job["startedAt"] = json!("2026-10-02T00:00:00.000Z");
            job["completedAt"] = json!(completed_at);
            match status {
                "complete" => job["result"] = json!({}),
                "failed" => job["error"] = json!("it broke"),
                _ => {}
            }
            serde_json::to_vec(&record).expect("JSON")
        };
        let deleted = |stored: &[u8], written| expired("job-1", stored, written, window);

        for status in ["complete", "failed", "cancelled"] {
            // Whenever it was written: a job's own record says when it ended.
            for written in [recent, old] {
                assert!(
                    !deleted(&ended(status, &recent.to_string()), written),
                    "{status}"
                );
                assert!(
                    deleted(&ended(status, &old.to_string()), written),
                    "{status}"
                );
                assert!(deleted(&ended(status, "a while ago"), written), "{status}");
            }
        }
        assert!(!deleted(&stored("job-1", "r1"), old));
        for undecodable in [&b"not a record"[..], &stored("job-1", "..")] {
            assert!(!deleted(undecodable, recent));
            assert!(deleted(undecodable, old));
        }
    }

    #[test]
    fn a_record_is_kept_with_the_last_writes_to_it_the_latest_last() {
        let writes: Vec<String> = (0..=WRITES_KEPT).map(|n| format!("write-{n}")).collect();
        let kept = writes
            .iter()
            .fold(String::new(), |earlier, write| with_write(&earlier, write));
        assert_eq!(kept, writes[1..].join(" "));

        let mut headers = HeaderMap::new();
        assert!(!has_write(&headers, &writes[1]));
        headers.insert(WRITES, kept.as_str());
        assert!(!has_write(&headers, &writes[0]));
        assert!(writes[1..].iter().all(|write| has_write(&headers, write)));
        assert!(!has_write(&headers, "write"));
    }

    #[test]
    fn a_conflict_is_known_by_either_of_the_brokers_codes_and_no_other_refusal_is_one() {
        let refused = |kind: PublishErrorKind, code: u64| {
            let refusal: jetstream::Error =
                serde_json::from_value(json!({ "code": 400, "err_code": code })).expect("an error");
            overtaken(&PublishError::with_source(kind, refusal))
        };
        assert!(refused(PublishErrorKind::WrongLastSequence, 10071));
        assert!(refused(PublishErrorKind::Other, 10164));
        assert!(!refused(PublishErrorKind::Other, 10077));
        assert!(!overtaken(&PublishError::new(PublishErrorKind::TimedOut)));
    }

    #[test]
    fn a_named_jobs_record_that_does_not_decode_is_the_failure_and_says_which() {
        let error = decode("job-2", &stored("job-2", "..")).expect_err("`..` is no ResourceId");
        assert!(error.0.starts_with("job job-2's record: "), "{}", error.0);
    }
}
