//! The count a linking job asks of a provider that verifies yield, after
//! each piece it reads (K5, K6), and what a job logs of its extractions.

use serde_json::{Value, json};
use xynolog_inference::client::StructuredResponse;
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_text::{Chunking, chunk_text, cut_chunk};
use xynolog_worker_jobs::prompts::{count_prompt, mention_prompt};

use super::kinds::long_text;
use super::model::{Asked, Model, budget_of, count_of, cuts_of, room_beside};
use super::ran::{DoesMarkJobs, cursor};
use xynolog_worker_jobs::testing::Rig;

fn markers() -> Value {
    json!({ "motivation": "linking", "entityTypes": ["Marker"] })
}

fn marker(words: &str) -> Value {
    json!({ "exact": words, "entityType": "Marker" })
}

/// The job's prompt around `piece`.
fn prompt(piece: &str) -> String {
    mention_prompt(piece, &["Marker"], false, None)
}

fn with_room(room: u64, model: Model) -> Model {
    model.with(|model| model.window = room_beside(&prompt(""), room))
}

fn counted_prompts(model: &Model) -> Vec<String> {
    model
        .counted()
        .into_iter()
        .map(|call| call.prompt)
        .collect()
}

/// A text too short to be cut, and too short to halve.
fn short_text() -> String {
    long_text().chars().take(299).collect()
}

/// How a type was done, as the job's last report lists it.
fn completed(rig: &Rig) -> Value {
    rig.reports().pop().expect("a report")["completedItems"][0].clone()
}

#[tokio::test(start_paused = true)]
async fn each_piece_is_counted_after_it_is_read_in_thirty_two_tokens_and_at_no_temperature() {
    let text = long_text();
    let model =
        with_room(600, Model::saying(vec![vec![marker("marker 001")]])).counting(|_| count_of(1));
    let budget = budget_of(&model.window, &prompt(""));
    let cuts = cuts_of(&text, &budget, 0, budget.size);
    let rig = Rig::of(&text);

    let ran = rig.ran(markers(), &model).await;

    let asked: Vec<_> = model
        .counted()
        .into_iter()
        .map(
            |Asked {
                 prompt,
                 max_tokens,
                 temperature,
                 ..
             }| (prompt, max_tokens, temperature),
        )
        .collect();
    let expected: Vec<_> = cuts
        .iter()
        .map(|(_, cut)| (count_prompt(&cut.piece, &["Marker"]), 32, 0.0))
        .collect();
    assert_eq!(asked, expected);
    // One counted in each piece, and so as many expected. Nothing was under-reported, and nothing was left unchecked.
    let last = rig.reports().pop().expect("a report");
    assert_eq!(last["entitiesExpected"], cuts.len());
    assert_eq!(ran.result(), json!({ "found": cuts.len(), "persisted": 1 }));
}

