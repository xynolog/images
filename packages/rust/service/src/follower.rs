//! Following the record: a cursor for each log, moved by one.
//!
//! The record is a set of logs, one for each resource, one for the knowledge
//! base's vocabulary, one for each principal and one for each conversation,
//! each numbered from 1 with no holes. A service that keeps a projection of the record follows the logs of
//! the kinds its projection is made of. It keeps a cursor for each log it
//! follows, the last event of it taken, and moves a cursor only by taking the
//! event right after it. A delivered event is a hint: at or below the cursor
//! it is dropped, right after it taken, and further on the log is read from
//! the record after the cursor and taken in order. At its start, and each
//! time its stream opens after a drop, the follower sweeps: each log it
//! follows is taken up to what the record holds.
//!
//! An event the projection refuses as recorded is taken as nothing, and
//! counted. A taking that fails for any other reason stops its log where it
//! is, and the next sweep takes the log on from there.
//!
//! The rule is protocol/contract/TRANSPORT-CONTRACT.md § What repairs a
//! passing frame, and what it does in each case is
//! protocol/specs/src/follower/follow-cases.json. Cursors are kept in a file
//! on the container's own disk, never in the knowledge base: losing one costs
//! time, never correctness. The file names no log whose own start has not
//! ended: a follower made again from it starts that log again.
//!
//! **How it takes a log.** A log's events are taken in a lane of the log's
//! own (`crate::lanes`), a run at a time: the delivered events that follow
//! its cursor with no gap, or else what the record holds after its cursor,
//! an answer at a time. The projection takes a run whole, in order. A sweep
//! lists the record's logs and takes those that moved, a few at a time. The
//! projection does its own work on a log in the same lane (`in_turn`), and a
//! log is taken again from its first event there too (`again`): once the
//! projection has forgotten what it made of it, as it is when the record has
//! gone behind its cursor.

use crate::guarded::Guarded;
use crate::lanes::{Lanes, Stopping};
use futures::future::{self, BoxFuture};
use futures::{StreamExt, TryStreamExt, stream};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use xynolog::channels::PERSISTED_EVENT_TYPES;
use xynolog::read_as;
use xynolog::transport::Frame;
use xynolog::types::{
    ConnectionState, FollowerFollowing, FollowerFollowingSweep, ResourceId, StoredEventResponse,
};
use xynolog_core::streams::{NoStream, Stated, StreamKind, StreamName};

/// How many logs a sweep takes at a time: each reads the record, and a
/// start that takes every log takes them a few at a time.
pub(crate) const SWEEP_AT_ONCE: usize = 8;

/// How often the cursors are written, when one has moved.
pub(crate) const KEEP_EVERY: Duration = Duration::from_secs(5);

/// How long a sweep the record did not answer waits before it is tried
/// again: the first wait, and the longest, each twice the last.
pub(crate) const SWEEP_AGAIN: (Duration, Duration) =
    (Duration::from_secs(1), Duration::from_secs(60));

/// Why something failed, as it was said.
pub type Failure = Box<dyn std::error::Error + Send + Sync>;

/// The log an event is in.
pub fn log_of(event: &StoredEventResponse) -> Result<StreamName, NoStream> {
    StreamName::of(
        &event.r#type,
        Stated {
            resource_id: event.resource_id.as_ref().map(ResourceId::as_str),
            user_id: Some(event.user_id.as_str()),
            conversation_id: event
                .payload
                .get("conversationId")
                .and_then(serde_json::Value::as_str),
        },
    )
}

/// The event of the record a frame carries: none for a frame on a channel
/// that carries none, and the fault of one on such a channel that carries no
/// stored event.
pub fn recorded(frame: &Frame) -> Option<Result<StoredEventResponse, String>> {
    PERSISTED_EVENT_TYPES
        .contains(&frame.bus_frame.channel.as_str())
        .then(|| read_as(serde_json::Value::Object(frame.bus_frame.payload.clone())))
}

/// The record could not be read: the account could not sign in, or the
/// record's keeper did not answer or refused. A passing failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordUnread(pub String);

impl fmt::Display for RecordUnread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RecordUnread {}

