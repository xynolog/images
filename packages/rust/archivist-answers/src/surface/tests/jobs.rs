//! What the log tells of a job when it is asked, what an end says was made, and
//! what is written as an attempt ends; and the engines a knowledge base names.

use super::anchored_text::{add, answer};
use super::unread::{annotation, asked};
use super::{
    Kb, PERSON, PICTURE, STROKES, Went, as_far_as_it_goes, by_hand, go_on, multipart, object,
    upload,
};
use crate::jobs::testing::{append_after, appended, ending, over, stands, taken};
use crate::surface::{Sent, added, recorded};
use crate::{bus, content::checksum};
use axum::http::StatusCode;
use serde_json::{Value, json};
use std::pin::{Pin, pin};
use xynolog::channels::{
    BrowseEnginesRequested, BrowseEventsRequested, Channel, JobAppend, MarkCommit, MarkDelete,
    YieldCreate,
};
use xynolog::service_texts::{
    archivist_layout_event_file_name, archivist_layout_files_anchored_text_path,
    archivist_messages_http_representation_text_attempt_not_open as text_attempt_not_open,
    archivist_messages_http_representation_text_not_the_holder as text_not_the_holder,
    archivist_messages_refusals_attempt_not_open as attempt_not_open,
    archivist_messages_refusals_not_the_holder as not_the_holder,
};
use xynolog::types::{JobId, UserId};
use xynolog_archivist_record::shard::shard_path;
use xynolog_core::ids::resource_of_job;
use xynolog_core::streams::StreamName;

const WORKER: &str = "did:web:kb.example:agents:xynolog-worker";
const ANOTHER: &str = "did:web:kb.example:users:bea%40kb.example";
const JOB: &str = "job-1";
const SHOWN: &str = "file://a.png";
const MADE: &str = "file://made.png";

/// `fields` of an upload, and the attempt at `JOB` it is for.
fn for_the_job<'a>(fields: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    [fields, &[("jobId", JOB), ("attempt", "1")]].concat()
}

/// An upload, or one more file of a resource, that `WORKER` brings.
fn brought(sent: Sent) -> Sent {
    Sent {
        principal: WORKER.to_owned(),
        ..sent
    }
}

/// The bytes of an anchored text.
fn text() -> Vec<u8> {
    super::anchored_text::saying("Hello")
}

/// `WORKER` marks `resource` with `ids`, for `JOB`: whether it was taken.
async fn marked(kb: &Kb, resource: &str, ids: &[&str]) -> bool {
    let annotations: Vec<Value> = ids.iter().map(|id| annotation(id, resource)).collect();
    let batch = json!({
        "_userId": WORKER,
        "resourceId": resource,
        "jobId": JOB,
        "attempt": 1,
        "annotations": annotations,
    });
    asked(kb, MarkCommit::NAME, batch).await.is_ok()
}

/// `WORKER` brings the resource that `JOB`, which is on `source`, makes: whether
/// it was taken.
async fn made(kb: &Kb, source: &str) -> bool {
    let fields = [
        ("storageUri", MADE),
        ("format", "image/png"),
        ("sourceResourceId", source),
    ];
    let sent = brought(upload("made", &for_the_job(&fields), STROKES, &[]));
    recorded(&kb.archivist, sent).await.status().is_success()
}

/// `WORKER` brings the anchored text of `resource`, for `JOB`: whether it was
/// taken.
async fn read(kb: &Kb, resource: &str) -> bool {
    let (content, text) = (checksum(PICTURE), text());
    let fields = super::anchored_text::of(&content, &[]);
    let sent = brought(Sent {
        principal: WORKER.to_owned(),
        key: "a text".to_owned(),
        request: multipart(&for_the_job(&fields), &[("file", &text)]),
    });
    added(&kb.archivist, resource, sent)
        .await
        .status()
        .is_success()
}

/// What each job does, and what it has made once it has made something.
fn jobs() -> [(Value, Value); 3] {
    [
        (json!({ "jobType": "mark" }), json!({ "annotations": 2 })),
        (
            json!({ "jobType": "yield", "yields": "resource" }),
            json!({
                "resourceId": resource_of_job(&JOB.parse().expect("an id")),
                "resourceName": "made",
            }),
        ),
        (
            json!({ "jobType": "yield", "yields": "anchored-text" }),
            json!({ "anchoredText": checksum(&text()) }),
        ),
    ]
}

