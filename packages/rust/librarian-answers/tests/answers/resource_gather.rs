//! Gathering around a resource (protocol/contract/LIBRARIAN.md § Gathering
//! around a resource), and what it waits for the Smelter (§ The waits).

use std::time::Duration;

use serde_json::{Value, json};
use xynolog::types::SmeltSettledOutcome::{Indexed, Skipped};
use xynolog_graph::store::Reference;
use xynolog_librarian_answers::knowledge_graph::RESOURCE_CEILING;
use xynolog_librarian_answers::prompts::{ReferenceSuggestions, ResourceSummary};
use xynolog_librarian_answers::reads::{Projection, Unsignalled};
use xynolog_librarian_answers::replies::SUGGESTION_ELEMENT;
use xynolog_logging::testing::logging;
use xynolog_vectors::store::{Declined, ResourceStamp, SearchFilter, SearchOptions};

use crate::doubles::{
    Call, IndexFailure, Text, conversation_id, described, extracted, for_a_text, hit, id, reference,
};
use crate::gathering::{SETTLE, World, checksum, link, nodes, said, stored, stored_pdf};

const QUAY: &str = "res-quay";
const FERRY: &str = "res-ferry";
const TIDES: &str = "res-tides";
const COPY: &str = "res-copy";
const TEXT: &str = "A ferry leaves the quay at dawn.";

/// The graph one link out, content and no summary, with `more` over them.
fn options(more: Value) -> Value {
    let mut stated =
        json!({"depth": 1, "maxResources": 10, "includeContent": true, "includeSummary": false});
    for (member, value) in more.as_object().expect("more options are an object") {
        stated[member] = value.clone();
    }
    stated
}

/// A world that holds the quay, its text, and nothing it links to.
fn quay(more: Value) -> World {
    let quay = stored(QUAY, "The quay", more);
    let mut world = World::empty();
    world.records(&quay);
    world.says(QUAY, TEXT);
    world.connects(&quay, &[]);
    world
}

/// A world in which the quay links to the ferry and the ferry to the tides,
/// and each has a text.
fn crossing() -> World {
    let quay = stored(QUAY, "The quay", json!({}));
    let ferry = stored(FERRY, "The ferry", json!({}));
    let tides = stored(TIDES, "The tides", json!({}));
    let mut world = World::empty();
    for resource in [&quay, &ferry, &tides] {
        world.records(resource);
        let name = resource.id.as_str();
        world.says(name, &format!("The text of {name}."));
    }
    world.connects(&quay, &[&ferry]);
    world.connects(&ferry, &[&tides]);
    world.connects(&tides, &[]);
    world
}

async fn gathered(world: &World, more: Value) -> Value {
    said(world.around_resource(QUAY, options(more)).await)
}

async fn refusal(world: &World) -> String {
    let refused = world.around_resource(QUAY, options(json!({}))).await;
    refused.expect_err("the gather fails").to_string()
}

fn searched(limit: usize, excluding: &[&str]) -> (xynolog::types::ResourceId, SearchOptions) {
    let filter = (!excluding.is_empty()).then(|| SearchFilter {
        exclude_entity_types: excluding.iter().map(ToString::to_string).collect(),
        ..SearchFilter::default()
    });
    let options = SearchOptions {
        limit,
        score_threshold: Some(0.5),
        filter,
    };
    (id(QUAY), options)
}

/// The points an index holds of the quay, made of the bytes of a checksum.
fn stamp(checksum: &str) -> ResourceStamp {
    ResourceStamp {
        content_checksum: Some(checksum.to_owned()),
        anchored_text_checksum: None,
        media_type: Some("text/plain".to_owned()),
        entity_types: Vec::new(),
        machine_read: false,
    }
}

