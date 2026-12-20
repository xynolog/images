//! Linking: one unit for each entity type, as many with the model at once as
//! its provider has room for, and a count each reply's yield is held to.

use std::time::Duration;

use serde_json::{Value, json};
use xynolog_inference::client::StructuredResponse;
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_logging::testing::{logged_by, logging};

use super::model::{Model, count_of};
use super::ran::{DoesMarkJobs, cursor, textual, words_of};
use xynolog_worker_jobs::testing::{Rig, SOURCE, position, report};

fn linking(entity_types: &[&str]) -> Value {
    json!({ "motivation": "linking", "entityTypes": entity_types })
}

fn mention(words: &str, entity_type: &str) -> Value {
    json!({ "exact": words, "entityType": entity_type })
}

/// The entity type an extraction's prompt asks for.
fn asked_for(prompt: &str) -> String {
    let (_, rest) = prompt
        .split_once("Look for mentions of: ")
        .expect("the types");
    rest.split_once(".\n").expect("their end").0.to_owned()
}

/// A model that answers each type with the mentions `of` says, whenever it
/// is asked.
fn finding(of: impl Fn(&str) -> Vec<Value> + Send + Sync + 'static) -> Model {
    Model::answering(move |_, prompt| of(&asked_for(prompt)))
}

fn types_asked(model: &Model) -> Vec<String> {
    model
        .prompts()
        .iter()
        .map(|prompt| asked_for(prompt))
        .collect()
}

