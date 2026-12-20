//! What no case table reaches of the plan of a text's pieces: the check that
//! a reply was not cut off, the cursor a piece leaves, what a descent tells
//! its caller as it goes and what it logs, and a walk whose job is cancelled.
//! What a descent records of its calls is `telemetry.rs`'s.

use std::future::ready;

use serde_json::{Value, json};
use tokio::sync::watch;
use xynolog::types::{InferenceLimits, KbDid, UnitCursor};
use xynolog_inference::client::Limits;
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_text::estimate_tokens;
use xynolog_worker_jobs::chunk_plan::{
    AdaptiveChunk, ChunkCallResult, ChunkWalk, Counted, DetectionBudget, assert_not_truncated,
    call_chunk_subdividing, derive_detection_budget,
};
use xynolog_worker_jobs::chunk_size::CallOutcome;
use xynolog_worker_jobs::failure::{CallError, UnderReportedPiece, YieldCollapseError};
use xynolog_worker_jobs::inference_call::InferenceTimeoutError;
use xynolog_worker_jobs::telemetry::DetectionLabel;

const OVERLAP: u64 = 16;

fn kb() -> KbDid {
    KbDid::new("did:web:plan.example").expect("a knowledge base's DID")
}

/// A piece whose own half is over the size floor, and cuts it in two or
/// more: one that can descend.
fn chunk() -> String {
    (0..200)
        .map(|number| format!("passage {number} lorem ipsum dolor sit amet "))
        .collect()
}

// ── the check that a reply was not cut off ──────────────────────────────

#[test]
fn a_reply_that_was_cut_off_fails_and_says_where() {
    let cut_off = assert_not_truncated("max_tokens", "highlight detection", 704, 2816, 5128)
        .expect_err("the reply was cut off")
        .to_string();
    assert!(
        cut_off.starts_with("highlight detection response truncated (max_tokens)"),
        "{cut_off}"
    );
    // The offset of the piece, the length of the text, and the output budget the reply was cut off despite.
    let numbers: Vec<&str> = cut_off
        .split(|character: char| !character.is_ascii_digit())
        .filter(|digits| !digits.is_empty())
        .collect();
    assert_eq!(numbers, ["704", "2816", "5128"]);
}

#[test]
fn a_reply_that_was_not_cut_off_is_let_through() {
    for stop_reason in ["end_turn", "stop_sequence", "unknown"] {
        assert_eq!(
            assert_not_truncated(stop_reason, "highlight detection", 704, 2816, 5128),
            Ok(()),
            "{stop_reason}"
        );
    }
}

// ── what a descent tells its caller as it goes ──────────────────────────

#[tokio::test]
async fn a_count_is_told_as_its_piece_is_accepted_though_a_later_piece_then_fails() {
    let mut told = Vec::new();
    let mut asked = 0;
    let raised = call_chunk_subdividing(
        &kb(),
        DetectionLabel::Reference,
        &chunk(),
        OVERLAP,
        |_| {
            asked += 1;
            ready(match asked {
                1 => Err(InferenceTimeoutError::new("bound".to_owned()).into()),
                2 => Ok(ChunkCallResult {
                    items: vec![json!("x")],
                    usage: None,
                    counted: Some(Counted::Mentions(7)),
                }),
                _ => Err(InferenceError::from(ProviderStatusError::new(
                    "the provider went away".to_owned(),
                    503,
                ))
                .into()),
            })
        },
        |_| {},
        |counted| told.push(counted),
    )
    .await
    .expect_err("the third call failed");

    assert_eq!(raised.to_string(), "the provider went away");
    assert_eq!(asked, 3);
    assert_eq!(told, [Counted::Mentions(7)]);
}

