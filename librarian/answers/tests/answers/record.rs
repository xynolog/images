//! The record and the profiles, read over the bus: each read is answered here as the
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
use xynolog::types::{
    Annotation, AnnotationId, BrowseConversationsRequest, ConversationId,
    GatherReferencedByRequest, UserId,
};
use xynolog::{bounds_of, read_as};
use xynolog_librarian_answers::reads::{Described, Profiles, Record};
use xynolog_librarian_answers::record::{AWAITED, BusProfiles, BusRecord};

use crate::doubles::{ADA, HeldProfiles, annotation_id, conversation_id, described, id, reference};
use crate::table::wire;

const ROCK: &str = "res-rock";
const NOTE: &str = "ann-note";

fn note() -> Annotation {
    reference(NOTE, ROCK, json!({}))
}

/// What the Archivist answers of the one resource it holds, of the one
/// annotation on it, of the one conversation it holds, and of profiles, of
/// which Ada alone has one.
fn answered(operation: &str) -> Value {
    let resource = wire(&described(ROCK, json!({})));
    match operation {
        "browse:resource-requested" => json!({"resource": resource, "lastSequence": 3}),
        "browse:annotation-requested" => {
            json!({"annotation": wire(&note()), "resource": resource, "resolvedResource": null})
        }
        "browse:conversations-requested" => json!({
            "conversations": [{
                "conversationId": "c-1",
                "title": "Waders",
                "began": "2026-03-30T12:00:00.000Z",
                "lastAddedTo": "2026-03-30T12:00:00.000Z",
                "writers": [{"@type": "Person", "@id": ADA, "name": "Ada"}],
            }],
            "total": 1,
            "offset": 0,
            "limit": 100,
        }),
        "browse:profiles-requested" => {
            json!({"profiles": wire(&HeldProfiles::of_ada().held)})
        }
        other => panic!("the Librarian asked {other}, which it is not to"),
    }
}

/// An Archivist that answers each request as `schedule` lets its reply
/// through, or refuses every one with `refusal`.
fn on_the_bus(schedule: Vec<FaultAction>, refusal: Option<Value>) -> (Bus, FaultyTransport) {
    let transport = FaultyTransport::answering(
        &reply_channels_for(&AWAITED),
        schedule,
        |operation, _: &Map<String, Value>| Ok(Some(answered(operation))),
    );
    if let Some(refusal) = refusal {
        transport.refuse_when(move |_, _| Some(refusal.clone()));
    }
    let bus = Bus::new(Arc::new(transport.clone()), ClientTiming::default());
    (bus, transport)
}

fn archivist(schedule: Vec<FaultAction>, refusal: Option<Value>) -> (BusRecord, FaultyTransport) {
    let (bus, transport) = on_the_bus(schedule, refusal);
    (BusRecord::new(bus), transport)
}