/// `WORKER` does what the job that `does` this is for: whether it was taken.
async fn done(kb: &Kb, resource: &str, does: &Value) -> bool {
    match does["yields"].as_str() {
        None => marked(kb, resource, &["ann-1", "ann-2"]).await,
        Some("resource") => made(kb, resource).await,
        Some(_) => read(kb, resource).await,
    }
}

/// The dispatcher's word of what was made counts for nothing, and one that it does
/// not have is there.
#[test]
fn an_end_says_what_the_log_has_that_the_job_made() {
    for kind in ["job:completed", "job:failed", "job:cancelled"] {
        for (does, makes) in jobs() {
            for said in [None, Some(json!({ "annotations": 99 }))] {
                by_hand(async {
                    let what = format!("{kind}, {does}, {said:?}");
                    let kb = Kb::new();
                    let resource = kb.shown_as("application/pdf", SHOWN, PICTURE).await;
                    taken(&kb.archivist, &resource, JOB, WORKER, does.clone()).await;
                    assert!(done(&kb, &resource, &does).await, "{what}");

                    let before = stands(&kb.archivist, &resource, JOB).await;
                    assert_eq!(before["made"], makes, "{what}");
                    let mut end = ending(&before, kind);
                    if let Some(said) = said {
                        end["made"] = said;
                    }
                    let after = appended(&kb.archivist, &resource, JOB, kind, end).await;
                    assert_eq!(after["made"], makes, "{what}");
                    let events = kb.events_of(&resource);
                    let last = events.last().expect("it has events");
                    assert_eq!(last["type"], kind, "{what}");
                    assert_eq!(last["payload"]["made"], makes, "{what}");
                });
            }
        }
    }
}

#[test]
fn what_somebody_removed_of_what_a_job_marked_is_not_counted_as_made() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource(SHOWN, PICTURE).await;
        let does = json!({ "jobType": "mark" });
        taken(&kb.archivist, &resource, JOB, WORKER, does).await;
        assert!(marked(&kb, &resource, &["ann-1", "ann-2"]).await);
        let removed = json!({
            "_userId": PERSON,
            "resourceId": resource,
            "annotationId": "ann-1",
        });
        let removed = bus::handle(&kb.archivist, MarkDelete::NAME, &object(removed)).await;
        removed.expect("it is answered");
        let ended = over(&kb.archivist, &resource, JOB, "job:completed").await;
        assert_eq!(ended["made"], json!({ "annotations": 1 }));
    });
}

/// It says how many of the job's events it knows of. When there are others, it is
/// told of them, and nothing is written.
#[test]
fn an_event_is_appended_where_the_dispatcher_knows_of_all_that_were() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource(SHOWN, PICTURE).await;
        let none = json!({ "count": 0, "events": [] });
        assert_eq!(stands(&kb.archivist, &resource, JOB).await, none);

        let does = json!({ "jobType": "yield", "yields": "resource" });
        taken(&kb.archivist, &resource, JOB, WORKER, does).await;
        let assigned = stands(&kb.archivist, &resource, JOB).await;
        assert!(made(&kb, &resource).await);
        let events = kb.events_of(&resource);
        let ending =
            json!({ "type": "job:released", "payload": ending(&assigned, "job:released") });
        for after in [0, 1, 3] {
            let ending = Some(ending.clone());
            let answer = append_after(&kb.archivist, &resource, JOB, after, ending).await;
            assert_eq!(answer["count"], json!(2), "after {after}");
            assert_eq!(answer["events"], assigned["events"], "after {after}");
            assert_eq!(kb.events_of(&resource), events, "after {after}");
        }
        let answer = append_after(&kb.archivist, &resource, JOB, 2, Some(ending)).await;
        assert_eq!(answer["count"], json!(3));
        let events = kb.events_of(&resource);
        let last = events.last().expect("it has events");
        assert_eq!(last["type"], "job:released");
        assert_eq!(last["payload"].get("made"), None);
        assert_eq!(answer["events"][1]["payload"], last["payload"]);
    });
}

#[test]
fn a_job_on_a_resource_that_is_not_held_is_not_found() {
    by_hand(async {
        let kb = Kb::new();
        for resource in ["none", "__system__"] {
            let command = json!({
                "_userId": WORKER,
                "resourceId": resource,
                "jobId": JOB,
                "after": 0,
            });
            let refused = asked(&kb, JobAppend::NAME, command).await;
            let refused = refused.expect_err("a refusal");
            assert_eq!(refused["code"], "not-found", "{resource}");
            assert_eq!(refused["message"], "Resource not found", "{resource}");
        }
    });
}

