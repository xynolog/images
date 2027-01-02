//! A resource's anchored text: where it is put, what is recorded and answered of
//! it, what is sent again, and what is refused.

use super::super::{Attributed, Sent, added, recorded, said};
use super::unread::asked;
use super::{DRAWING, Kb, PDF, PERSON, PLACE, STROKES, by_hand, multipart, sent, upload};
use crate::archivist::representations;
use crate::content::checksum;
use crate::jobs::testing::{over, taken};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use xynolog::channels::{Channel, YieldUpdate};
use xynolog::service_texts::{
    archivist_layout_files_anchored_text_path,
    archivist_messages_http_representation_text_attempt_not_open as not_open,
    archivist_messages_http_representation_text_half_cited as half_cited,
    archivist_messages_http_representation_text_not_the_holder as not_the_holder,
    archivist_messages_http_representation_text_of_another_job as not_for_this,
    archivist_messages_http_representation_text_unassigned as unassigned,
};
use xynolog::types::{JobId, UserId};
use xynolog_archivist_record::Object;
use xynolog_archivist_record::shard::shard_path;
use xynolog_core::ids::resource_of_job;

const WORKER: &str = "did:web:kb.example:agents:xynolog-worker";
const ANOTHER: &str = "did:web:kb.example:users:bea%40kb.example";
const TEXT: &str = "application/vnd.xynolog.anchored-text+json";
const LETTER: &str = "file://letter.pdf";
const FIRST: &[u8] = b"%PDF-1.7 a letter";
const SECOND: &[u8] = b"%PDF-1.7 a letter, written again";
const READER: &str = r#"[{"name":"A reader","settings":{"dpi":300,"skew":0}}]"#;

/// The bytes of an anchored text that says `word`.
pub(super) fn saying(word: &str) -> Vec<u8> {
    let words = json!([[72, 30, 0, word.chars().count()]]);
    let said = json!({
        "text": word,
        "lines": [{ "p": 1, "y": 700, "h": 12, "words": words }],
        "method": "transcribed",
    });
    said.to_string().into_bytes()
}

/// What an upload says of the text of `content`, and `more`.
pub(super) fn of<'a>(content: &'a str, more: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let said = [
        ("format", TEXT),
        ("rel", "anchored-text"),
        ("contentChecksum", content),
    ];
    [&said, more].concat()
}

/// The status and the body of an answer.
pub(super) async fn answer(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await;
    let body = serde_json::from_slice(&body.expect("the body is read"));
    (status, body.expect("the body is JSON"))
}

/// What `sender` is answered that adds `text` to `resource`.
pub(super) async fn add(
    kb: &Kb,
    sender: &str,
    resource: &str,
    fields: &[(&str, &str)],
    text: &[u8],
) -> (StatusCode, Value) {
    let sent = Sent {
        principal: sender.to_owned(),
        key: "an addition".to_owned(),
        request: multipart(fields, &[("file", text)]),
    };
    answer(added(&kb.archivist, resource, sent).await).await
}

/// The text `person` adds, as they are answered it.
async fn is_added(
    kb: &Kb,
    person: &str,
    resource: &str,
    fields: &[(&str, &str)],
    text: &[u8],
) -> Value {
    let (status, body) = add(kb, person, resource, fields, text).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["representation"].clone()
}

/// Give the letter `bytes`.
async fn renew(kb: &Kb, resource: &str, bytes: &[u8]) {
    std::fs::write(kb.path(LETTER), bytes).expect("the file is written");
    let renewed = json!({
        "_userId": PERSON,
        "resourceId": resource,
        "storageUri": LETTER,
        "contentChecksum": checksum(bytes),
        "byteSize": bytes.len(),
    });
    let renewed = asked(kb, YieldUpdate::NAME, renewed).await;
    renewed.expect("it has new bytes");
}

/// `WORKER` takes `job`, which gives its resource an anchored text: the attempt.
async fn reading(kb: &Kb, resource: &str, job: &str) -> String {
    let does = json!({ "jobType": "yield", "yields": "anchored-text" });
    let attempt = taken(&kb.archivist, resource, job, WORKER, does).await;
    attempt.to_string()
}

