//! What refers to a resource (protocol/contract/LIBRARIAN.md § What refers to
//! a resource).

use std::collections::BTreeMap;

use serde_json::json;
use xynolog::types::{
    AnnotationReference, GatherReferencedByRequest, GetReferencedByResponse, IncomingReference,
    Motivation, ResourceDescriptor,
};
use xynolog_graph::store::Reference;
use xynolog_librarian_answers::referenced_by::answer;
use xynolog_logging::testing::logging;

use crate::doubles::{Around, ById, Graph, HeldRecord, conversation_id, described, id, reference};
use crate::gathering::link;
use crate::table::wire;

const CITED: &str = "res-cited";
const HAWK: &str = "res-hawk";
const KEOKUK: &str = "res-keokuk";

/// An annotation on `on` that links to the resource cited.
fn cites(annotation: &str, on: &str) -> Reference {
    Reference::Annotation(Box::new(reference(
        annotation,
        on,
        json!({"body": [link(CITED)]}),
    )))
}

/// A conversation the resource cited is a message of, or a text given in.
fn conversation(id: &str) -> Reference {
    Reference::Conversation(conversation_id(id))
}

/// As many of them, each on a resource of its own.
fn each_in_turn(count: usize) -> Vec<Reference> {
    (0..count)
        .map(|number| cites(&format!("ann-{number:03}"), &format!("res-{number:03}")))
        .collect()
}

/// A graph that answers these as what refers to the resource cited. It holds
/// two resources, and none of the others these are on.
fn graph(referenced_by: Vec<Reference>) -> Graph {
    let mut by_id: BTreeMap<_, _> = referenced_by
        .iter()
        .filter_map(|reference| match reference {
            Reference::Annotation(annotation) => {
                let on = xynolog::annotations::target_source(&annotation.target);
                Some((on.clone(), ById::HoldsNone))
            }
            Reference::Conversation(_) => None,
        })
        .collect();
    for (resource, name) in [(HAWK, "Black Hawk"), (KEOKUK, "Keokuk")] {
        let held = described(resource, json!({"name": name}));
        by_id.insert(id(resource), ById::Holds(Box::new(held)));
    }
    let around = Around {
        referenced_by,
        ..Around::default()
    };
    Graph {
        by_id,
        around: [(id(CITED), around)].into(),
        ..Graph::default()
    }
}

/// A record that holds the resource cited, and these.
fn record(held: &[ResourceDescriptor]) -> HeldRecord {
    let cited = described(CITED, json!({}));
    let all = std::iter::once(&cited).chain(held);
    HeldRecord::of(all.map(|resource| (resource.clone(), 1)))
}

/// A record that holds the resource cited, and these conversations, each
/// with what it is called.
fn record_of_conversations(titles: &[(&str, &str)]) -> HeldRecord {
    HeldRecord {
        titles: titles
            .iter()
            .map(|(id, title)| (conversation_id(id), (*title).to_owned()))
            .collect(),
        ..record(&[])
    }
}

fn request() -> GatherReferencedByRequest {
    GatherReferencedByRequest::new(id(CITED))
}

fn page(offset: Option<u64>, limit: Option<u16>) -> GatherReferencedByRequest {
    GatherReferencedByRequest {
        offset,
        limit,
        ..request()
    }
}

async fn answered(
    request: &GatherReferencedByRequest,
    graph: &Graph,
    record: &HeldRecord,
) -> GetReferencedByResponse {
    answer(request, graph, record)
        .await
        .expect("the graph and the record answer")
}

/// The ids a reply's page has, and the total, the offset and the limit it
/// states.
fn page_of(reply: &GetReferencedByResponse) -> (Vec<&str>, u64, u64, u64) {
    let ids = reply.referenced_by.iter().map(|entry| match entry {
        IncomingReference::AnnotationReference(annotation) => annotation.id.as_str(),
        IncomingReference::ConversationReference(conversation) => {
            conversation.conversation_id.as_str()
        }
    });
    (ids.collect(), reply.total, reply.offset, reply.limit)
}

