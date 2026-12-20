//! A cancellation, whenever it arrives (Q1, Q2, Q4, Q5): the piece the job is
//! on is finished, and the job stops at its next stopping place, with the
//! units it finished named.

use std::time::Duration;

use serde_json::{Value, json};

use super::kinds::{ASSESSMENT, COMMENT, HIGHLIGHT, KINDS, Kind, REFERENCE, TAG, long_text};
use super::model::{Model, budget_of, count_of, cuts_of, room_beside};
use super::ran::{DoesMarkJobs, cursor, words_of};
use xynolog_worker_jobs::testing::{Rig, quoted, report};

const ONE_UNIT: [Kind; 3] = [HIGHLIGHT, COMMENT, ASSESSMENT];

const SHORT: &str = "alpha beta gamma delta";

/// A model with room for a piece of the long text that is not all of it.
fn with_room(kind: &Kind, model: Model) -> Model {
    model.with(|model| model.window = room_beside(&(kind.prompt)(""), 600))
}

/// A model that has the job's cancellation arrive as it is first asked, and
/// answers a second later with each of `words`.
fn cancelling_as_asked(rig: &Rig, kind: &Kind, words: &[&str]) -> Model {
    let cancel = rig.canceller();
    let proposed: Vec<Value> = words.iter().map(|words| (kind.proposes)(words)).collect();
    Model::answering(move |nth, _| {
        if nth == 0 {
            cancel();
        }
        proposed.clone()
    })
    .with(|model| model.takes = Duration::from_secs(1))
}

/// Where the walk stands after its first piece of the long text.
fn first_stop(kind: &Kind) -> (u64, u64) {
    let budget = budget_of(&room_beside(&(kind.prompt)(""), 600), &(kind.prompt)(""));
    let (_, first) = &cuts_of(&long_text(), &budget, 0, budget.size)[0];
    (first.next as u64, budget.size)
}

// ── while a piece is with the model ─────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_generation_under_way_is_not_ended_the_piece_is_committed_when_it_is_answered_and_no_other_is_asked_about()
 {
    // Q1 and Q4.
    let text = long_text();
    for kind in KINDS {
        let (next, size) = first_stop(&kind);
        assert!(next < text.len() as u64);
        let rig = Rig::of(&text);
        let model = cancelling_as_asked(&rig, &kind, &["marker 001", "marker 002"]);
        let model = with_room(&kind, model);

        let ran = rig.ran((kind.params)(), &model).await;

        assert_eq!(
            (model.asked().len(), model.unanswered()),
            (1, 0),
            "{}",
            kind.label
        );
        assert_eq!(words_of(&rig.batches()), [["marker 001", "marker 002"]]);
        let stood = json!({ kind.unit: cursor(next, size, 2, 2, 0) });
        assert_eq!(rig.checkpoints(), [(json!([]), stood)]);
        // It was partway through its one unit: none is named.
        assert_eq!(ran.cancelled(), Vec::<String>::new());
    }
}