/// The place of the text of `content` that `resource` has.
fn place(resource: &str, content: &[u8]) -> String {
    let shard = shard_path(resource);
    let path = archivist_layout_files_anchored_text_path(&shard, resource, &checksum(content));
    format!("file://{path}")
}

/// The texts the view of `resource` shows.
fn shown(kb: &Kb, resource: &str) -> Vec<Value> {
    let view = kb.archivist.held_view(resource).expect("it is read");
    let view = view.expect("it has a view");
    representations(&view)
        .filter(|held| held["mediaType"] == TEXT)
        .map(|held| json!(held))
        .collect()
}

/// The events of `resource`, and the file at the place of each content's text.
fn state(kb: &Kb, resource: &str) -> (Vec<Object>, [Option<Vec<u8>>; 2]) {
    let files =
        [FIRST, SECOND].map(|content| std::fs::read(kb.path(&place(resource, content))).ok());
    (kb.events_of(resource), files)
}

/// Its sender says no place for it, and what a job adds is recorded with the job.
/// The one who added it is answered as a reader of the resource is.
#[test]
fn a_text_is_put_at_its_place_and_recorded_with_what_was_said_of_it() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.shown_as(PDF, LETTER, FIRST).await;
        let attempt = reading(&kb, &resource, "job-1").await;
        let (content, text) = (checksum(FIRST), saying("Hello"));
        let more = [
            ("jobId", "job-1"),
            ("attempt", &attempt),
            ("language", "en"),
            ("instrument", READER),
        ];
        let (status, body) = add(&kb, WORKER, &resource, &of(&content, &more), &text).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        let events = kb.events_of(&resource);
        let event = events.last().expect("it is recorded");
        let said = json!({
            "mediaType": TEXT,
            "storageUri": place(&resource, FIRST),
            "byteSize": text.len(),
            "checksum": checksum(&text),
            "language": "en",
            "conformsTo": "https://xynolog.org/protocol/PageAnchoredText.json",
            "rel": "anchored-text",
            "contentChecksum": content,
        });
        assert_eq!(event["type"], "yield:representation-added");
        assert_eq!(event["userId"], WORKER);
        let instrument: Value = serde_json::from_str(READER).expect("it is JSON");
        assert_eq!(event["instrument"], instrument);
        assert_eq!(
            event["payload"],
            json!({ "representation": said, "jobId": "job-1" })
        );

        let there = std::fs::read(kb.path(&place(&resource, FIRST)));
        assert_eq!(there.expect("its file is there"), text);
        let mut answered = body["representation"].clone();
        assert_eq!([answered.clone()].as_slice(), shown(&kb, &resource));
        let answered = answered.as_object_mut().expect("it is an object");
        assert_eq!(answered.remove("created"), Some(event["timestamp"].clone()));
        let by = answered.remove("generator").expect("it says who added it");
        assert_eq!(by["@id"], WORKER);
        assert_eq!(answered.remove("instrument"), Some(instrument));
        assert_eq!(json!(answered), said);
    });
}

/// The settings of an instrument are the same in any order, and a number is its
/// value. Anything else that is new of the same bytes is recorded.
#[test]
fn a_text_sent_again_records_nothing_and_puts_its_file_right() {
    let otherwise = r#"[{"settings":{"skew":0.0,"dpi":3e2},"name":"A reader"}]"#;
    let another = r#"[{"name":"A reader","settings":{"dpi":600,"skew":0}}]"#;
    for (sender, language, instrument, is_new) in [
        (PERSON, "en", Some(READER), false),
        (PERSON, "en", Some(otherwise), false),
        (PERSON, "en", Some(another), true),
        (PERSON, "en", None, true),
        (PERSON, "fr", Some(READER), true),
        (PERSON, "", Some(READER), true),
        (ANOTHER, "en", Some(READER), true),
    ] {
        by_hand(async {
            let what = format!("{sender}, {language}, {instrument:?}");
            let kb = Kb::new();
            let resource = kb.shown_as(PDF, LETTER, FIRST).await;
            let (content, text) = (checksum(FIRST), saying("Hello"));
            let first = [("language", "en"), ("instrument", READER)];
            let first = is_added(&kb, PERSON, &resource, &of(&content, &first), &text).await;
            let before = kb.events_of(&resource);

            let there = kb.path(&place(&resource, FIRST));
            for changed in [None, Some("by hand")] {
                match changed {
                    None => std::fs::remove_file(&there).expect("it is taken out"),
                    Some(by_hand) => std::fs::write(&there, by_hand).expect("it is changed"),
                }
                let replaced = checksum(&text);
                let mut more = vec![("language", language)];
                more.extend(instrument.map(|made| ("instrument", made)));
                // Where nothing is recorded, what it is to replace is not read.
                if is_new {
                    more.push(("replaces", &replaced));
                }
                let again = is_added(&kb, sender, &resource, &of(&content, &more), &text).await;
                assert_eq!(std::fs::read(&there).ok(), Some(text.clone()), "{what}");
                assert_eq!(again == first, !is_new, "{what}");
                assert_eq!(shown(&kb, &resource), [again], "{what}");
                if is_new {
                    assert_eq!(kb.events_of(&resource).len(), before.len() + 1, "{what}");
                    break;
                }
                assert_eq!(kb.events_of(&resource), before, "{what}");
            }
        });
    }
}