fn of_profiles(
    schedule: Vec<FaultAction>,
    refusal: Option<Value>,
) -> (BusProfiles, FaultyTransport) {
    let (bus, transport) = on_the_bus(schedule, refusal);
    (BusProfiles::new(bus), transport)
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

#[tokio::test]
async fn an_annotation_the_record_does_not_hold_is_none() {
    let refusal = json!({"code": "not-found", "message": "no annotation ann-note"});
    let (record, _) = archivist(vec![], Some(refusal));
    assert_eq!(record.annotation(&id(ROCK), &on_the_rock()).await, Ok(None));
}

/// A refusal that is not `not-found` does not say the annotation is gone: one
/// with no code is an Archivist that could not read what it was asked for.
#[tokio::test(start_paused = true)]
async fn an_annotation_read_that_is_refused_otherwise_or_not_answered_is_unread() {
    for refusal in [
        json!({"message": "the Archivist could not read its view"}),
        json!({"code": "peer-unavailable", "message": "nothing answers"}),
    ] {
        let (refused, _) = archivist(vec![], Some(refusal.clone()));
        let read = refused.annotation(&id(ROCK), &on_the_rock()).await;
        let unread = read.expect_err("refused");
        let said = refusal["message"].as_str().expect("a message");
        assert!(unread.0.contains(said), "{unread}");
    }

    let (unanswered, _) = archivist(vec![FaultAction::DropReply], None);
    let read = unanswered.annotation(&id(ROCK), &on_the_rock()).await;
    assert!(read.is_err(), "{read:?}");
}

#[tokio::test]
async fn what_conversations_are_called_is_asked_at_once_of_as_many_as_a_page_may_have() {
    let (record, transport) = archivist(vec![], None);
    let most = bounds_of::<GatherReferencedByRequest>("limit").and_then(|limit| limit.maximum);
    let most = most.expect("Protocol bounds a page of what refers to a resource") as usize;
    let page: Vec<ConversationId> = (1..=most)
        .map(|number| conversation_id(&format!("c-{number}")))
        .collect();

    let titles = record.titles(&page).await;

    let held = [(conversation_id("c-1"), "Waders".to_owned())];
    assert_eq!(titles, Ok(held.into()));
    let asked = asked(&transport);
    let [(channel, request)] = asked.as_slice() else {
        panic!("one question is asked: {asked:?}");
    };
    assert_eq!(channel, "browse:conversations-requested");
    assert_eq!(request, &json!({"conversationIds": page, "limit": most}));
    let asked: Result<BrowseConversationsRequest, String> = read_as(request.clone());
    assert!(asked.is_ok(), "the gateway takes it: {asked:?}");
}

#[tokio::test(start_paused = true)]
async fn titles_the_archivist_refuses_or_does_not_answer_are_unread() {
    let refusal = json!({"code": "peer-unavailable", "message": "nothing answers"});
    let (refused, _) = archivist(vec![], Some(refusal));
    let read = refused.titles(&[conversation_id("c-1")]).await;
    let unread = read.expect_err("refused");
    assert!(unread.0.contains("nothing answers"), "{unread}");

    let (unanswered, _) = archivist(vec![FaultAction::DropReply], None);
    let read = unanswered.titles(&[conversation_id("c-1")]).await;
    assert!(read.is_err(), "{read:?}");
}

#[tokio::test]
async fn a_read_over_a_bus_that_is_closed_is_unread() {
    let (record, transport) = archivist(vec![], None);
    transport.close().await;
    assert!(record.described(&id(ROCK)).await.is_err());
    assert!(record.annotation(&id(ROCK), &on_the_rock()).await.is_err());
}

fn did(text: &str) -> UserId {
    UserId::new(text).expect("it is a DID")
}

#[tokio::test]
async fn the_profiles_are_those_of_the_dids_given_that_have_one() {
    let (profiles, transport) = of_profiles(vec![], None);
    let grace = "did:web:kb.example:users:grace";

    let read = profiles.of(&[did(ADA), did(grace)]).await;

    assert_eq!(read, Ok(HeldProfiles::of_ada().held));
    assert_eq!(
        asked(&transport),
        [(
            "browse:profiles-requested".to_owned(),
            json!({"dids": [ADA, grace]})
        )]
    );
}

#[tokio::test]
async fn more_principals_than_one_request_may_ask_after_are_asked_after_in_parts() {
    let (profiles, transport) = of_profiles(vec![], None);
    let mut many: Vec<UserId> = (0..500)
        .map(|n| did(&format!("did:web:kb.example:users:person-{n}")))
        .collect();
    many.push(did(ADA));

    let read = profiles.of(&many).await;

    assert_eq!(read, Ok(HeldProfiles::of_ada().held));
    let parts: Vec<Value> = asked(&transport)
        .into_iter()
        .map(|(_, part)| part)
        .collect();
    assert_eq!(
        parts,
        [json!({"dids": many[..500]}), json!({"dids": many[500..]})]
    );
}

#[tokio::test(start_paused = true)]
async fn profiles_the_archivist_refuses_or_does_not_answer_are_unread() {
    let refusal = json!({"code": "peer-unavailable", "message": "nothing answers"});
    let (refused, _) = of_profiles(vec![], Some(refusal));
    let unread = refused.of(&[did(ADA)]).await.expect_err("refused");
    assert!(unread.0.contains("nothing answers"), "{unread}");

    let (unanswered, _) = of_profiles(vec![FaultAction::DropReply], None);
    assert!(unanswered.of(&[did(ADA)]).await.is_err());
}

/// One part of the profiles that cannot be read leaves them all unread: a
/// reply is named in whole or not at all.
#[tokio::test(start_paused = true)]
async fn a_part_that_is_not_answered_leaves_them_all_unread() {
    let (profiles, _) = of_profiles(vec![FaultAction::Deliver, FaultAction::DropReply], None);
    let mut many = vec![did(ADA)];
    many.extend((0..500).map(|n| did(&format!("did:web:kb.example:users:person-{n}"))));
    assert!(profiles.of(&many).await.is_err());
}
