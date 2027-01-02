//! Gathering around an annotation (protocol/contract/LIBRARIAN.md §
//! Gathering around an annotation).

use std::time::Duration;

use serde_json::{Value, json};
use xynolog::types::{GatherAnnotationOptions, GatherAnnotationRequest};
use xynolog_graph::store::Reference;
use xynolog_librarian_answers::prompts::{Relationship, ResourceSummary};
use xynolog_librarian_answers::reads::Projection;
use xynolog_vectors::store::{SearchFilter, SearchOptions, VectorSearchResult};

use crate::doubles::{
    Embedding, IndexFailure, Text, annotation_id, described, extracted, for_a_text, hit, id,
    reference,
};
use crate::gathering::{SETTLE, World, checksum, link, nodes, said, stored, stored_pdf, tag};

const MYTHS: &str = "res-myths";
const OLYMPUS: &str = "res-olympus";
const THEOGONY: &str = "res-theogony";
const ZEUS: &str = "ann-zeus";

const BEFORE: &str = "It is told that ";
const AFTER: &str = " ruled from Olympus.";

/// A character that is one code point, and two UTF-16 code units.
const BOOK: &str = "📖";

fn selected() -> Value {
    json!({"before": BEFORE, "text": "Zeus", "after": AFTER})
}

/// A world that holds the myths, their text, and the reference to Zeus on
/// them, with the body given where it has anything in it.
fn world(body: &[Value]) -> World {
    let myths = stored(MYTHS, "Greek Myths", json!({}));
    let mut world = World::empty();
    world.records(&myths);
    world.says(MYTHS, &format!("{BEFORE}Zeus{AFTER}"));
    world.connects(&myths, &[]);
    let place = json!({"type": "TextPositionSelector", "start": 16, "end": 20});
    let target = json!({"source": MYTHS, "selector": place});
    let mut more = json!({"target": target});
    if !body.is_empty() {
        more["body"] = json!(body);
    }
    let zeus = reference(ZEUS, MYTHS, more);
    world.annotates(MYTHS, &zeus);
    world.counts(&[("Deity", 3), ("Place", 1)]);
    world
}

/// The same, where the reference links to the Theogony, which has the text
/// given.
fn linked(text: &str) -> World {
    let mut world = world(&[link(THEOGONY)]);
    let theogony = stored(THEOGONY, "Theogony", json!({"entityTypes": ["Poem"]}));
    world.records(&theogony);
    world.says(THEOGONY, text);
    world
}

fn request(options: Option<GatherAnnotationOptions>) -> GatherAnnotationRequest {
    GatherAnnotationRequest {
        options,
        ..GatherAnnotationRequest::new(annotation_id(ZEUS), id(MYTHS))
    }
}

async fn gathered(world: &World) -> Value {
    said(world.around_annotation(&request(None)).await)
}

async fn gathered_by(world: &World, options: GatherAnnotationOptions) -> Value {
    said(world.around_annotation(&request(Some(options))).await)
}

async fn refusal(world: &World) -> String {
    let refused = world.around_annotation(&request(None)).await;
    refused.expect_err("the gather fails").to_string()
}

