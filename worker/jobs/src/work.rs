//! What a job's work is done with, how it ends, and where it stands while it
//! is done. The work is done on the held job itself: it commits, checkpoints
//! and reports through it. Starting the job and settling it are its
//! caller's.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

use xynolog::client::XynologClient;
use xynolog::types::{HeldJobRecord, Instrument, JobCheckpoint, JobReached, KbDid, UnitCursor};

/// Whom a job is done for, and with what.
pub struct AtWork<'a, Model> {
    /// The client of the knowledge base the job is of.
    pub client: &'a XynologClient,
    /// That knowledge base, which what is measured of the job names.
    pub kb: &'a KbDid,
    pub model: &'a Model,
    /// What the job is done with, as its start, what it makes, and its
    /// completion or its work's failure state it.
    pub instrument: &'a [Instrument],
}

/// How a job's work ended, where nothing failed.
#[derive(Debug, Clone, PartialEq)]
pub enum Ended<Done> {
    Completed(Done),
    /// A cancellation stopped it: the units it had finished by then, which is
    /// what `job:cancel` names. A unit it was partway through is not among
    /// them, and neither is one an earlier attempt finished.
    Cancelled(Vec<String>),
}

/// Where a job stands, as this attempt has stated it to the gateway: what its
/// failure carries.
///
/// It is its caller's, and lent to the work, because a failure is said where
/// the work has already been left: it ended with one, or was dropped.
#[derive(Debug)]
pub struct Stood(Mutex<Standing>);

#[derive(Debug)]
struct Standing {
    /// The units this attempt finished, in the order they finished.
    finished: Vec<String>,
    /// The cursor of every unit the job has begun: each as the job was
    /// claimed with it, until this attempt commits a piece of that unit. A
    /// finished unit keeps its cursor, where it ended.
    cursors: BTreeMap<String, UnitCursor>,
    /// Whether this attempt has stated any of it.
    stated: bool,
}

impl Standing {
    fn checkpoint(&mut self) -> JobCheckpoint {
        self.stated = true;
        JobCheckpoint {
            completed_units: self.finished.clone(),
            unit_cursors: self.some_cursors(),
        }
    }

    fn some_cursors(&self) -> Option<BTreeMap<String, UnitCursor>> {
        (!self.cursors.is_empty()).then(|| self.cursors.clone())
    }
}

impl Stood {
    /// Where a job stands as its attempt begins, with nothing stated yet.
    pub fn of(record: &HeldJobRecord) -> Stood {
        Stood(Mutex::new(Standing {
            finished: Vec::new(),
            cursors: record.unit_cursors.clone(),
            stated: false,
        }))
    }

    /// What this attempt has stated: the units it finished, where it
    /// finished any, and the cursors, where it stated them.
    pub fn reached(&self) -> JobReached {
        let standing = self.standing();
        if !standing.stated {
            return JobReached {
                completed_units: None,
                unit_cursors: None,
            };
        }
        JobReached {
            completed_units: (!standing.finished.is_empty()).then(|| standing.finished.clone()),
            unit_cursors: standing.some_cursors(),
        }
    }

    /// A piece of `unit` is committed, which leaves the unit at `cursor`.
    /// Answers the checkpoint that says so.
    pub(crate) fn committed(&self, unit: &str, cursor: UnitCursor) -> JobCheckpoint {
        let mut standing = self.standing();
        standing.cursors.insert(unit.to_owned(), cursor);
        standing.checkpoint()
    }

    /// `unit` is finished: every piece of it is committed. Answers the
    /// checkpoint that says so.
    pub(crate) fn finished(&self, unit: &str) -> JobCheckpoint {
        let mut standing = self.standing();
        standing.finished.push(unit.to_owned());
        standing.checkpoint()
    }

    fn standing(&self) -> MutexGuard<'_, Standing> {
        self.0.lock().expect("nothing panics while it holds this")
    }
}
