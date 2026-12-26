//! What is answered when something the Archivist keeps cannot be read: a line of
//! the log that is no event, a view, a directory of views, the content.

use super::{Kb, PERSON, PICTURE, PLACE, addition, by_hand, object};
use crate::surface::{added, content_of};
use crate::{browse, bus};
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::fs::symlink;
use std::path::Path;
use xynolog::bus::operation;
use xynolog::channels::{
    BrowseAnnotationHistoryRequested, BrowseAnnotationRequested, BrowseDirectoryRequested,
    BrowseEventsRequested, BrowseResourcesRequested, Channel, JobAssign, MarkCommit,
    YieldCloneTokenRequested,
};
use xynolog::service_texts::{
    archivist_layout_event_file_name, archivist_messages_refusals_clone_content_not_found,
};
use xynolog_core::streams::StreamName;
use xynolog_logging::testing::{logged_by, logging};

const SOFTWARE: &str = "did:web:kb.example:agents:xynolog-worker";
const SHOWN: &str = "file://a.png";

/// What `kb` answers `command` on `channel` with: its result, or its failure.
async fn asked(kb: &Kb, channel: &str, command: Value) -> Result<Value, Value> {
    let reply = bus::handle(&kb.archivist, channel, &object(command)).await;
    let reply = reply.expect("the command is answered");
    match reply.channel == operation(channel).expect("it is an operation").result {
        true => Ok(reply.payload),
        false => Err(reply.payload),
    }
}

fn annotation(id: &str, resource: &str) -> Value {
    json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": id,
        "motivation": "tagging",
        "target": { "source": resource },
        "created": "2026-01-01T00:00:00.000Z",
        "body": [{ "type": "TextualBody", "value": "Animal", "purpose": "tagging" }],
    })
}

/// A resource with an annotation, `ann-1`, on it.
async fn annotated(kb: &Kb) -> String {
    let resource = kb.resource(SHOWN, PICTURE).await;
    let batch = json!({
        "_userId": PERSON,
        "resourceId": resource,
        "annotations": [annotation("ann-1", &resource)],
    });
    asked(kb, MarkCommit::NAME, batch).await.expect("committed");
    resource
}

/// Put a link to itself where `path` is: it cannot be read, whoever asks.
fn unreadable(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(path);
    symlink(path, path).expect("a link to itself is made");
}

/// Each line is the resource's annotation event without one of the members an
/// event has. Every reader passes over it, as over a line that is not JSON.
#[test]
fn a_line_that_lacks_a_member_of_an_event_is_passed_over_by_every_reader() {
    by_hand(async {
        let kb = Kb::new();
        let resource = annotated(&kb).await;
        let assigned = json!({
            "_userId": SOFTWARE,
            "resourceId": resource,
            "jobId": "job-1",
            "jobType": "mark",
            "holder": SOFTWARE,
            "requester": PERSON,
        });
        bus::handle(&kb.archivist, JobAssign::NAME, &object(assigned)).await;
        let events = || kb.archivist.events(&resource).expect("its events are read");
        let recorded = events();
        assert_eq!(recorded.len(), 3);

        let mut lines = String::from("\n");
        for event in &recorded {
            for member in [
                "type",
                "payload",
                "metadata",
                "userId",
                "id",
                "timestamp",
                "version",
            ] {
                let mut line = event.clone();
                line.shift_remove(member).expect("an event has it");
                lines.push_str(&format!("{}\n", Value::Object(line)));
            }
            for (member, otherwise) in [("payload", json!("ann-1")), ("metadata", json!({}))] {
                let mut line = event.clone();
                line.insert(member.to_owned(), otherwise);
                lines.push_str(&format!("{}\n", Value::Object(line)));
            }
        }
        let stream = StreamName::Resource(resource.parse().expect("it is a resource's id"));
        let file = kb.archivist.record().log.stream_dir(&stream);
        let file = file.join(archivist_layout_event_file_name(1));
        let held = std::fs::read_to_string(&file).expect("its log is read");
        std::fs::write(&file, held + &lines).expect("the lines are written");

        let of_it = json!({ "resourceId": resource, "annotationId": "ann-1" });
        let history = asked(&kb, BrowseAnnotationHistoryRequested::NAME, of_it).await;
        let history = history.expect("its history is answered");
        assert_eq!(history["response"]["total"], json!(1));
        let all = asked(
            &kb,
            BrowseEventsRequested::NAME,
            json!({ "resourceId": resource }),
        )
        .await;
        assert_eq!(
            all.expect("its events are answered")["response"]["total"],
            json!(3)
        );
        let by_job = json!({
            "_userId": SOFTWARE,
            "resourceId": resource,
            "jobId": "job-1",
            "annotations": [annotation("ann-2", &resource)],
        });
        asked(&kb, MarkCommit::NAME, by_job)
            .await
            .expect("committed");
        assert_eq!(events()[..3], recorded);
        assert_eq!(events().len(), 4);
        let (page, last) = kb.archivist.events_from(&stream, 1, 100).expect("a page");
        assert_eq!((page.len(), last), (4, 4));
    });
}

/// What is done to a view's file.
type Breaking<'a> = &'a dyn Fn(&Path);