/// The record, as a follower reads it: by position.
pub trait Record: Send + Sync + 'static {
    /// Every log the record has, each with the sequence of its last event.
    fn logs(&self) -> impl Future<Output = Result<BTreeMap<StreamName, u64>, RecordUnread>> + Send;

    /// The first of a log's events after `sequence`, in order: as many as
    /// one read holds, at least one where there are any. None where the log
    /// has none after `sequence`. A follower that wants more reads again
    /// after the last one it was given.
    fn after(
        &self,
        log: &StreamName,
        sequence: u64,
    ) -> impl Future<Output = Result<Vec<StoredEventResponse>, RecordUnread>> + Send;
}

/// A run whose taking failed after the first `taken` of its events were
/// taken, `refused` of them refused, for `cause`.
#[derive(Debug)]
pub struct Unfinished {
    pub taken: usize,
    pub refused: u64,
    pub cause: Failure,
}

impl fmt::Display for Unfinished {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} of the run were taken, {} of them refused",
            self.taken, self.refused
        )
    }
}

impl std::error::Error for Unfinished {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.cause)
    }
}

/// What a follower is followed for.
pub trait Projection: Send + Sync + 'static {
    /// Take a run of one log's events, each the one right after the last, in
    /// order: applying each, or applying it as nothing where the projection
    /// has no use for its type. It answers how many of them it refused as
    /// recorded, and where it fails, how many it took first.
    fn take(
        &self,
        run: &[StoredEventResponse],
    ) -> impl Future<Output = Result<u64, Unfinished>> + Send;

    /// Undo what the projection made of a log, before the log is taken again
    /// from its first event.
    fn forget(&self, log: &StreamName) -> impl Future<Output = Result<(), Failure>> + Send;
}

/// Starts the logs named, as the projection rebuilds itself.
pub type OwnStart =
    Box<dyn Fn(BTreeSet<StreamName>) -> BoxFuture<'static, Result<(), Failure>> + Send + Sync>;

/// How a log with no cursor at the start is started. A log first met after
/// the start is a new one, and is taken from its first event.
pub enum WithNoCursor {
    /// Taken from its first event.
    FromTheFirst,
    /// Started the projection's own way, and followed from its last event as
    /// it was before. Its cursor is kept once that start has ended; where the
    /// start fails, the next sweep begins it again.
    OwnStart(OwnStart),
}

/// What taking logs again from their first events came to: how many events
/// were taken, and whether a log was stopped first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retaken {
    pub taken: u64,
    pub stopped: bool,
}

/// Each log's cursor, in a file on the container's own disk.
pub struct Cursors {
    path: PathBuf,
}

impl Cursors {
    pub fn new(path: PathBuf) -> Cursors {
        Cursors { path }
    }

    /// The file they are kept in.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Each log's cursor, as the file holds it. None where there is no
    /// file, or nothing in it is readable as cursors, and none for what is
    /// no log's name.
    pub fn held(&self) -> BTreeMap<StreamName, u64> {
        let Ok(bytes) = fs::read(&self.path) else {
            return BTreeMap::new();
        };
        let Ok(serde_json::Value::Object(held)) = serde_json::from_slice(&bytes) else {
            return BTreeMap::new();
        };
        held.into_iter()
            .filter_map(|(log, sequence)| Some((log.parse().ok()?, sequence.as_u64()?)))
            .collect()
    }

    /// Write the cursors, in place of what the file held.
    pub fn keep(&self, cursors: &BTreeMap<StreamName, u64>) -> io::Result<()> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        // Written beside the file and moved over it, so that a process killed
        // while writing leaves the cursors it had.
        let mut beside = self.path.clone().into_os_string();
        beside.push(".tmp");
        let named: BTreeMap<String, u64> = cursors
            .iter()
            .map(|(log, sequence)| (log.to_string(), *sequence))
            .collect();
        fs::write(&beside, serde_json::to_vec(&named)?)?;
        fs::rename(&beside, &self.path)
    }
}

/// A follower of `record`, taking each log it follows with `projection`, its
/// cursors kept in `cursors`. See the module's documentation. Made, and
/// closed, on the runtime it follows on.
pub struct Follower<R: Record, P: Projection> {
    shared: Arc<Shared<R, P>>,
}

struct Shared<R, P> {
    record: Arc<R>,
    projection: Arc<P>,
    follows: BTreeSet<StreamKind>,
    with_no_cursor: WithNoCursor,
    cursors: Arc<Cursors>,
    lanes: Lanes,
    state: Guarded<State>,
}

