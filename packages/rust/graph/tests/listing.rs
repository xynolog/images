//! A listing of resources, and the order of annotations and conversations, by themselves,
//! where Protocol's graph store table says nothing. The table states listings read through a store (what a
//! listing keeps, its total, its order, its ties, its pages and its search)
//! and xynolog-graph-drivers' `tests/store_cases` holds every store to it,
//! the memory store's listing, which is this one, among them: none of that
//! is restated here. The table states no resource without an archived flag
//! or a date, none created at what is no time, and no moment written at
//! another offset than UTC's: those are held here alone.

use serde_json::{Value, json};
use xynolog::read_as;
use xynolog::types::{Annotation, ConversationId, ResourceDescriptor};
use xynolog_graph::listing::{newest_first, query_resources, references_newest_first};
use xynolog_graph::store::{GraphError, Reference, ResourceQuery};

/// A resource as the Weaver gives one to the graph, with `fields` in place
/// of its own.
fn resource(id: &str, fields: Value) -> ResourceDescriptor {
    let mut stated = json!({
        "@context": "https://schema.org/",
        "@id": id,
        "name": "A resource",
        "entityTypes": ["Person"],
        "representations": [{"mediaType": "text/plain", "checksum": "sha256:c", "rel": "display"}],
        "archived": false,
        "dateCreated": "2020-03-04T05:06:07.000Z",
        "wasAttributedTo": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
    });
    let (Value::Object(stated_fields), Value::Object(given)) = (&mut stated, fields) else {
        panic!("a resource and its fields are objects");
    };
    stated_fields.extend(given);
    read_as(stated).expect("a resource the protocol states")
}

fn query() -> ResourceQuery {
    ResourceQuery {
        entity_types: Vec::new(),
        search: None,
        archived: None,
        offset: 0,
        limit: 20,
    }
}

/// The names of what a listing answers, in its order.
fn names(resources: &[ResourceDescriptor], query: &ResourceQuery) -> Vec<String> {
    query_resources(resources.to_vec(), query)
        .expect("the resources are listed")
        .resources
        .into_iter()
        .map(|listed| listed.name)
        .collect()
}

#[test]
fn a_resource_that_states_no_archived_flag_is_not_archived() {
    let mut unflagged = resource("a", json!({"name": "Unflagged"}));
    unflagged.archived = None;
    let not_archived = ResourceQuery {
        archived: Some(false),
        ..query()
    };
    assert_eq!(names(&[unflagged], &not_archived), ["Unflagged"]);
}

#[test]
fn a_resource_with_no_date_is_listed_after_every_dated_one() {
    let mut undated = resource("undated", json!({"name": "Undated"}));
    undated.date_created = None;
    let resources = [
        undated,
        resource(
            "ancient",
            json!({"name": "Ancient", "dateCreated": "0001-01-01T00:00:00.000Z"}),
        ),
    ];
    assert_eq!(names(&resources, &query()), ["Ancient", "Undated"]);
}

#[test]
fn a_resource_created_at_what_is_no_time_is_refused_and_not_placed() {
    let resources = vec![resource(
        "garbled",
        json!({"name": "Garbled", "dateCreated": "last Tuesday"}),
    )];
    match query_resources(resources, &query()) {
        Err(GraphError::ResourceUndated {
            resource_id,
            created,
        }) => assert_eq!(
            (resource_id.as_str(), created.as_str()),
            ("garbled", "last Tuesday")
        ),
        other => panic!("a resource created at no time is listed: {other:?}"),
    }
}

#[test]
fn a_moment_written_at_another_offset_is_placed_by_the_instant_it_names() {
    // Newest first by the text of their dates: tie-b, earlier, tie-a, later.
    // By the instants they name: tie-a and tie-b at one moment, and so by
    // id, then later, then earlier.
    let resources = [
        resource(
            "earlier",
            json!({"name": "earlier", "dateCreated": "2026-01-01T00:30:00.000+01:00"}),
        ),
        resource(
            "later",
            json!({"name": "later", "dateCreated": "2025-12-31T23:45:00.000Z"}),
        ),
        resource(
            "tie-b",
            json!({"name": "tie-b", "dateCreated": "2026-01-01T01:00:00.000+01:00"}),
        ),
        resource(
            "tie-a",
            json!({"name": "tie-a", "dateCreated": "2026-01-01T00:00:00.000Z"}),
        ),
    ];
    assert_eq!(
        names(&resources, &query()),
        ["tie-a", "tie-b", "later", "earlier"]
    );
}

fn annotation(id: &str, created: &str) -> Annotation {
    read_as(json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": id,
        "motivation": "highlighting",
        "target": {"source": "res-on"},
        "created": created,
    }))
    .expect("an annotation the protocol states")
}

#[test]
fn annotations_are_placed_by_the_instant_each_was_made_and_not_by_its_text() {
    // Newest first by the text of their dates: tie-b, earlier, tie-a, later.
    let placed = newest_first(vec![
        annotation("earlier", "2026-01-01T00:30:00.000+01:00"),
        annotation("later", "2025-12-31T23:45:00.000Z"),
        annotation("tie-b", "2026-01-01T01:00:00.000+01:00"),
        annotation("tie-a", "2026-01-01T00:00:00.000Z"),
    ])
    .expect("each has a place");
    assert_eq!(
        placed
            .iter()
            .map(|annotation| annotation.id.as_str())
            .collect::<Vec<_>>(),
        ["tie-a", "tie-b", "later", "earlier"]
    );
}

#[test]
fn an_annotation_made_at_what_is_no_time_is_refused_and_not_placed() {
    match newest_first(vec![annotation("garbled", "last Tuesday")]) {
        Err(GraphError::AnnotationUndated {
            annotation_id,
            created,
        }) => assert_eq!(
            (annotation_id.as_str(), created.as_str()),
            ("garbled", "last Tuesday")
        ),
        other => panic!("an annotation made at no time is placed: {other:?}"),
    }
}

fn conversation(id: &str) -> ConversationId {
    ConversationId::new(id).expect("an id")
}

#[test]
fn annotations_and_conversations_are_placed_together_by_the_instant_and_then_by_id() {
    let placed = references_newest_first(
        vec![
            annotation("earlier", "2026-01-01T00:30:00.000+01:00"),
            annotation("tie-b", "2026-01-01T01:00:00.000+01:00"),
        ],
        [
            ("tie-a", "2026-01-01T00:00:00.000Z"),
            ("tie-c", "2026-01-01T00:00:00Z"),
        ]
        .map(|(id, began)| (conversation(id), began.to_owned()))
        .into(),
    )
    .expect("each has a place");
    let ids: Vec<&str> = placed
        .iter()
        .map(|reference| match reference {
            Reference::Annotation(annotation) => annotation.id.as_str(),
            Reference::Conversation(id) => id.as_str(),
        })
        .collect();
    assert_eq!(ids, ["tie-a", "tie-b", "tie-c", "earlier"]);
}

#[test]
fn a_conversation_that_began_at_what_is_no_time_is_refused_and_not_placed() {
    let garbled = [(conversation("garbled"), "last Tuesday".to_owned())];
    match references_newest_first(Vec::new(), garbled.into()) {
        Err(GraphError::ConversationUndated {
            conversation_id,
            created,
        }) => assert_eq!(
            (conversation_id.as_str(), created.as_str()),
            ("garbled", "last Tuesday")
        ),
        other => panic!("a conversation begun at no time is placed: {other:?}"),
    }
}