/// The log says what the view would. Whatever is in the view's place, a read is
/// answered from it, and the next event writes the view again.
#[test]
fn a_view_that_cannot_be_read_is_answered_as_the_log_has_it() {
    logging();
    let written = |text: &'static str| {
        move |path: &Path| std::fs::write(path, text).expect("the view is written over")
    };
    let breakings: [(&str, Breaking); 6] = [
        ("cut short", &written("{ \"resource\": {")),
        ("not an object", &written("[]")),
        ("an object that is no view", &written("{}")),
        (
            "a view with no annotations",
            &written("{ \"resource\": {} }"),
        ),
        ("unreadable", &unreadable),
        ("gone", &|path| {
            std::fs::remove_file(path).expect("the view is removed")
        }),
    ];
    for (what, breaking) in breakings {
        by_hand(async {
            let kb = Kb::new();
            let resource = annotated(&kb).await;
            let path = kb.archivist.record().views.path(&resource).expect("a path");
            let whole = std::fs::read_to_string(&path).expect("the view is read");
            breaking(&path);

            let read = content_of(&kb.archivist, &resource, None, &HeaderMap::new()).await;
            assert_eq!(read.status(), StatusCode::OK, "{what}: its content");
            let held = browse::resource_annotations(&kb.archivist, &resource);
            let held = held.expect("they are read").map(|held| held.total);
            assert_eq!(held, Some(1), "{what}: its annotations");
            let of_it = json!({ "resourceId": resource, "annotationId": "ann-1" });
            let found = asked(&kb, BrowseAnnotationRequested::NAME, of_it).await;
            found.unwrap_or_else(|why| panic!("{what}: its annotation: {why}"));
            let token = json!({ "resourceId": resource });
            let token = asked(&kb, YieldCloneTokenRequested::NAME, token).await;
            token.unwrap_or_else(|why| panic!("{what}: a token: {why}"));
            if what != "gone" {
                let all = asked(&kb, BrowseResourcesRequested::NAME, json!({})).await;
                let all = all.expect("the resources are listed");
                assert_eq!(all["response"]["total"], json!(1), "{what}: the resources");
                let listed =
                    asked(&kb, BrowseDirectoryRequested::NAME, json!({ "path": "" })).await;
                let listed = listed.expect("the directory is listed");
                let entries = listed["response"]["entries"].as_array().expect("a list");
                let shown = entries.iter().find(|entry| entry["name"] == "a.png");
                assert_eq!(
                    shown.expect("it is listed")["tracked"],
                    json!(true),
                    "{what}"
                );
            }

            // Sent again, the batch adds what is not there: nothing.
            let batch = json!({
                "_userId": PERSON,
                "resourceId": resource,
                "annotations": [annotation("ann-1", &resource)],
            });
            asked(&kb, MarkCommit::NAME, batch)
                .await
                .expect("committed");
            let events = kb.archivist.events(&resource).expect("its events are read");
            assert_eq!(events.len(), 2, "{what}: the events");

            let answer = added(&kb.archivist, &resource, addition(PLACE)).await;
            assert_eq!(answer.status(), StatusCode::OK, "{what}: a file added");
            assert_eq!(kb.held(&resource), [SHOWN, PLACE], "{what}");
            let written = std::fs::read_to_string(&path).expect("the view is written again");
            assert!(written.len() > whole.len(), "{what}: the view written");
        });
    }
}

/// A list that lacks what could not be read would say that it is not there.
#[test]
fn views_that_cannot_be_listed_are_no_empty_list() {
    logging();
    by_hand(async {
        let kb = Kb::new();
        let resource = annotated(&kb).await;
        let view = kb.archivist.record().views.path(&resource).expect("a path");
        let shard = view.parent().expect("a view is in a shard").to_path_buf();
        unreadable(&shard);
        for (channel, command) in [
            (BrowseResourcesRequested::NAME, json!({})),
            (BrowseDirectoryRequested::NAME, json!({ "path": "" })),
        ] {
            let answer = asked(&kb, channel, command).await;
            assert!(answer.is_err(), "{channel}: {answer:?}");
        }
    });
}

/// Each view of the five that are there and cannot be read, and each of the two
/// lists that cannot be made.
#[test]
fn what_cannot_be_read_is_logged_by_its_path() {
    let errors = |test: &str| -> Vec<String> {
        let lines = logged_by(&format!("surface::tests::unread::{test}"));
        let errors = lines.iter().filter(|line| line["level"] == "error");
        errors
            .map(|line| line["error"].as_str().expect("it says why").to_owned())
            .collect()
    };
    let views = errors("a_view_that_cannot_be_read_is_answered_as_the_log_has_it");
    let paths: BTreeSet<&str> = views
        .iter()
        .map(|why| why.split(".json").next().expect("it names a file"))
        .collect();
    assert_eq!(paths.len(), 5, "{views:?}");
    let lists = errors("views_that_cannot_be_listed_are_no_empty_list");
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(
        lists.iter().all(|why| why.contains("/resources/")),
        "{lists:?}"
    );
}

/// Nobody can say of a file that cannot be looked at that it is not there.
#[test]
fn content_that_cannot_be_looked_at_is_not_said_to_be_gone() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource(SHOWN, PICTURE).await;
        let asks = json!({ "resourceId": resource });
        let gone = archivist_messages_refusals_clone_content_not_found();
        unreadable(&kb.path(SHOWN));
        let refused = asked(&kb, YieldCloneTokenRequested::NAME, asks.clone()).await;
        let refused = refused.expect_err("no token");
        assert_ne!(refused["message"], json!(gone));
        std::fs::remove_file(kb.path(SHOWN)).expect("the link is removed");
        let refused = asked(&kb, YieldCloneTokenRequested::NAME, asks).await;
        assert_eq!(refused.expect_err("no token")["message"], json!(gone));
    });
}
