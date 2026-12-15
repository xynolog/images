//! Following the record: a cursor for each log, moved by one.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use xynolog::types::StoredEventResponse;

/// The log of the knowledge base's own events, by the record's name for it.
pub const SYSTEM: &str = "__system__";

/// What a follower follows: every resource's log, and `__system__`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Followed {
    Resources,
    System,
}

/// Why something failed, as it was said.
pub type Failure = Box<dyn std::error::Error + Send + Sync>;

/// The log an event is of: its resource's, or `__system__` for an event
/// that names none.
pub fn log_of(event: &StoredEventResponse) -> &str {
    event.resource_id.as_ref().map_or(SYSTEM, |id| id.as_str())
}

/// The record could not be read.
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
    fn logs(&self) -> impl Future<Output = Result<BTreeMap<String, u64>, RecordUnread>> + Send;

    /// The first of a log's events after `sequence`, in order.
    fn after(
        &self,
        log: &str,
        sequence: u64,
    ) -> impl Future<Output = Result<Vec<StoredEventResponse>, RecordUnread>> + Send;
}

/// A run whose taking failed after the first `taken` of its events were
/// taken, `refused` of them refused.
#[derive(Debug)]
pub struct Unfinished {
    pub taken: usize,
    pub refused: u64,
    pub cause: Failure,
}

/// What a follower is followed for.
pub trait Projection: Send + Sync + 'static {
    /// Take a run of one log's events, in order: answers how many of them
    /// it refused as recorded.
    fn take(
        &self,
        run: &[StoredEventResponse],
    ) -> impl Future<Output = Result<u64, Unfinished>> + Send;

    /// Undo what the projection made of a log.
    fn forget(&self, log: &str) -> impl Future<Output = Result<(), Failure>> + Send;
}

/// Starts the logs named, as the projection rebuilds itself.
pub type OwnStart = Box<
    dyn Fn(BTreeSet<String>) -> futures::future::BoxFuture<'static, Result<(), Failure>>
        + Send
        + Sync,
>;

/// How a log with no cursor at the start is started.
pub enum WithNoCursor {
    FromTheFirst,
    OwnStart(OwnStart),
}

/// Each log's cursor, in a file on the container's own disk.
pub struct Cursors {
    path: PathBuf,
}

impl Cursors {
    pub fn new(path: PathBuf) -> Cursors {
        Cursors { path }
    }

    /// Each log's cursor, as the file holds it.
    pub fn held(&self) -> BTreeMap<String, u64> {
        let _ = &self.path;
        BTreeMap::new()
    }

    /// Write the cursors, in place of what the file held.
    pub fn keep(&self, cursors: &BTreeMap<String, u64>) -> io::Result<()> {
        let _ = cursors;
        Ok(())
    }
}

/// A follower of `record`, taking each log it follows with `projection`.
pub struct Follower<R: Record, P: Projection> {
    record: Arc<R>,
    projection: Arc<P>,
    follows: BTreeSet<Followed>,
    with_no_cursor: WithNoCursor,
    cursors: Cursors,
}

impl<R: Record, P: Projection> Follower<R, P> {
    pub fn new(
        record: Arc<R>,
        projection: Arc<P>,
        follows: BTreeSet<Followed>,
        with_no_cursor: WithNoCursor,
        cursors: Cursors,
    ) -> Follower<R, P> {
        Follower {
            record,
            projection,
            follows,
            with_no_cursor,
            cursors,
        }
    }

    /// How many events were refused as recorded, and taken as nothing.
    pub fn refused(&self) -> u64 {
        0
    }

    /// The logs a failed taking has stopped, until the next sweep.
    pub fn stopped(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }

    /// Wait until nothing is left to take, and every cursor moved is in its file.
    pub async fn settled(&self) {}

    /// Start following.
    pub fn start(&self) {}

    /// The stream dropped.
    pub fn dropped(&self) {}

    /// The stream opened again after a drop.
    pub fn reopened(&self) {}

    /// An event the stream delivered.
    pub fn delivered(&self, event: StoredEventResponse) {
        let _ = event;
    }

    /// Stop following.
    pub async fn aclose(&self) {
        let _ = (
            &self.record,
            &self.projection,
            &self.follows,
            &self.with_no_cursor,
            &self.cursors,
        );
    }
}