#[tokio::test]
async fn a_gather_answers_the_selection_the_graph_the_frequencies_the_relationship_and_what_is_like_it()
 {
    let mut world = world(&[tag("Deity")]);
    let myths = stored(MYTHS, "Greek Myths", json!({}));
    let olympus = described(OLYMPUS, json!({"name": "Mount Olympus"}));
    world.connects(&myths, &[&olympus]);
    world.records(&described(THEOGONY, json!({"name": "Theogony"})));
    world.records(&described("res-unnamed", json!({"name": ""})));
    world.index.annotations = Some(Ok(vec![
        VectorSearchResult {
            annotation_id: Some(annotation_id("ann-thunderer")),
            entity_types: Some(vec!["Deity".to_owned()]),
            machine_read: true,
            ..hit(THEOGONY, 0.9, "the thunderer")
        },
        // A match whose resource the record does not hold, or names with nothing, is left out.
        hit("res-gone", 0.8, "lost words"),
        hit("res-unnamed", 0.8, "words of nothing"),
    ]));
    world.model.texts = vec![Some("The passage names a god.")];

    let said = gathered(&world).await;

    let focus = &said["focus"];
    assert_eq!(focus["kind"], "annotation");
    assert_eq!(focus["annotation"]["id"], ZEUS);
    assert_eq!(focus["sourceResource"]["@id"], MYTHS);
    assert_eq!(focus["selected"], selected());
    assert!(focus.get("targetResource").is_none());
    assert!(focus.get("targetContext").is_none());
    assert_eq!(nodes(&said), [MYTHS, OLYMPUS, ZEUS]);
    // The graph is one link out: what the myths link to is asked nothing.
    assert_eq!(world.graph.asked_connections.all(), [id(MYTHS)]);
    assert_eq!(
        said["metadata"],
        json!({
            "resourceType": "document",
            "entityTypes": ["Deity"],
            // Of the annotation's own entity types, and of no other the graph counts.
            "entityTypeFrequencies": {"Deity": 3},
        })
    );
    assert_eq!(
        said["inferredRelationshipSummary"],
        "The passage names a god."
    );
    assert_eq!(
        said["semanticContext"],
        json!({"similar": [{
            "text": "the thunderer",
            "resourceId": THEOGONY,
            "resourceName": "Theogony",
            "annotationId": "ann-thunderer",
            "score": 0.9,
            "entityTypes": ["Deity"],
            "machineRead": true,
        }]})
    );

    let relating = Relationship {
        passage: "Zeus",
        connected: &["Mount Olympus"],
        cited_by: &[],
        sibling_entity_types: &[],
        entity_types: &["Deity".to_owned()],
    };
    assert_eq!(world.model.asked.all(), [for_a_text(&relating.prompt())]);
    assert_eq!(world.embedding.asked.all(), ["Zeus"]);
    let like_the_selection = SearchOptions {
        limit: 10,
        score_threshold: Some(0.5),
        filter: Some(SearchFilter {
            exclude_resource_id: Some(id(MYTHS)),
            ..SearchFilter::default()
        }),
    };
    assert_eq!(
        world.index.asked_annotations.all(),
        [(vec![1.0], like_the_selection)]
    );
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn the_relationship_is_asked_for_with_what_cites_the_resource_and_the_types_of_its_other_annotations()
 {
    let mut world = world(&[tag("Deity")]);
    let other = reference("ann-other", MYTHS, json!({"body": [tag("Place")]}));
    world.annotates(MYTHS, &other);
    let cites = reference("ann-cites", THEOGONY, json!({"body": [link(MYTHS)]}));
    world
        .around(MYTHS)
        .referenced_by
        .push(Reference::Annotation(Box::new(cites)));
    world.records(&described(THEOGONY, json!({"name": "Theogony"})));

    gathered(&world).await;

    let relating = Relationship {
        passage: "Zeus",
        connected: &[],
        cited_by: &["Theogony"],
        sibling_entity_types: &["Place".to_owned()],
        entity_types: &["Deity".to_owned()],
    };
    assert_eq!(world.model.asked.all(), [for_a_text(&relating.prompt())]);
}

#[tokio::test]
async fn a_window_less_than_100_or_more_than_5000_fails_the_gather_and_nothing_is_read() {
    for window in [99, 5001] {
        let world = world(&[]);
        let options = GatherAnnotationOptions {
            context_window: Some(window),
            ..GatherAnnotationOptions::default()
        };
        let refused = world.around_annotation(&request(Some(options))).await;
        assert_eq!(
            refused.expect_err("it is refused").to_string(),
            "contextWindow must be between 100 and 5000"
        );
        world.unasked();
    }
}

#[tokio::test]
async fn the_selection_has_as_much_text_on_each_side_as_the_window_and_1000_where_none_is_stated() {
    for (window, cut) in [(Some(100), 100), (Some(5000), 5000), (None, 1000)] {
        let mut world = world(&[]);
        let side = BOOK.repeat(6000);
        world.says(MYTHS, &format!("{side}Zeus{side}"));
        let place = json!({"type": "TextPositionSelector", "start": 6000, "end": 6004});
        let target = json!({"source": MYTHS, "selector": place});
        let zeus = reference(ZEUS, MYTHS, json!({"target": target}));
        world.record.annotations = vec![(id(MYTHS), zeus)];
        let options = GatherAnnotationOptions {
            context_window: window,
            ..GatherAnnotationOptions::default()
        };

        let said = gathered_by(&world, options).await;

        let near = BOOK.repeat(cut);
        assert_eq!(
            said["focus"]["selected"],
            json!({"before": near, "text": "Zeus", "after": near})
        );
    }
}

#[tokio::test]
async fn a_resource_or_an_annotation_that_is_not_there_fails_the_gather() {
    let mut world = world(&[]);
    let elsewhere = reference(ZEUS, OLYMPUS, json!({}));
    world.record.annotations = vec![(id(MYTHS), elsewhere)];
    assert_eq!(
        refusal(&world).await,
        "Annotation target resource ID (res-olympus) does not match expected resource ID (res-myths)"
    );
    world.record.annotations = vec![(id(MYTHS), reference("ann-another", MYTHS, json!({})))];
    assert_eq!(refusal(&world).await, "Annotation not found in view");
    world.record.held.clear();
    assert_eq!(refusal(&world).await, "Source resource not found");
    assert!(world.content.asked.all().is_empty());
}

#[tokio::test]
async fn a_read_the_context_cannot_be_made_without_fails_the_gather() {
    let mut unread = world(&[]);
    unread.record.unread = vec![id(MYTHS)];
    assert_eq!(refusal(&unread).await, "the Archivist did not answer");

    let mut no_bytes = world(&[]);
    no_bytes.content.held.clear();
    assert_eq!(refusal(&no_bytes).await, "the bytes could not be read");

    let mut no_graph = world(&[]);
    no_graph.graph.around.clear();
    assert!(refusal(&no_graph).await.contains("nothing states"));

    let mut no_counts = world(&[]);
    no_counts.graph.entity_types = None;
    assert!(refusal(&no_counts).await.contains("entity types"));
}

#[tokio::test]
async fn a_resource_with_no_stored_bytes_fails_a_gather_that_asks_for_the_selection() {
    let mut world = world(&[]);
    world.records(&described(MYTHS, json!({"name": "Greek Myths"})));
    assert_eq!(
        refusal(&world).await,
        "Source content not found: no storageUri"
    );
}

#[tokio::test]
async fn without_the_source_context_no_text_is_read_and_no_model_and_no_provider_is_asked() {
    let world = world(&[tag("Deity")]);
    let options = GatherAnnotationOptions {
        include_source_context: Some(false),
        ..GatherAnnotationOptions::default()
    };

    let said = gathered_by(&world, options).await;

    assert!(said["focus"].get("selected").is_none());
    assert!(said.get("inferredRelationshipSummary").is_none());
    assert!(said.get("semanticContext").is_none());
    assert!(world.content.asked.all().is_empty());
    assert!(world.model.asked.all().is_empty());
    assert!(world.embedding.asked.all().is_empty());
    assert!(world.index.asked_annotations.all().is_empty());
    // The graph and the frequencies are gathered all the same.
    assert_eq!(nodes(&said), [MYTHS, ZEUS]);
    assert_eq!(
        said["metadata"]["entityTypeFrequencies"],
        json!({"Deity": 3})
    );
}

#[tokio::test]
async fn an_annotation_of_more_than_100_entity_types_is_stated_by_its_first_100_and_how_many_resources_have_each()
 {
    let kinds: Vec<String> = (0..101).map(|number| format!("Kind {number:03}")).collect();
    let tags: Vec<Value> = kinds.iter().map(|kind| tag(kind)).collect();
    let mut world = world(&tags);
    // The graph counts the one that is left out, the last that is stated and the first.
    world.counts(&[(&kinds[100], 2), (&kinds[99], 2), (&kinds[0], 2)]);

    let said = gathered(&world).await;

    assert_eq!(
        said["metadata"],
        json!({
            "resourceType": "document",
            "entityTypes": kinds[..100],
            "entityTypeFrequencies": {"Kind 000": 2, "Kind 099": 2},
        })
    );
    // The prompt names every one the annotation has.
    let relating = Relationship {
        passage: "Zeus",
        connected: &[],
        cited_by: &[],
        sibling_entity_types: &[],
        entity_types: &kinds,
    };
    assert_eq!(world.model.asked.all(), [for_a_text(&relating.prompt())]);
}

#[tokio::test(start_paused = true)]
async fn a_text_that_is_not_there_in_time_and_one_that_places_nothing_give_no_selection_and_the_gather_goes_on()
 {
    let mut no_text = world(&[]);
    no_text.records(&stored_pdf(MYTHS, "Greek Myths"));
    no_text.has_text(MYTHS, &[Text::NotYet]);
    no_text.smelt.takes = SETTLE * 2;

    let mut unplaced = world(&[]);
    unplaced.says(MYTHS, "Of pumpkins, nothing is told.");
    unplaced.record.annotations = vec![(id(MYTHS), reference(ZEUS, MYTHS, json!({})))];

    for world in [no_text, unplaced] {
        let said = gathered(&world).await;
        assert!(said["focus"].get("selected").is_none());
        assert!(world.model.asked.all().is_empty());
        assert!(world.embedding.asked.all().is_empty());
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn the_texts_of_the_resource_and_of_the_one_it_links_to_are_each_waited_for_out_of_one_bound()
{
    let mut world = linked("");
    world.records(&stored_pdf(MYTHS, "Greek Myths"));
    world.records(&stored_pdf(THEOGONY, "Theogony"));
    let myths = extracted(&format!("{BEFORE}Zeus{AFTER}"));
    world.has_text(MYTHS, &[Text::NotYet, myths]);
    let theogony = extracted("Verily at the first Chaos came to be.");
    world.has_text(THEOGONY, &[Text::NotYet, theogony]);
    world.smelt.takes = Duration::from_secs(4);

    let said = gathered(&world).await;

    assert_eq!(said["focus"]["selected"], selected());
    assert_eq!(
        said["focus"]["targetContext"]["content"],
        "Verily at the first Chaos came to be."
    );
    assert_eq!(
        world.waited(),
        [(MYTHS.to_owned(), 15.0), (THEOGONY.to_owned(), 11.0)]
    );
    assert!(world.content.asked.all().is_empty());
}

#[tokio::test]
async fn a_linked_resource_is_the_target_with_the_start_of_its_text_and_a_summary_of_it() {
    let mut world = linked(&BOOK.repeat(250));
    world.model.texts = vec![
        Some("How the gods were born."),
        Some("It links to the poem."),
    ];
    let options = GatherAnnotationOptions {
        context_window: Some(100),
        ..GatherAnnotationOptions::default()
    };

    let said = gathered_by(&world, options).await;

    assert_eq!(said["focus"]["targetResource"]["@id"], THEOGONY);
    // Twice the window, counted in code points.
    assert_eq!(
        said["focus"]["targetContext"],
        json!({"content": BOOK.repeat(200), "summary": "How the gods were born."})
    );
    assert_eq!(said["inferredRelationshipSummary"], "It links to the poem.");
    // The summary is asked for first, of the whole text.
    let summarizing = ResourceSummary {
        name: "Theogony",
        content: &BOOK.repeat(250),
        entity_types: &["Poem".to_owned()],
    };
    let asked = world.model.asked.all();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0], for_a_text(&summarizing.prompt()));
    assert_eq!(world.read_bytes_of(), [MYTHS, THEOGONY]);
}

#[tokio::test]
async fn a_model_that_fails_on_the_linked_resource_s_summary_leaves_its_text_and_is_counted() {
    let mut world = linked(BOOK);
    world.model.texts = vec![None, Some("It links to the poem.")];

    let said = gathered(&world).await;

    assert_eq!(said["focus"]["targetContext"], json!({"content": BOOK}));
    assert_eq!(said["inferredRelationshipSummary"], "It links to the poem.");
    assert_eq!(world.degraded.all(), [Projection::Summary]);
}

#[tokio::test]
async fn a_linked_resource_with_no_text_or_an_empty_one_is_the_target_with_no_context() {
    let mut no_bytes = linked("");
    no_bytes.records(&described(THEOGONY, json!({"name": "Theogony"})));
    for world in [linked(""), no_bytes] {
        let said = gathered(&world).await;
        assert_eq!(said["focus"]["targetResource"]["@id"], THEOGONY);
        assert!(said["focus"].get("targetContext").is_none());
        // The one request of the model is the relationship sentence.
        assert_eq!(world.model.asked.all().len(), 1);
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test]
async fn without_the_target_context_the_linked_resource_is_stated_and_its_text_is_not_read() {
    let world = linked("How the gods were born.");
    let options = GatherAnnotationOptions {
        include_target_context: Some(false),
        ..GatherAnnotationOptions::default()
    };

    let said = gathered_by(&world, options).await;

    assert_eq!(said["focus"]["targetResource"]["@id"], THEOGONY);
    assert!(said["focus"].get("targetContext").is_none());
    assert_eq!(world.read_bytes_of(), [MYTHS]);
    // A model that answers the empty text has given no sentence, and has not failed.
    assert_eq!(world.model.asked.all().len(), 1);
    assert!(said.get("inferredRelationshipSummary").is_none());
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn a_link_to_a_resource_with_no_view_or_with_one_that_cannot_be_read_gives_no_target() {
    let mut unread = linked("How the gods were born.");
    unread.record.unread = vec![id(THEOGONY)];
    for world in [world(&[link(THEOGONY)]), unread] {
        let said = gathered(&world).await;
        assert!(said["focus"].get("targetResource").is_none());
        assert!(said["focus"].get("targetContext").is_none());
        assert_eq!(said["focus"]["selected"], selected());
        assert_eq!(world.record.asked.all(), [id(MYTHS), id(THEOGONY)]);
        assert!(world.degraded.all().is_empty());
    }
}

#[tokio::test]
async fn a_model_that_fails_on_the_relationship_leaves_the_context_without_it_and_is_counted() {
    let mut world = world(&[]);
    world.model.texts = vec![None];

    let said = gathered(&world).await;

    assert!(said.get("inferredRelationshipSummary").is_none());
    assert_eq!(said["focus"]["selected"], selected());
    // What is like the selection is still looked for.
    assert_eq!(world.embedding.asked.all(), ["Zeus"]);
    assert_eq!(world.degraded.all(), [Projection::Relationship]);
}

#[tokio::test]
async fn an_embedding_or_an_index_that_fails_leaves_the_context_without_what_is_alike_and_is_counted()
 {
    let mut no_embedding = world(&[]);
    no_embedding.embedding = Embedding::of(None);
    let mut no_index = world(&[]);
    no_index.index.annotations = Some(Err(IndexFailure::Unreached));
    for mut world in [no_embedding, no_index] {
        world.model.texts = vec![Some("The passage names a god.")];
        let said = gathered(&world).await;
        assert!(said.get("semanticContext").is_none());
        assert_eq!(
            said["inferredRelationshipSummary"],
            "The passage names a god."
        );
        assert_eq!(world.degraded.all(), [Projection::Vectors]);
    }
}

#[tokio::test]
async fn an_index_with_no_such_collection_fails_the_gather() {
    let mut world = world(&[]);
    world.index.annotations = Some(Err(IndexFailure::CollectionAbsent));
    assert_eq!(refusal(&world).await, "the index has no such collection");
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn a_match_whose_view_cannot_be_read_is_left_out_and_the_others_are_stated() {
    let mut world = world(&[]);
    world.records(&described(THEOGONY, json!({"name": "Theogony"})));
    world.record.unread = vec![id(OLYMPUS)];
    world.index.annotations = Some(Ok(vec![
        hit(OLYMPUS, 0.9, "the mountain"),
        hit(THEOGONY, 0.8, "the thunderer"),
    ]));

    let said = gathered(&world).await;

    assert_eq!(
        said["semanticContext"],
        json!({"similar": [{
            "text": "the thunderer", "resourceId": THEOGONY, "resourceName": "Theogony", "score": 0.8,
        }]})
    );
    assert!(world.degraded.all().is_empty());
}

#[tokio::test]
async fn a_selection_nothing_is_like_states_no_semantic_context_and_an_empty_one_is_not_looked_for()
{
    let nothing_alike = world(&[]);
    let said = gathered(&nothing_alike).await;
    assert!(said.get("semanticContext").is_none());
    assert_eq!(nothing_alike.embedding.asked.all(), ["Zeus"]);

    let mut empty = world(&[]);
    let place = json!({"type": "TextPositionSelector", "start": 16, "end": 16});
    let target = json!({"source": MYTHS, "selector": place});
    let nowhere = reference(ZEUS, MYTHS, json!({"target": target}));
    empty.record.annotations = vec![(id(MYTHS), nowhere)];
    let said = gathered(&empty).await;
    assert_eq!(said["focus"]["selected"]["text"], "");
    assert!(empty.embedding.asked.all().is_empty());
}

#[tokio::test]
async fn the_language_of_a_context_is_the_one_the_resource_s_display_states() {
    let mut world = world(&[]);
    let german = json!({"representations": [{
        "rel": "display", "mediaType": "text/plain", "storageUri": "file://myths", "language": "de",
        "checksum": checksum(MYTHS),
    }]});
    world.records(&stored(MYTHS, "Greek Myths", german));
    // An annotation with no entity type states that it has none.
    assert_eq!(
        gathered(&world).await["metadata"],
        json!({
            "resourceType": "document",
            "language": "de",
            "entityTypes": [],
            "entityTypeFrequencies": {},
        })
    );
}