/// The entries of a page that has annotations alone, in order.
fn annotations_of(reply: &GetReferencedByResponse) -> Vec<&AnnotationReference> {
    let entries = reply.referenced_by.iter();
    entries
        .map(|entry| match entry {
            IncomingReference::AnnotationReference(annotation) => annotation,
            IncomingReference::ConversationReference(other) => panic!("{other:?} is one of them"),
        })
        .collect()
}

/// The name each entry of such a page states, in order.
fn names_of(reply: &GetReferencedByResponse) -> Vec<Option<&str>> {
    let entries = annotations_of(reply).into_iter();
    entries
        .map(|entry| entry.resource_name.as_deref())
        .collect()
}

#[tokio::test]
async fn a_page_has_an_entry_for_each_annotation_in_the_graph_s_order_and_each_resource_is_read_once()
 {
    let graph = graph(vec![
        cites("ann-2", KEOKUK),
        cites("ann-1", HAWK),
        cites("ann-3", KEOKUK),
    ]);
    let record = record(&[]);

    let reply = answered(&request(), &graph, &record).await;

    let entry = |id: &str, name: &str, on: &str| json!({"kind": "annotation", "id": id, "resourceName": name, "target": {"source": on, "selector": {"exact": "some words"}}});
    assert_eq!(
        wire(&reply),
        json!({
            "referencedBy": [
                entry("ann-2", "Keokuk", KEOKUK),
                entry("ann-1", "Black Hawk", HAWK),
                entry("ann-3", "Keokuk", KEOKUK),
            ],
            "total": 3,
            "offset": 0,
            "limit": 50,
        })
    );
    assert_eq!(graph.read.all(), [id(KEOKUK), id(HAWK)]);
    // The graph holds both, so the record is asked of nothing but the resource cited.
    assert_eq!(record.asked.all(), [id(CITED)]);
    assert!(record.asked_titles.all().is_empty());
}

#[tokio::test]
async fn a_conversation_is_an_entry_in_the_graph_s_order_and_a_page_s_are_asked_after_once() {
    let graph = graph(vec![
        conversation("c-3"),
        cites("ann-1", HAWK),
        conversation("c-2"),
        conversation("c-1"),
        cites("ann-2", HAWK),
        conversation("c-0"),
    ]);
    let record = record_of_conversations(&[("c-3", "Waders"), ("c-1", "Gulls"), ("c-0", "Terns")]);

    let reply = answered(&page(None, Some(5)), &graph, &record).await;

    let annotation = |id: &str| json!({"kind": "annotation", "id": id, "resourceName": "Black Hawk", "target": {"source": HAWK, "selector": {"exact": "some words"}}});
    assert_eq!(
        wire(&reply),
        json!({
            "referencedBy": [
                {"kind": "conversation", "conversationId": "c-3", "title": "Waders"},
                annotation("ann-1"),
                // The Archivist does not answer it, and no title is made up.
                {"kind": "conversation", "conversationId": "c-2"},
                {"kind": "conversation", "conversationId": "c-1", "title": "Gulls"},
                annotation("ann-2"),
            ],
            "total": 6,
            "offset": 0,
            "limit": 5,
        })
    );
    let of_the_page = ["c-3", "c-2", "c-1"].map(conversation_id).to_vec();
    assert_eq!(record.asked_titles.all(), [of_the_page]);
    assert_eq!(graph.read.all(), [id(HAWK)]);
}

#[tokio::test]
async fn titles_that_cannot_be_read_are_left_out_of_each_entry_and_the_request_is_answered() {
    logging();
    let graph = graph(vec![
        conversation("c-1"),
        cites("ann-1", HAWK),
        conversation("c-2"),
    ]);
    let record = HeldRecord {
        titles_unread: true,
        ..record_of_conversations(&[("c-1", "Gulls")])
    };

    let reply = answered(&request(), &graph, &record).await;

    let entries = wire(&reply)["referencedBy"].clone();
    assert_eq!(
        entries[0],
        json!({"kind": "conversation", "conversationId": "c-1"})
    );
    assert_eq!(entries[1]["resourceName"], "Black Hawk");
    assert_eq!(
        entries[2],
        json!({"kind": "conversation", "conversationId": "c-2"})
    );
}

