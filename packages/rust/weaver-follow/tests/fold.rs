//! What the fold does that no case of Protocol's fold table states. Each test
//! is a rule the table could hold as a row.

use serde_json::{Map, Value, json};
use xynolog::read_as;
use xynolog::types::{
    Annotation, AnnotationId, Instrument, ResourceDescriptor, ResourceId, StoredEventResponse,
};
use xynolog_weaver_follow::fold::{Become, Fold, Refused, Tagged, Unfolded, Write, fold};

const RECORDED: &str = "2021-06-07T08:09:10.000Z";

/// A recorded event of `event_type`, of `resource` where it names one.
fn event(event_type: &str, resource: Option<&str>, payload: Value) -> StoredEventResponse {
    let mut event = json!({
        "id": "evt-1",
        "type": event_type,
        "timestamp": RECORDED,
        "userId": "did:web:example.org:agents:xynolog-worker",
        "version": 1,
        "payload": payload,
        "metadata": {"sequenceNumber": 2},
    });
    if let Some(resource) = resource {
        event["resourceId"] = Value::from(resource);
    }
    read_as(event).expect("the event is a stored event")
}

/// What a `yield:created` records of a resource, made by the person who asked
/// for it.
fn created() -> Value {
    let ada = json!({"@type": "Person", "@id": "did:web:example.org:users:ada"});
    json!({
        "name": "Name of res-1",
        "format": "text/markdown",
        "contentChecksum": "sha256:res-1",
        "generator": ada,
        "creator": ada,
        "wasAttributedTo": ada,
    })
}

fn annotation_id() -> AnnotationId {
    AnnotationId::new("ann-1").expect("ann-1 is an annotation's id")
}

/// The reference ann-1 on res-1, tagged `Person` and linked to res-2, as the
/// graph holds it.
fn held_reference() -> Annotation {
    read_as(json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": "ann-1",
        "motivation": "linking",
        "target": {"source": "res-1"},
        "creator": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
        "created": "2020-03-04T05:06:07.000Z",
        "body": [
            {"type": "TextualBody", "value": "Person", "purpose": "tagging"},
            {"type": "SpecificResource", "source": "res-2", "purpose": "linking"},
        ],
    }))
    .expect("the reference is an annotation")
}

/// What a body update of ann-1 makes of the reference the graph holds.
fn body_updated(operations: Value) -> Become {
    let updated = event(
        "mark:body-updated",
        Some("res-1"),
        json!({"annotationId": "ann-1", "operations": operations}),
    );
    let Ok(Fold::OnAnnotation(annotation_id, annotated)) = fold(&updated) else {
        panic!("a body update turns on the annotation the graph holds");
    };
    assert_eq!(annotation_id, self::annotation_id());
    annotated
        .given(Some(&held_reference()))
        .expect("a body update of an annotation the graph holds is not refused")
}

fn updates(body: Value) -> Map<String, Value> {
    let Value::Object(updates) = json!({"body": body, "modified": RECORDED}) else {
        unreachable!("an object is written as one");
    };
    updates
}

#[test]
fn an_event_of_a_resource_that_names_no_resource_is_refused() {
    for (event_type, payload) in [
        ("yield:created", created()),
        ("mark:archived", json!({})),
        ("mark:unarchived", json!({})),
        ("mark:entity-tag-added", json!({"entityType": "Place"})),
        ("mark:entity-tag-removed", json!({"entityType": "Place"})),
    ] {
        assert_eq!(
            fold(&event(event_type, None, payload)),
            Err(Unfolded::Refused(Refused::NoResource)),
            "{event_type}"
        );
    }
}

#[test]
fn an_annotation_the_graph_holds_already_is_not_made_again_even_where_its_event_records_no_creator()
{
    let mut uncredited = held_reference();
    uncredited.creator = None;
    let added = event(
        "mark:added",
        Some("res-1"),
        json!({"annotation": uncredited}),
    );
    let Ok(Fold::OnAnnotation(annotation_id, annotated)) = fold(&added) else {
        panic!("an annotation added turns on whether the graph holds it");
    };
    assert_eq!(annotation_id, self::annotation_id());
    assert_eq!(
        annotated.clone().given(Some(&held_reference())),
        Ok(Become::AsItIs)
    );
    assert_eq!(
        annotated.given(None),
        Err(Refused::NoCreator(self::annotation_id()))
    );
}

