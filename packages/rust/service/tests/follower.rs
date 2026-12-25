//! The follower beyond its table: the stream it watches, a record that does
//! not answer, a log taken again, and the file of its cursors.
//!
//! How a follower takes each log is protocol/specs/src/follower/follow-cases.json's,
//! run by tests/follow_cases.rs. Here is what the table does not state: that
//! the stream's first opening starts it and each opening after a drop sweeps;
//! that a sweep the record does not answer is tried again; that a log the
//! record has gone behind is forgotten and taken again from its first event,
//! as one is on purpose; that an own start that fails is started again; that
//! the cursors' file names no log whose own start has not ended; and what
//! else that file holds.

use futures::FutureExt;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Notify, mpsc, watch};
use xynolog::types::{
    ConnectionState, FollowerFollowing, FollowerFollowingSweep, StoredEventResponse,
};
use xynolog_core::streams::{StreamKind, StreamName};
use xynolog_service::follower::{
    Cursors, Failure, Follower, Projection, Record, RecordUnread, Retaken, Unfinished,
    WithNoCursor, log_of,
};

#[path = "support/directory.rs"]
mod directory;
#[path = "support/logs.rs"]
mod logs;
#[path = "support/pass_time.rs"]
mod pass_time;
#[path = "support/record.rs"]
mod record;
#[path = "support/turns.rs"]
mod turns;
use directory::directory;
use logs::log_of_resource;
use pass_time::pass_time;
use record::stored;
use turns::turns;

/// A record of each log's events, by sequence. While `unanswered` it is not
/// there; every listing is counted.
struct Kept {
    logs: Mutex<BTreeMap<StreamName, Vec<StoredEventResponse>>>,
    unanswered: AtomicBool,
    listed: AtomicU64,
}

impl Kept {
    fn new(logs: &[(&str, u64)]) -> Arc<Kept> {
        let logs = logs
            .iter()
            .map(|&(log, last)| {
                let events = (1..=last).map(|at| marked(log, at)).collect();
                (log_of_resource(log), events)
            })
            .collect();
        Arc::new(Kept {
            logs: Mutex::new(logs),
            unanswered: AtomicBool::new(false),
            listed: AtomicU64::new(0),
        })
    }

    fn add(&self, log: &str) {
        let mut logs = self.logs.lock().expect("the record");
        let events = logs.entry(log_of_resource(log)).or_default();
        let next = events.len() as u64 + 1;
        events.push(marked(log, next));
    }

    fn answers(&self) -> Result<(), RecordUnread> {
        if self.unanswered.load(Ordering::SeqCst) {
            return Err(RecordUnread("nothing answers".to_owned()));
        }
        Ok(())
    }
}

fn marked(log: &str, sequence: u64) -> StoredEventResponse {
    stored(&log_of_resource(log), sequence, "mark:added")
}

impl Record for Kept {
    async fn logs(&self) -> Result<BTreeMap<StreamName, u64>, RecordUnread> {
        self.listed.fetch_add(1, Ordering::SeqCst);
        self.answers()?;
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
        self.answers()?;
        let logs = self.logs.lock().expect("the record");
        Ok(logs[log][sequence as usize..].to_vec())
    }
}

/// What a follower is followed for: each event taken, by log, and each log
/// forgotten.
#[derive(Default)]
struct Projected {
    taken: BTreeMap<StreamName, Vec<u64>>,
    forgotten: Vec<StreamName>,
    failing: BTreeSet<(StreamName, u64)>,
}

#[derive(Default)]
struct Projector {
    projected: Mutex<Projected>,
    holding: Mutex<Option<Arc<Notify>>>,
}

impl Projector {
    /// Have the next taking wait until what is answered is notified.
    fn hold_the_next_taking(&self) -> Arc<Notify> {
        let let_go = Arc::new(Notify::new());
        *self.holding.lock().expect("holding") = Some(let_go.clone());
        let_go
    }

