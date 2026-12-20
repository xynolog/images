//! Walking a unit's text, of every kind of job: what each piece's call asks
//! for, what is made of its reply, where the job then stands, and where a
//! unit left partway is taken up.

use std::time::Duration;

use serde_json::{Value, json};
use xynolog::types::FailureClass;
use xynolog_text::{Chunking, Cut, cut_chunk};
use xynolog_worker_jobs::chunk_size::{CallOutcome, next_chunk_size};
use xynolog_worker_jobs::failure::{CallError, WorkError};

use super::kinds::{HIGHLIGHT, KINDS, Kind, REFERENCE, TAG, long_text};
use super::model::{Model, budget_of, cuts_of, room_beside};
use super::ran::{DoesMarkJobs, cursor};
use xynolog_worker_jobs::testing::recorded::{counted, recorded_kb};
use xynolog_worker_jobs::testing::{Rig, quoted, report};

/// The pieces `kind`'s job cuts of `text` with `room` for its prompt, and the
/// size it cuts them at.
fn pieces_of(kind: &Kind, text: &str, room: u64) -> (Vec<(u64, Cut)>, u64) {
    let scaffold = (kind.prompt)("");
    let budget = budget_of(&room_beside(&scaffold, room), &scaffold);
    (cuts_of(text, &budget, 0, budget.size), budget.size)
}

/// A model with `room` beside `kind`'s prompt, which answers as `model` does.
fn with_room(kind: &Kind, room: u64, model: Model) -> Model {
    model.with(|model| model.window = room_beside(&(kind.prompt)(""), room))
}

/// The last marker a piece names.
fn last_marker(piece: &str) -> String {
    let at = piece.rfind("marker ").expect("a marker");
    piece[at..].chars().take("marker 000".len()).collect()
}

/// The cursors each checkpoint of a job of one unit states of it, less the
/// checkpoint that only says its unit is finished.
fn cursors(kind: &Kind, rig: &Rig) -> Vec<Value> {
    let mut stated: Vec<_> = rig
        .checkpoints()
        .into_iter()
        .map(|(_, cursors)| cursors[kind.unit].clone())
        .collect();
    stated.dedup();
    stated
}