struct State {
    /// Each log's cursor. A log with none has taken nothing: it is at 0, a
    /// log's sequences beginning at 1.
    at: BTreeMap<StreamName, u64>,
    /// The logs whose own start has not ended. Each is followed from its
    /// cursor, which is not written: what it says was taken is what that
    /// start is still to read.
    starting: BTreeSet<StreamName>,
    /// Whether a cursor has moved, or an own start ended, since the cursors
    /// were last written.
    moved: bool,
    /// The logs the record had at the start, and those met since. None
    /// until the start's sweep has listed the record.
    known: Option<BTreeSet<StreamName>>,
    /// For each log, the last of its events known to be recorded and not
    /// yet taken.
    wanted: BTreeMap<StreamName, u64>,
    /// For each log, the events delivered after its cursor and not yet
    /// taken, by sequence.
    waiting: BTreeMap<StreamName, BTreeMap<u64, StoredEventResponse>>,
    /// The logs a turn is put on the lane of, not yet begun.
    turned: BTreeSet<StreamName>,
    stopped: BTreeSet<StreamName>,
    refused: u64,
    drops: u64,
    phase: FollowerFollowingSweep,
    /// How many sweeps were begun.
    sweeps: u64,
    /// The sweep under way, by its count.
    sweeping: Option<u64>,
    sweep_task: Option<JoinHandle<()>>,
    /// Whether another sweep is to follow the one under way.
    again: bool,
    /// Whether a sweep has taken each log it found up to what the record
    /// held, and none is under way.
    swept: bool,
    keeping: Option<JoinHandle<()>>,
    closed: bool,
}

impl State {
    /// The last event of a log taken. 0 for a log of which none is.
    fn cursor(&self, log: &StreamName) -> u64 {
        self.at.get(log).copied().unwrap_or(0)
    }

    fn move_to(&mut self, log: &StreamName, sequence: u64) {
        self.at.insert(log.clone(), sequence);
        self.moved = true;
    }

    /// Each log's cursor, as it is written.
    fn kept(&self) -> BTreeMap<StreamName, u64> {
        self.at
            .iter()
            .filter(|(log, _)| !self.starting.contains(*log))
            .map(|(log, sequence)| (log.clone(), *sequence))
            .collect()
    }

    fn want(&mut self, log: &StreamName, sequence: u64) {
        if self.wanted.get(log).is_none_or(|wanted| sequence > *wanted) {
            self.wanted.insert(log.clone(), sequence);
        }
    }

    /// The delivered events of a log that follow its cursor with no gap, in
    /// order. Those at or below the cursor are dropped.
    fn delivered_run(&mut self, log: &StreamName, cursor: u64) -> Vec<StoredEventResponse> {
        let Some(waiting) = self.waiting.get_mut(log) else {
            return Vec::new();
        };
        waiting.retain(|sequence, _| *sequence > cursor);
        let mut run = Vec::new();
        while let Some(next) = waiting.remove(&(cursor + run.len() as u64 + 1)) {
            run.push(next);
        }
        if waiting.is_empty() {
            self.waiting.remove(log);
        }
        run
    }
}

/// Why a sweep ended before it took each log.
enum Unswept {
    Unread(RecordUnread),
    Stopping,
}

impl<R: Record, P: Projection> Follower<R, P> {
    pub fn new(
        record: Arc<R>,
        projection: Arc<P>,
        follows: BTreeSet<StreamKind>,
        with_no_cursor: WithNoCursor,
        cursors: Cursors,
    ) -> Follower<R, P> {
        let at = cursors.held();
        Follower {
            shared: Arc::new(Shared {
                record,
                projection,
                follows,
                with_no_cursor,
                cursors: Arc::new(cursors),
                lanes: Lanes::default(),
                state: Guarded::new(State {
                    at,
                    starting: BTreeSet::new(),
                    moved: false,
                    known: None,
                    wanted: BTreeMap::new(),
                    waiting: BTreeMap::new(),
                    turned: BTreeSet::new(),
                    stopped: BTreeSet::new(),
                    refused: 0,
                    drops: 0,
                    phase: FollowerFollowingSweep::Pending,
                    sweeps: 0,
                    sweeping: None,
                    sweep_task: None,
                    again: false,
                    swept: false,
                    keeping: None,
                    closed: false,
                }),
            }),
        }
    }

    // ── What it says of itself ─────────────────────────────────────────

    /// How many events were refused as recorded, and taken as nothing.
    pub fn refused(&self) -> u64 {
        self.shared.state.lock().refused
    }

