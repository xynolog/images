//! The follower of the record, held to protocol/specs/src/follower/follow-cases.json,
//! read through the SDK's loader.
//!
//! The table is the one every implementation of a follower runs: a case is a
//! record, the cursors a follower starts with and what happens to it, and
//! what it must take of each log. What a follower does in each case is stated
//! in the table once, and not once for each language.
//!
//! Every type the table names is first shown to be an event of the record,
//! by the SDK's list of them (`PERSISTED_EVENT_TYPES`), and every log and
//! place it names to be one its record has. A case that names what no record
//! holds shows nothing of what a follower does.

use futures::FutureExt;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use xynolog::channels::PERSISTED_EVENT_TYPES;
use xynolog::protocol_data::{
    FollowerFollowCases, FollowerFollowCasesBusRegistryKind, FollowerFollowCasesCasesItem,
    FollowerFollowCasesFold, FollowerFollowCasesHow, FollowerFollowCasesStepsItem,
    FollowerFollowCasesWithNoCursor, follower_follow_cases,
};
use xynolog::types::StoredEventResponse;
use xynolog_core::streams::{StreamKind, StreamName};
use xynolog_service::follower::{
    Cursors, Failure, Follower, Projection, Record, RecordUnread, Unfinished, WithNoCursor, log_of,
};

#[path = "support/directory.rs"]
mod directory;
#[path = "support/record.rs"]
mod record;
use directory::directory;
use record::stored;

fn table() -> FollowerFollowCases {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let table = follower_follow_cases(&protocol).expect("the follow table is read as its type");
    assert!(
        !table.cases.is_empty(),
        "the follow table has no cases: a gate that runs nothing passes on silence"
    );
    table
}

fn sequence(stated: i64) -> u64 {
    u64::try_from(stated).expect("the table states no sequence below zero")
}

/// The events of the record, by the SDK's list of them.
fn recorded() -> BTreeSet<&'static str> {
    PERSISTED_EVENT_TYPES.iter().copied().collect()
}

/// A kind of log a case says a follower follows, as the follower names it.
fn followed(follows: FollowerFollowCasesBusRegistryKind) -> StreamKind {
    match follows {
        FollowerFollowCasesBusRegistryKind::Resource => StreamKind::Resource,
        FollowerFollowCasesBusRegistryKind::Vocabulary => StreamKind::Vocabulary,
        FollowerFollowCasesBusRegistryKind::Principal => StreamKind::Principal,
        FollowerFollowCasesBusRegistryKind::Conversation => StreamKind::Conversation,
    }
}

/// The log a case names.
fn named(log: &str) -> StreamName {
    log.parse().expect("a case names a log by its name")
}

/// The cursors a case states.
fn cursors(stated: &BTreeMap<String, i64>) -> BTreeMap<StreamName, u64> {
    stated
        .iter()
        .map(|(log, at)| (named(log), sequence(*at)))
        .collect()
}

/// An event of `log`, which is in the log it is of.
fn event_of(log: &StreamName, sequence: u64, event_type: &str) -> StoredEventResponse {
    let event = stored(log, sequence, event_type);
    assert_eq!(log_of(&event).as_ref(), Ok(log), "{event_type}");
    event
}

/// The record a case states, read as a follower reads it: by position. A
/// `record` step adds to it.
struct Kept {
    logs: Mutex<BTreeMap<StreamName, Vec<StoredEventResponse>>>,
}

impl Kept {
    fn new(record: &BTreeMap<String, Vec<String>>) -> Kept {
        let logs = record
            .iter()
            .map(|(log, kinds)| {
                let log = named(log);
                let events = (1..)
                    .zip(kinds)
                    .map(|(at, kind)| event_of(&log, at, kind))
                    .collect();
                (log, events)
            })
            .collect();
        Kept {
            logs: Mutex::new(logs),
        }
    }

    fn add(&self, log: &str, event_type: &str) {
        let mut logs = self.logs.lock().expect("the record");
        let log = named(log);
        let events = logs.entry(log.clone()).or_default();
        let next = events.len() as u64 + 1;
        events.push(event_of(&log, next, event_type));
    }

    fn event(&self, log: &str, sequence: u64) -> StoredEventResponse {
        let logs = self.logs.lock().expect("the record");
        logs[&named(log)][(sequence - 1) as usize].clone()
    }
}

impl Record for Kept {
    async fn logs(&self) -> Result<BTreeMap<StreamName, u64>, RecordUnread> {
        let logs = self.logs.lock().expect("the record");
        Ok(logs
            .iter()
            .map(|(log, events)| (log.clone(), events.len() as u64))
            .collect())
    }

    async fn after(
        &self,
        log: &StreamName,
        sequence: u64,
    ) -> Result<Vec<StoredEventResponse>, RecordUnread> {
        let logs = self.logs.lock().expect("the record");
        Ok(logs[log][sequence as usize..].to_vec())
    }
}