/// The reports of where a linking job stands, in order.
fn standing(rig: &Rig) -> Vec<Value> {
    rig.reports()
        .into_iter()
        .filter(|said| said["message"]["code"] == "detecting-entities")
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_reference_s_body_is_a_list_of_one_textual_body_that_tags_its_entity_type() {
    // K4.
    for (stated, language) in [(None, "en"), (Some("fr"), "fr")] {
        let rig = Rig::of("Paris and Berlin");
        let model = finding(|_| vec![mention("Paris", "Location"), mention("Berlin", "Location")]);
        let mut params = linking(&["Location"]);
        if let Some(stated) = stated {
            params["language"] = json!(stated);
        }

        let ran = rig.ran(params, &model).await;

        let committed = rig.committed();
        assert_eq!(words_of(&rig.batches()), [["Paris", "Berlin"]]);
        assert_eq!(
            (position(&committed[0]), position(&committed[1])),
            ((0, 5), (10, 16))
        );
        for annotation in &committed {
            assert_eq!(annotation["motivation"], "linking");
            assert_eq!(annotation["target"]["source"], SOURCE);
            assert_eq!(
                annotation["body"],
                json!([textual("Location", "tagging", Some(language))])
            );
        }
        assert_eq!(ran.result(), json!({ "found": 2, "persisted": 2 }));
    }
}

/// Where a job of two types stands, as a report says it.
fn stands(
    percentage: u64,
    entity_type: &str,
    processed: u64,
    found: u64,
    expected: Option<u64>,
    emitted: u64,
    completed: &[&Value],
) -> Value {
    let mut extra = json!({
        "current": { "kind": "entity-type", "value": entity_type },
        "processed": processed,
        "total": 2,
        "entitiesFound": found,
        "entitiesEmitted": emitted,
        "completedItems": completed,
        "requestParams": [{ "label": "entity-types", "value": "Person, Place" }],
    });
    if let Some(expected) = expected {
        extra["entitiesExpected"] = json!(expected);
    }
    report(
        percentage,
        json!({ "code": "detecting-entities", "entityType": entity_type }),
        extra,
    )
}

#[tokio::test(start_paused = true)]
async fn a_linking_job_reports_as_d18_says_and_checkpoints_as_d14_says() {
    let text = "Ada Lovelace met Charles Babbage in London, far from Paris and from Rome.";
    let rig = Rig::of(text);
    let model = finding(|entity_type| {
        let words: &[&str] = match entity_type {
            "Person" => &["Ada Lovelace", "Charles Babbage"],
            _ => &["London", "Paris", "Rome"],
        };
        words
            .iter()
            .map(|words| mention(words, entity_type))
            .collect()
    })
    .counting(|nth| count_of([2, 3][nth]));

    let ran = rig.ran(linking(&["Person", "Place"]), &model).await;

    let echo = json!([{ "label": "entity-types", "value": "Person, Place" }]);
    let person = json!({ "value": "Person", "foundCount": 2, "persistedCount": 2 });
    let place = json!({ "value": "Place", "foundCount": 3, "persistedCount": 3 });
    assert_eq!(
        rig.reports(),
        [
            report(
                10,
                json!({ "code": "loading" }),
                json!({ "requestParams": echo })
            ),
            // Person: begun, counted, committed, finished.
            stands(20, "Person", 0, 0, None, 0, &[]),
            stands(20, "Person", 0, 0, Some(2), 0, &[]),
            stands(20, "Person", 0, 2, Some(2), 2, &[]),
            stands(50, "Person", 1, 2, Some(2), 2, &[&person]),
            // Place: the same four.
            stands(50, "Place", 1, 2, Some(2), 2, &[&person]),
            stands(50, "Place", 1, 2, Some(5), 2, &[&person]),
            stands(50, "Place", 1, 5, Some(5), 5, &[&person]),
            stands(80, "Place", 2, 5, Some(5), 5, &[&person, &place]),
            report(
                100,
                json!({ "code": "complete-created", "count": 5, "motivation": "linking" }),
                json!({
                    "entitiesExpected": 5, "completedItems": [person, place], "requestParams": echo,
                }),
            ),
        ]
    );
    assert_eq!(ran.result(), json!({ "found": 5, "persisted": 5 }));
    // D14: a type is said to be finished once its last batch is established, and keeps its cursor.
    let checkpoints = rig.checkpoints();
    let size = checkpoints[0].1["Person"]["size"].as_u64().expect("a size");
    let end = text.len() as u64;
    let of_person = json!({ "Person": cursor(end, size, 2, 2, 0) });
    let of_both = json!({
        "Person": cursor(end, size, 2, 2, 0), "Place": cursor(end, size, 3, 3, 0),
    });
    assert_eq!(
        checkpoints,
        [
            (json!([]), of_person.clone()),
            (json!(["Person"]), of_person),
            (json!(["Person"]), of_both.clone()),
            (json!(["Person", "Place"]), of_both.clone()),
        ]
    );
    assert_eq!(
        ran.stood,
        json!({ "completedUnits": ["Person", "Place"], "unitCursors": of_both })
    );
}

#[tokio::test(start_paused = true)]
async fn a_linking_job_whose_provider_counts_nothing_states_no_entities_expected() {
    let rig = Rig::of("Paris and Berlin and Rome");
    let model = finding(|_| vec![mention("Paris", "Location")]);

    rig.ran(linking(&["Location"]), &model).await.result();

    let reports = rig.reports();
    assert_eq!(reports.len(), 5);
    // No claim, and not nought.
    assert!(
        reports
            .iter()
            .all(|said| said.get("entitiesExpected").is_none())
    );
}

#[tokio::test(start_paused = true)]
async fn while_an_extraction_is_under_way_a_linking_job_says_again_where_it_stands() {
    // F9. For a linking job that is the report of its type.
    let rig = Rig::of("content");
    let mut model = Model::finding_nothing();
    model.takes = Duration::from_secs(35);

    rig.ran(linking(&["Location"]), &model).await.result();

    let standing = standing(&rig);
    // Begun, awaited at fifteen seconds and at thirty, committed, and finished.
    assert_eq!(standing.len(), 5);
    assert_eq!((&standing[0], &standing[0]), (&standing[1], &standing[2]));
}

// ── K8: as many types at once as the provider has room for ──────────────

#[tokio::test(start_paused = true)]
async fn entity_types_are_asked_about_as_many_at_once_as_the_provider_says_and_no_more() {
    // K4 and K8: one at a time on a model that takes one thing at a time, and several where the provider has room. A
    // provider that says none is asked one at a time.
    let types: Vec<String> = (0..8).map(|n| format!("T{n}")).collect();
    let types: Vec<&str> = types.iter().map(String::as_str).collect();
    for (room, at_once) in [(4, 4), (1, 1), (2, 2), (0, 1), (20, 8)] {
        let rig = Rig::of(&"x ".repeat(50));
        let mut model = Model::finding_nothing();
        model.max_concurrency = room;

        let ran = rig.ran(linking(&types), &model).await;

        assert_eq!(model.most_in_flight(), at_once);
        // Begun in the job's order, each asked about once.
        assert_eq!(types_asked(&model), types);
        let (finished, _) = rig.checkpoints().pop().expect("a checkpoint");
        let mut finished: Vec<_> = finished.as_array().expect("units").clone();
        finished.sort_by_key(Value::to_string);
        assert_eq!(finished, types);
        assert_eq!(ran.result(), json!({ "found": 0, "persisted": 0 }));
        // D18: each report is at 20 + round(60 x finished / types), a half rounded to the greater: three of eight is
        // 22.5, and seven of eight 52.5.
        if at_once == 1 {
            let mut stood: Vec<_> = standing(&rig)
                .iter()
                .map(|said| (said["processed"].clone(), said["percentage"].clone()))
                .collect();
            stood.dedup();
            let expected = [20, 28, 35, 43, 50, 58, 65, 73, 80];
            assert_eq!(stood.len(), expected.len());
            for ((place, (processed, percentage)), expected) in
                stood.iter().enumerate().zip(expected)
            {
                assert_eq!((processed, percentage), (&json!(place), &json!(expected)));
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn entity_types_that_finish_out_of_the_job_s_order_are_each_finished_once() {
    let rig = Rig::of("Paris and Ada are here.");
    let mut model = finding(|entity_type| {
        vec![match entity_type {
            "Location" => mention("Paris", "Location"),
            _ => mention("Ada", "Person"),
        }]
    });
    model.max_concurrency = 4;
    let left = json!({ "unitCursors": { "Person": cursor(23, 400, 1, 1, 0) } });

    let ran = rig
        .resumed(linking(&["Location", "Person"]), left, &model)
        .await;

    // Person had nothing left to ask about, and was finished while Location was with the model.
    let (finished, _) = rig.checkpoints().pop().expect("a checkpoint");
    assert_eq!(finished, json!(["Person", "Location"]));
    // The last report lists the finished in the order they finished, each once.
    let last = rig.reports().pop().expect("a report");
    assert_eq!(
        last["completedItems"],
        json!([
            { "value": "Person", "foundCount": 1, "persistedCount": 1 },
            { "value": "Location", "foundCount": 1, "persistedCount": 1 },
        ])
    );
    assert_eq!(ran.result(), json!({ "found": 2, "persisted": 2 }));
}

#[tokio::test(start_paused = true)]
async fn an_entity_type_with_no_name_is_passed_over_without_a_word() {
    let rig = Rig::of("Paris");
    let model = finding(|_| vec![mention("Paris", "Location")]);

    let ran = rig.ran(linking(&["", "Location"]), &model).await;

    // It is not asked about, and is not finished. It is still one of the job's types by number: the job ends with one of
    // two done.
    assert_eq!(types_asked(&model), ["Location"]);
    assert_eq!(
        rig.checkpoints().pop().expect("a checkpoint").0,
        json!(["Location"])
    );
    assert_eq!(ran.result(), json!({ "found": 1, "persisted": 1 }));
    let last = standing(&rig).pop().expect("a report");
    assert_eq!(
        (&last["percentage"], &last["processed"], &last["total"]),
        (&json!(50), &json!(1), &json!(2))
    );
}

#[tokio::test(start_paused = true)]
async fn a_type_that_fails_stops_the_job_with_the_types_before_it_finished_and_those_beside_it_ended()
 {
    // One at a time: Person and Date are finished, and Place is never begun.
    let rig = Rig::of("Greeley went west");
    rig.refuse_a_commit_after(1, "the sink is down");
    let model = finding(|entity_type| match entity_type {
        "Person" => vec![mention("Greeley", "Person")],
        "Date" => vec![],
        _ => vec![mention("west", entity_type)],
    });
    let left = json!({ "unitCursors": { "Location": cursor(0, 500, 0, 0, 0) } });

    let ran = rig
        .resumed(
            linking(&["Person", "Date", "Location", "Place"]),
            left,
            &model,
        )
        .await;

    assert!(ran.failure().words().contains("the sink is down"));
    assert_eq!(types_asked(&model), ["Person", "Date", "Location"]);
    // A type with nothing found is finished like any other. One whose batch was refused is not.
    assert_eq!(ran.stood["completedUnits"], json!(["Person", "Date"]));
    assert_eq!(
        ran.stood["unitCursors"]["Location"],
        cursor(0, 500, 0, 0, 0)
    );
    assert_eq!(words_of(&rig.batches()), [["Greeley"]]);

    // Two at once. Person's batch is refused while Location, which took Date's place, is with the model: that call is
    // ended, and Place is never begun.
    let rig = Rig::of("Greeley went west");
    let mut model = finding(|entity_type| match entity_type {
        "Person" => vec![mention("Greeley", "Person")],
        _ => vec![],
    });
    model.max_concurrency = 2;
    model.takes = Duration::from_secs(1);
    rig.refuse_a_commit("the sink is down");

    let ran = rig
        .ran(linking(&["Person", "Date", "Location", "Place"]), &model)
        .await;

    assert!(ran.failure().words().contains("the sink is down"));
    assert_eq!(types_asked(&model), ["Person", "Date", "Location"]);
    assert_eq!(model.unanswered(), 1);
    assert_eq!(ran.stood["completedUnits"], json!(["Date"]));
}

// ── what is found, recorded, and nowhere ────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_mention_of_another_entity_type_is_found_and_an_error_though_it_is_no_item() {
    // K4.
    let rig = Rig::of("alpha beta gamma delta");
    let model = finding(|_| {
        vec![
            mention("alpha", "Person"),
            mention("beta", "Place"),
            mention("gamma", "person"),
            json!({ "exact": 7, "entityType": "Person" }),
        ]
    });

    let ran = rig.ran(linking(&["Person"]), &model).await;

    assert_eq!(words_of(&rig.batches()), [["alpha"]]);
    assert_eq!(
        ran.result(),
        json!({ "found": 3, "persisted": 1, "errors": 2 })
    );
    let of_person = &rig.checkpoints()[0].1["Person"];
    assert_eq!(
        (
            &of_person["found"],
            &of_person["emitted"],
            &of_person["errors"]
        ),
        (&json!(3), &json!(1), &json!(2))
    );
}

#[tokio::test(start_paused = true)]
async fn a_type_with_no_mentions_is_checkpointed_and_finished_like_any_other() {
    // D13: a piece with nothing to commit is checkpointed all the same. And the type is finished: a later attempt does not
    // do it again.
    let rig = Rig::of("content");
    let ran = rig
        .ran(linking(&["Location"]), &Model::finding_nothing())
        .await;
    assert_eq!(rig.batches(), Vec::<Vec<Value>>::new());
    assert_eq!(rig.sent("mark:commit"), Vec::<Value>::new());
    let finished: Vec<_> = rig
        .checkpoints()
        .into_iter()
        .map(|(units, _)| units)
        .collect();
    assert_eq!(finished, [json!([]), json!(["Location"])]);
    assert_eq!(ran.result(), json!({ "found": 0, "persisted": 0 }));
}

#[tokio::test(start_paused = true)]
async fn three_mentions_at_one_place_are_one_reference_and_one_place_of_two_types_is_two() {
    // D5: within an entity type. The same words as two types are two annotations: their bodies differ.
    let rig = Rig::of("A trip to Paris.");
    let model = finding(|_| vec![mention("Paris", "Location"); 3]);
    let ran = rig.ran(linking(&["Location"]), &model).await;
    assert_eq!(words_of(&rig.batches()), [["Paris"]]);
    assert_eq!(ran.result(), json!({ "found": 3, "persisted": 1 }));
    // What a type found and what was recorded of it are both said when it is finished.
    assert_eq!(
        rig.reports().pop().expect("a report")["completedItems"],
        json!([{ "value": "Location", "foundCount": 3, "persistedCount": 1 }])
    );

    let rig = Rig::of("The metal Mercury is dense.");
    let model = finding(|entity_type| vec![mention("Mercury", entity_type)]);
    let ran = rig.ran(linking(&["Planet", "Element"]), &model).await;
    let bodies: Vec<_> = rig
        .committed()
        .iter()
        .map(|made| made["body"].clone())
        .collect();
    assert_eq!(
        bodies,
        ["Planet", "Element"].map(|of| json!([textual(of, "tagging", Some("en"))]))
    );
    assert_eq!(ran.result(), json!({ "found": 2, "persisted": 2 }));
}

// ── K5 and K6: the count a reply is held to ─────────────────────────────

fn no_answer() -> Result<StructuredResponse, InferenceError> {
    Err(InferenceError::ProviderStatus(ProviderStatusError::new(
        "the provider went away".to_owned(),
        503,
    )))
}

#[tokio::test(start_paused = true)]
async fn a_piece_kept_though_under_reported_is_said_with_its_type_and_counted_in_the_result() {
    // K5. A short text is one piece, too small to halve.
    let rig = Rig::of("Paris and Berlin and Rome");
    let model = finding(|_| vec![mention("Paris", "Location")]).counting(|_| count_of(4));

    let ran = rig.ran(linking(&["Location"]), &model).await;

    let last = rig.reports().pop().expect("a report");
    assert_eq!(
        last["completedItems"],
        json!([{
            "value": "Location", "foundCount": 1, "persistedCount": 1,
            "underReported": { "pieces": 1, "found": 1, "counted": 4 },
        }])
    );
    assert_eq!(last["entitiesExpected"], 4);
    assert_eq!(
        ran.result(),
        json!({ "found": 1, "persisted": 1, "underReportedPieces": 1 })
    );
}

#[tokio::test(start_paused = true)]
async fn pieces_kept_with_their_check_not_run_are_counted_in_the_result_and_said_in_no_report() {
    // K6.
    let rig = Rig::of("Paris and Berlin and Rome");
    let model = finding(|of| vec![mention("Paris", of)]).counting(|nth| match nth {
        0 => no_answer(),
        _ => Ok(StructuredResponse {
            items: vec![json!({ "count": 3 })],
            stop_reason: "max_tokens".to_owned(),
            usage: None,
        }),
    });

    let ran = rig.ran(linking(&["Location", "City"]), &model).await;

    let last = rig.reports().pop().expect("a report");
    assert_eq!(
        last["completedItems"],
        json!([
            { "value": "Location", "foundCount": 1, "persistedCount": 1 },
            { "value": "City", "foundCount": 1, "persistedCount": 1 },
        ])
    );
    assert!(last.get("entitiesExpected").is_none());
    assert_eq!(
        ran.result(),
        json!({ "found": 2, "persisted": 2, "uncheckedPieces": 2 })
    );
}

// ── U2: a job claimed with finished entity types ────────────────────────

#[tokio::test(start_paused = true)]
async fn a_type_an_earlier_attempt_finished_is_not_done_again_and_is_counted_by_its_cursor_from_the_first_report()
 {
    let text = "Paris and Berlin and Rome";
    let end = text.len() as u64;
    let rig = Rig::of(text);
    let model = finding(|_| vec![mention("Paris", "Place")]);
    // Person ended at the end of the text: twenty proposed, eighteen recorded, one that made nothing.
    let record = json!({
        "completedUnits": ["Person"],
        "unitCursors": { "Person": cursor(end, 250, 20, 18, 1) },
    });

    let ran = rig
        .resumed(linking(&["Person", "Place"]), record, &model)
        .await;

    assert_eq!(types_asked(&model), ["Place"]);
    // Only what this attempt finished is said to be finished by it.
    let finished: Vec<_> = rig
        .checkpoints()
        .into_iter()
        .map(|(units, _)| units)
        .collect();
    assert_eq!(finished, [json!([]), json!(["Place"])]);
    assert_eq!(
        ran.result(),
        json!({ "found": 21, "persisted": 19, "errors": 1 })
    );

    let person = json!({ "value": "Person", "foundCount": 20, "persistedCount": 18 });
    let place = json!({ "value": "Place", "foundCount": 1, "persistedCount": 1 });
    let standing = standing(&rig);
    // Both types are the job's, and one of them is finished before this attempt asks anything.
    assert_eq!(
        standing[0],
        stands(50, "Place", 1, 20, None, 18, &[&person])
    );
    assert_eq!(
        standing[standing.len() - 1],
        stands(80, "Place", 2, 21, None, 19, &[&person, &place])
    );
    assert_eq!(
        rig.reports().pop().expect("a report"),
        report(
            100,
            json!({ "code": "complete-created", "count": 19, "motivation": "linking" }),
            json!({
                "completedItems": [person, place],
                "requestParams": [{ "label": "entity-types", "value": "Person, Place" }],
            }),
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_finished_type_the_record_holds_no_cursor_for_is_not_done_again_and_counts_nothing() {
    let rig = Rig::of("Paris and Berlin and Rome");
    let model = finding(|_| vec![mention("Paris", "Place")]);

    let ran = rig
        .resumed(
            linking(&["Person", "Place"]),
            json!({ "completedUnits": ["Person"] }),
            &model,
        )
        .await;

    assert_eq!(types_asked(&model), ["Place"]);
    assert_eq!(ran.result(), json!({ "found": 1, "persisted": 1 }));
    // Among the finished by number. Nothing says what it found, so it is not listed.
    let standing = standing(&rig);
    let place = json!({ "value": "Place", "foundCount": 1, "persistedCount": 1 });
    assert_eq!(standing[0], stands(50, "Place", 1, 0, None, 0, &[]));
    assert_eq!(
        standing[standing.len() - 1],
        stands(80, "Place", 2, 1, None, 1, &[&place])
    );
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_every_type_was_finished_asks_about_nothing_and_answers_the_whole_job_from_its_cursors()
 {
    let text = "Paris and Berlin and Rome";
    let end = text.len() as u64;
    let rig = Rig::of(text);
    let model = Model::finding_nothing();
    // The record names them in another order than the job does.
    let record = json!({
        "completedUnits": ["Place", "Person"],
        "unitCursors": {
            "Person": cursor(end, 250, 20, 18, 1), "Place": cursor(end, 250, 3, 3, 0),
        },
    });

    let ran = rig
        .resumed(linking(&["Person", "Place"]), record, &model)
        .await;

    assert_eq!((model.asked(), rig.checkpoints()), (vec![], vec![]));
    assert_eq!(
        ran.result(),
        json!({ "found": 23, "persisted": 21, "errors": 1 })
    );
    let echo = json!([{ "label": "entity-types", "value": "Person, Place" }]);
    assert_eq!(
        rig.reports(),
        [
            report(
                10,
                json!({ "code": "loading" }),
                json!({ "requestParams": echo })
            ),
            report(
                100,
                json!({ "code": "complete-created", "count": 21, "motivation": "linking" }),
                json!({
                    // The finished are listed in the job's order.
                    "completedItems": [
                        { "value": "Person", "foundCount": 20, "persistedCount": 18 },
                        { "value": "Place", "foundCount": 3, "persistedCount": 3 },
                    ],
                    "requestParams": echo,
                }),
            ),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_type_whose_cursor_stands_at_the_end_is_named_finished_when_the_job_comes_to_it() {
    // U1.
    let rig = Rig::of("Paris");
    let record = json!({ "unitCursors": { "Place": cursor(5, 250, 3, 2, 1) } });
    let model = Model::finding_nothing();

    let ran = rig.resumed(linking(&["Place"]), record, &model).await;

    assert_eq!(model.asked(), []);
    let carried = json!({ "Place": cursor(5, 250, 3, 2, 1) });
    assert_eq!(rig.checkpoints(), [(json!(["Place"]), carried)]);
    assert_eq!(
        ran.result(),
        json!({ "found": 3, "persisted": 2, "errors": 1 })
    );
}

// ── the log ─────────────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn logging_a_linking_job() {
    logging();
    let rig = Rig::of("Alice went to Paris, and then to Paris again.");
    let model = finding(|_| {
        vec![
            mention("Alice", "Person"),
            mention("NoSuchPerson", "Person"),
            mention("Paris", "Person"),
        ]
    });
    rig.ran(linking(&["Person"]), &model).await.result();
}

#[test]
fn a_mention_the_text_does_not_have_and_one_found_in_a_doubtful_place_are_each_said() {
    let lines = logged_by("mark::linking::logging_a_linking_job");
    let saying = |message: &str| -> Vec<Value> {
        lines
            .iter()
            .filter(|line| line["message"] == message)
            .map(|line| Value::Object(line.clone()))
            .collect()
    };
    assert_eq!(
        saying("Entity dropped — text not found in source"),
        [json!({
            "level": "error", "message": "Entity dropped — text not found in source",
            "text": "NoSuchPerson", "entityType": "Person",
        })]
    );
    let [doubtful] = &saying("Annotation anchored via degraded method")[..] else {
        panic!("one doubtful place: {lines:?}")
    };
    assert_eq!(
        (
            &doubtful["label"],
            &doubtful["text"],
            &doubtful["anchorMethod"]
        ),
        (
            &json!("reference"),
            &json!("Paris"),
            &json!("first-of-many")
        )
    );
}
