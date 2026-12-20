//! Tagging: one unit for each category of the schema handed over with the
//! job, taken in the job's order.

use std::time::Duration;

use serde_json::{Value, json};
use xynolog::types::FailureClass;
use xynolog_worker_jobs::failure::WorkError;

use super::model::Model;
use super::ran::{DoesMarkJobs, cursor, textual, words_of};
use xynolog_worker_jobs::testing::{Rig, position, report};

const CATEGORIES: [&str; 3] = ["catA", "catB", "Issue"];

fn schema_of(categories: &[&str]) -> Value {
    let tags: Vec<Value> = categories
        .iter()
        .map(|name| json!({ "name": name, "description": name, "examples": [] }))
        .collect();
    json!({
        "id": "schema-1", "name": "Test Schema", "description": "Test", "domain": "test",
        "tags": tags,
    })
}

/// A job as the dispatcher hands it over: with the schema its `schemaId`
/// names.
fn tagging(categories: &[&str]) -> Value {
    json!({
        "motivation": "tagging", "schemaId": "schema-1", "categories": categories,
        "schema": schema_of(&CATEGORIES),
    })
}

/// A model that answers the nth category with the passages `words[n]`.
fn finding(words: &'static [&'static [&'static str]]) -> Model {
    Model::answering(move |nth, _| {
        words[nth]
            .iter()
            .map(|words| json!({ "exact": words }))
            .collect()
    })
}

#[tokio::test(start_paused = true)]
async fn a_tag_s_body_is_its_category_and_the_schema_it_is_a_category_of() {
    // K7: two bodies. Only the category's is in a language: the other is a schema's id.
    for (stated, language) in [(None, "en"), (Some("de"), "de")] {
        let rig = Rig::of("foo bar baz");
        let mut params = tagging(&["catA", "catB"]);
        if let Some(stated) = stated {
            params["language"] = json!(stated);
        }

        let ran = rig
            .ran(params, &finding(&[&["foo", "bar"], &["baz"]]))
            .await;

        assert_eq!(words_of(&rig.batches()), [vec!["foo", "bar"], vec!["baz"]]);
        let bodies: Vec<_> = rig
            .committed()
            .iter()
            .map(|made| made["body"].clone())
            .collect();
        assert_eq!(
            bodies,
            ["catA", "catA", "catB"].map(|category| json!([
                textual(category, "tagging", Some(language)),
                textual("schema-1", "classifying", None),
            ]))
        );
        // D15: a tagging job adds the annotations committed for each category that has any.
        assert_eq!(
            ran.result(),
            json!({ "found": 3, "persisted": 3, "byCategory": { "catA": 2, "catB": 1 } })
        );
    }
}

fn stands(
    percentage: u64,
    category: &str,
    processed: usize,
    total: usize,
    completed: &Value,
) -> Value {
    report(
        percentage,
        json!({ "code": "analyzing-tags" }),
        json!({
            "current": { "kind": "category", "value": category },
            "processed": processed, "total": total, "completedItems": completed,
        }),
    )
}

#[tokio::test(start_paused = true)]
async fn a_tagging_job_reports_as_d19_says_and_checkpoints_each_category_under_its_own_name() {
    let text = "Issue: the duty of care.";
    let rig = Rig::of(text);

    let ran = rig
        .ran(
            tagging(&["catA", "catB"]),
            &finding(&[&["duty of care"], &[]]),
        )
        .await;

    let counting = |count: u64| {
        report(
            60,
            json!({ "code": "creating-tag-annotations", "count": count }),
            json!({}),
        )
    };
    assert_eq!(
        rig.reports(),
        [
            report(10, json!({ "code": "loading" }), json!({})),
            report(30, json!({ "code": "analyzing-tags" }), json!({})),
            stands(30, "catA", 0, 2, &json!([])),
            counting(1),
            stands(
                45,
                "catB",
                1,
                2,
                &json!([{ "value": "catA", "foundCount": 1 }])
            ),
            // Said after each category's piece, with what the job has made so far.
            counting(1),
            report(
                100,
                json!({ "code": "complete-created", "count": 1, "motivation": "tagging" }),
                json!({}),
            ),
        ]
    );
    // D13 and D14: a category with nothing to commit is checkpointed all the same, each under its own name, and none is
    // named as finished.
    let checkpoints = rig.checkpoints();
    let size_of = |category: &str| checkpoints[1].1[category]["size"].as_u64().expect("a size");
    let end = text.len() as u64;
    let first = cursor(end, size_of("catA"), 1, 1, 0);
    let second = cursor(end, size_of("catB"), 0, 0, 0);
    assert_eq!(
        checkpoints,
        [
            (json!([]), json!({ "catA": first })),
            (json!([]), json!({ "catA": first, "catB": second })),
        ]
    );
    // A category with no annotation is not among the counts by category.
    assert_eq!(
        ran.result(),
        json!({ "found": 1, "persisted": 1, "byCategory": { "catA": 1 } })
    );
}

#[tokio::test(start_paused = true)]
async fn a_tagging_job_that_made_nothing_states_no_category() {
    let rig = Rig::of("content");
    let ran = rig.ran(tagging(&["catA"]), &Model::finding_nothing()).await;
    assert_eq!(
        ran.result(),
        json!({ "found": 0, "persisted": 0, "byCategory": {} })
    );
}

#[tokio::test(start_paused = true)]
async fn where_a_tagging_job_stands_in_a_category_is_that_category_s_share_of_thirty_to_sixty() {
    // D19. Each category is taken up halfway, so that it says so while a call is awaited (F9).
    let rig = Rig::of(&"x".repeat(120));
    let mut model = Model::finding_nothing();
    model.takes = Duration::from_secs(20);
    let categories = ["cat0", "cat1", "cat2", "cat3"];
    let mut params = tagging(&categories);
    params["schema"] = schema_of(&categories);
    let left: serde_json::Map<String, Value> = categories
        .iter()
        .map(|category| ((*category).to_owned(), cursor(60, 400, 0, 0, 0)))
        .collect();

    rig.resumed(params, json!({ "unitCursors": left }), &model)
        .await
        .result();

    let stood: Vec<_> = rig
        .reports()
        .iter()
        .filter(|said| said.get("current").is_some())
        .map(|said| {
            assert_eq!(said["total"], 4);
            let category = said["current"]["value"]
                .as_str()
                .expect("a category")
                .to_owned();
            (
                category,
                said["processed"].as_u64().expect("a count"),
                said["percentage"].as_u64().expect("a percentage"),
            )
        })
        .collect();
    let expected = [
        // Begun at 30 + round(30 x 0 / 4), and halfway through it at 30 + round(30 x 0.5 / 4).
        ("cat0", 0, 30),
        ("cat0", 0, 34),
        ("cat1", 1, 38),
        ("cat1", 1, 41),
        ("cat2", 2, 45),
        ("cat2", 2, 49),
        // A half is rounded to the greater: 30 x 3 / 4 is 22.5.
        ("cat3", 3, 53),
        ("cat3", 3, 56),
    ];
    assert_eq!(
        stood,
        expected.map(|(named, done, at)| (named.to_owned(), done, at))
    );
}

#[tokio::test(start_paused = true)]
async fn two_tags_alike_are_one_annotation_and_are_counted_once_for_their_category() {
    // D5, and D15: the counts by category are of what is committed.
    let rig = Rig::of("Issue: the duty of care.");
    let ran = rig
        .ran(
            tagging(&["Issue"]),
            &finding(&[&["duty of care", "duty of care"]]),
        )
        .await;
    let committed = rig.committed();
    assert_eq!(
        committed.iter().map(position).collect::<Vec<_>>(),
        [(11, 23)]
    );
    assert_eq!(
        ran.result(),
        json!({ "found": 2, "persisted": 1, "byCategory": { "Issue": 1 } })
    );

    // A category the job names twice is walked twice, and what it finds again is a repeat.
    let rig = Rig::of("Issue: the duty of care.");
    let ran = rig
        .ran(
            tagging(&["Issue", "Issue"]),
            &finding(&[&["duty of care"], &["duty of care"]]),
        )
        .await;
    assert_eq!(rig.committed().len(), 1);
    assert_eq!(
        ran.result(),
        json!({ "found": 2, "persisted": 1, "byCategory": { "Issue": 1 } })
    );
}

#[tokio::test(start_paused = true)]
async fn a_resumed_tagging_job_counts_by_category_what_an_earlier_attempt_committed() {
    // U1: a category whose cursor stands at the length of the text is asked nothing, and is counted by its cursor.
    let text = "Paris and Berlin and Rome";
    let rig = Rig::of(text);
    let model = finding(&[&["Paris", "nowhere"]]);
    let end = text.len() as u64;
    // catA was walked to the end of the text: three proposed, two recorded, one that made nothing.
    let record = json!({ "unitCursors": { "catA": cursor(end, 300, 3, 2, 1) } });

    let ran = rig
        .resumed(tagging(&["catA", "catB"]), record, &model)
        .await;

    assert_eq!(model.asked().len(), 1);
    assert_eq!(
        ran.result(),
        json!({
            "found": 5, "persisted": 3, "errors": 2, "byCategory": { "catA": 2, "catB": 1 },
        })
    );
    assert_eq!(
        rig.reports().pop().expect("a report"),
        report(
            100,
            json!({ "code": "complete-created", "count": 3, "motivation": "tagging" }),
            json!({}),
        )
    );
}

#[tokio::test(start_paused = true)]
async fn what_an_earlier_attempt_committed_is_counted_once_for_a_category_the_job_names_twice() {
    let text = "Paris and Berlin and Rome";
    let rig = Rig::of(text);
    let model = Model::finding_nothing();
    let record = json!({ "unitCursors": { "catA": cursor(text.len() as u64, 300, 3, 2, 1) } });

    let ran = rig
        .resumed(tagging(&["catA", "catA"]), record, &model)
        .await;

    assert!(model.asked().is_empty());
    let result = ran.result();
    assert_eq!(
        (&result["persisted"], &result["byCategory"]),
        (&json!(2), &json!({ "catA": 2 }))
    );
}

// ── a job that cannot be run ────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_category_its_schema_does_not_have_fails_the_job_before_anything_is_asked_of_the_model() {
    let rig = Rig::of("content");
    let model = Model::finding_nothing();

    let ran = rig.ran(tagging(&["Rule"]), &model).await;

    assert_eq!(
        ran.failure().words(),
        "Invalid category \"Rule\" for schema schema-1"
    );
    assert_eq!((ran.failure().class(), model.asked()), (None, vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_tagging_job_handed_over_without_its_schema_fails_as_deterministic() {
    // N7: a second attempt would be handed the same job.
    let rig = Rig::of("content");
    let mut params = tagging(&["catA"]);
    params.as_object_mut().expect("an object").remove("schema");

    let model = Model::finding_nothing();

    let ran = rig.ran(params, &model).await;

    assert_eq!(model.asked(), []);
    assert!(
        matches!(ran.failure(), WorkError::Refused(_)),
        "{:?}",
        ran.failure()
    );
    assert_eq!(ran.failure().class(), Some(FailureClass::Deterministic));
    assert_eq!(
        ran.failure().words(),
        xynolog::service_texts::worker_messages_errors_no_processor(
            &xynolog::service_texts::worker_messages_job_mark("tagging")
        )
    );
}