    fn taken(&self) -> BTreeMap<StreamName, Vec<u64>> {
        self.projected.lock().expect("the projection").taken.clone()
    }

    fn forgotten(&self) -> Vec<StreamName> {
        self.projected
            .lock()
            .expect("the projection")
            .forgotten
            .clone()
    }
}

impl Projection for Projector {
    async fn take(&self, run: &[StoredEventResponse]) -> Result<u64, Unfinished> {
        let held = self.holding.lock().expect("holding").take();
        if let Some(let_go) = held {
            let_go.notified().await;
        }
        let mut projected = self.projected.lock().expect("the projection");
        for (taken, event) in run.iter().enumerate() {
            let log = log_of(event).expect("an event of a log");
            let place = (log, event.metadata.sequence_number);
            if projected.failing.contains(&place) {
                let cause: Failure = format!("the store did not answer for {place:?}").into();
                return Err(Unfinished {
                    taken,
                    refused: 0,
                    cause,
                });
            }
            projected.taken.entry(place.0).or_default().push(place.1);
        }
        Ok(0)
    }

    async fn forget(&self, log: &StreamName) -> Result<(), Failure> {
        let mut projected = self.projected.lock().expect("the projection");
        projected.forgotten.push(log.clone());
        Ok(())
    }
}

/// An own start that ends when a test says, and as it says.
struct Started {
    begun: Mutex<Vec<BTreeSet<StreamName>>>,
    ends: mpsc::UnboundedSender<Result<(), Failure>>,
    ending: tokio::sync::Mutex<mpsc::UnboundedReceiver<Result<(), Failure>>>,
}

impl Started {
    fn new() -> Arc<Started> {
        let (ends, ending) = mpsc::unbounded_channel();
        Arc::new(Started {
            begun: Mutex::default(),
            ends,
            ending: tokio::sync::Mutex::new(ending),
        })
    }

    fn own(self: &Arc<Self>) -> WithNoCursor {
        let started = self.clone();
        WithNoCursor::OwnStart(Box::new(move |logs| {
            let started = started.clone();
            async move {
                started.begun.lock().expect("begun").push(logs);
                let ended = started.ending.lock().await.recv().await;
                ended.expect("the test holds what says how it ends")
            }
            .boxed()
        }))
    }

    /// The logs each start was begun of, in order.
    fn begun(&self) -> Vec<BTreeSet<StreamName>> {
        self.begun.lock().expect("begun").clone()
    }

    fn end(&self, how: Result<(), Failure>) {
        self.ends.send(how).expect("the starts are there");
    }
}

fn following(
    record: &Arc<Kept>,
    projector: &Arc<Projector>,
    cursors: PathBuf,
    with_no_cursor: WithNoCursor,
) -> Follower<Kept, Projector> {
    Follower::new(
        record.clone(),
        projector.clone(),
        BTreeSet::from([StreamKind::Resource]),
        with_no_cursor,
        Cursors::new(cursors),
    )
}

fn taken(logs: &[(&str, &[u64])]) -> BTreeMap<StreamName, Vec<u64>> {
    logs.iter()
        .map(|(log, taken)| (log_of_resource(log), taken.to_vec()))
        .collect()
}