/// `work` is gone on with until it has begun `steps` file operations: whether it
/// is over by then.
async fn is_over_in<T>(steps: usize, mut work: Pin<&mut impl Future<Output = T>>) -> bool {
    for _ in 0..steps {
        if let Went::Done(_) = go_on(work.as_mut()).await {
            return true;
        }
    }
    false
}

/// Whichever of its file operations it has come to when the attempt ends, what is
/// written for it is in the log by then or never, and a file that is not in the
/// record is not left in the working tree.
#[test]
fn what_is_written_for_an_attempt_is_recorded_before_its_end_or_not_at_all() {
    for (does, makes) in jobs() {
        for next in [None, Some(WORKER), Some(ANOTHER)] {
            let what = format!("{does}, then {next:?}");
            let (mut taken_in, mut left_out) = (0, 0);
            for steps in 0.. {
                let mut is_over = false;
                by_hand(async {
                    let kb = Kb::new();
                    let resource = kb.shown_as("application/pdf", SHOWN, PICTURE).await;
                    taken(&kb.archivist, &resource, JOB, WORKER, does.clone()).await;
                    let mut work = pin!(done(&kb, &resource, &does));
                    if is_over_in(steps, work.as_mut()).await {
                        is_over = true;
                        return;
                    }
                    let ended = over(&kb.archivist, &resource, JOB, "job:failed").await;
                    if let Some(next) = next {
                        taken(&kb.archivist, &resource, JOB, next, does.clone()).await;
                    }
                    let before = kb.events_of(&resource);
                    let was_taken = as_far_as_it_goes(work).await;
                    let was_taken = was_taken.expect("it waits for nobody");

                    let stands = stands(&kb.archivist, &resource, JOB).await;
                    assert_eq!(stands["made"], ended["made"], "{what}, {steps}");
                    assert_eq!(kb.events_of(&resource), before, "{what}, {steps}");
                    assert_eq!(was_taken, ended["made"] == makes, "{what}, {steps}");
                    assert_eq!(kb.lost(), [""; 0], "{what}, {steps}");
                    let shard = shard_path(&resource);
                    let text = archivist_layout_files_anchored_text_path(
                        &shard,
                        &resource,
                        &checksum(PICTURE),
                    );
                    for place in [MADE, &format!("file://{text}")] {
                        let is_there = kb.path(place).exists();
                        assert!(was_taken || !is_there, "{what}, {steps}: {place}");
                    }
                    match was_taken {
                        true => taken_in += 1,
                        false => left_out += 1,
                    }
                });
                if is_over {
                    break;
                }
            }
            assert!(left_out > 0, "{what}: {taken_in} taken in");
        }
    }
}

/// The job that a log of Xynolog 26.12 tells of.
const OF_26_12: &str = "job-of-26-12";

/// What Xynolog 26.12 recorded of `OF_26_12`, which was on `resource`: that
/// `WORKER` took it, first.
fn of_26_12(resource: &str) -> Vec<(String, Value)> {
    let recorded = |kind: &str, mut payload: Value| {
        payload["jobId"] = json!(OF_26_12);
        payload["jobType"] = json!("mark");
        (kind.to_owned(), payload)
    };
    vec![
        recorded(
            "job:assigned",
            json!({ "resourceId": resource, "holder": WORKER, "requester": PERSON }),
        ),
        recorded("job:started", json!({ "attempt": 1 })),
        recorded(
            "job:failed",
            json!({ "error": "no model", "willRetry": true }),
        ),
        recorded("job:completed", json!({ "attempt": 2, "foundCount": 2 })),
        recorded("job:cancelled", json!({ "requester": PERSON })),
    ]
}

/// The log of `resource` goes on with `lines`, and the Archivist starts again.
fn goes_on(kb: &mut Kb, resource: &str, lines: &[(String, Value)]) {
    let first = kb.events_of(resource).len() + 1;
    let stream = StreamName::Resource(resource.parse().expect("it is a resource's id"));
    let log = kb.archivist.record().log.stream_dir(&stream);
    let log = log.join(archivist_layout_event_file_name(1));
    let mut held = std::fs::read_to_string(&log).expect("it is read");
    for (at, (kind, payload)) in lines.iter().enumerate() {
        let line = json!({
            "type": kind,
            "resourceId": resource,
            "userId": "did:web:kb.example:agents:xynolog-dispatcher",
            "version": 1,
            "payload": payload,
            "id": uuid::Uuid::new_v4().to_string(),
            "timestamp": "2026-12-20T00:00:00.000Z",
            "metadata": { "sequenceNumber": first + at },
        });
        held.push_str(&format!("{line}\n"));
    }
    std::fs::write(&log, held).expect("it is written");
    kb.restart();
}