    /// The logs a failed taking has stopped, until the next sweep.
    pub fn stopped(&self) -> BTreeSet<StreamName> {
        self.shared.state.lock().stopped.clone()
    }

    /// This, as a service's health reports it.
    pub fn said(&self) -> FollowerFollowing {
        let state = self.shared.state.lock();
        FollowerFollowing {
            sweep: state.phase,
            stopped: state.stopped.len() as u64,
            refused: state.refused,
            stream_drops: state.drops,
        }
    }

    /// Wait until nothing is left to take, and every cursor moved is in its
    /// file. What a test waits on. Nothing of a service does: a follower is
    /// never done.
    pub async fn settled(&self) {
        let shared = &self.shared;
        loop {
            let sweeps = shared
                .state
                .until(|state| state.sweeping.is_none().then_some(state.sweeps))
                .await;
            shared.lanes.settled().await;
            let settled = {
                let state = shared.state.lock();
                state.sweeping.is_none() && state.sweeps == sweeps && state.turned.is_empty()
            };
            if settled {
                break;
            }
        }
        shared.keep().await;
    }

    /// Wait until a sweep has taken each log it found up to what the record
    /// held, and none is under way.
    pub async fn swept(&self) {
        self.shared
            .state
            .until(|state| state.swept.then_some(()))
            .await;
    }

    // ── The stream ─────────────────────────────────────────────────────

    /// Follow the stream's states until it closes: its first opening starts
    /// the follower, and each opening after a drop sweeps.
    pub async fn watch(&self, mut states: watch::Receiver<ConnectionState>) {
        let (mut started, mut was_open, mut down) = (false, false, false);
        loop {
            let state = *states.borrow_and_update();
            if state == ConnectionState::Closed {
                return;
            }
            // A state that was open and is open again was something else
            // between the two looks.
            if was_open {
                self.dropped();
                down = true;
            }
            if state == ConnectionState::Open {
                if !started {
                    started = true;
                    self.start();
                } else if down {
                    down = false;
                    self.reopened();
                }
            }
            was_open = state == ConnectionState::Open;
            if states.changed().await.is_err() {
                // The stream is gone, and says no more.
                return;
            }
        }
    }

    /// Start following: sweep each log followed, and keep the cursors from
    /// now on.
    pub fn start(&self) {
        let shared = &self.shared;
        {
            let mut state = shared.state.lock();
            if state.keeping.is_none() {
                state.keeping = Some(tokio::spawn(shared.clone().keep_every()));
            }
        }
        shared.sweep();
    }

    /// The stream dropped: what is recorded while it is down is never
    /// delivered.
    pub fn dropped(&self) {
        let drops = {
            let mut state = self.shared.state.lock();
            state.drops += 1;
            state.drops
        };
        xynolog_logging::warn(
            "The stream of the record dropped: what is recorded until it opens again is taken by the sweep when it does",
            json!({"streamDrops": drops}),
        );
    }

    /// The stream opened again after a drop: sweep each log followed.
    pub fn reopened(&self) {
        self.shared.sweep();
    }

    // ── Delivered ──────────────────────────────────────────────────────