#[test]
fn what_an_annotation_was_made_with_is_what_its_event_says_and_not_what_its_payload_does() {
    let of_payload = Annotation {
        instrument: Some(vec![Instrument::new("gemma3:27b")]),
        ..held_reference()
    };
    for said in [None, Some(vec![Instrument::new("Apple Pencil")])] {
        let added = StoredEventResponse {
            instrument: said.clone(),
            ..event(
                "mark:added",
                Some("res-1"),
                json!({"annotation": of_payload}),
            )
        };
        let Ok(Fold::OnAnnotation(_, annotated)) = fold(&added) else {
            panic!("an annotation added turns on whether the graph holds it");
        };
        let stored = Annotation {
            instrument: said,
            ..held_reference()
        };
        assert_eq!(
            annotated.given(None),
            Ok(Become::Written(Write::StoreAnnotation(Box::new(stored))))
        );
    }
}

#[test]
fn a_body_update_of_an_annotation_the_graph_does_not_hold_is_passed_by() {
    let updated = event(
        "mark:body-updated",
        Some("res-1"),
        json!({"annotationId": "ann-1", "operations": [
            {"op": "add", "item": {"type": "SpecificResource", "source": "res-3", "purpose": "linking"}},
        ]}),
    );
    let Ok(Fold::OnAnnotation(_, annotated)) = fold(&updated) else {
        panic!("a body update turns on the annotation the graph holds");
    };
    assert_eq!(annotated.given(None), Ok(Become::PassedBy));
}

#[test]
fn an_operation_finds_the_item_the_body_holds_whatever_purpose_it_names() {
    assert_eq!(
        body_updated(json!([
            {"op": "remove", "item": {"type": "SpecificResource", "source": "res-2", "purpose": "identifying"}},
            {"op": "remove", "item": {"type": "TextualBody", "value": "Person"}},
        ])),
        Become::Written(Write::UpdateAnnotation(annotation_id(), updates(json!([]))))
    );
}

#[test]
fn a_replace_of_an_item_the_body_does_not_hold_leaves_the_body_as_it_was_and_dates_it() {
    assert_eq!(
        body_updated(json!([
            {
                "op": "replace",
                "oldItem": {"type": "SpecificResource", "source": "res-9", "purpose": "linking"},
                "newItem": {"type": "SpecificResource", "source": "res-3", "purpose": "linking"},
            },
        ])),
        Become::Written(Write::UpdateAnnotation(
            annotation_id(),
            updates(json!([
                {"type": "TextualBody", "value": "Person", "purpose": "tagging"},
                {"type": "SpecificResource", "source": "res-2", "purpose": "linking"},
            ]))
        ))
    );
}

#[test]
fn an_entity_tag_of_a_resource_the_graph_does_not_hold_changes_nothing() {
    for (event_type, tagged) in [
        ("mark:entity-tag-added", Tagged::Added("Place".to_owned())),
        (
            "mark:entity-tag-removed",
            Tagged::Removed("Place".to_owned()),
        ),
    ] {
        let resource_id = ResourceId::new("res-1").expect("res-1 is a resource's id");
        assert_eq!(
            fold(&event(
                event_type,
                Some("res-1"),
                json!({"entityType": "Place"})
            )),
            Ok(Fold::OnResource(resource_id, tagged.clone())),
            "{event_type}"
        );
        assert_eq!(tagged.given(None), Become::AsItIs, "{event_type}");
    }
}

#[test]
fn a_tag_the_resource_holds_already_added_or_one_it_does_not_hold_removed_changes_nothing() {
    let tagged_person: ResourceDescriptor = read_as(json!({
        "@context": "https://schema.org/",
        "@id": "res-1",
        "name": "Name of res-1",
        "entityTypes": ["Person"],
        "representations": [{"rel": "display", "mediaType": "text/markdown", "checksum": "ab12"}],
    }))
    .expect("res-1 is a resource");
    assert_eq!(
        Tagged::Added("Person".to_owned()).given(Some(&tagged_person)),
        Become::AsItIs
    );
    assert_eq!(
        Tagged::Removed("Place".to_owned()).given(Some(&tagged_person)),
        Become::AsItIs
    );
}

#[test]
fn an_event_whose_payload_is_not_its_type_s_is_unread_and_not_refused() {
    // One of them is of a resource that does not say who it is by: the graph makes no one up.
    let mut by_nobody = created();
    by_nobody
        .as_object_mut()
        .expect("a payload is an object")
        .remove("wasAttributedTo");
    for (event_type, payload) in [("mark:removed", json!({})), ("yield:created", by_nobody)] {
        let folded = fold(&event(event_type, Some("res-1"), payload));
        assert!(
            matches!(folded, Err(Unfolded::Unread(_))),
            "{event_type}: {folded:?}"
        );
    }
}
