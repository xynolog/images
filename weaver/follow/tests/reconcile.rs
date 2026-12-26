//! What reconcile calls divergent, reason by reason of
//! protocol/contract/WEAVER.md: the resource and the annotations the graph
//! holds, beside the ones the record's views do; and the conversation it
//! holds, beside its log.
//!
//! What is done about one it names is `tests/weaver.rs`'s.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use xynolog::read_as;
use xynolog::types::{Annotation, ResourceDescriptor, ResourceId, StoredEventResponse, TurnId};
use xynolog_graph::codec::{CodecError, intended_graph_annotation};
use xynolog_graph::store::{GraphConversation, GraphTurn};
use xynolog_weaver_follow::reconcile::{
    Divergence, Logged, of_annotations, of_conversation, of_resource,
};

const WORKER: &str = "did:web:example.org:agents:xynolog-worker";

/// What every annotation here was made with.
fn instrument() -> Value {
    json!([{"name": "gemma3:27b", "provider": "ollama", "settings": {"temperature": 0}}])
}

/// A resource as the catalog lists one, with these members beside the ones
/// every resource states.
fn resource(stated: &Value) -> ResourceDescriptor {
    let mut resource = json!({
        "@context": "https://schema.org/",
        "@id": "res-1",
        "name": "Name of res-1",
        "representations": [],
    });
    let members = resource.as_object_mut().expect("a resource is an object");
    members.extend(stated.as_object().expect("members").clone());
    read_as(resource).expect("a scenario's resource is one")
}

/// An annotation as the record's view answers one: asked for by a person and
/// made by a worker, each of them named, what it was made with, the tags of
/// its body in no order, and who is responsible for it.
fn recorded(id: &str) -> Annotation {
    let ada = json!({"@type": "Person", "@id": "did:web:example.org:users:ada", "name": "Ada"});
    let worker = json!({"@type": "Software", "@id": WORKER, "name": "Xynolog Worker"});
    let annotation = json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": id,
        "motivation": "linking",
        "target": {
            "source": "res-1",
            "selector": {"type": "TextQuoteSelector", "exact": "some words"},
        },
        "body": [
            {"type": "SpecificResource", "source": "res-2", "purpose": "linking"},
            {"type": "TextualBody", "value": "Place", "purpose": "tagging"},
            {"type": "TextualBody", "value": "County", "purpose": "tagging"},
        ],
        "creator": ada,
        "created": "2020-03-04T05:06:07.000Z",
        "generator": worker,
        "instrument": instrument(),
        "wasAttributedTo": [ada, worker],
    });
    read_as(annotation).expect("a scenario's annotation is one")
}

/// The same, where the record states no creator of it. A view keeps one, and
/// the fold refuses it.
fn by_nobody(id: &str) -> Annotation {
    Annotation {
        creator: None,
        ..recorded(id)
    }
}

/// What the graph is to hold of an annotation.
fn held(annotation: &Annotation) -> Annotation {
    intended_graph_annotation(annotation).expect("the graph can hold it")
}

#[test]
fn a_resource_the_graph_does_not_have_is_missing() {
    let listed = resource(&json!({}));
    assert_eq!(of_resource(&listed, None), Some(Divergence::MissingNode));
}

#[test]
fn a_resource_whose_archived_flag_differs_is_named_so_and_one_that_states_none_is_not_archived() {
    let (archived, not, unsaid) = (
        resource(&json!({"archived": true})),
        resource(&json!({"archived": false})),
        resource(&json!({})),
    );
    let differs = Some(Divergence::ArchivedMismatch);
    assert_eq!(of_resource(&archived, Some(&not)), differs);
    assert_eq!(of_resource(&not, Some(&archived)), differs);
    assert_eq!(of_resource(&archived, Some(&unsaid)), differs);
    assert_eq!(of_resource(&not, Some(&unsaid)), None);
    assert_eq!(of_resource(&archived, Some(&archived)), None);
}

#[test]
fn a_resource_whose_entity_types_differ_is_named_so_and_they_are_a_set() {
    let types = |stated: &[&str]| resource(&json!({"entityTypes": stated}));
    let listed = types(&["Person", "Place"]);
    let differs = Some(Divergence::EntityTypesMismatch);
    assert_eq!(of_resource(&listed, Some(&types(&["Person"]))), differs);
    assert_eq!(of_resource(&types(&["Person"]), Some(&listed)), differs);
    assert_eq!(
        of_resource(&listed, Some(&types(&["Place", "Person"]))),
        None
    );
    // One that states none has none.
    assert_eq!(of_resource(&types(&[]), Some(&resource(&json!({})))), None);
}

#[test]
fn a_resource_that_differs_in_both_is_named_by_the_first() {
    let listed = resource(&json!({"archived": true, "entityTypes": ["Place"]}));
    let in_graph = resource(&json!({}));
    assert_eq!(
        of_resource(&listed, Some(&in_graph)),
        Some(Divergence::ArchivedMismatch)
    );
}