    /// An event the stream delivered: a hint of what the record holds. One
    /// that is in no log is passed by.
    pub fn delivered(&self, event: StoredEventResponse) {
        let shared = &self.shared;
        let log = match log_of(&event) {
            Ok(log) => log,
            Err(unnamed) => {
                xynolog_logging::error(
                    "An event was delivered that is in no log of the record",
                    json!({"type": event.r#type, "error": unnamed.to_string()}),
                );
                return;
            }
        };
        let sequence = event.metadata.sequence_number;
        let mut held = shared.state.lock();
        let state = &mut *held;
        if state.closed
            || !shared.follows_log(&log)
            || sequence <= state.cursor(&log)
            || state.stopped.contains(&log)
        {
            // At or below the cursor it was taken; a stopped log waits for the
            // next sweep, which reads it from the record.
            return;
        }
        state
            .waiting
            .entry(log.clone())
            .or_default()
            .insert(sequence, event);
        state.want(&log, sequence);
        if let Some(known) = state.known.as_mut() {
            // A log first met after the start is a new one: taken from its
            // first event.
            known.insert(log.clone());
            if state.turned.insert(log.clone()) {
                shared.lanes.put(&log, shared.clone().turn(log.clone()));
            }
        }
    }

    // ── The projection's own work ──────────────────────────────────────

    /// Do `work` in a log's lane, in its turn, and answer what it answers.
    pub async fn in_turn<T: Send + 'static>(
        &self,
        log: &StreamName,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, Stopping> {
        self.shared.lanes.run(log, work).await
    }

    /// Take a log again from its first event, in its lane, once the
    /// projection has forgotten what it made of it.
    pub async fn again(&self, log: &StreamName) -> Result<Retaken, Failure> {
        let shared = &self.shared;
        shared
            .lanes
            .run(log, shared.clone().again_in_turn(log.clone()))
            .await?
    }

    /// Take every followed log again from its first event, once `first` is
    /// done with no lane working. `first` undoes everything the projection
    /// made. Events delivered meanwhile wait for it.
    pub async fn again_all(
        &self,
        first: impl Future<Output = Result<(), Failure>> + Send,
    ) -> Result<Retaken, Failure> {
        let shared = &self.shared;
        let listed: Vec<StreamName> = shared
            .record
            .logs()
            .await?
            .into_keys()
            .filter(|log| shared.follows_log(log))
            .collect();
        {
            let _alone = shared.lanes.alone().await;
            first.await?;
            let mut state = shared.state.lock();
            let followed: BTreeSet<StreamName> = state
                .at
                .keys()
                .chain(&listed)
                .filter(|log| shared.follows_log(log))
                .cloned()
                .collect();
            for log in &followed {
                state.move_to(log, 0);
            }
            state.stopped.clear();
        }
        let taken = stream::iter(listed.iter().cloned())
            .map(|log| {
                let shared = shared.clone();
                async move {
                    shared
                        .lanes
                        .run(&log, shared.clone().take_up_to(log.clone(), None))
                        .await
                }
            })
            .buffer_unordered(SWEEP_AT_ONCE)
            .try_fold(0, |taken, this_log| future::ready(Ok(taken + this_log)))
            .await?;
        let stopped = {
            let state = shared.state.lock();
            listed.iter().any(|log| state.stopped.contains(log))
        };
        Ok(Retaken { taken, stopped })
    }

    /// Stop following. Nothing more is taken, and the cursors are written.
    pub async fn aclose(&self) {
        let shared = &self.shared;
        let tasks: Vec<JoinHandle<()>> = {
            let mut state = shared.state.lock();
            state.closed = true;
            [state.sweep_task.take(), state.keeping.take()]
                .into_iter()
                .flatten()
                .collect()
        };
        for task in &tasks {
            task.abort();
        }
        for task in tasks {
            // Given up on purpose: its end says nothing.
            let _ = task.await;
        }
        shared.lanes.aclose().await;
        shared.keep().await;
    }
}

impl<R: Record, P: Projection> Shared<R, P> {
    fn follows_log(&self, log: &StreamName) -> bool {
        self.follows.contains(&log.kind())
    }

    // ── Taking a log ───────────────────────────────────────────────────

    /// Take a log up to the last event of it known to be recorded. A log
    /// that cannot be taken is stopped.
    async fn turn(self: Arc<Self>, log: StreamName) {
        let wanted = {
            let mut state = self.state.lock();
            state.turned.remove(&log);
            let wanted = state.wanted.remove(&log);
            if state.stopped.contains(&log) {
                state.waiting.remove(&log);
                return;
            }
            wanted
        };
        if let Some(wanted) = wanted {
            self.take_up_to(log, Some(wanted)).await;
        }
    }

    /// Take a log, a run at a time, up to `wanted`, or to its end where none
    /// is: answers how many events were taken.
    async fn take_up_to(self: Arc<Self>, log: StreamName, wanted: Option<u64>) -> u64 {
        let mut taken = 0;
        loop {
            let (cursor, delivered) = {
                let mut state = self.state.lock();
                let cursor = state.cursor(&log);
                match wanted {
                    Some(wanted) if cursor >= wanted => return taken,
                    Some(_) => (cursor, state.delivered_run(&log, cursor)),
                    None => (cursor, Vec::new()),
                }
            };
            let run = if delivered.is_empty() {
                let read = match self.record.after(&log, cursor).await {
                    Ok(read) => read,
                    Err(failure) => {
                        self.stop(&log, &failure);
                        return taken;
                    }
                };
                let Some(first) = read.first() else {
                    return taken;
                };
                let began = first.metadata.sequence_number;
                let next = cursor + 1;
                if began != next {
                    let failure = RecordUnread(format!(
                        "the record holds no event {next} of {log}: its answer began at {began}"
                    ));
                    self.stop(&log, &failure);
                    return taken;
                }
                read
            } else {
                delivered
            };
            taken += self.take_run(&log, &run).await;
            let stopped = self.state.lock().stopped.contains(&log);
            if stopped {
                return taken;
            }
        }
    }

    /// Hand a run to the projection, and move the cursor over what it took.
    /// Answers how many it took.
    async fn take_run(&self, log: &StreamName, run: &[StoredEventResponse]) -> u64 {
        let (taken, refused, failure) = match self.projection.take(run).await {
            Ok(refused) => (run.len(), refused, None),
            Err(Unfinished {
                taken,
                refused,
                cause,
            }) => (taken, refused, Some(cause)),
        };
        {
            let mut state = self.state.lock();
            state.refused += refused;
            if let Some(last) = taken.checked_sub(1) {
                state.move_to(log, run[last].metadata.sequence_number);
            }
        }
        if let Some(failure) = failure {
            self.stop(log, &*failure);
        }
        taken as u64
    }

    /// A log whose taking failed waits where it is for the next sweep, and so
    /// does what was delivered of it.
    fn stop(&self, log: &StreamName, failure: &dyn std::error::Error) {
        let cursor = {
            let mut state = self.state.lock();
            state.stopped.insert(log.clone());
            state.waiting.remove(log);
            state.cursor(log)
        };
        xynolog_logging::error(
            "A log of the record stopped: its later events wait for the next sweep",
            json!({"log": log.to_string(), "cursor": cursor, "error": xynolog_logging::chain(failure)}),
        );
    }

    // ── Sweeping ───────────────────────────────────────────────────────

    fn sweep(self: &Arc<Self>) {
        let mut state = self.state.lock();
        if state.closed {
            return;
        }
        if state.sweeping.is_some() {
            state.again = true;
            return;
        }
        state.sweeps += 1;
        let sweep = state.sweeps;
        state.sweeping = Some(sweep);
        state.swept = false;
        state.sweep_task = Some(tokio::spawn(self.clone().sweep_until_done(sweep)));
    }

    /// Sweep, and again where a sweep was asked for while one was under way,
    /// until one ends with none asked for since.
    async fn sweep_until_done(self: Arc<Self>, sweep: u64) {
        let _ending = SweepEnding {
            state: &self.state,
            sweep,
        };
        let mut wait = SWEEP_AGAIN.0;
        loop {
            {
                let mut state = self.state.lock();
                state.again = false;
                state.phase = FollowerFollowingSweep::Running;
            }
            match self.sweep_once().await {
                Ok(()) => {}
                Err(Unswept::Stopping) => return,
                Err(Unswept::Unread(failure)) => {
                    self.state.lock().phase = FollowerFollowingSweep::Due;
                    xynolog_logging::error(
                        "A sweep could not list the record: it is tried again",
                        json!({"seconds": wait.as_secs_f64(), "error": xynolog_logging::chain(&failure)}),
                    );
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(SWEEP_AGAIN.1);
                    continue;
                }
            }
            wait = SWEEP_AGAIN.0;
            let done = {
                let mut state = self.state.lock();
                let done = !state.again;
                if done {
                    state.phase = FollowerFollowingSweep::Done;
                    state.sweeping = None;
                    state.swept = true;
                }
                done
            };
            if done {
                return;
            }
        }
    }

    /// List the record's logs, and take each followed log up to what the
    /// record holds: those a taking stopped among them.
    async fn sweep_once(self: &Arc<Self>) -> Result<(), Unswept> {
        let listed: BTreeMap<StreamName, u64> = self
            .record
            .logs()
            .await
            .map_err(Unswept::Unread)?
            .into_iter()
            .filter(|(log, _)| self.follows_log(log))
            .collect();
        let own_start = match &self.with_no_cursor {
            WithNoCursor::OwnStart(own) => Some(own),
            WithNoCursor::FromTheFirst => None,
        };
        let to_start = {
            let mut held = self.state.lock();
            let state = &mut *held;
            let mut to_start = None;
            if let Some(known) = state.known.as_mut() {
                known.extend(listed.keys().cloned());
            } else {
                if own_start.is_some() {
                    // Followed from its last event as it was before the
                    // projection's own start reads anything.
                    for (log, &last) in &listed {
                        if !state.at.contains_key(log) {
                            state.move_to(log, last);
                            state.starting.insert(log.clone());
                        }
                    }
                    if !state.starting.is_empty() {
                        to_start = Some(state.starting.clone());
                    }
                }
                state.known = Some(listed.keys().cloned().collect());
            }
            state.stopped.clear();
            to_start
        };
        let own_start = to_start.zip(own_start).map(|(logs, own)| own(logs));
        let taking = async {
            for (log, &last) in &listed {
                let cursor = self.state.lock().cursor(log);
                if last < cursor {
                    // The record has gone behind the cursor: it was rewound,
                    // and the cursor claims what is not so.
                    xynolog_logging::warn(
                        "A log of the record is behind its cursor: it is taken again from its first event",
                        json!({"log": log.to_string(), "cursor": cursor, "last": last}),
                    );
                    match self
                        .lanes
                        .run(log, self.clone().again_in_turn(log.clone()))
                        .await
                    {
                        Ok(Ok(_)) => {}
                        Ok(Err(failure)) => self.stop(log, &*failure),
                        Err(Stopping) => return Err(Stopping),
                    }
                }
                self.state.lock().want(log, last);
            }
            let due: Vec<StreamName> = {
                let state = self.state.lock();
                state
                    .wanted
                    .iter()
                    .filter(|(log, wanted)| **wanted > state.cursor(log))
                    .map(|(log, _)| log.clone())
                    .collect()
            };
            stream::iter(due.into_iter().map(Ok))
                .try_for_each_concurrent(SWEEP_AT_ONCE, |log| {
                    let shared = self.clone();
                    async move {
                        shared
                            .lanes
                            .run(&log, shared.clone().turn(log.clone()))
                            .await
                    }
                })
                .await
        };
        let started = async {
            if let Some(own_start) = own_start {
                own_start.await?;
                let mut state = self.state.lock();
                state.starting.clear();
                state.moved = true;
            }
            Ok::<(), Failure>(())
        };
        let (taken, started) = futures::join!(taking, started);
        taken.map_err(|Stopping| Unswept::Stopping)?;
        started.map_err(|failure| {
            // Those logs are started again, the projection's own way, by the
            // sweep that follows.
            let mut state = self.state.lock();
            state.known = None;
            Unswept::Unread(RecordUnread(format!(
                "the projection's own start of {} log(s) failed: {}",
                state.starting.len(),
                xynolog_logging::chain(&*failure)
            )))
        })
    }

    async fn again_in_turn(self: Arc<Self>, log: StreamName) -> Result<Retaken, Failure> {
        self.projection.forget(&log).await?;
        {
            let mut state = self.state.lock();
            state.move_to(&log, 0);
            state.stopped.remove(&log);
            state.waiting.remove(&log);
        }
        let taken = self.clone().take_up_to(log.clone(), None).await;
        let stopped = self.state.lock().stopped.contains(&log);
        Ok(Retaken { taken, stopped })
    }

    // ── The cursors, kept ──────────────────────────────────────────────

    async fn keep_every(self: Arc<Self>) {
        loop {
            tokio::time::sleep(KEEP_EVERY).await;
            self.keep().await;
        }
    }

    /// Write the cursors, if one has moved since they were last written.
    /// Cursors that cannot be written are written the next time.
    async fn keep(&self) {
        let at = {
            let mut state = self.state.lock();
            if !state.moved {
                return;
            }
            state.moved = false;
            state.kept()
        };
        let cursors = self.cursors.clone();
        let kept = tokio::task::spawn_blocking(move || cursors.keep(&at))
            .await
            .unwrap_or_else(|failure| Err(io::Error::other(failure)));
        if let Err(failure) = kept {
            self.state.lock().moved = true;
            xynolog_logging::warn(
                "The cursors could not be kept",
                json!({"error": xynolog_logging::chain(&failure)}),
            );
        }
    }
}

/// A sweep that ends however it ends is no longer under way.
struct SweepEnding<'a> {
    state: &'a Guarded<State>,
    sweep: u64,
}

impl Drop for SweepEnding<'_> {
    fn drop(&mut self) {
        let mut state = self.state.lock();
        if state.sweeping == Some(self.sweep) {
            state.sweeping = None;
        }
    }
}