#[tokio::test]
async fn a_gather_answers_the_resource_its_text_the_graph_and_the_texts_of_what_it_links_to() {
    let mut world = quay(json!({}));
    let ferry = stored(FERRY, "The ferry", json!({}));
    let tides = stored(TIDES, "The tides", json!({}));
    let gone = described("res-gone", json!({}));
    world.connects(
        &stored(QUAY, "The quay", json!({})),
        &[&ferry, &gone, &tides],
    );
    world.records(&ferry);
    world.says(FERRY, "It sails at dawn.");
    // A text with nothing in it is not held among the related texts.
    world.records(&tides);
    world.says(TIDES, "");

    let said = gathered(&world, json!({})).await;

    assert_eq!(said["focus"]["kind"], "resource");
    assert_eq!(said["focus"]["resource"]["@id"], QUAY);
    assert_eq!(
        said["focus"]["content"],
        json!({"main": TEXT, "related": {FERRY: "It sails at dawn."}})
    );
    assert!(said["focus"].get("summary").is_none());
    assert!(said["focus"].get("suggestedReferences").is_none());
    assert_eq!(nodes(&said), [QUAY, FERRY, "res-gone", TIDES]);
    assert_eq!(said["metadata"], json!({"resourceType": "document"}));
    assert!(said.get("semanticContext").is_none());
    assert_eq!(world.read_bytes_of(), [QUAY, FERRY, TIDES]);
    assert!(world.model.asked.all().is_empty());
    assert_eq!(world.index.asked_alike.all(), [searched(10, &[])]);
}

#[tokio::test]
async fn a_resource_with_no_view_or_with_one_that_cannot_be_read_fails_the_gather() {
    assert_eq!(refusal(&World::empty()).await, "Resource not found");
    let mut unread = quay(json!({}));
    unread.record.unread = vec![id(QUAY)];
    assert_eq!(refusal(&unread).await, "the Archivist did not answer");
}

#[tokio::test]
async fn a_text_that_cannot_be_read_and_a_graph_that_is_not_built_fail_the_gather() {
    let mut no_bytes = quay(json!({}));
    no_bytes.content.held.clear();
    assert_eq!(refusal(&no_bytes).await, "the bytes could not be read");

    let mut no_related_bytes = crossing();
    no_related_bytes.content.held.remove(&id(FERRY));
    assert_eq!(
        refusal(&no_related_bytes).await,
        "the bytes could not be read"
    );

    let mut no_graph = quay(json!({}));
    no_graph.graph.around.clear();
    assert!(refusal(&no_graph).await.contains("nothing states"));
}

#[tokio::test]
async fn a_depth_less_than_1_or_more_than_3_fails_the_gather_and_nothing_is_read() {
    for depth in [0, 4] {
        let world = quay(json!({}));
        let refused = world
            .around_resource(QUAY, options(json!({"depth": depth})))
            .await;
        assert_eq!(
            refused.expect_err("it is refused").to_string(),
            "depth must be between 1 and 3"
        );
        world.unasked();
    }
}

#[tokio::test]
async fn the_graph_reaches_as_many_links_out_as_the_depth_and_the_texts_are_those_of_what_it_reaches()
 {
    let near = crossing();
    let one_out = gathered(&near, json!({"depth": 1})).await;
    assert_eq!(nodes(&one_out), [QUAY, FERRY]);
    assert_eq!(
        one_out["focus"]["content"]["related"],
        json!({FERRY: "The text of res-ferry."})
    );

    let far = crossing();
    let two_out = gathered(&far, json!({"depth": 2})).await;
    assert_eq!(nodes(&two_out), [QUAY, FERRY, TIDES]);
    assert_eq!(
        two_out["focus"]["content"]["related"],
        json!({FERRY: "The text of res-ferry.", TIDES: "The text of res-tides."})
    );
    assert_eq!(far.graph.asked_connections.all(), [id(QUAY), id(FERRY)]);
    assert!(two_out["graph"].get("truncated").is_none());
}

#[tokio::test]
async fn the_related_resources_are_the_nearest_one_fewer_than_max_resources_and_the_graph_is_whole()
{
    let world = crossing();
    let said = gathered(&world, json!({"depth": 2, "maxResources": 2})).await;
    assert_eq!(
        said["focus"]["content"]["related"],
        json!({FERRY: "The text of res-ferry."})
    );
    assert_eq!(world.read_bytes_of(), [QUAY, FERRY]);
    assert_eq!(nodes(&said), [QUAY, FERRY, TIDES]);

    let alone = crossing();
    let said = gathered(&alone, json!({"depth": 2, "maxResources": 1})).await;
    assert_eq!(said["focus"]["content"]["related"], json!({}));
}

#[tokio::test]
async fn a_graph_the_ceiling_cut_says_so_in_the_context() {
    let mut world = quay(json!({}));
    let ferry = stored(FERRY, "The ferry", json!({}));
    world.connects(&stored(QUAY, "The quay", json!({})), &[&ferry]);
    let beyond: Vec<_> = (0..RESOURCE_CEILING)
        .map(|number| described(&format!("res-buoy-{number:03}"), json!({})))
        .collect();
    world.connects(&ferry, &beyond.iter().collect::<Vec<_>>());

    let said = gathered(&world, json!({"depth": 2, "includeContent": false})).await;

    assert_eq!(said["graph"]["truncated"], true);
    assert_eq!(nodes(&said).len(), RESOURCE_CEILING);
}