#[test]
fn annotations_the_graph_and_the_record_do_not_both_hold_are_another_set() {
    let (one, other) = (recorded("ann-1"), recorded("ann-2"));
    let differs = Ok(Some(Divergence::AnnotationSetMismatch));
    let both = [one.clone(), other.clone()];
    // One the graph lost, one the record does not hold, and one in the other's place.
    assert_eq!(of_annotations(&both, &[held(&one)]), differs);
    assert_eq!(
        of_annotations(&both[..1], &[held(&one), held(&other)]),
        differs
    );
    assert_eq!(of_annotations(&both[..1], &[held(&other)]), differs);
}

#[test]
fn an_annotation_the_record_states_no_creator_of_and_the_graph_does_not_hold_is_no_difference() {
    let (one, nobodys) = (recorded("ann-1"), by_nobody("ann-2"));
    // The fold refused it, so the graph is as the record leaves it.
    assert_eq!(
        of_annotations(std::slice::from_ref(&nobodys), &[]),
        Ok(None)
    );
    let of_record = [one.clone(), nobodys];
    assert_eq!(of_annotations(&of_record, &[held(&one)]), Ok(None));
}

#[test]
fn an_annotation_in_the_graph_whose_creator_the_record_does_not_state_is_named_so() {
    let in_graph = held(&recorded("ann-1"));
    let differs = Ok(Some(Divergence::AnnotationCreatorUnrecorded));
    let of_record = [by_nobody("ann-1"), by_nobody("ann-2")];
    // The graph can hold nothing of it: that is the reason, and no failure of the pass.
    let graph = std::slice::from_ref(&in_graph);
    assert_eq!(of_annotations(&of_record[..1], graph), differs);
    // And so it is beside another the graph rightly does not hold.
    assert_eq!(of_annotations(&of_record, graph), differs);
}

#[test]
fn an_annotation_no_creator_is_recorded_of_hides_no_other_difference_of_the_two_sets() {
    let (one, other) = (recorded("ann-1"), recorded("ann-2"));
    let differs = Ok(Some(Divergence::AnnotationSetMismatch));
    let of_record = [one.clone(), by_nobody("ann-3")];
    // One the graph lost, one the record does not hold, and one in the other's place.
    assert_eq!(of_annotations(&of_record, &[]), differs);
    assert_eq!(
        of_annotations(&of_record, &[held(&one), held(&other)]),
        differs
    );
    assert_eq!(of_annotations(&of_record, &[held(&other)]), differs);
}

#[test]
fn an_annotation_that_is_not_what_the_graph_is_to_hold_of_it_is_named_so() {
    let of_record = recorded("ann-1");
    let differs = Ok(Some(Divergence::AnnotationContentMismatch));
    let rewritten = Annotation {
        body: None,
        ..held(&of_record)
    };
    let made_at_another_time = Annotation {
        created: "2021-03-04T05:06:07.000Z".to_owned(),
        ..held(&of_record)
    };
    let made_by_nobody = Annotation {
        generator: None,
        ..held(&of_record)
    };
    let made_with_nothing = Annotation {
        instrument: None,
        ..held(&of_record)
    };
    let of_record = std::slice::from_ref(&of_record);
    for in_graph in [
        rewritten,
        made_at_another_time,
        made_by_nobody,
        made_with_nothing,
    ] {
        let graph = std::slice::from_ref(&in_graph);
        assert_eq!(of_annotations(of_record, graph), differs, "{in_graph:?}");
    }
}

#[test]
fn what_the_record_holds_and_the_graph_is_not_to_hold_is_no_difference() {
    let (one, other) = (recorded("ann-1"), recorded("ann-2"));
    // Each agent's name, who is responsible for it and the order of its tags are the record's alone.
    assert_ne!(held(&one), one);
    let of_record = [one.clone(), other.clone()];
    // And neither answers its annotations in an order that says anything.
    assert_eq!(
        of_annotations(&of_record, &[held(&other), held(&one)]),
        Ok(None)
    );
    assert_eq!(of_annotations(&[], &[]), Ok(None));
}

#[test]
fn an_agent_s_name_in_the_record_s_view_is_no_difference_from_a_graph_that_names_no_one() {
    // Stated here, and not by the codec, which the comparison is made with.
    let in_graph: Annotation = read_as(json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": "ann-1",
        "motivation": "linking",
        "target": {
            "source": "res-1",
            "selector": {"type": "TextQuoteSelector", "exact": "some words"},
        },
        "body": [
            {"type": "TextualBody", "value": "County", "purpose": "tagging"},
            {"type": "TextualBody", "value": "Place", "purpose": "tagging"},
            {"type": "SpecificResource", "source": "res-2", "purpose": "linking"},
        ],
        "creator": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
        "created": "2020-03-04T05:06:07.000Z",
        "generator": {"@type": "Software", "@id": WORKER},
        "instrument": instrument(),
    }))
    .expect("what the graph holds is an annotation");
    assert_eq!(of_annotations(&[recorded("ann-1")], &[in_graph]), Ok(None));
}

#[test]
fn an_annotation_the_codec_refuses_for_another_reason_fails_the_pass() {
    let in_graph = held(&recorded("ann-1"));
    let of_record = Annotation {
        created: String::new(),
        ..recorded("ann-1")
    };
    let refused = of_annotations(&[of_record], &[in_graph]);
    assert!(
        matches!(
            refused,
            Err(CodecError::Missing {
                field: "created",
                ..
            })
        ),
        "{refused:?}"
    );
}