#[tokio::test]
async fn a_request_that_states_no_page_is_answered_with_the_first_50_and_how_many_there_are() {
    let reply = answered(&request(), &graph(each_in_turn(51)), &record(&[])).await;

    let (ids, total, offset, limit) = page_of(&reply);
    assert_eq!((ids.len(), total, offset, limit), (50, 51, 0, 50));
    assert_eq!((ids[0], ids[49]), ("ann-000", "ann-049"));
}

#[tokio::test]
async fn a_page_is_the_limit_of_them_that_follow_the_offset() {
    let graph = graph(each_in_turn(5));
    let record = record(&[]);

    let first = answered(&page(None, Some(2)), &graph, &record).await;
    assert_eq!(page_of(&first), (vec!["ann-000", "ann-001"], 5, 0, 2));
    let second = answered(&page(Some(2), Some(2)), &graph, &record).await;
    assert_eq!(page_of(&second), (vec!["ann-002", "ann-003"], 5, 2, 2));
    let last = answered(&page(Some(4), Some(2)), &graph, &record).await;
    assert_eq!(page_of(&last), (vec!["ann-004"], 5, 4, 2));
}

#[tokio::test]
async fn a_page_past_the_last_is_empty_and_still_says_how_many_there_are() {
    for past in [3, u64::MAX] {
        let graph = graph(each_in_turn(3));

        let reply = answered(&page(Some(past), Some(2)), &graph, &record(&[])).await;

        assert_eq!(page_of(&reply), (vec![], 3, past, 2));
        assert!(graph.read.all().is_empty());
    }
}

#[tokio::test]
async fn a_resource_nothing_refers_to_has_an_empty_page_and_a_total_of_0() {
    let reply = answered(&request(), &graph(Vec::new()), &record(&[])).await;

    assert_eq!(page_of(&reply), (vec![], 0, 0, 50));
}

#[tokio::test]
async fn only_the_resources_of_the_page_are_read() {
    let graph = graph(each_in_turn(5));
    let record = record(&[]);

    answered(&page(Some(1), Some(2)), &graph, &record).await;

    assert_eq!(graph.read.all(), [id("res-001"), id("res-002")]);
    // The graph holds neither, so each is asked of the record, and no other is.
    assert_eq!(
        record.asked.all(),
        [id(CITED), id("res-001"), id("res-002")]
    );
}

#[tokio::test]
async fn a_resource_nobody_made_fails_the_request_and_the_graph_is_not_asked() {
    let graph = graph(vec![cites("ann-1", HAWK)]);

    let refused = answer(&request(), &graph, &HeldRecord::default()).await;

    let refused = refused.expect_err("the record holds no such resource");
    assert_eq!(refused.to_string(), "Resource not found");
    assert!(graph.asked_referring.all().is_empty());
}

#[tokio::test]
async fn a_record_that_cannot_be_read_fails_the_request_and_the_graph_is_not_asked() {
    let graph = graph(vec![cites("ann-1", HAWK)]);
    let record = HeldRecord {
        unread: vec![id(CITED)],
        ..record(&[])
    };

    let refused = answer(&request(), &graph, &record).await;

    let refused = refused.expect_err("the record could not be read");
    assert_eq!(refused.to_string(), "the Archivist did not answer");
    assert!(graph.asked_referring.all().is_empty());
}

#[tokio::test]
async fn a_graph_that_fails_to_answer_fails_the_request_and_nothing_else_is_read() {
    let record = record(&[]);

    let refused = answer(&request(), &Graph::default(), &record).await;

    let refused = refused.expect_err("the graph answers nothing").to_string();
    assert!(refused.contains("nothing states"), "{refused}");
    assert_eq!(record.asked.all(), [id(CITED)]);
}