#[tokio::test]
async fn the_stream_s_first_opening_starts_it_and_each_opening_after_a_drop_sweeps() {
    let (record, projector) = (Kept::new(&[("res-1", 1)]), Arc::new(Projector::default()));
    let follower = Arc::new(following(
        &record,
        &projector,
        directory().join("cursors.json"),
        WithNoCursor::FromTheFirst,
    ));
    let (states, watched) = watch::channel(ConnectionState::Connecting);
    let watching = tokio::spawn({
        let follower = follower.clone();
        async move { follower.watch(watched).await }
    });
    turns().await;
    assert_eq!(record.listed.load(Ordering::SeqCst), 0);

    states.send_replace(ConnectionState::Open);
    turns().await;
    follower.settled().await;
    assert_eq!(projector.taken(), taken(&[("res-1", &[1])]));

    states.send_replace(ConnectionState::Reconnecting);
    turns().await;
    record.add("res-1");
    states.send_replace(ConnectionState::Open);
    turns().await;
    follower.settled().await;
    assert_eq!(projector.taken(), taken(&[("res-1", &[1, 2])]));
    assert_eq!(
        follower.said(),
        FollowerFollowing {
            sweep: FollowerFollowingSweep::Done,
            stopped: 0,
            refused: 0,
            stream_drops: 1
        }
    );

    states.send_replace(ConnectionState::Closed);
    turns().await;
    assert!(watching.is_finished());
    follower.aclose().await;
}

#[tokio::test(start_paused = true)]
async fn a_sweep_the_record_does_not_answer_is_tried_again() {
    let (record, projector) = (Kept::new(&[("res-1", 2)]), Arc::new(Projector::default()));
    record.unanswered.store(true, Ordering::SeqCst);
    let follower = following(
        &record,
        &projector,
        directory().join("cursors.json"),
        WithNoCursor::FromTheFirst,
    );
    follower.start();
    turns().await;
    assert_eq!(follower.said().sweep, FollowerFollowingSweep::Due);
    assert_eq!(projector.taken(), BTreeMap::new());

    record.unanswered.store(false, Ordering::SeqCst);
    pass_time(Duration::from_secs(2), Duration::from_millis(500)).await;
    follower.settled().await;
    assert_eq!(projector.taken(), taken(&[("res-1", &[1, 2])]));
    assert_eq!(follower.said().sweep, FollowerFollowingSweep::Done);
    follower.aclose().await;
}

#[tokio::test]
async fn a_log_the_record_has_gone_behind_is_forgotten_and_taken_again_from_its_first_event() {
    let path = directory().join("cursors.json");
    Cursors::new(path.clone())
        .keep(&BTreeMap::from([(log_of_resource("res-1"), 5)]))
        .expect("the cursors are written");
    let (record, projector) = (Kept::new(&[("res-1", 2)]), Arc::new(Projector::default()));
    let follower = following(
        &record,
        &projector,
        path.clone(),
        WithNoCursor::FromTheFirst,
    );
    follower.start();
    follower.settled().await;
    assert_eq!(projector.forgotten(), [log_of_resource("res-1")]);
    assert_eq!(projector.taken(), taken(&[("res-1", &[1, 2])]));
    follower.aclose().await;
    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-1"), 2)])
    );
}

#[tokio::test]
async fn a_log_is_taken_again_on_purpose_and_says_whether_it_reached_its_end() {
    let (record, projector) = (
        Kept::new(&[("res-1", 3), ("res-2", 1)]),
        Arc::new(Projector::default()),
    );
    let follower = following(
        &record,
        &projector,
        directory().join("cursors.json"),
        WithNoCursor::FromTheFirst,
    );
    follower.start();
    follower.settled().await;

    let again = follower
        .again(&log_of_resource("res-1"))
        .await
        .expect("res-1 is taken again");
    assert_eq!(
        again,
        Retaken {
            taken: 3,
            stopped: false
        }
    );
    assert_eq!(projector.forgotten(), [log_of_resource("res-1")]);
    assert_eq!(
        projector.taken(),
        taken(&[("res-1", &[1, 2, 3, 1, 2, 3]), ("res-2", &[1])])
    );

    projector
        .projected
        .lock()
        .expect("the projection")
        .failing
        .insert((log_of_resource("res-1"), 2));
    let stopped = follower
        .again(&log_of_resource("res-1"))
        .await
        .expect("res-1 is taken again");
    assert_eq!(
        stopped,
        Retaken {
            taken: 1,
            stopped: true
        }
    );
    assert_eq!(
        follower.stopped(),
        BTreeSet::from([log_of_resource("res-1")])
    );

    projector
        .projected
        .lock()
        .expect("the projection")
        .failing
        .clear();
    let cleared = Arc::new(Mutex::new(Vec::new()));
    let clear = {
        let cleared = cleared.clone();
        async move {
            cleared.lock().expect("cleared").push("everything");
            Ok::<(), Failure>(())
        }
    };
    let everything = follower
        .again_all(clear)
        .await
        .expect("every log is taken again");
    assert_eq!(*cleared.lock().expect("cleared"), ["everything"]);
    assert_eq!(
        everything,
        Retaken {
            taken: 4,
            stopped: false
        }
    );
    assert_eq!(follower.stopped(), BTreeSet::new());
    follower.aclose().await;
}