#[tokio::test(start_paused = true)]
async fn each_piece_is_asked_about_in_the_job_s_prompt_within_the_budget_and_at_no_temperature() {
    let text = long_text();
    for kind in KINDS {
        let (cuts, _) = pieces_of(&kind, &text, 600);
        assert!(cuts.len() >= 4, "the text is one of several pieces");
        let model = with_room(&kind, 600, Model::finding_nothing());

        Rig::of(&text).ran((kind.params)(), &model).await.result();

        let prompts: Vec<_> = cuts
            .iter()
            .map(|(_, cut)| (kind.prompt)(&cut.piece))
            .collect();
        assert_eq!(model.prompts(), prompts, "{}", kind.label);
        // The most a call may answer is the budget's, a detection's temperature is 0, and the answer is to be an array of
        // the kind's element.
        let budget = budget_of(&model.window, &(kind.prompt)(""));
        for call in model.asked() {
            assert_eq!(
                (call.max_tokens, call.temperature, &call.element),
                (budget.bounds.output_budget, 0.0, kind.answers.element())
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn what_a_piece_gave_is_committed_as_the_piece_is_done_with_and_where_the_walk_then_stands_is_stated()
 {
    let text = long_text();
    for kind in KINDS {
        let (cuts, size) = pieces_of(&kind, &text, 600);
        // Each piece proposes the last marker it names, and one the text does not hold.
        let proposed: Vec<_> = cuts
            .iter()
            .map(|(_, cut)| last_marker(&cut.piece))
            .collect();
        let replies = proposed
            .iter()
            .map(|marker| vec![(kind.proposes)(marker), (kind.proposes)("marker 999")])
            .collect();
        let model = with_room(&kind, 600, Model::saying(replies));
        let rig = Rig::of(&text);

        rig.ran((kind.params)(), &model).await.result();

        // A passage is anchored in the whole text, whichever piece proposed it.
        let committed = rig.committed();
        let words: Vec<_> = committed.iter().map(quoted).collect();
        assert_eq!(words, proposed, "{}", kind.label);
        for (annotation, words) in committed.iter().zip(&proposed) {
            assert_eq!(annotation.get("body"), (kind.body)(words).as_ref());
        }
        let stood: Vec<_> = (1..)
            .zip(&cuts)
            .map(|(nth, (_, cut))| cursor(cut.next as u64, size, 2 * nth, nth, nth))
            .collect();
        assert_eq!(cursors(&kind, &rig), stood);
        assert_eq!(cuts[cuts.len() - 1].1.next, text.len());
    }
}

#[tokio::test(start_paused = true)]
async fn a_batch_that_is_refused_stops_the_walk_before_the_next_piece_is_asked_about() {
    let text = long_text();
    for kind in KINDS {
        let replies = vec![vec![(kind.proposes)("marker 001")]];
        let model = with_room(&kind, 600, Model::saying(replies));
        let rig = Rig::of(&text);
        rig.refuse_a_commit("the record refused the batch");

        let ran = rig.ran((kind.params)(), &model).await;

        assert!(
            ran.failure()
                .words()
                .contains("the record refused the batch")
        );
        assert_eq!(
            (model.asked().len(), rig.checkpoints()),
            (1, vec![]),
            "{}",
            kind.label
        );
    }
}

// ── where the job says it stands ────────────────────────────────────────

/// `first` and as much of `share` more as the walk is through `of`, with a
/// half rounded to the greater.
fn percentage(first: u64, share: u64, next: usize, of: usize) -> u64 {
    first + (2 * share * next as u64 + of as u64) / (2 * of as u64)
}

#[tokio::test(start_paused = true)]
async fn a_job_of_one_motivation_says_the_count_after_each_piece_and_then_where_it_stands_where_text_remains()
 {
    // D17: analyzing at 30 + round(30 x next / length), and nothing of it after the last piece.
    let text = long_text();
    for kind in &KINDS[..3] {
        let (cuts, _) = pieces_of(kind, &text, 600);
        let rig = Rig::of(&text);
        let model = with_room(kind, 600, Model::finding_nothing());

        rig.ran((kind.params)(), &model).await.result();

        let echo = rig.reports()[0]["requestParams"].clone();
        let echo = json!({ "requestParams": echo });
        let counted = || {
            report(
                60,
                json!({ "code": "creating-annotations", "count": 0 }),
                echo.clone(),
            )
        };
        let analyzing = |at| report(at, json!({ "code": "analyzing" }), echo.clone());
        let mut said = vec![
            report(10, json!({ "code": "loading" }), echo.clone()),
            analyzing(30),
        ];
        for (_, cut) in &cuts[..cuts.len() - 1] {
            said.push(counted());
            said.push(analyzing(percentage(30, 30, cut.next, text.len())));
        }
        said.push(counted());
        said.push(report(
            100,
            json!({ "code": "complete-created", "count": 0, "motivation": kind.unit }),
            echo.clone(),
        ));
        assert_eq!(rig.reports(), said, "{}", kind.label);
    }
}

#[tokio::test(start_paused = true)]
async fn a_tagging_job_says_at_each_boundary_how_far_through_its_category_it_is() {
    // D19.
    let text = long_text();
    let (cuts, _) = pieces_of(&TAG, &text, 600);
    let rig = Rig::of(&text);

    rig.ran(
        (TAG.params)(),
        &with_room(&TAG, 600, Model::finding_nothing()),
    )
    .await
    .result();

    let stood: Vec<_> = rig
        .reports()
        .iter()
        .filter(|said| said.get("current").is_some())
        .map(|said| said["percentage"].as_u64().expect("a percentage"))
        .collect();
    let mut expected = vec![30];
    expected.extend(
        cuts[..cuts.len() - 1]
            .iter()
            .map(|(_, cut)| percentage(30, 30, cut.next, text.len())),
    );
    assert_eq!(stood, expected);
}

#[tokio::test(start_paused = true)]
async fn a_linking_job_says_where_it_stands_as_a_batch_is_established_and_as_the_next_piece_is_begun()
 {
    // D18.
    let text = long_text();
    let (cuts, _) = pieces_of(&REFERENCE, &text, 600);
    let rig = Rig::of(&text);
    let replies = cuts
        .iter()
        .map(|(_, cut)| vec![(REFERENCE.proposes)(&last_marker(&cut.piece))])
        .collect();

    rig.ran(
        (REFERENCE.params)(),
        &with_room(&REFERENCE, 600, Model::saying(replies)),
    )
    .await
    .result();

    let emitted: Vec<_> = rig
        .reports()
        .iter()
        .filter(|said| said["message"]["code"] == "detecting-entities")
        .map(|said| said["entitiesEmitted"].as_u64().expect("a count"))
        .collect();
    let mut expected = vec![0];
    for nth in 1..cuts.len() as u64 {
        expected.extend([nth, nth]);
    }
    // After the last piece, that its batch is established, and that its type is finished.
    expected.extend([cuts.len() as u64; 2]);
    assert_eq!(emitted, expected);
}

#[tokio::test(start_paused = true)]
async fn while_a_call_is_awaited_the_job_says_every_fifteen_seconds_that_it_stands_where_the_piece_began()
 {
    // F9.
    let text = long_text();
    for kind in KINDS {
        let (cuts, _) = pieces_of(&kind, &text, 600);
        let rig = Rig::of(&text);
        let mut model = with_room(&kind, 600, Model::finding_nothing());
        let hurried = Rig::of(&text);
        hurried.ran((kind.params)(), &model).await.result();
        model.takes = Duration::from_secs(40);

        rig.ran((kind.params)(), &model).await.result();

        // Two more of each report of where a piece begins, and otherwise the reports of a job nothing held up.
        let (hurried, slow) = (hurried.reports(), rig.reports());
        assert_eq!(slow.len(), hurried.len() + 2 * cuts.len(), "{}", kind.label);
        let (mut once, mut of_slow) = (hurried.clone(), slow.clone());
        once.dedup();
        of_slow.dedup();
        assert_eq!(of_slow, once, "{}", kind.label);
    }
}

// ── the size of a piece ─────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn what_the_provider_counted_of_a_piece_sizes_the_next() {
    // S7.
    let text = long_text();
    for kind in KINDS {
        let scaffold = (kind.prompt)("");
        let budget = budget_of(&room_beside(&scaffold, 900), &scaffold);
        // Every answer fills the output budget, so each piece is cut smaller than the last, down to the floor.
        let model = with_room(&kind, 900, Model::finding_nothing())
            .with(|model| model.output_tokens = Some(budget.bounds.output_budget));
        let filled = CallOutcome {
            recovered: None,
            output_tokens: Some(budget.bounds.output_budget),
        };
        let (mut at, mut size) = (0, budget.size);
        let (mut prompts, mut stood) = (Vec::new(), Vec::new());
        while at < text.len() {
            let chunking = Chunking::new(size, budget.overlap).expect("a chunking");
            let cut = cut_chunk(&text, at, &chunking).expect("a piece");
            prompts.push((kind.prompt)(&cut.piece));
            stood.push(cursor(cut.next as u64, size, 0, 0, 0));
            at = cut.next;
            size = next_chunk_size(&filled, size, &budget.bounds);
        }
        let sizes: Vec<_> = stood
            .iter()
            .map(|at| at["size"].as_u64().expect("a size"))
            .collect();
        assert!(sizes[0] > sizes[1] && sizes[1] > sizes[2] && sizes[2] >= budget.bounds.floor);
        let rig = Rig::of(&text);

        rig.ran((kind.params)(), &model).await.result();

        assert_eq!(model.prompts(), prompts, "{}", kind.label);
        assert_eq!(cursors(&kind, &rig), stood);
    }
}

#[tokio::test(start_paused = true)]
async fn a_unit_left_partway_is_taken_up_where_its_cursor_stands() {
    // U1.
    let text = long_text();
    for kind in KINDS {
        let scaffold = (kind.prompt)("");
        let budget = budget_of(&room_beside(&scaffold, 900), &scaffold);
        let left = cuts_of(&text, &budget, 0, budget.size)[1].1.next as u64;
        // The attempt that wrote the cursor died, so the unit opens one step under the cursor's size: seven tenths of it.
        let size = budget.size * 7 / 10;
        assert!(budget.bounds.floor < size);
        let cuts = cuts_of(&text, &budget, left, size);
        let model = with_room(&kind, 900, Model::finding_nothing());
        let rig = Rig::of(&text);
        let record = json!({ "unitCursors": { kind.unit: cursor(left, budget.size, 7, 5, 2) } });

        rig.resumed((kind.params)(), record, &model).await.result();

        let prompts: Vec<_> = cuts
            .iter()
            .map(|(_, cut)| (kind.prompt)(&cut.piece))
            .collect();
        assert_eq!(model.prompts(), prompts, "{}", kind.label);
        let stood: Vec<_> = cuts
            .iter()
            .map(|(_, cut)| cursor(cut.next as u64, size, 7, 5, 2))
            .collect();
        assert_eq!(cursors(&kind, &rig), stood);
    }
}

// ── a reply that is refused ─────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_reply_that_was_cut_off_is_refused_in_words_that_say_whose_it_was_and_where_its_piece_began()
 {
    // F6. A text of one piece too small to halve: it is asked about once more, and the second cut-off reply is the job's
    // failure.
    let text: String = long_text().chars().take(300).collect();
    for kind in KINDS {
        let budget = budget_of(&room_beside(&(kind.prompt)(""), 600), &(kind.prompt)(""));
        let model = with_room(&kind, 600, Model::finding_nothing())
            .with(|model| model.stop_reason = "max_tokens");

        let ran = Rig::of(&text).ran((kind.params)(), &model).await;

        let failure = ran.failure();
        assert!(
            matches!(failure, WorkError::Call(CallError::Deterministic(_))),
            "{failure:?}"
        );
        assert_eq!(failure.class(), Some(FailureClass::Deterministic));
        let words = failure.words();
        assert!(
            words.starts_with(&format!(
                "{} response truncated (max_tokens) on the piece at offset 0 of a text of 300 code points",
                kind.whose
            )),
            "{words}"
        );
        assert!(words.contains(&format!(
            "the derived output budget of {} tokens",
            budget.bounds.output_budget
        )));
        assert_eq!(model.asked().len(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn a_window_that_leaves_a_text_no_room_fails_the_job_before_anything_is_asked() {
    // S3: nothing of the text is sent to a model that cannot take the prompt's own words.
    let mut model = Model::finding_nothing();
    model.window = xynolog_worker_jobs::testing::window(60);
    let rig = Rig::of("content");

    let ran = rig.ran((HIGHLIGHT.params)(), &model).await;

    assert_eq!(ran.failure().class(), Some(FailureClass::Deterministic));
    assert_eq!(model.asked(), []);
    // The job had begun: both reports are made before the limits are asked for.
    assert_eq!(rig.codes(), ["loading", "analyzing"]);
}

// ── what is told to OpenTelemetry ───────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_kind_s_calls_are_counted_as_that_kind_s() {
    let text = long_text();
    for kind in KINDS {
        let (cuts, _) = pieces_of(&kind, &text, 600);
        let mut rig = Rig::of(&text);
        rig.kb = recorded_kb(&format!("counted-{}", kind.label));

        rig.ran(
            (kind.params)(),
            &with_room(&kind, 600, Model::finding_nothing()),
        )
        .await
        .result();

        let filed = [
            ("detection.label", kind.label),
            ("detection.outcome", "success"),
            ("detection.depth", "0"),
            ("detection.reroll", "false"),
        ];
        assert_eq!(
            counted(&rig.kb, "xynolog.detection.calls"),
            [(
                filed
                    .map(|(key, value)| (key.to_owned(), value.to_owned()))
                    .into(),
                cuts.len() as u64,
            )]
        );
    }
}