#[test]
fn a_text_takes_the_place_of_the_one_it_names_and_of_no_other() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.shown_as(PDF, LETTER, FIRST).await;
        let content = checksum(FIRST);
        let (first, second) = (saying("Helo"), saying("Hello"));
        let (of_first, of_second) = (checksum(&first), checksum(&second));
        let refused = async |more: &[(&str, &str)], has: &str| {
            let before = state(&kb, &resource);
            let fields = of(&content, more);
            let (status, body) = add(&kb, ANOTHER, &resource, &fields, &second).await;
            assert_eq!(status, StatusCode::CONFLICT, "{more:?}");
            let why = format!("This content has another anchored text: {has}");
            assert_eq!(body, json!({ "error": why }), "{more:?}");
            assert_eq!(state(&kb, &resource), before, "{more:?}");
        };

        refused(&[("replaces", &of_first)], "none").await;
        is_added(&kb, PERSON, &resource, &of(&content, &[]), &first).await;
        refused(&[], &of_first).await;
        refused(&[("replaces", &of_second)], &of_first).await;

        let more = [("replaces", of_first.as_str())];
        let newer = is_added(&kb, ANOTHER, &resource, &of(&content, &more), &second).await;
        assert_eq!(shown(&kb, &resource), [newer]);
        let (events, files) = state(&kb, &resource);
        assert_eq!(files, [Some(second), None]);
        assert_eq!(events.len(), 3, "both are in the log");
    });
}

/// It is that content's, and shown once the display has that content again.
#[test]
fn a_text_of_a_content_the_display_had_before_is_kept_and_not_shown() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.shown_as(PDF, LETTER, FIRST).await;
        renew(&kb, &resource, SECOND).await;
        let (earlier, present) = (checksum(FIRST), checksum(SECOND));
        let (late, now) = (saying("Late"), saying("Now"));
        let of_present = is_added(&kb, PERSON, &resource, &of(&present, &[]), &now).await;
        let of_earlier = is_added(&kb, ANOTHER, &resource, &of(&earlier, &[]), &late).await;
        assert_eq!(of_earlier["contentChecksum"], earlier);
        assert_eq!(of_earlier["generator"]["@id"], ANOTHER);
        assert_eq!(shown(&kb, &resource), [of_present]);

        let before = state(&kb, &resource);
        assert_eq!(before.1, [Some(late.clone()), Some(now)]);
        let again = is_added(&kb, ANOTHER, &resource, &of(&earlier, &[]), &late).await;
        assert_eq!(again, of_earlier);
        let another = of(&earlier, &[]);
        let (status, _) = add(&kb, PERSON, &resource, &another, &saying("No")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(state(&kb, &resource), before);

        renew(&kb, &resource, FIRST).await;
        assert_eq!(shown(&kb, &resource), [of_earlier]);
    });
}