#[tokio::test]
async fn a_piece_kept_though_under_reported_is_told_with_its_verdict_and_its_count() {
    let verdict = UnderReportedPiece {
        found: 1,
        counted: 4,
        piece_chars: 400,
    };
    let (mut under_reported, mut counted) = (Vec::new(), Vec::new());
    let gave = call_chunk_subdividing(
        &kb(),
        DetectionLabel::Reference,
        &"a".repeat(400),
        OVERLAP,
        |_| {
            ready(Err(CallError::from(YieldCollapseError::new(
                "found 1 of 4 counted mentions".to_owned(),
                vec![json!("kept")],
                verdict,
            ))))
        },
        |verdict| under_reported.push(verdict),
        |mentions| counted.push(mentions),
    )
    .await
    .expect("the piece is kept");

    assert_eq!(gave.items, [json!("kept")]);
    assert_eq!(
        (under_reported, counted),
        (vec![verdict], vec![Counted::Mentions(4)])
    );
}

// ── what a descent logs ─────────────────────────────────────────────────

/// Ask about `piece`, where the first call ends as `failing` says and each
/// after it finds nothing.
async fn asked_after(piece: &str, failing: CallError) -> Result<(), CallError> {
    let mut failing = Some(failing);
    call_chunk_subdividing(
        &kb(),
        DetectionLabel::Highlight,
        piece,
        OVERLAP,
        |_| {
            ready(match failing.take() {
                Some(failure) => Err(failure),
                None => Ok(ChunkCallResult {
                    items: vec![],
                    usage: None,
                    counted: None,
                }),
            })
        },
        |_| {},
        |_| {},
    )
    .await
    .map(|_| ())
}

fn cut_off() -> CallError {
    assert_not_truncated("max_tokens", "highlight detection", 0, 400, 100)
        .expect_err("the reply was cut off")
        .into()
}

/// The lines `test` logged.
fn lines_of(test: &str) -> Vec<Value> {
    logged_by(test).into_iter().map(Value::Object).collect()
}

#[tokio::test]
async fn logging_a_piece_that_descends() {
    logging();
    asked_after(&chunk(), cut_off())
        .await
        .expect("its smaller pieces are answered");
}

#[test]
fn a_piece_that_descends_is_warned_of_with_its_length_its_level_and_the_size_it_is_cut_at_next() {
    let piece = chunk();
    assert_eq!(
        lines_of("logging_a_piece_that_descends"),
        [json!({
            "level": "warn",
            "message": "Chunk call failed at a size-shaped bound — subdividing and retrying smaller",
            "depth": "1",
            "pieceChars": piece.chars().count().to_string(),
            "nextChunkSizeTokens": (estimate_tokens(&piece) / 2).to_string(),
            "error": cut_off().to_string(),
        })]
    );
}

#[tokio::test]
async fn logging_a_piece_too_small_to_cut() {
    logging();
    asked_after(&"a".repeat(400), cut_off())
        .await
        .expect("it is answered when it is asked about again");
}

#[test]
fn a_piece_too_small_to_cut_is_warned_of_before_it_is_asked_about_once_more() {
    assert_eq!(
        lines_of("logging_a_piece_too_small_to_cut"),
        [json!({
            "level": "warn",
            "message": "Floor-size piece truncated — re-rolling once before giving up",
            "pieceChars": "400",
            "pieceTokens": "100",
            "error": cut_off().to_string(),
        })]
    );
}

#[tokio::test]
async fn logging_a_failure_no_smaller_piece_can_mend() {
    logging();
    let refused = ProviderStatusError::new("the provider went away".to_owned(), 503);
    asked_after(&chunk(), InferenceError::from(refused).into())
        .await
        .expect_err("it fails as the provider did");
}

#[test]
fn a_failure_no_smaller_piece_can_mend_is_not_logged_where_it_is_raised() {
    assert_eq!(
        lines_of("logging_a_failure_no_smaller_piece_can_mend"),
        [] as [Value; 0]
    );
}

// ── a job that is cancelled ─────────────────────────────────────────────

const NOTHING_COUNTED: CallOutcome = CallOutcome {
    recovered: None,
    output_tokens: None,
};