#[tokio::test(start_paused = true)]
async fn what_a_reply_found_is_every_element_it_has_whether_or_not_each_is_a_mention_of_the_type() {
    // Three elements: twice three is not less than six, and is less than seven.
    let reply = vec![
        marker("marker 001"),
        json!({ "exact": 7 }),
        json!({ "exact": "marker 002", "entityType": "River" }),
    ];
    for (count, under_reported) in [
        (6, None),
        (7, Some(json!({ "pieces": 1, "found": 3, "counted": 7 }))),
    ] {
        let rig = Rig::of(&short_text());
        let model =
            with_room(600, Model::saying(vec![reply.clone()])).counting(move |_| count_of(count));

        rig.ran(markers(), &model).await.result();

        assert_eq!(
            completed(&rig).get("underReported"),
            under_reported.as_ref()
        );
        assert_eq!(
            rig.reports().pop().expect("a report")["entitiesExpected"],
            count
        );
        // Two of them are what the cursor counts as found: an element that is no mention is none.
        let (_, cursors) = rig.checkpoints().pop().expect("a checkpoint");
        assert_eq!(
            (&cursors["Marker"]["found"], &cursors["Marker"]["errors"]),
            (&json!(2), &json!(1))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn what_was_found_and_counted_in_each_piece_kept_under_reported_is_added_up_for_its_type() {
    let text = long_text();
    let model = with_room(600, Model::saying(vec![vec![marker("marker 001")]]))
        .counting(|nth| count_of(9 + nth as u64));
    let budget = budget_of(&model.window, &prompt(""));
    // A piece this small is not cut smaller: each is kept as it is.
    assert!(budget.size / 2 < budget.bounds.floor);
    let pieces = cuts_of(&text, &budget, 0, budget.size).len() as u64;
    assert!(pieces >= 2);
    let rig = Rig::of(&text);

    rig.ran(markers(), &model).await.result();

    let counted: u64 = (0..pieces).map(|nth| 9 + nth).sum();
    assert_eq!(
        completed(&rig)["underReported"],
        json!({ "pieces": pieces, "found": pieces, "counted": counted })
    );
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_found_under_half_the_count_of_a_piece_that_can_be_cut_smaller_is_asked_again_in_smaller_pieces()
 {
    let limits = room_beside(&prompt(""), 1200);
    let budget = budget_of(&limits, &prompt(""));
    assert!(budget.size / 2 > budget.bounds.floor);
    // The first piece of the long text, as a text of its own: one piece of the walk, and one that halves.
    let whole = Chunking::new(budget.size, budget.overlap).expect("a chunking");
    let text = cut_chunk(&long_text(), 0, &whole).expect("a piece").piece;
    let half = Chunking::new(budget.size / 2, budget.overlap).expect("a chunking");
    let halves = chunk_text(&text, &half);
    assert!(halves.len() >= 2);
    // The whole piece is counted at ten, of which one was found. Each smaller piece is counted at one.
    let model = with_room(1200, Model::saying(vec![vec![marker("marker 001")]]))
        .counting(|nth| count_of(if nth == 0 { 10 } else { 1 }));
    let rig = Rig::of(&text);

    rig.ran(markers(), &model).await.result();

    let pieces = || std::iter::once(&text).chain(&halves);
    assert_eq!(
        model.prompts(),
        pieces().map(|piece| prompt(piece)).collect::<Vec<_>>()
    );
    assert_eq!(
        counted_prompts(&model),
        pieces()
            .map(|piece| count_prompt(piece, &["Marker"]))
            .collect::<Vec<_>>()
    );
    // The piece that descended tells no count: its smaller pieces' stand in its place. Nothing was kept under-reported.
    let last = rig.reports().pop().expect("a report");
    assert_eq!(last["entitiesExpected"], halves.len());
    assert!(completed(&rig).get("underReported").is_none());
    // And what it found is not kept: what the smaller pieces found is the piece's.
    let found = halves.len() as u64;
    let end = text.chars().count() as u64;
    let stated = json!({ "Marker": cursor(end, budget.size, found, 1, 0) });
    assert_eq!(rig.checkpoints()[0], (json!([]), stated));
}

// ── what is said ────────────────────────────────────────────────────────

fn saying(lines: &[serde_json::Map<String, Value>], message: &str) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["message"] == message)
        .map(|line| Value::Object(line.clone()))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn logging_a_piece_kept_though_under_reported() {
    logging();
    // A character outside the Basic Multilingual Plane is one code point of a piece's length, and two UTF-16 code units.
    let text = format!("\u{1f600} {}", short_text());
    let model =
        with_room(600, Model::saying(vec![vec![marker("marker 001")]])).counting(|_| count_of(9));
    Rig::of(&text).ran(markers(), &model).await.result();
}

#[test]
fn a_collapse_kept_says_what_was_found_and_counted_over_how_long_a_piece() {
    let lines = logged_by("mark::counts::logging_a_piece_kept_though_under_reported");
    let kept = saying(
        &lines,
        "Floor-size piece still flagged as collapsed — accepting its under-reported salvage and continuing",
    );
    assert_eq!(kept.len(), 1);
    let length = format!("\u{1f600} {}", short_text()).trim().chars().count();
    assert_eq!(
        kept[0]["error"],
        format!(
            "Extraction found 1 entities where a count call reports ~9 mentions (band \u{d7}2) on a chunk of \
             {length} code points — silent yield collapse: deterministic — a same-size retry returns the identical \
             under-report."
        )
    );
}

#[tokio::test(start_paused = true)]
async fn logging_a_long_text_s_extraction() {
    logging();
    let replies = vec![vec![marker("marker 001"), Value::Null]];
    let model = with_room(600, Model::saying(replies));
    Rig::of(&long_text()).ran(markers(), &model).await.result();
}

#[test]
fn an_extraction_says_what_it_opens_with_and_what_each_reply_carried() {
    let text = long_text();
    let budget = budget_of(&room_beside(&prompt(""), 600), &prompt(""));
    let lines = logged_by("mark::counts::logging_a_long_text_s_extraction");
    assert_eq!(
        saying(&lines, "Sending entity extraction request"),
        [json!({
            "level": "debug", "message": "Sending entity extraction request",
            "entityTypes": "Marker",
            "chars": text.len().to_string(),
            "openingChunkSizeTokens": budget.size.to_string(),
            "ceilingChunkSizeTokens": budget.bounds.ceiling.to_string(),
            "outputBudget": budget.bounds.output_budget.to_string(),
        })]
    );
    let carried: Vec<_> = cuts_of(&text, &budget, 0, budget.size)
        .iter()
        .map(|(at, cut)| {
            json!({
                "level": "debug", "message": "Got entity extraction response",
                "at": at.to_string(), "totalChars": text.len().to_string(), "chunkSizeTokens": budget.size.to_string(),
                "pieceChars": cut.piece.len().to_string(), "items": "2",
            })
        })
        .collect();
    assert_eq!(saying(&lines, "Got entity extraction response"), carried);
}

#[tokio::test(start_paused = true)]
async fn logging_a_reply_with_no_mention_of_what_was_asked_for() {
    logging();
    let model = Model::saying(vec![vec![
        json!({ "exact": "marker 001" }),
        json!({ "exact": "the river", "entityType": "River" }),
    ]]);
    Rig::of(&short_text()).ran(markers(), &model).await.result();
}

#[test]
fn an_element_that_is_no_mention_is_whispered_of_and_a_mention_of_another_type_is_warned_of() {
    let lines = logged_by("mark::counts::logging_a_reply_with_no_mention_of_what_was_asked_for");
    let malformed = "Dropped malformed LLM entity";
    assert_eq!(
        saying(&lines, malformed),
        [json!({ "level": "debug", "message": malformed, "entity": { "exact": "marker 001" } })]
    );
    let of_another = "Mention dropped — not of an entity type that was asked for";
    assert_eq!(
        saying(&lines, of_another),
        [json!({
            "level": "warn", "message": of_another, "text": "the river", "entityType": "River",
        })]
    );
}

#[tokio::test(start_paused = true)]
async fn logging_counts_that_check_nothing() {
    logging();
    // The first count fails, and the second was cut off.
    for failing in [true, false] {
        let model = with_room(600, Model::finding_nothing()).counting(move |_| {
            if failing {
                return Err(InferenceError::ProviderStatus(ProviderStatusError::new(
                    "the provider went away".to_owned(),
                    503,
                )));
            }
            Ok(StructuredResponse {
                items: vec![json!({ "count": 3 })],
                stop_reason: "max_tokens".to_owned(),
                usage: None,
            })
        });
        let ran = Rig::of(&short_text()).ran(markers(), &model).await;
        assert_eq!(
            ran.result(),
            json!({ "found": 0, "persisted": 0, "uncheckedPieces": 1 })
        );
    }
}

#[test]
fn a_count_that_fails_or_answers_no_count_is_warned_of_and_checks_nothing() {
    let length = short_text().trim().chars().count().to_string();
    let lines = logged_by("mark::counts::logging_counts_that_check_nothing");
    let failed = "Count-verifier call failed — yield check skipped for this chunk";
    let no_count = "Count-verifier answer carried no count — yield check skipped for this chunk";
    assert_eq!(
        saying(&lines, failed),
        [json!({
            "level": "warn", "message": failed, "pieceChars": length,
            "error": "the provider went away",
        })]
    );
    assert_eq!(
        saying(&lines, no_count),
        [json!({
            "level": "warn", "message": no_count, "pieceChars": length, "stopReason": "max_tokens",
            "elements": "1",
        })]
    );
}