#[tokio::test]
async fn without_content_no_text_is_read_and_the_focus_states_no_content() {
    let world = quay(json!({}));
    let said = gathered(&world, json!({"includeContent": false})).await;
    assert!(said["focus"].get("content").is_none());
    assert!(world.content.asked.all().is_empty());
    assert_eq!(nodes(&said), [QUAY]);
}

#[tokio::test]
async fn a_text_with_nothing_in_it_is_no_main_content_and_is_not_summarized() {
    let mut world = quay(json!({}));
    world.says(QUAY, "");
    let said = gathered(&world, json!({"includeSummary": true})).await;
    assert_eq!(said["focus"]["content"], json!({"related": {}}));
    assert!(world.model.asked.all().is_empty());
}

/// A world whose model gives a summary and these elements.
fn summarized(elements: Option<Vec<Value>>) -> World {
    let mut world = quay(json!({"entityTypes": ["Place", "Harbour"]}));
    world.model.texts = vec![Some("A quay a ferry leaves from.")];
    world.model.elements = elements;
    world
}

#[tokio::test]
async fn a_summary_and_suggestions_are_asked_of_the_model_when_the_request_asks_for_them() {
    let suggested = vec![
        json!({"suggestion": "Read the timetable"}),
        json!({"suggestion": " Map the crossing "}),
    ];
    for include_content in [true, false] {
        let world = summarized(Some(suggested.clone()));

        let asked = json!({"includeSummary": true, "includeContent": include_content});
        let said = gathered(&world, asked).await;

        assert_eq!(said["focus"]["summary"], "A quay a ferry leaves from.");
        assert_eq!(
            said["focus"]["suggestedReferences"],
            json!(["Read the timetable", "Map the crossing"])
        );
        assert_eq!(said["focus"].get("content").is_some(), include_content);
        assert_eq!(world.read_bytes_of(), [QUAY]);
        let summarizing = ResourceSummary {
            name: "The quay",
            content: TEXT,
            entity_types: &["Place".to_owned(), "Harbour".to_owned()],
        };
        let suggesting = ReferenceSuggestions {
            title: "The quay",
            entity_type: Some("Place"),
            stub: None,
        };
        let for_elements = Call {
            element: Some(SUGGESTION_ELEMENT.clone()),
            ..for_a_text(&suggesting.prompt())
        };
        assert_eq!(
            world.model.asked.all(),
            [for_a_text(&summarizing.prompt()), for_elements]
        );
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test]
async fn a_reply_with_no_suggestion_leaves_the_summary_and_states_no_suggestions() {
    let world = summarized(Some(Vec::new()));
    let said = gathered(&world, json!({"includeSummary": true})).await;
    assert_eq!(said["focus"]["summary"], "A quay a ferry leaves from.");
    assert!(said["focus"].get("suggestedReferences").is_none());
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn a_model_that_answers_the_empty_text_has_given_no_summary_and_has_not_failed() {
    let mut world = summarized(Some(vec![json!({"suggestion": "Read the timetable"})]));
    world.model.texts = vec![Some("")];
    let said = gathered(&world, json!({"includeSummary": true})).await;
    assert!(said["focus"].get("summary").is_none());
    assert_eq!(
        said["focus"]["suggestedReferences"],
        json!(["Read the timetable"])
    );
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn a_model_that_fails_at_either_leaves_the_context_with_neither_and_is_counted_once() {
    let mut no_summary = summarized(Some(vec![json!({"suggestion": "Read the timetable"})]));
    no_summary.model.texts = vec![None];
    for world in [summarized(None), no_summary] {
        let said = gathered(&world, json!({"includeSummary": true})).await;
        assert!(said["focus"].get("summary").is_none());
        assert!(said["focus"].get("suggestedReferences").is_none());
        assert_eq!(said["focus"]["content"]["main"], TEXT);
        assert_eq!(world.degraded.all(), [Projection::Suggestions]);
    }
}

#[tokio::test]
async fn what_is_like_the_resource_is_named_by_its_view_and_states_the_entity_types_excluded() {
    for (excluding, excluded) in [(json!(["Question"]), &["Question"][..]), (json!([]), &[])] {
        let mut world = quay(json!({}));
        world.records(&described(COPY, json!({"name": "The quay, copied"})));
        world.index.alike = vec![Ok(vec![
            hit(COPY, 0.97, TEXT),
            hit("res-gone", 0.7, "lost words"),
        ])];

        let asked = json!({"maxResources": 4, "excludeEntityTypes": excluding});
        let said = gathered(&world, asked).await;

        let mut context = json!({"similar": [{
            "text": TEXT, "resourceId": COPY, "resourceName": "The quay, copied", "score": 0.97,
        }]});
        if !excluded.is_empty() {
            context["excludedEntityTypes"] = json!(excluded);
        }
        assert_eq!(said["semanticContext"], context);
        assert_eq!(world.index.asked_alike.all(), [searched(4, excluded)]);
        // Something was found, so nothing is waited for.
        assert!(world.smelt.asked.all().is_empty());
    }
}

#[tokio::test]
async fn an_index_with_nothing_of_the_resource_is_asked_again_once_the_smelter_has_indexed_its_bytes()
 {
    let mut world = quay(json!({}));
    world.records(&described(COPY, json!({"name": "The quay, copied"})));
    world.smelt.settled = Some(Ok(Some(Indexed)));
    world.index.alike = vec![Ok(Vec::new()), Ok(vec![hit(COPY, 0.97, TEXT)])];

    let said = gathered(&world, json!({})).await;

    let waited = (id(QUAY), checksum(QUAY), SETTLE);
    assert_eq!(world.smelt.asked.all(), [waited]);
    assert_eq!(world.index.asked_alike.all().len(), 2);
    assert_eq!(said["semanticContext"]["similar"][0]["resourceId"], COPY);
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn a_resource_the_smelter_skipped_and_a_wait_that_was_let_go_are_answered_without_asking_again()
 {
    for decision in [Some(Skipped), None] {
        let mut world = quay(json!({}));
        world.smelt.settled = Some(Ok(decision));
        let said = gathered(&world, json!({})).await;
        assert!(said.get("semanticContext").is_none());
        assert_eq!(world.smelt.asked.all().len(), 1);
        assert_eq!(world.index.asked_alike.all().len(), 1);
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_index_that_does_not_settle_within_the_bound_is_counted_and_the_gather_is_answered() {
    logging();
    let mut world = quay(json!({}));
    world.smelt.takes = SETTLE * 2;
    let said = gathered(&world, json!({})).await;
    assert!(said.get("semanticContext").is_none());
    assert_eq!(nodes(&said), [QUAY]);
    assert_eq!(world.index.asked_alike.all().len(), 1);
    assert_eq!(world.degraded.all(), [Projection::Vectors]);
}

#[tokio::test]
async fn a_wait_that_fails_in_any_way_but_running_out_fails_the_gather() {
    let for_the_index = quay(json!({}));
    let mut for_the_text = quay(json!({}));
    for_the_text.records(&stored_pdf(QUAY, "The quay"));
    for_the_text.has_text(QUAY, &[Text::NotYet]);
    for (mut world, reads) in [(for_the_index, 1), (for_the_text, 0)] {
        world.smelt.settled = Some(Err(Unsignalled::Failed("the fold is broken".into())));
        assert_eq!(refusal(&world).await, "the fold is broken");
        assert_eq!(world.index.asked_alike.all().len(), reads);
        assert!(world.degraded.all().is_empty());
    }
}

/// The crossing, where each resource is a PDF that has no text yet, and then
/// has one.
fn crossing_of_pdfs() -> World {
    let mut world = crossing();
    for (resource, name) in [
        (QUAY, "The quay"),
        (FERRY, "The ferry"),
        (TIDES, "The tides"),
    ] {
        world.records(&stored_pdf(resource, name));
        let text = extracted(&format!("The text of {resource}."));
        world.has_text(resource, &[Text::NotYet, text]);
    }
    world
}

#[tokio::test(start_paused = true)]
async fn a_gather_of_many_resources_whose_texts_do_not_come_waits_no_longer_than_a_gather_of_one() {
    logging();
    let one = json!({"includeContent": true, "maxResources": 1});
    for (options, waits) in [(one, 2), (json!({"depth": 2}), 4)] {
        let mut world = crossing_of_pdfs();
        world.smelt.takes = SETTLE * 2;
        let began = tokio::time::Instant::now();

        let said = gathered(&world, options).await;

        assert_eq!(began.elapsed().as_secs(), SETTLE.as_secs());
        assert_eq!(said["focus"]["content"], json!({"related": {}}));
        let waited = world.waited();
        assert_eq!(waited.len(), waits);
        assert_eq!(waited[0], (QUAY.to_owned(), 15.0));
        assert!(waited[1..].iter().all(|(_, within)| *within == 0.0));
        // Of the texts nothing is counted, and of the index that it was gone without.
        assert_eq!(world.degraded.all(), [Projection::Vectors]);
    }
}

#[tokio::test(start_paused = true)]
async fn each_wait_of_a_gather_has_what_the_waits_before_it_left_and_a_model_s_time_is_not_waited()
{
    let mut world = crossing_of_pdfs();
    world.smelt.takes = Duration::from_secs(4);
    world.model.takes = Duration::from_secs(60);
    world.model.texts = vec![Some("It is where the ferry leaves.")];

    let said = gathered(&world, json!({"depth": 2, "includeSummary": true})).await;

    assert_eq!(
        said["focus"]["content"],
        json!({
            "main": "The text of res-quay.",
            "related": {FERRY: "The text of res-ferry.", TIDES: "The text of res-tides."},
        })
    );
    let waited = [(QUAY, 15.0), (FERRY, 11.0), (TIDES, 7.0), (QUAY, 3.0)];
    assert_eq!(
        world.waited(),
        waited.map(|(resource, within)| (resource.to_owned(), within))
    );
}

#[tokio::test]
async fn an_index_that_fails_at_any_read_leaves_the_context_without_what_is_alike_and_is_counted() {
    let mut no_search = quay(json!({}));
    no_search.index.alike = vec![Err(IndexFailure::Unreached)];
    let mut no_stamp = quay(json!({}));
    no_stamp.index.stamp = Some(Err(IndexFailure::Unreached));
    let mut no_skip = quay(json!({}));
    no_skip.index.declined = Some(Err(IndexFailure::Unreached));
    let mut not_again = quay(json!({}));
    not_again.smelt.settled = Some(Ok(Some(Indexed)));
    not_again.index.alike = vec![Ok(Vec::new()), Err(IndexFailure::Unreached)];
    for (world, waits) in [(no_search, 0), (no_stamp, 0), (no_skip, 0), (not_again, 1)] {
        let said = gathered(&world, json!({})).await;
        assert!(said.get("semanticContext").is_none());
        assert_eq!(said["focus"]["content"]["main"], TEXT);
        assert_eq!(world.smelt.asked.all().len(), waits);
        assert_eq!(world.degraded.all(), [Projection::Vectors]);
    }
}

#[tokio::test]
async fn an_index_with_no_such_collection_at_any_read_fails_the_gather() {
    let mut no_search = quay(json!({}));
    no_search.index.alike = vec![Err(IndexFailure::CollectionAbsent)];
    let mut no_stamp = quay(json!({}));
    no_stamp.index.stamp = Some(Err(IndexFailure::CollectionAbsent));
    let mut no_skip = quay(json!({}));
    no_skip.index.declined = Some(Err(IndexFailure::CollectionAbsent));
    let mut not_again = quay(json!({}));
    not_again.smelt.settled = Some(Ok(Some(Indexed)));
    not_again.index.alike = vec![Ok(Vec::new()), Err(IndexFailure::CollectionAbsent)];
    for world in [no_search, no_stamp, no_skip, not_again] {
        assert_eq!(refusal(&world).await, "the index has no such collection");
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test]
async fn a_resource_the_index_holds_the_bytes_of_is_not_waited_for_and_one_of_other_bytes_is() {
    for (held, waits) in [(checksum(QUAY), 0), ("sum-of-what-it-was".to_owned(), 1)] {
        let mut world = quay(json!({}));
        world.index.stamp = Some(Ok(Some(stamp(&held))));
        let said = gathered(&world, json!({})).await;
        assert!(said.get("semanticContext").is_none());
        assert_eq!(world.index.asked_stamps.all(), [id(QUAY)]);
        assert_eq!(world.smelt.asked.all().len(), waits, "{held}");
        // A resource with points is not one that was skipped.
        assert!(world.index.asked_declined.all().is_empty());
    }
}

#[tokio::test]
async fn a_resource_whose_bytes_the_index_remembers_a_skip_of_is_not_waited_for_and_one_of_other_bytes_is()
 {
    for (skipped, waits) in [(checksum(QUAY), 0), ("sum-of-what-it-was".to_owned(), 1)] {
        let mut world = quay(json!({}));
        world.index.declined = Some(Ok(Some(Declined {
            content_checksum: skipped.clone(),
            anchored_text_checksum: None,
            media_type: "text/markdown".to_owned(),
            reason: "empty".to_owned(),
        })));
        let said = gathered(&world, json!({})).await;
        assert!(said.get("semanticContext").is_none());
        assert_eq!(world.index.asked_declined.all(), [id(QUAY)]);
        assert_eq!(world.smelt.asked.all().len(), waits, "{skipped}");
        assert_eq!(world.index.asked_alike.all().len(), 1);
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test]
async fn a_resource_the_smelter_never_indexes_is_not_waited_for_and_the_index_is_not_asked_what_it_holds()
 {
    let uri = format!("file://{QUAY}");
    for described in [
        json!({"representations": [{"rel": "display", "mediaType": "image/png", "storageUri": uri, "checksum": "sum-of-a-chart"}]}),
        json!({"representations": []}),
        json!({"archived": true}),
    ] {
        let world = quay(described);
        let said = gathered(&world, json!({})).await;
        assert!(said.get("semanticContext").is_none());
        assert!(world.index.asked_stamps.all().is_empty());
        assert!(world.smelt.asked.all().is_empty());
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test]
async fn the_language_of_a_context_is_the_one_the_resource_s_display_states() {
    let uri = format!("file://{QUAY}");
    let source = json!({"rel": "source", "mediaType": "text/markdown", "storageUri": "file://quay.md", "checksum": "sum-of-a-source", "language": "fr"});
    for (language, metadata) in [
        ("de", json!({"resourceType": "document", "language": "de"})),
        ("", json!({"resourceType": "document"})),
    ] {
        let display = json!({"rel": "display", "mediaType": "text/plain", "storageUri": uri, "checksum": checksum(QUAY), "language": language});
        let world = quay(json!({"representations": [source, display]}));
        assert_eq!(gathered(&world, json!({})).await["metadata"], metadata);
    }
}

#[tokio::test]
async fn a_related_resource_whose_view_cannot_be_read_is_left_out_and_the_others_are_read() {
    let mut world = crossing();
    world.record.unread = vec![id(FERRY)];
    let said = gathered(&world, json!({"depth": 2})).await;
    assert_eq!(
        said["focus"]["content"]["related"],
        json!({TIDES: "The text of res-tides."})
    );
    assert_eq!(nodes(&said), [QUAY, FERRY, TIDES]);
}

/// A link to the quay, on a resource.
fn cites(annotation: &str, on: &str) -> Reference {
    Reference::Annotation(Box::new(reference(
        annotation,
        on,
        json!({"body": [link(QUAY)]}),
    )))
}

#[tokio::test]
async fn a_gather_is_the_same_whether_or_not_a_conversation_refers_to_what_it_reaches() {
    let gathered_with = async |conversations: &[&str]| {
        let mut world = crossing();
        world.around(QUAY).referenced_by = vec![cites("ann-tides", TIDES)];
        for resource in [QUAY, FERRY, TIDES] {
            let of_it = conversations.iter().map(|id| conversation_id(id));
            world
                .around(resource)
                .referenced_by
                .splice(0..0, of_it.map(Reference::Conversation));
        }
        let said = gathered(&world, json!({"depth": 3})).await;
        assert!(world.record.asked_titles.all().is_empty());
        said
    };
    let apart = gathered_with(&[]).await;
    assert_eq!(gathered_with(&["c-1", "c-2"]).await, apart);
    assert_eq!(nodes(&apart), [QUAY, FERRY, TIDES, "ann-tides"]);
}

#[tokio::test]
async fn a_citing_resource_that_is_a_node_already_is_not_read_for_the_graph_again() {
    let mut world = crossing();
    world.record.unread = vec![id(TIDES)];
    world.around(QUAY).referenced_by = vec![cites("ann-ferry", FERRY), cites("ann-tides", TIDES)];

    let said = gathered(&world, json!({"includeContent": false})).await;

    assert_eq!(nodes(&said), [QUAY, FERRY, "ann-ferry", TIDES, "ann-tides"]);
    assert_eq!(said["graph"]["nodes"][3]["label"], TIDES);
    // The ferry's view is read once, as a related resource; the tides' is asked for as a citing one, and again as a
    // related one.
    assert_eq!(
        world.record.asked.all(),
        [id(QUAY), id(TIDES), id(FERRY), id(TIDES)]
    );
}
