//! The record, read over the bus: each read is answered here as the
//! Archivist answers it, through a transport whose stream names the replies
//! of `AWAITED` and no other, so an operation that is asked and is not among
//! them is never answered.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::testing::kit::FaultAction;
use xynolog::timing::ClientTiming;
use xynolog::transport::Transport;
use xynolog::types::{Annotation, AnnotationId};
use xynolog_librarian_answers::reads::{Described, Record};
use xynolog_librarian_answers::record::{AWAITED, BusRecord};

use crate::doubles::{annotation_id, described, id, reference};
use crate::table::wire;

const ROCK: &str = "res-rock";
const NOTE: &str = "ann-note";

fn note() -> Annotation {
    reference(NOTE, ROCK, json!({}))
}

/// What the Archivist answers of the one resource it holds, and of the one
/// annotation on it.
fn answered(operation: &str) -> Value {
    let resource = wire(&described(ROCK, json!({})));
    match operation {
        "browse:resource-requested" => json!({"resource": resource, "lastSequence": 3}),
        "browse:annotation-requested" => {
            json!({"annotation": wire(&note()), "resource": resource, "resolvedResource": null})
        }
        other => panic!("the Librarian asked {other}, which it is not to"),
    }
}

/// An Archivist that answers each request as `schedule` lets its reply
/// through, or refuses every one with `refusal`.
fn archivist(schedule: Vec<FaultAction>, refusal: Option<Value>) -> (BusRecord, FaultyTransport) {
    let transport = FaultyTransport::answering(
        &reply_channels_for(&AWAITED),
        schedule,
        |operation, _: &Map<String, Value>| Ok(Some(answered(operation))),
    );
    if let Some(refusal) = refusal {
        transport.refuse_when(move |_, _| Some(refusal.clone()));
    }
    let bus = Bus::new(Arc::new(transport.clone()), ClientTiming::default());
    (BusRecord::new(bus), transport)
}

/// Each request sent, by its channel, with what it asked.
fn asked(transport: &FaultyTransport) -> Vec<(String, Value)> {
    transport
        .request_log()
        .into_iter()
        .map(|entry| (entry.channel, Value::Object(entry.payload)))
        .collect()
}

fn on_the_rock() -> AnnotationId {
    annotation_id(NOTE)
}

#[tokio::test]
async fn a_resource_is_its_descriptor_and_the_sequence_number_of_its_last_event() {
    let (record, transport) = archivist(vec![], None);

    let read = record.described(&id(ROCK)).await;

    let held = Described {
        resource: described(ROCK, json!({})),
        last_sequence: 3,
    };
    assert_eq!(read, Ok(Some(held)));
    let request = json!({"resourceId": ROCK});
    assert_eq!(
        asked(&transport),
        [("browse:resource-requested".to_owned(), request)]
    );
}

#[tokio::test]
async fn a_resource_the_record_does_not_hold_is_none() {
    let refusal = json!({"code": "not-found", "message": "no resource res-rock"});
    let (record, _) = archivist(vec![], Some(refusal));
    assert_eq!(record.described(&id(ROCK)).await, Ok(None));
}

#[tokio::test(start_paused = true)]
async fn a_resource_read_that_is_refused_otherwise_or_not_answered_is_unread() {
    let refusal = json!({"message": "the Archivist could not read its view"});
    let (refused, _) = archivist(vec![], Some(refusal));
    let unread = refused.described(&id(ROCK)).await.expect_err("refused");
    assert!(
        unread.0.contains("the Archivist could not read its view"),
        "{unread}"
    );

    let (unanswered, _) = archivist(vec![FaultAction::DropReply], None);
    assert!(unanswered.described(&id(ROCK)).await.is_err());
}

#[tokio::test]
async fn an_annotation_is_the_one_the_archivist_holds_on_the_resource() {
    let (record, transport) = archivist(vec![], None);

    let read = record.annotation(&id(ROCK), &on_the_rock()).await;

    assert_eq!(read, Ok(Some(note())));
    let request = json!({"resourceId": ROCK, "annotationId": NOTE});
    assert_eq!(
        asked(&transport),
        [("browse:annotation-requested".to_owned(), request)]
    );
}

/// Asked of a resource the record holds, the Archivist's one refusal is that
/// the annotation is not in it. It states no code.
#[tokio::test]
async fn an_annotation_the_archivist_refuses_is_none() {
    let (record, _) = archivist(vec![], Some(json!({"message": "no annotation ann-note"})));
    assert_eq!(record.annotation(&id(ROCK), &on_the_rock()).await, Ok(None));
}

#[tokio::test(start_paused = true)]
async fn an_annotation_read_the_archivist_does_not_answer_is_unread() {
    let (unanswered, _) = archivist(vec![FaultAction::DropReply], None);
    let read = unanswered.annotation(&id(ROCK), &on_the_rock()).await;
    assert!(read.is_err(), "{read:?}");
}

#[tokio::test]
async fn an_annotation_read_of_an_archivist_that_is_not_there_is_unread() {
    let refusal = json!({"code": "peer-unavailable", "message": "nothing answers"});
    let (absent, _) = archivist(vec![], Some(refusal));
    let read = absent.annotation(&id(ROCK), &on_the_rock()).await;
    assert!(read.is_err(), "{read:?}");
}

#[tokio::test]
async fn a_read_over_a_bus_that_is_closed_is_unread() {
    let (record, transport) = archivist(vec![], None);
    transport.close().await;
    assert!(record.described(&id(ROCK)).await.is_err());
    assert!(record.annotation(&id(ROCK), &on_the_rock()).await.is_err());
}