/// What the fold a case states has done.
#[derive(Default)]
struct Projected {
    taken: BTreeMap<StreamName, Vec<(u64, FollowerFollowCasesHow)>>,
    started_own_way: BTreeSet<StreamName>,
    forgotten: Vec<StreamName>,
    /// For each event whose taking fails, how many more of its takings fail.
    failing: BTreeMap<(StreamName, u64), i64>,
}

/// The fold a case states: what it takes of each log, the events it refuses
/// as recorded, and the takings that fail.
struct Projector {
    uses: BTreeSet<String>,
    refuses: BTreeSet<(StreamName, u64)>,
    projected: Mutex<Projected>,
}

impl Projector {
    fn new(fold: &FollowerFollowCasesFold) -> Projector {
        Projector {
            uses: fold.uses.iter().cloned().collect(),
            refuses: fold
                .refuses
                .iter()
                .map(|place| (named(&place.log), sequence(place.sequence)))
                .collect(),
            projected: Mutex::new(Projected {
                failing: fold
                    .fails
                    .iter()
                    .map(|failing| {
                        (
                            (named(&failing.log), sequence(failing.sequence)),
                            failing.times,
                        )
                    })
                    .collect(),
                ..Projected::default()
            }),
        }
    }
}

impl Projection for Projector {
    /// Take a run an event at a time, and answer how many it refused. A
    /// taking that fails stops the run where it is.
    async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let mut projected = self.projected.lock().expect("the projection");
        let mut refused = 0;
        for (taken, event) in run.iter().enumerate() {
            let log = log_of(event).expect("an event of a log");
            let place = (log, event.metadata.sequence_number);
            if let Some(times) = projected
                .failing
                .get_mut(&place)
                .filter(|times| **times > 0)
            {
                *times -= 1;
                let cause: Failure = format!("the store did not answer for {place:?}").into();
                return Err(Unfinished {
                    taken,
                    refused,
                    cause,
                });
            }
            let how = if self.refuses.contains(&place) {
                FollowerFollowCasesHow::Refused
            } else if self.uses.contains(&event.r#type) {
                FollowerFollowCasesHow::Applied
            } else {
                FollowerFollowCasesHow::Nothing
            };
            refused += u64::from(how == FollowerFollowCasesHow::Refused);
            projected
                .taken
                .entry(place.0)
                .or_default()
                .push((place.1, how));
        }
        Ok(refused)
    }

    async fn forget(&self, log: &StreamName) -> Result<(), Failure> {
        let mut projected = self.projected.lock().expect("the projection");
        projected.forgotten.push(log.clone());
        Ok(())
    }
}