/// Whether its sender may write for the job is told before anything is told of
/// the text.
#[test]
fn a_text_for_a_job_is_taken_from_the_holder_of_one_that_gives_the_resource_one() {
    by_hand(async {
        let kb = Kb::new();
        let source = kb.resource("file://a.png", b"a picture").await;
        let does = json!({ "jobType": "yield", "yields": "resource" });
        let making = taken(&kb.archivist, &source, "job-made", WORKER, does.clone()).await;
        let making = making.to_string();
        let made = [
            ("storageUri", LETTER),
            ("format", PDF),
            ("sourceResourceId", source.as_str()),
            ("jobId", "job-made"),
            ("attempt", &making),
        ];
        let made = Sent {
            principal: WORKER.to_owned(),
            ..upload(LETTER, &made, FIRST, &[])
        };
        let answer = recorded(&kb.archivist, made).await;
        assert_eq!(answer.status(), StatusCode::OK);
        let resource = resource_of_job(&"job-made".parse().expect("an id"));
        reading(&kb, &resource, "job-text").await;
        over(&kb.archivist, &resource, "job-text", "job:failed").await;
        let text = reading(&kb, &resource, "job-text").await;
        assert_eq!(text, "2");
        for (job, does) in [
            ("job-summary", does),
            ("job-mark", json!({ "jobType": "mark" })),
        ] {
            taken(&kb.archivist, &resource, job, WORKER, does).await;
        }

        let content = checksum(FIRST);
        let id = |id: &str| id.parse::<JobId>().expect("an id");
        let worker: UserId = WORKER.parse().expect("a user's id");
        let held = |job: &str| not_the_holder(&id(job), &worker, PERSON);
        let (precondition, bad) = (StatusCode::PRECONDITION_FAILED, StatusCode::BAD_REQUEST);
        for (sender, job, attempt, status, why) in [
            (WORKER, Some("job-text"), None, bad, half_cited()),
            (WORKER, None, Some("1"), bad, half_cited()),
            (
                WORKER,
                Some("job-none"),
                Some("1"),
                precondition,
                unassigned(&resource, &id("job-none")),
            ),
            (
                PERSON,
                Some("job-text"),
                Some("2"),
                precondition,
                held("job-text"),
            ),
            (
                PERSON,
                Some("job-made"),
                Some("1"),
                precondition,
                held("job-made"),
            ),
            (
                WORKER,
                Some("job-text"),
                Some("1"),
                precondition,
                not_open("1", &id("job-text")),
            ),
            (
                WORKER,
                Some("job-text"),
                Some("3"),
                precondition,
                not_open("3", &id("job-text")),
            ),
            (
                WORKER,
                Some("job-summary"),
                Some("1"),
                bad,
                not_for_this(&id("job-summary"), &resource),
            ),
            (
                WORKER,
                Some("job-mark"),
                Some("1"),
                bad,
                not_for_this(&id("job-mark"), &resource),
            ),
        ] {
            let before = state(&kb, &resource);
            let mut more: Vec<_> = job.map(|job| ("jobId", job)).into_iter().collect();
            more.extend(attempt.map(|attempt| ("attempt", attempt)));
            let refused = add(&kb, sender, &resource, &of(&content, &more), b"no text").await;
            assert_eq!(refused, (status, json!({ "error": why })));
            assert_eq!(state(&kb, &resource), before, "{why}");
        }

        let mut replaced = None;
        for (job, attempt, word) in [
            ("job-made", making.as_str(), "Made"),
            ("job-text", &text, "Read"),
        ] {
            let mut more = vec![("jobId", job), ("attempt", attempt)];
            more.extend(replaced.as_deref().map(|text| ("replaces", text)));
            let text = saying(word);
            let (status, body) = add(&kb, WORKER, &resource, &of(&content, &more), &text).await;
            assert_eq!(status, StatusCode::OK, "{job}: {body}");
            replaced = Some(checksum(&text));
        }
    });
}