// ── Conversations ──────────────────────────────────────────────────────

/// When the first turn of the conversation here was recorded.
const BEGAN: &str = "2020-03-04T05:06:01.000Z";

/// A resource, and the content it had.
fn at_checksum(resource: &str) -> Value {
    json!({"resourceId": resource, "contentChecksum": "sha256:abc"})
}

/// What the log of a conversation of two turns has the graph hold: a
/// question, a run whose model was given two texts, what the run called, the
/// answer, and the name the conversation was given.
fn logged() -> Logged {
    let mut logged = Logged::default();
    for (sequence, (kind, payload)) in (1..).zip([
        (
            "yield:turn-added",
            json!({"turnId": "t-1", "message": at_checksum("res-asked")}),
        ),
        (
            "conversation:run-started",
            json!({
                "runId": "r-1", "answersTurnId": "t-1", "shownFromTurnId": "t-1",
                "given": [at_checksum("res-text"), at_checksum("res-tools")],
            }),
        ),
        (
            "conversation:tools-called",
            json!({"runId": "r-1", "calls": [{"callId": "k-1", "tool": "browse", "arguments": {}}]}),
        ),
        (
            "yield:turn-added",
            json!({
                "turnId": "t-2", "priorTurnId": "t-1", "runId": "r-1",
                "message": at_checksum("res-answered"),
            }),
        ),
        ("mark:conversation-named", json!({"name": "Rivers"})),
    ]) {
        let mut payload = payload;
        payload["conversationId"] = json!("c-1");
        let event: StoredEventResponse = read_as(json!({
            "id": format!("evt-{sequence}"),
            "type": kind,
            "timestamp": BEGAN,
            "userId": "did:web:example.org:users:ada",
            "version": 1,
            "payload": payload,
            "metadata": {"sequenceNumber": sequence},
        }))
        .expect("a scenario's event is recorded");
        logged.take(&event).expect("the fold takes it");
    }
    logged
}

/// A turn, as the graph holds one.
fn turn(turn: &str, prior: Option<&str>, message: &str) -> (TurnId, GraphTurn) {
    let turn_id = |id: &str| TurnId::new(id).expect("an id");
    let held = GraphTurn {
        prior_turn_id: prior.map(turn_id),
        resource_id: ResourceId::new(message).expect("an id"),
    };
    (turn_id(turn), held)
}

/// A conversation of these turns, given these texts, as the graph holds one.
fn conversation<const N: usize>(
    turns: [(TurnId, GraphTurn); N],
    given: &[&str],
) -> GraphConversation {
    GraphConversation {
        created: BEGAN.to_owned(),
        turns: BTreeMap::from(turns),
        given: given
            .iter()
            .map(|text| ResourceId::new(*text).expect("an id"))
            .collect::<BTreeSet<_>>(),
    }
}

#[test]
fn a_conversation_that_is_what_its_log_says_is_no_difference() {
    let (asked, answered) = (
        turn("t-1", None, "res-asked"),
        turn("t-2", Some("t-1"), "res-answered"),
    );
    // Its texts are a set. What a run called and what it is named are the record's alone.
    let held = conversation([answered, asked], &["res-tools", "res-text"]);
    assert_eq!(of_conversation(&logged(), Some(&held)), None);
}

#[test]
fn a_conversation_the_graph_does_not_have_is_missing() {
    assert_eq!(
        of_conversation(&logged(), None),
        Some(Divergence::MissingConversation)
    );
}

#[test]
fn a_conversation_whose_turns_are_other_than_its_logs_is_named_so() {
    let asked = || turn("t-1", None, "res-asked");
    let answered = || turn("t-2", Some("t-1"), "res-answered");
    let given = ["res-text", "res-tools"];
    for held in [
        // One the graph lost, and one its log does not hold.
        conversation([asked()], &given),
        conversation([asked(), answered(), turn("t-3", None, "res-3")], &given),
        // One after no other, and one with another message.
        conversation([asked(), turn("t-2", None, "res-answered")], &given),
        conversation([asked(), turn("t-2", Some("t-1"), "res-3")], &given),
        // And it is named so whatever texts were given in it.
        conversation([asked()], &[]),
    ] {
        assert_eq!(
            of_conversation(&logged(), Some(&held)),
            Some(Divergence::ConversationTurnsMismatch),
            "{held:?}"
        );
    }
}

#[test]
fn a_conversation_given_other_texts_than_its_log_says_is_named_so() {
    for given in [
        &["res-text"][..],
        &["res-text", "res-tools", "res-3"],
        &["res-text", "res-3"],
    ] {
        let held = conversation(
            [
                turn("t-1", None, "res-asked"),
                turn("t-2", Some("t-1"), "res-answered"),
            ],
            given,
        );
        assert_eq!(
            of_conversation(&logged(), Some(&held)),
            Some(Divergence::ConversationGivenMismatch),
            "{given:?}"
        );
    }
}