#[tokio::test]
async fn work_done_in_a_log_s_turn_answers_what_it_answers() {
    let follower = following(
        &Kept::new(&[]),
        &Arc::new(Projector::default()),
        directory().join("cursors.json"),
        WithNoCursor::FromTheFirst,
    );
    assert_eq!(
        follower
            .in_turn(&log_of_resource("res-1"), async { 7 })
            .await,
        Ok(7)
    );
    follower.aclose().await;
}

#[tokio::test(start_paused = true)]
async fn an_own_start_that_fails_is_started_again_by_the_next_sweep() {
    let (record, projector) = (Kept::new(&[("res-1", 2)]), Arc::new(Projector::default()));
    let path = directory().join("cursors.json");
    let started = Arc::new(Mutex::new(Vec::new()));
    let start = {
        let started = started.clone();
        WithNoCursor::OwnStart(Box::new(move |logs| {
            let started = started.clone();
            async move {
                let mut started = started.lock().expect("started");
                started.push(logs);
                if started.len() == 1 {
                    return Err::<(), Failure>("the index did not answer".into());
                }
                Ok(())
            }
            .boxed()
        }))
    };
    let follower = following(&record, &projector, path.clone(), start);
    follower.start();
    turns().await;
    assert_eq!(follower.said().sweep, FollowerFollowingSweep::Due);

    pass_time(Duration::from_secs(2), Duration::from_millis(500)).await;
    follower.settled().await;
    let res_1 = BTreeSet::from([log_of_resource("res-1")]);
    assert_eq!(
        *started.lock().expect("started"),
        [res_1.clone(), res_1.clone()]
    );
    // Started its own way each time, and followed from the log's last event as
    // it was: nothing of it was taken.
    assert_eq!(projector.taken(), BTreeMap::new());
    assert_eq!(follower.said().sweep, FollowerFollowingSweep::Done);
    follower.aclose().await;
    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-1"), 2)])
    );
}

/// A follower of `res-1`, which no cursor names and whose own start is under
/// way, and of `res-2`, whose cursor is one behind the record; and the path
/// of its cursors.
async fn starting_res_1(started: &Arc<Started>) -> (Follower<Kept, Projector>, PathBuf) {
    let path = directory().join("cursors.json");
    Cursors::new(path.clone())
        .keep(&BTreeMap::from([(log_of_resource("res-2"), 1)]))
        .expect("the cursors are written");
    let follower = following(
        &Kept::new(&[("res-1", 2), ("res-2", 2)]),
        &Arc::new(Projector::default()),
        path.clone(),
        started.own(),
    );
    follower.start();
    turns().await;
    assert_eq!(
        started.begun(),
        [BTreeSet::from([log_of_resource("res-1")])]
    );
    (follower, path)
}

#[tokio::test(start_paused = true)]
async fn the_cursors_written_while_an_own_start_is_under_way_do_not_name_its_log() {
    let started = Started::new();
    let (follower, path) = starting_res_1(&started).await;

    // They are written every five seconds.
    tokio::time::sleep(Duration::from_secs(6)).await;

    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-2"), 2)])
    );
    follower.aclose().await;
}