#[test]
fn a_text_that_is_none_or_none_of_the_resource_s_is_not_taken() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.shown_as(PDF, LETTER, FIRST).await;
        let picture = kb.resource("file://a.png", b"a picture").await;
        let (content, of_picture) = (checksum(FIRST), checksum(b"a picture"));
        let (never, text) = (checksum(b"others"), saying("No"));
        let elsewhere = [("storageUri", "file://chosen.json")];
        let without = [("format", TEXT), ("rel", "anchored-text")];
        let another_type = [
            ("format", "application/json"),
            ("rel", "anchored-text"),
            ("contentChecksum", content.as_str()),
        ];
        for (what, resource, fields, bytes, why) in [
            (
                "no JSON",
                &resource,
                of(&content, &[]),
                b"no text".as_slice(),
                "The file is not an anchored text: ",
            ),
            (
                "of a picture",
                &picture,
                of(&of_picture, &[]),
                &text,
                "This resource's text is not derived: image/png",
            ),
            (
                "of other content",
                &resource,
                of(&never, &[]),
                &text,
                "This text was read from content the resource never had",
            ),
            (
                "at a place",
                &resource,
                of(&content, &elsewhere),
                &text,
                "storageUri",
            ),
            (
                "of nothing said",
                &resource,
                without.to_vec(),
                &text,
                "contentChecksum",
            ),
            (
                "of another media type",
                &resource,
                another_type.to_vec(),
                &text,
                "format",
            ),
            (
                "made with a blank",
                &resource,
                of(&content, &[("instrument", "")]),
                &text,
                "",
            ),
        ] {
            let before = state(&kb, resource);
            let (status, body) = add(&kb, PERSON, resource, &fields, bytes).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {body}");
            let said = body["error"].as_str().expect("it says why");
            assert!(said.contains(why), "{what}: {said}");
            assert_eq!(state(&kb, resource), before, "{what}");
        }
        let nowhere = add(&kb, PERSON, "none", &of(&content, &[]), &text).await;
        assert_eq!(nowhere.0, StatusCode::NOT_FOUND);
    });
}

/// Whatever its parameters are, and in capitals too.
#[test]
fn no_other_file_has_an_anchored_text_s_media_type() {
    for format in [
        TEXT.to_owned(),
        format!("{}; charset=utf-8", TEXT.to_uppercase()),
    ] {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.shown_as(PDF, LETTER, FIRST).await;
            let text = saying("No");
            let before = kb.archivist.streams().expect("the streams are listed");

            let shown = [("storageUri", "file://b.json"), ("format", format.as_str())];
            let further =
                json!([{ "format": format, "rel": "other", "storageUri": PLACE }]).to_string();
            let brings = [
                ("name", "b"),
                ("storageUri", "file://b.json"),
                ("format", PDF),
                ("representationFields", &further),
            ];
            let addition = [
                ("storageUri", PLACE),
                ("format", format.as_str()),
                ("rel", "other"),
            ];
            let message = Attributed {
                principal: PERSON.to_owned(),
                request: multipart(
                    &[("name", "A message"), ("format", &format)],
                    &[("file", &text)],
                ),
            };
            let (conversation, turn) = (uuid::Uuid::new_v4().to_string(), "turn-1");
            for answered in [
                recorded(&kb.archivist, upload("b", &shown, &text, &[])).await,
                recorded(
                    &kb.archivist,
                    sent("b", &brings, &[("file", FIRST), ("representation", &text)]),
                )
                .await,
                added(
                    &kb.archivist,
                    &resource,
                    sent("an addition", &addition, &[("file", &text)]),
                )
                .await,
                said(&kb.archivist, &conversation, turn, message).await,
            ] {
                let why = format!("This media type is an anchored text's: {TEXT}");
                let refused = (StatusCode::BAD_REQUEST, json!({ "error": why }));
                assert_eq!(answer(answered).await, refused);
            }
            let after = kb.archivist.streams().expect("the streams are listed");
            assert_eq!(after, before);
            for uri in ["file://b.json", PLACE] {
                assert!(!kb.path(uri).exists(), "{uri}");
            }
        });
    }
}

/// A file of another `rel` is answered as a view shows it too: with when it was
/// added and by whom, whether it was there before or not.
#[test]
fn an_added_file_is_answered_with_when_it_was_added_and_by_whom() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.shown_as(PDF, LETTER, FIRST).await;
        let fields = [
            ("storageUri", PLACE),
            ("format", DRAWING),
            ("rel", "source"),
        ];
        let (_, first) = add(&kb, ANOTHER, &resource, &fields, STROKES).await;
        let held = kb.archivist.held_view(&resource).expect("it is read");
        let held = held.expect("it has a view");
        let held = representations(&held).find(|held| held["mediaType"] == DRAWING);
        assert_eq!(first["representation"], json!(held));
        assert_eq!(first["representation"]["generator"]["@id"], ANOTHER);
        assert!(first["representation"]["created"].is_string());
        let (_, again) = add(&kb, PERSON, &resource, &fields, STROKES).await;
        assert_eq!(again, first);
    });
}