/// What a follower did in `case` that the table does not say it does.
async fn differences(case: &FollowerFollowCasesCasesItem) -> Vec<String> {
    let path = directory().join("cursors.json");
    Cursors::new(path.clone())
        .keep(&cursors(&case.cursors))
        .expect("the cursors a case starts with are written");

    let kept = Arc::new(Kept::new(&case.record));
    let projector = Arc::new(Projector::new(&case.fold));
    let with_no_cursor = match case.with_no_cursor {
        FollowerFollowCasesWithNoCursor::FromTheFirst => WithNoCursor::FromTheFirst,
        FollowerFollowCasesWithNoCursor::OwnStart => {
            let projector = projector.clone();
            WithNoCursor::OwnStart(Box::new(move |logs| {
                let projector = projector.clone();
                async move {
                    let mut projected = projector.projected.lock().expect("the projection");
                    projected.started_own_way.extend(logs);
                    Ok::<(), Failure>(())
                }
                .boxed()
            }))
        }
    };
    let follower = Follower::new(
        kept.clone(),
        projector.clone(),
        case.follows.iter().copied().map(followed).collect(),
        with_no_cursor,
        Cursors::new(path.clone()),
    );
    for step in &case.steps {
        match step {
            FollowerFollowCasesStepsItem::Start(_) => follower.start(),
            FollowerFollowCasesStepsItem::Deliver(delivered) => {
                let place = &delivered.deliver;
                follower.delivered(kept.event(&place.log, sequence(place.sequence)));
            }
            FollowerFollowCasesStepsItem::Record(added) => {
                kept.add(&added.record.log, &added.record.r#type);
            }
            FollowerFollowCasesStepsItem::Drop(_) => follower.dropped(),
            FollowerFollowCasesStepsItem::Reopen(_) => follower.reopened(),
        }
        follower.settled().await;
    }

    let mut differences = Vec::new();
    let mut differ = |what: &str, did: String, said: String| {
        if did != said {
            differences.push(format!("{what}: {did}, where the table says {said}"));
        }
    };
    let said_taken: BTreeMap<StreamName, Vec<(u64, FollowerFollowCasesHow)>> = case
        .taken
        .iter()
        .map(|(log, taken)| {
            let taken = taken
                .iter()
                .map(|taking| (sequence(taking.sequence), taking.how))
                .collect();
            (named(log), taken)
        })
        .collect();
    let said_refused = said_taken
        .values()
        .flatten()
        .filter(|(_, how)| *how == FollowerFollowCasesHow::Refused)
        .count() as u64;
    {
        let projected = projector.projected.lock().expect("the projection");
        differ(
            "taken",
            format!("{:?}", projected.taken),
            format!("{said_taken:?}"),
        );
        let started_own_way: BTreeSet<StreamName> =
            case.started_own_way.iter().map(|log| named(log)).collect();
        differ(
            "started its own way",
            format!("{:?}", projected.started_own_way),
            format!("{started_own_way:?}"),
        );
        // No case rewinds the record, so no log is forgotten.
        differ(
            "forgotten",
            format!("{:?}", projected.forgotten),
            "[]".to_owned(),
        );
    }
    differ(
        "refused",
        follower.refused().to_string(),
        said_refused.to_string(),
    );
    let stopped: BTreeSet<StreamName> = case.stopped.iter().map(|log| named(log)).collect();
    differ(
        "stopped",
        format!("{:?}", follower.stopped()),
        format!("{stopped:?}"),
    );
    follower.aclose().await;
    // The cursors are on disk: a follower made again after a restart starts from them.
    differ(
        "cursors kept",
        format!("{:?}", Cursors::new(path).held()),
        format!("{:?}", cursors(&case.cursors_after)),
    );
    differences
}

#[tokio::test]
async fn a_follower_takes_each_log_as_the_table_states() {
    let mut failed = Vec::new();
    for case in table().cases {
        for difference in differences(&case).await {
            failed.push(format!("{}: {difference}", case.why));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
fn every_type_the_table_names_is_an_event_of_the_record_and_every_log_and_place_one_its_record_has()
{
    let table = table();
    let recorded = recorded();
    let whys: BTreeSet<&str> = table.cases.iter().map(|case| case.why.as_str()).collect();
    assert_eq!(whys.len(), table.cases.len(), "two cases say the same why");
    for case in &table.cases {
        let why = &case.why;
        let mut held: BTreeMap<&str, u64> = case
            .record
            .iter()
            .map(|(log, kinds)| (log.as_str(), kinds.len() as u64))
            .collect();
        let mut named: BTreeSet<&str> = case
            .record
            .values()
            .flatten()
            .chain(&case.fold.uses)
            .map(String::as_str)
            .collect();
        for (log, at) in &case.cursors {
            let last = held.get(log.as_str());
            assert!(last.is_some(), "{why}: the record has no log {log}");
            assert!(last.is_some_and(|last| sequence(*at) <= *last), "{why}");
        }
        for step in &case.steps {
            match step {
                FollowerFollowCasesStepsItem::Record(added) => {
                    *held.entry(added.record.log.as_str()).or_default() += 1;
                    named.insert(added.record.r#type.as_str());
                }
                FollowerFollowCasesStepsItem::Deliver(delivered) => {
                    let place = &delivered.deliver;
                    let at = sequence(place.sequence);
                    assert!(
                        at >= 1 && held.get(place.log.as_str()).is_some_and(|last| at <= *last),
                        "{why}: {} {at} is delivered before it is recorded",
                        place.log
                    );
                }
                FollowerFollowCasesStepsItem::Start(_)
                | FollowerFollowCasesStepsItem::Drop(_)
                | FollowerFollowCasesStepsItem::Reopen(_) => {}
            }
        }
        let unrecorded: Vec<&&str> = named.difference(&recorded).collect();
        assert!(
            unrecorded.is_empty(),
            "{why}: {unrecorded:?} are no events of the record"
        );
        let places = case
            .fold
            .refuses
            .iter()
            .map(|place| (place.log.as_str(), place.sequence))
            .chain(
                case.fold
                    .fails
                    .iter()
                    .map(|failing| (failing.log.as_str(), failing.sequence)),
            )
            .chain(case.taken.iter().flat_map(|(log, taken)| {
                taken
                    .iter()
                    .map(move |taking| (log.as_str(), taking.sequence))
            }));
        for (log, at) in places {
            let at = sequence(at);
            assert!(
                at >= 1 && held.get(log).is_some_and(|last| at <= *last),
                "{why}: the record has no {log} {at}"
            );
        }
        for log in case
            .cursors_after
            .keys()
            .chain(&case.stopped)
            .chain(&case.started_own_way)
        {
            assert!(
                held.contains_key(log.as_str()),
                "{why}: the record has no log {log}"
            );
        }
    }
}