/// A hundred and twenty sentences: a text of several pieces, under the budget
/// of `one_window`.
fn survey() -> String {
    (1..=120)
        .map(|n| format!("Sentence {n} of the survey names marker {n:03} beside the river."))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The budget of a model with one window of 1,400 tokens for prompt and
/// reply, 500 of them the prompt's.
fn one_window() -> DetectionBudget {
    let limits = Limits {
        wire: InferenceLimits::new(1400, 1400),
        output_tokens_per_hour: None,
    };
    derive_detection_budget(&limits, 500, 1).expect("the window has room for a text")
}

/// Walk the survey, and answer the pieces handed out. The cancellation of
/// `job` arrives while the piece `cancel_at` is in hand.
fn walked(
    job: &watch::Sender<bool>,
    cancel_at: Option<usize>,
    resume: Option<&UnitCursor>,
) -> Vec<AdaptiveChunk> {
    let (text, budget) = (survey(), one_window());
    let walk = ChunkWalk {
        text: &text,
        budget: &budget,
        cancelled: &job.subscribe(),
    };
    let mut handed = Vec::new();
    let mut next = walk.first(resume);
    while let Some(chunk) = next {
        handed.push(chunk.clone());
        if Some(handed.len()) == cancel_at {
            job.send_replace(true);
        }
        next = walk.after(&chunk, &NOTHING_COUNTED);
    }
    handed
}

#[test]
fn the_walk_cuts_no_piece_once_its_job_is_cancelled() {
    let (job, _) = watch::channel(false);
    let length = survey().chars().count() as u64;
    let whole = walked(&job, None, None);
    assert!(whole.len() >= 4, "the text is one of several pieces");
    assert_eq!(whole.last().map(|chunk| chunk.next), Some(length));

    let stopped = walked(&job, Some(2), None);

    // The second piece was handed out whole, and no third was cut though text remained.
    assert_eq!(stopped, whole[..2]);
    assert!(stopped[1].next < length);
}

#[test]
fn the_walk_of_a_job_cancelled_before_it_begins_cuts_nothing_wherever_it_would_have_begun() {
    let (job, _) = watch::channel(true);
    assert_eq!(walked(&job, None, None), []);

    let cursor = UnitCursor {
        next: 300,
        size: 200,
        found: 0,
        emitted: 0,
        errors: 0,
    };
    assert_eq!(walked(&job, None, Some(&cursor)), []);
}

// ── a job on a task of its own ──────────────────────────────────────────

#[tokio::test]
async fn a_walk_and_the_descents_in_it_run_on_a_task_of_their_own() {
    // A worker does its engines' jobs at once, each on a task, so all a job awaits can be moved between threads. A walk
    // or a descent that cannot be does not compile here.
    let found = tokio::spawn(async {
        let (_job, cancelled) = watch::channel(false);
        let (kb, text, budget) = (kb(), survey(), one_window());
        let walk = ChunkWalk {
            text: &text,
            budget: &budget,
            cancelled: &cancelled,
        };
        let (mut found, mut counted) = (Vec::new(), 0);
        let mut next = walk.first(None);
        while let Some(chunk) = next {
            let asked = call_chunk_subdividing(
                &kb,
                DetectionLabel::Highlight,
                &chunk.piece,
                budget.overlap,
                |piece: String| async move {
                    tokio::task::yield_now().await;
                    Ok(ChunkCallResult {
                        items: vec![json!(piece)],
                        usage: None,
                        counted: Some(Counted::Nothing),
                    })
                },
                |_| {},
                |_| counted += 1,
            )
            .await
            .expect("no piece fails");
            found.extend(asked.items);
            next = walk.after(&chunk, &asked.outcome);
        }
        assert_eq!(counted, found.len());
        found
    })
    .await
    .expect("the task ends");
    assert!(found.len() >= 4, "{found:?}");
}
