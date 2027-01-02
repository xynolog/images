//! An annotation's summary (protocol/contract/LIBRARIAN.md § An
//! annotation's summary).

use serde_json::{Value, json};
use xynolog::types::{ContextualSummaryResponse, GatherSummaryRequest};
use xynolog_librarian_answers::gathering::Ungathered;
use xynolog_librarian_answers::prompts::AnnotationSummary;
use xynolog_librarian_answers::summary::summarize;

use crate::doubles::{Text, annotation_id, extracted, for_a_text, id, reference};
use crate::gathering::{SETTLE, World, stored, stored_pdf, tag};
use crate::table::{read, wire};

const WAR: &str = "res-war";
const TREATY: &str = "ann-treaty";
const PASSAGE: &str = "the treaty of 1804";

/// The passage between more text than a summary is given, another on each
/// side: a book and a scroll are each one code point, and two UTF-16 code
/// units.
fn text() -> String {
    let (letters, books, scrolls) = ("a".repeat(400), "📖".repeat(300), "📜".repeat(300));
    format!("{letters}{books}{PASSAGE}{scrolls}{letters}")
}

/// A world that holds the war, its text, and an annotation of it with the
/// selector given.
fn world(selector: Value) -> World {
    let mut world = World::empty();
    world.records(&stored(WAR, "Black Hawk War", json!({})));
    world.says(WAR, &text());
    let target = json!({"source": WAR, "selector": selector});
    let treaty = reference(
        TREATY,
        WAR,
        json!({"target": target, "body": [tag("Treaty")]}),
    );
    world.annotates(WAR, &treaty);
    world.model.texts = vec![Some("He broke the treaty.")];
    world
}

/// Where the passage is, counted in code points.
fn position() -> Value {
    json!({"type": "TextPositionSelector", "start": 700, "end": 718})
}

async fn summarized(world: &World) -> Result<ContextualSummaryResponse, Ungathered> {
    let request = GatherSummaryRequest {
        annotation_id: annotation_id(TREATY),
        resource_id: id(WAR),
    };
    summarize(
        &request,
        &world.record,
        &world.content,
        &world.texts.client,
        &world.model,
        &mut world.settling(),
    )
    .await
}

async fn refusal(world: &World) -> String {
    let refused = summarized(world).await;
    refused.expect_err("the request fails").to_string()
}

#[tokio::test]
async fn a_summary_is_the_model_s_words_what_they_are_of_and_the_passage_where_it_stands() {
    let quote = json!({"type": "TextQuoteSelector", "exact": PASSAGE});
    for selector in [position(), quote] {
        let world = world(selector);

        let answered = wire(&summarized(&world).await.expect("it is answered"));

        read::<ContextualSummaryResponse>(&answered);
        let (before, after) = ("📖".repeat(200), "📜".repeat(200));
        assert_eq!(
            answered,
            json!({
                "summary": "He broke the treaty.",
                "relevantFields": {"resourceId": WAR, "resourceName": "Black Hawk War", "entityTypes": ["Treaty"]},
                "context": {"before": before, "selected": PASSAGE, "after": after},
            })
        );
        let asking = AnnotationSummary {
            resource: "Black Hawk War",
            before: &before,
            selected: PASSAGE,
            after: &after,
            entity_types: &["Treaty".to_owned()],
        };
        assert_eq!(world.model.asked.all(), [for_a_text(&asking.prompt())]);
        assert_eq!(world.content.asked.all(), [id(WAR)]);
        assert_eq!(world.record.asked.all(), [id(WAR)]);
    }
}

#[tokio::test]
async fn an_annotation_nothing_places_in_the_text_fails_and_no_model_is_asked() {
    let world = world(json!({"type": "TextQuoteSelector", "exact": "a harvest of pumpkins"}));
    assert_eq!(
        refusal(&world).await,
        "No selector of the annotation's target places it in the text"
    );
    assert!(world.model.asked.all().is_empty());
}

#[tokio::test]
async fn an_annotation_whose_target_names_another_resource_fails_and_no_text_is_read() {
    let mut world = world(position());
    world.record.annotations.clear();
    let elsewhere = reference(TREATY, "res-peace", json!({}));
    world.record.annotations.push((id(WAR), elsewhere));
    assert_eq!(
        refusal(&world).await,
        "Annotation target resource ID (res-peace) does not match expected resource ID (res-war)"
    );
    assert!(world.content.asked.all().is_empty());
}

#[tokio::test]
async fn a_resource_or_an_annotation_the_record_does_not_hold_fails_and_nothing_more_is_read() {
    let mut world = world(position());
    world.record.annotations.clear();
    assert_eq!(refusal(&world).await, "Annotation not found");
    world.record.held.clear();
    assert_eq!(
        refusal(&world).await,
        "Resource res-war not found in view storage"
    );
    assert!(world.content.asked.all().is_empty());
    assert!(world.model.asked.all().is_empty());
}

#[tokio::test]
async fn a_record_that_cannot_be_read_fails_the_request() {
    let mut world = world(position());
    world.record.unread = vec![id(WAR)];
    assert_eq!(refusal(&world).await, "the Archivist did not answer");
}

#[tokio::test]
async fn a_text_that_is_not_there_or_cannot_be_read_fails_and_no_model_is_asked() {
    let mut world = world(position());
    world.records(&stored_pdf(WAR, "Black Hawk War"));
    world.has_text(WAR, &[Text::NotYet]);
    world.smelt.settled = Some(Ok(None));
    let refused = refusal(&world).await;
    assert!(
        refused.starts_with("Resource content not found"),
        "{refused}"
    );
    assert_eq!(world.texts.asked(), [id(WAR)]);

    world.records(&stored(WAR, "Black Hawk War", json!({})));
    world.content.held.clear();
    assert_eq!(refusal(&world).await, "the bytes could not be read");
    assert!(world.model.asked.all().is_empty());
}

#[tokio::test]
async fn a_model_that_fails_fails_the_request() {
    let mut world = world(position());
    world.model.texts = vec![None];
    let refused = refusal(&world).await;
    assert!(refused.contains("the model is away"), "{refused}");
}

#[tokio::test]
async fn a_text_that_was_just_added_is_waited_for_and_the_passage_is_found_in_it() {
    let mut world = world(position());
    world.records(&stored_pdf(WAR, "Black Hawk War"));
    world.has_text(WAR, &[Text::NotYet, extracted(&text())]);
    let answered = summarized(&world).await.expect("it is answered");
    assert_eq!(answered.context.selected, PASSAGE);
    assert_eq!(world.waited(), [(WAR.to_owned(), SETTLE.as_secs_f64())]);
}