#[tokio::test]
async fn the_cursors_written_at_a_close_do_not_name_a_log_whose_own_start_was_under_way() {
    let started = Started::new();
    let (follower, path) = starting_res_1(&started).await;

    follower.aclose().await;

    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-2"), 2)])
    );
}

#[tokio::test(start_paused = true)]
async fn a_log_is_followed_from_its_last_event_while_its_own_start_is_under_way_and_its_cursor_kept_once_that_has_ended()
 {
    let (record, projector) = (Kept::new(&[("res-1", 2)]), Arc::new(Projector::default()));
    let path = directory().join("cursors.json");
    let started = Started::new();
    let follower = following(&record, &projector, path.clone(), started.own());
    follower.start();
    turns().await;

    record.add("res-1");
    follower.delivered(marked("res-1", 3));
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(projector.taken(), taken(&[("res-1", &[3])]));
    assert_eq!(Cursors::new(path.clone()).held(), BTreeMap::new());

    started.end(Ok(()));
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-1"), 3)])
    );
    assert_eq!(projector.taken(), taken(&[("res-1", &[3])]));
    follower.aclose().await;
}

#[tokio::test(start_paused = true)]
async fn an_own_start_that_fails_while_an_event_of_its_log_is_being_taken_is_started_again() {
    let (record, projector) = (Kept::new(&[("res-1", 2)]), Arc::new(Projector::default()));
    let path = directory().join("cursors.json");
    let started = Started::new();
    let follower = following(&record, &projector, path.clone(), started.own());
    follower.start();
    turns().await;
    let let_go = projector.hold_the_next_taking();
    record.add("res-1");
    follower.delivered(marked("res-1", 3));
    turns().await;

    started.end(Err("the index did not answer".into()));
    turns().await;
    assert_eq!(follower.said().sweep, FollowerFollowingSweep::Due);
    let_go.notify_one();
    turns().await;
    assert_eq!(projector.taken(), taken(&[("res-1", &[3])]));

    pass_time(Duration::from_secs(2), Duration::from_millis(500)).await;
    let res_1 = BTreeSet::from([log_of_resource("res-1")]);
    assert_eq!(started.begun(), [res_1.clone(), res_1]);
    started.end(Ok(()));
    follower.settled().await;
    assert_eq!(projector.taken(), taken(&[("res-1", &[3])]));
    follower.aclose().await;
    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-1"), 3)])
    );
}

#[test]
fn the_cursors_file_holds_each_log_s_cursor_and_what_cannot_be_read_as_one_is_no_cursor() {
    let path = directory().join("state").join("cursors.json");
    let cursors = Cursors::new(path.clone());
    assert_eq!(cursors.held(), BTreeMap::new());
    let of_ada = "principals/did:web:example.org:users:ada%40example.org";
    let kept = ["resources/res-1", "vocabulary", of_ada]
        .map(|name| name.parse().expect("a log's name"))
        .into_iter()
        .zip(1..)
        .collect();
    cursors.keep(&kept).expect("the cursors are written");
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("the file")).expect("JSON");
    assert_eq!(
        written,
        serde_json::json!({"resources/res-1": 1, "vocabulary": 2, of_ada: 3})
    );
    assert_eq!(Cursors::new(path.clone()).held(), kept);

    for written in ["", "{", "[1, 2]", "\"text\"", "null"] {
        std::fs::write(&path, written).expect("the file is written");
        assert_eq!(
            Cursors::new(path.clone()).held(),
            BTreeMap::new(),
            "{written}"
        );
    }
    std::fs::write(
        &path,
        r#"{"resources/res-1": 3, "resources/res-2": "four", "resources/res-3": true, "resources/res-4": 2.5,
            "res-5": 5, "resources/": 6, "principals/ada": 7}"#,
    )
    .expect("the file is written");
    assert_eq!(
        Cursors::new(path).held(),
        BTreeMap::from([(log_of_resource("res-1"), 3)])
    );
}