#[tokio::test(start_paused = true)]
async fn what_the_piece_made_is_reported_and_where_the_next_would_begin_and_an_end_are_not() {
    // Q5.
    let rig = Rig::of(&long_text());
    let model = cancelling_as_asked(&rig, &HIGHLIGHT, &["marker 001", "marker 002"]);
    rig.ran(
        json!({ "motivation": "highlighting" }),
        &with_room(&HIGHLIGHT, model),
    )
    .await
    .cancelled();
    assert_eq!(
        rig.reports(),
        [
            report(10, json!({ "code": "loading" }), json!({})),
            report(30, json!({ "code": "analyzing" }), json!({})),
            report(
                60,
                json!({ "code": "creating-annotations", "count": 2 }),
                json!({})
            ),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_linking_job_cancelled_while_a_piece_s_extraction_is_with_the_model_counts_and_commits_that_piece_and_stops()
 {
    let rig = Rig::of(&long_text());
    let params = json!({ "motivation": "linking", "entityTypes": ["Marker", "Place"] });
    let model = cancelling_as_asked(&rig, &REFERENCE, &["marker 001"]).counting(|_| count_of(1));
    let model = with_room(&REFERENCE, model);

    let ran = rig.ran(params, &model).await;

    // The piece's two generations, its extraction and its count, and no more: not the type's next piece, and not the next
    // type.
    assert_eq!((model.asked().len(), model.counted().len()), (1, 1));
    assert_eq!(rig.batches().len(), 1);
    assert_eq!(ran.cancelled(), Vec::<String>::new());
    // The type begun, and its mentions counted: both said while the piece was being asked about. Nothing after its
    // checkpoint.
    let echo = json!([{ "label": "entity-types", "value": "Marker, Place" }]);
    let standing = |expected: Option<u64>| {
        let mut extra = json!({
            "current": { "kind": "entity-type", "value": "Marker" },
            "processed": 0, "total": 2, "entitiesFound": 0, "entitiesEmitted": 0,
            "completedItems": [], "requestParams": echo,
        });
        if let Some(expected) = expected {
            extra["entitiesExpected"] = json!(expected);
        }
        report(
            20,
            json!({ "code": "detecting-entities", "entityType": "Marker" }),
            extra,
        )
    };
    assert_eq!(
        rig.reports(),
        [
            report(
                10,
                json!({ "code": "loading" }),
                json!({ "requestParams": echo })
            ),
            standing(None),
            standing(Some(1)),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_tagging_job_stopped_partway_through_a_category_names_none_and_never_begins_the_next() {
    let text = long_text();
    let (next, size) = first_stop(&TAG);
    let rig = Rig::of(&text);
    let mut params = (TAG.params)();
    params["categories"] = json!(["Claim", "Evidence"]);
    let model = with_room(&TAG, cancelling_as_asked(&rig, &TAG, &["marker 001"]));

    let ran = rig.ran(params, &model).await;

    assert_eq!((model.asked().len(), model.unanswered()), (1, 0));
    assert_eq!(words_of(&rig.batches()), [["marker 001"]]);
    let stood = json!({ "Claim": cursor(next, size, 1, 1, 0) });
    assert_eq!(rig.checkpoints(), [(json!([]), stood)]);
    assert_eq!(ran.cancelled(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn types_that_are_with_the_model_together_are_each_finished_with_their_piece_and_no_other_is_begun()
 {
    let rig = Rig::of(SHORT);
    let cancel = rig.canceller();
    let model = Model::answering(move |nth, _| {
        if nth == 1 {
            cancel();
        }
        vec![]
    })
    .with(|model| {
        model.takes = Duration::from_secs(1);
        model.max_concurrency = 2;
    });
    let params = json!({ "motivation": "linking", "entityTypes": ["A", "B", "C"] });

    let ran = rig.ran(params, &model).await;

    assert_eq!((model.asked().len(), model.unanswered()), (2, 0));
    let mut finished = ran.cancelled().to_vec();
    finished.sort();
    assert_eq!(finished, ["A", "B"]);
}

// ── as a unit ends ──────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_job_stopped_on_the_last_piece_of_its_last_unit_is_cancelled_all_the_same_with_the_unit_named()
 {
    // Q2: a job with nothing left to do but settle is settled as cancelled all the same, every unit named.
    for kind in KINDS {
        let rig = Rig::of(SHORT);
        let model = cancelling_as_asked(&rig, &kind, &["alpha"]);

        let ran = rig.ran((kind.params)(), &model).await;

        assert_eq!(ran.cancelled(), [kind.unit]);
        assert_eq!(rig.committed().len(), 1);
        assert!(
            !rig.codes().contains(&"complete-created".to_owned()),
            "{}",
            kind.label
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_cancellation_that_arrives_as_a_piece_is_committed_stops_the_job_there() {
    for kind in ONE_UNIT {
        let rig = Rig::of(SHORT);
        rig.cancel_as_it_commits();
        let model = Model::saying(vec![vec![(kind.proposes)("alpha")]]);

        let ran = rig.ran((kind.params)(), &model).await;

        assert_eq!(ran.cancelled(), [kind.unit]);
        assert_eq!(
            rig.codes(),
            ["loading", "analyzing", "creating-annotations"]
        );
        // The batch was with the record, so the piece is committed, and its checkpoint is sent.
        assert_eq!((rig.committed().len(), rig.checkpoints().len()), (1, 1));
    }
}

#[tokio::test(start_paused = true)]
async fn a_tagging_job_stopped_as_a_category_ends_names_that_category_and_never_begins_the_next() {
    let rig = Rig::of(SHORT);
    let mut params = (TAG.params)();
    params["categories"] = json!(["Claim", "Evidence"]);
    let model = cancelling_as_asked(&rig, &TAG, &["gamma"]);

    let ran = rig.ran(params, &model).await;

    assert_eq!(model.prompts(), [(TAG.prompt)(SHORT)]);
    assert_eq!(ran.cancelled(), ["Claim"]);
    assert_eq!(quoted(&rig.committed()[0]), "gamma");
    // Nothing is said of the second category, and no end.
    assert_eq!(
        rig.reports(),
        [
            report(10, json!({ "code": "loading" }), json!({})),
            report(30, json!({ "code": "analyzing-tags" }), json!({})),
            report(
                30,
                json!({ "code": "analyzing-tags" }),
                json!({
                    "current": { "kind": "category", "value": "Claim" },
                    "processed": 0, "total": 2, "completedItems": [],
                }),
            ),
            report(
                60,
                json!({ "code": "creating-tag-annotations", "count": 1 }),
                json!({})
            ),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_linking_job_stopped_as_a_type_s_last_batch_is_committed_names_it_and_begins_no_other() {
    // D14 and Q1: the piece was the type's last, so the type is finished as any other is.
    let rig = Rig::of(SHORT);
    rig.cancel_as_it_commits();
    let params = json!({ "motivation": "linking", "entityTypes": ["Marker", "Place"] });
    let model = Model::saying(vec![vec![(REFERENCE.proposes)("alpha")]]);

    let ran = rig.ran(params, &model).await;

    assert_eq!(
        (model.asked().len(), ran.cancelled()),
        (1, &["Marker".to_owned()][..])
    );
    let finished: Vec<_> = rig
        .checkpoints()
        .into_iter()
        .map(|(units, _)| units)
        .collect();
    assert_eq!(finished, [json!([]), json!(["Marker"])]);
    // Nothing is reported after the piece's commit: not that its batch is established, and no end.
    assert_eq!(rig.codes(), ["loading", "detecting-entities"]);
}

#[tokio::test(start_paused = true)]
async fn a_linking_job_names_on_its_cancel_what_this_attempt_finished_and_not_what_the_record_already_names()
 {
    // Q2.
    let rig = Rig::of(SHORT);
    let record = json!({
        "completedUnits": ["Person"],
        "unitCursors": { "Person": cursor(22, 250, 2, 2, 0) },
    });
    let params = json!({ "motivation": "linking", "entityTypes": ["Person", "Marker"] });
    let model = cancelling_as_asked(&rig, &REFERENCE, &["alpha"]);

    let ran = rig.resumed(params, record, &model).await;

    assert_eq!(ran.cancelled(), ["Marker"]);
    assert_eq!(model.asked().len(), 1);
}

// ── before the work began ───────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_job_cancelled_before_it_began_asks_nothing_and_reports_nothing() {
    // Q1: a job that is on no piece when the cancellation arrives asks about none.
    for kind in KINDS {
        let rig = Rig::of(SHORT);
        let model = Model::finding_nothing();

        let ran = rig.cancelled_at_once((kind.params)(), &model).await;

        assert_eq!(ran.cancelled(), Vec::<String>::new());
        assert_eq!(model.asked(), []);
        assert_eq!(
            (rig.reports(), rig.checkpoints()),
            (vec![], vec![]),
            "{}",
            kind.label
        );
    }
}

// ── a job given up ──────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_job_that_is_dropped_ends_its_call_and_where_it_stood_is_still_to_be_read() {
    // F5 and Q4: a worker that shuts down fails the job with what its units have done, and waits for no model.
    let text = long_text();
    let (next, size) = first_stop(&HIGHLIGHT);
    let rig = Rig::of(&text);
    let model = with_room(
        &HIGHLIGHT,
        Model::finding_nothing().with(|model| model.takes = Duration::from_secs(60)),
    );

    let stood = rig
        .given_up_after(Duration::from_secs(90), (HIGHLIGHT.params)(), &model)
        .await;

    assert_eq!((model.asked().len(), model.unanswered()), (2, 1));
    assert_eq!(
        stood,
        json!({ "unitCursors": { "highlighting": cursor(next, size, 0, 0, 0) } })
    );
}