#[tokio::test]
async fn the_graph_is_asked_for_the_motivation_the_request_names_and_for_every_one_where_it_names_none()
 {
    logging();
    for motivation in [None, Some(Motivation::Linking)] {
        let graph = graph(Vec::new());
        let asking = GatherReferencedByRequest {
            motivation,
            ..request()
        };

        answered(&asking, &graph, &record(&[])).await;

        assert_eq!(graph.asked_referring.all(), [(id(CITED), motivation)]);
    }
}

#[tokio::test]
async fn the_words_are_the_quote_selector_s_and_the_empty_text_where_the_target_has_none() {
    let position = json!({"type": "TextPositionSelector", "start": 4, "end": 9});
    let quote = json!({"type": "TextQuoteSelector", "exact": "quick", "prefix": "The "});
    let targets = [
        json!({"source": HAWK, "selector": [position, quote]}),
        json!({"source": HAWK, "selector": position}),
        json!({"source": HAWK}),
        json!(HAWK),
    ];
    let referring = targets.into_iter().enumerate().map(|(number, target)| {
        let more = json!({"body": [link(CITED)], "target": target});
        Reference::Annotation(Box::new(reference(&format!("ann-{number}"), HAWK, more)))
    });

    let reply = answered(&request(), &graph(referring.collect()), &record(&[])).await;

    let said: Vec<(&str, &str)> = annotations_of(&reply)
        .into_iter()
        .map(|entry| {
            let target = &entry.target;
            (target.source.as_str(), target.selector.exact.as_str())
        })
        .collect();
    assert_eq!(said, [(HAWK, "quick"), (HAWK, ""), (HAWK, ""), (HAWK, "")]);
}

#[tokio::test]
async fn a_resource_the_graph_does_not_hold_or_fails_to_read_is_named_by_its_view() {
    logging();
    for by_id in [ById::HoldsNone, ById::Fails] {
        let mut graph = graph(vec![cites("ann-1", HAWK), cites("ann-2", KEOKUK)]);
        graph.by_id.insert(id(HAWK), by_id);
        let held = described(HAWK, json!({"name": "As the view holds it"}));

        let reply = answered(&request(), &graph, &record(&[held])).await;

        let names = [Some("As the view holds it"), Some("Keokuk")];
        assert_eq!(names_of(&reply), names);
    }
}

#[tokio::test]
async fn a_resource_nobody_holds_or_whose_name_is_empty_is_left_unnamed_and_is_still_an_entry() {
    logging();
    let mut graph = graph(vec![cites("ann-1", HAWK), cites("ann-2", KEOKUK)]);
    graph.by_id.insert(id(HAWK), ById::HoldsNone);
    let unnamed = described(KEOKUK, json!({"name": ""}));
    graph
        .by_id
        .insert(id(KEOKUK), ById::Holds(Box::new(unnamed)));

    let reply = answered(&request(), &graph, &record(&[])).await;

    // No name is made up: neither entry states one.
    assert_eq!(
        wire(&reply)["referencedBy"],
        json!([
            {"kind": "annotation", "id": "ann-1", "target": {"source": HAWK, "selector": {"exact": "some words"}}},
            {"kind": "annotation", "id": "ann-2", "target": {"source": KEOKUK, "selector": {"exact": "some words"}}},
        ])
    );
}

#[tokio::test]
async fn a_view_that_cannot_be_read_leaves_its_resource_unnamed_and_the_request_is_answered() {
    logging();
    let mut graph = graph(vec![cites("ann-1", HAWK), cites("ann-2", KEOKUK)]);
    graph.by_id.insert(id(HAWK), ById::HoldsNone);
    let record = HeldRecord {
        unread: vec![id(HAWK)],
        ..record(&[described(HAWK, json!({"name": "As the view holds it"}))])
    };

    let reply = answered(&request(), &graph, &record).await;

    assert_eq!(names_of(&reply), [None, Some("Keokuk")]);
}