/// Its lines of jobs are read as they stand, and say nothing of a job asked for
/// since.
#[test]
fn a_log_with_the_job_events_of_xynolog_26_12_is_read_and_another_job_is_done() {
    by_hand(async {
        let mut kb = Kb::new();
        let resource = kb.resource(SHOWN, PICTURE).await;
        let before = kb.events_of(&resource);
        let lines = of_26_12(&resource);
        goes_on(&mut kb, &resource, &lines);

        let history = asked(
            &kb,
            BrowseEventsRequested::NAME,
            json!({ "resourceId": resource }),
        );
        let history = history.await.expect("it is answered");
        let history = history["response"]["events"].as_array().expect("a list");
        let told: Vec<(String, Value)> = history[before.len()..]
            .iter()
            .map(|event| {
                let kind = event["type"].as_str().expect("an event has a type");
                (kind.to_owned(), event["payload"].clone())
            })
            .collect();
        assert_eq!(told, lines);

        let does = json!({ "jobType": "mark" });
        assert_eq!(taken(&kb.archivist, &resource, JOB, WORKER, does).await, 1);
        assert!(marked(&kb, &resource, &["ann-1", "ann-2"]).await);
        let ended = over(&kb.archivist, &resource, JOB, "job:completed").await;
        assert_eq!(ended["made"], json!({ "annotations": 2 }));
    });
}

/// It counted no attempts, so no write can name one of a job of then, be it over
/// or not. Whoever tries is told so, as of any attempt that is not open.
#[test]
fn a_write_for_a_job_of_xynolog_26_12_is_refused_as_for_an_attempt_that_is_not_open() {
    by_hand(async {
        let id: JobId = OF_26_12.parse().expect("an id");
        let holder: UserId = WORKER.parse().expect("a user's id");
        for told in [1, 5] {
            let mut kb = Kb::new();
            let resource = kb.resource(SHOWN, PICTURE).await;
            let lines = of_26_12(&resource);
            goes_on(&mut kb, &resource, &lines[..told]);
            let before = kb.events_of(&resource);
            for sender in [WORKER, ANOTHER] {
                let refused = |channel: &str| match sender {
                    WORKER => attempt_not_open(channel, "1", &id),
                    _ => not_the_holder(channel, &id, &holder, sender),
                };
                let batch = json!({
                    "_userId": sender,
                    "resourceId": resource,
                    "jobId": OF_26_12,
                    "attempt": 1,
                    "annotations": [annotation("ann-1", &resource)],
                });
                let marked = asked(&kb, MarkCommit::NAME, batch).await;
                let why = marked.expect_err("it is refused");
                assert_eq!(why["message"], refused(MarkCommit::NAME));

                let not_held =
                    |why: String| (StatusCode::PRECONDITION_FAILED, json!({ "error": why }));
                let cites = [("jobId", OF_26_12), ("attempt", "1")];
                let fields = [
                    ("storageUri", MADE),
                    ("format", "image/png"),
                    ("sourceResourceId", &resource),
                ];
                let sent = Sent {
                    principal: sender.to_owned(),
                    ..upload("made", &[&fields[..], &cites].concat(), STROKES, &[])
                };
                let made = answer(recorded(&kb.archivist, sent).await).await;
                assert_eq!(made, not_held(refused(YieldCreate::NAME)));

                let content = checksum(PICTURE);
                let fields = super::anchored_text::of(&content, &cites);
                let read = add(&kb, sender, &resource, &fields, &text()).await;
                let why = match sender {
                    WORKER => text_attempt_not_open("1", &id),
                    _ => text_not_the_holder(&id, &holder, sender),
                };
                assert_eq!(read, not_held(why));
            }
            assert_eq!(kb.events_of(&resource), before);
        }
    });
}

#[test]
fn each_engine_is_named_once() {
    by_hand(async {
        let mut kb = Kb::new();
        let engine = |model: &str| json!({ "provider": "anthropic", "model": model });
        let engines = json!({
            "jobs": {
                "mark": { "tagging": engine("a-model") },
                "yield": { "resource": engine("a-model") },
            },
            "actors": { "gatherer": engine("another-model") },
        });
        kb.archivist.config.engines = serde_json::from_value(engines).expect("they are read");
        let answered = asked(&kb, BrowseEnginesRequested::NAME, json!({})).await;
        assert_eq!(
            answered.expect("it is answered")["response"]["engines"],
            json!([
                { "engine": engine("a-model") },
                { "engine": engine("another-model") },
            ])
        );
    });
}
