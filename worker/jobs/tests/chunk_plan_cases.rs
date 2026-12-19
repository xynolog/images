//! How the worker plans the pieces of a text, held to Protocol's
//! `specs/src/worker/chunk-plan-cases.json`.
//!
//! It is the table every worker runs, so that one text under one budget is
//! asked about in the same pieces, and a failed piece is asked again the same
//! way, whichever language planned it.

use std::future::ready;
use std::path::Path;

use serde_json::Value;
use tokio::sync::watch;
use xynolog::protocol_data::{
    WorkerChunkPlanCases, WorkerChunkPlanCasesAskedItem, WorkerChunkPlanCasesBudgetBudget,
    WorkerChunkPlanCasesCasesItem, WorkerChunkPlanCasesLimits, WorkerChunkPlanCasesPieces,
    WorkerChunkPlanCasesRecovered, WorkerChunkPlanCasesRepliesItem,
    WorkerChunkPlanCasesResultResult, WorkerChunkPlanCasesWorkerFailureClassCasesFailure,
    WorkerChunkPlanCasesWorkerFailureClassCasesVerdict, worker_chunk_plan_cases,
};
use xynolog::service_texts::worker_messages_errors_window_too_small;
use xynolog::text_offsets::Offsets;
use xynolog::types::{InferenceLimits, KbDid, UnitCursor};
use xynolog_inference::client::{Limits, TokenUsage};
use xynolog_inference::error::{InferenceError, ProviderStatusError, StructuredReadError};
use xynolog_worker_jobs::chunk_plan::{
    AdaptiveChunk, ChunkCallResult, ChunkWalk, Counted, DetectionBudget, SubdividedCall,
    call_chunk_subdividing, derive_detection_budget,
};
use xynolog_worker_jobs::chunk_size::{
    CHUNK_SIZING_POLICY, CallOutcome, ChunkSizingPolicy, Recovered, SizingBounds, next_chunk_size,
};
use xynolog_worker_jobs::failure::{
    CallError, DeterministicJobError, UnderReportedPiece, YieldCollapseError,
};
use xynolog_worker_jobs::inference_call::InferenceTimeoutError;
use xynolog_worker_jobs::telemetry::DetectionLabel;

fn table() -> WorkerChunkPlanCases {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    worker_chunk_plan_cases(&protocol).expect("the chunk plan's table is read as its type")
}

fn count(stated: i64) -> u64 {
    u64::try_from(stated).expect("the table states a count")
}

fn recovered_of(stated: &WorkerChunkPlanCasesRecovered) -> Recovered {
    match stated {
        WorkerChunkPlanCasesRecovered::Integer(size) => Recovered::At(count(*size)),
        WorkerChunkPlanCasesRecovered::String(_) => Recovered::Uncut,
    }
}

fn outcome_of(
    recovered: Option<&WorkerChunkPlanCasesRecovered>,
    output_tokens: Option<i64>,
) -> CallOutcome {
    CallOutcome {
        recovered: recovered.map(recovered_of),
        output_tokens: output_tokens.map(count),
    }
}

fn limits_of(stated: &WorkerChunkPlanCasesLimits) -> Limits {
    Limits {
        wire: InferenceLimits::new(
            count(stated.context_tokens),
            count(stated.max_output_tokens),
        ),
        output_tokens_per_hour: stated.output_tokens_per_hour.map(count),
    }
}

fn budget_of(stated: &WorkerChunkPlanCasesBudgetBudget) -> DetectionBudget {
    DetectionBudget {
        size: count(stated.size),
        overlap: count(stated.overlap),
        bounds: SizingBounds {
            floor: count(stated.floor),
            ceiling: count(stated.ceiling),
            output_budget: count(stated.output_budget),
        },
    }
}

fn verdict_of(stated: &WorkerChunkPlanCasesWorkerFailureClassCasesVerdict) -> UnderReportedPiece {
    UnderReportedPiece {
        found: count(stated.found),
        counted: count(stated.counted),
        piece_chars: count(stated.piece_chars),
    }
}

fn items_of(stated: &[String]) -> Vec<Value> {
    stated.iter().map(|item| Value::from(&**item)).collect()
}

/// The failure a case describes, which says it is reply `reply`'s: the
/// worker's or the client's own of the kind the table names, and for `Error`
/// one that says nothing of the piece.
fn failure_of(
    described: &WorkerChunkPlanCasesWorkerFailureClassCasesFailure,
    reply: usize,
) -> CallError {
    let said = format!("scripted by the table as reply {reply}");
    assert!(
        described.aborted.is_none() && described.status.is_none(),
        "this runner builds no failure from {described:?}"
    );
    let carries = (
        described.stop_reason.as_deref(),
        described.salvage.as_deref(),
        described.verdict.as_ref(),
    );
    match (described.name.as_deref(), carries) {
        (Some("InferenceTimeoutError"), (None, None, None)) => {
            CallError::TimedOut(InferenceTimeoutError::new(said))
        }
        (Some("DeterministicJobError"), (None, None, None)) => {
            CallError::Deterministic(DeterministicJobError::new(said))
        }
        (Some("StructuredReadError"), (Some(stop_reason), None, None)) => {
            CallError::Inference(StructuredReadError::new(&said, stop_reason).into())
        }
        (Some("YieldCollapseError"), (None, Some(salvage), Some(verdict))) => {
            CallError::YieldCollapse(YieldCollapseError::new(
                said,
                items_of(salvage),
                verdict_of(verdict),
            ))
        }
        (Some("Error"), (None, None, None)) => {
            CallError::Inference(InferenceError::from(ProviderStatusError::new(said, 503)))
        }
        _ => panic!("the table describes a failure this runner cannot raise: {described:?}"),
    }
}

#[test]
fn the_table_states_the_sizing_the_worker_steps_by() {
    let stated = table().sizing;
    assert_eq!(
        CHUNK_SIZING_POLICY,
        ChunkSizingPolicy {
            grow_below: stated.grow_below,
            shrink_above: stated.shrink_above,
            grow_factor: stated.grow_factor,
            shrink_factor: stated.shrink_factor,
        }
    );
}

#[test]
fn each_unit_opens_with_the_budget_the_table_gives_or_is_refused() {
    let (mut opened, mut refused) = (0, 0);
    for case in table().cases {
        match case {
            WorkerChunkPlanCasesCasesItem::Budget(case) => {
                opened += 1;
                assert_eq!(
                    derive_detection_budget(
                        &limits_of(&case.limits),
                        count(case.scaffold_tokens) as usize,
                        count(case.types_per_call) as usize,
                    ),
                    Ok(budget_of(&case.budget)),
                    "{}",
                    case.why
                );
            }
            WorkerChunkPlanCasesCasesItem::Refused(case) => {
                refused += 1;
                // What a budget is refused with is one kind of failure, and the table names it.
                assert!(
                    matches!(
                        failure_of(&case.refused, 0),
                        CallError::Deterministic(DeterministicJobError { .. })
                    ),
                    "{}",
                    case.why
                );
                let budget = derive_detection_budget(
                    &limits_of(&case.limits),
                    count(case.scaffold_tokens) as usize,
                    count(case.types_per_call) as usize,
                );
                assert!(budget.is_err(), "{}: {budget:?}", case.why);
            }
            _ => {}
        }
    }
    assert!(
        opened >= 9 && refused >= 1,
        "the table has fewer budgets than it did: a gate that runs less passes on silence"
    );
}

#[test]
fn a_window_refused_says_what_it_was_and_what_it_left() {
    let limits = Limits {
        wire: InferenceLimits::new(694, 694),
        output_tokens_per_hour: None,
    };
    let refused = derive_detection_budget(&limits, 500, 1).expect_err("the window is too small");
    // The window, the prompt around the text, and what the two leave the text.
    assert_eq!(
        refused.to_string(),
        worker_messages_errors_window_too_small("694", "500", "64")
    );
}

#[test]
fn the_next_piece_is_the_size_the_table_gives() {
    let mut steps = 0;
    for case in table().cases {
        let WorkerChunkPlanCasesCasesItem::NextSize(case) = case else {
            continue;
        };
        steps += 1;
        let bounds = SizingBounds {
            floor: count(case.bounds.floor),
            ceiling: count(case.bounds.ceiling),
            output_budget: count(case.bounds.output_budget),
        };
        let outcome = outcome_of(case.outcome.recovered.as_ref(), case.outcome.output_tokens);
        assert_eq!(
            next_chunk_size(&outcome, count(case.size), &bounds),
            count(case.next_size),
            "{}",
            case.why
        );
    }
    assert!(
        steps >= 17,
        "the table has fewer steps than it did: a gate that runs less passes on silence"
    );
}

fn walk_as_the_table_says(case: &WorkerChunkPlanCasesPieces) {
    let resume: Option<UnitCursor> = case.resume.clone().map(|stated| {
        serde_json::from_value(stated).unwrap_or_else(|unread| panic!("{}: {unread}", case.why))
    });
    // No case of the table cancels its job: `chunk_plan.rs` holds a walk whose job is.
    let (_job, cancelled) = watch::channel(false);
    let budget = budget_of(&case.budget);
    let walk = ChunkWalk {
        text: &case.text,
        budget: &budget,
        cancelled: &cancelled,
    };
    let mut handed: Vec<AdaptiveChunk> = Vec::new();
    let mut next = walk.first(resume.as_ref());
    let mut completes = true;
    while let Some(chunk) = next {
        let scripted = case.outcomes.get(handed.len()).unwrap_or_else(|| {
            panic!(
                "{}: more pieces than the table scripts outcomes for",
                case.why
            )
        });
        handed.push(chunk.clone());
        if scripted.fails.is_some() {
            // The walk stands where its piece failed.
            completes = false;
            break;
        }
        let outcome = outcome_of(scripted.recovered.as_ref(), scripted.output_tokens);
        next = walk.after(&chunk, &outcome);
    }
    assert_eq!(completes, case.completes, "{}", case.why);

    let offsets = Offsets::of(&case.text);
    let stated: Vec<AdaptiveChunk> = case
        .pieces
        .iter()
        .map(|piece| AdaptiveChunk {
            piece: offsets
                .between(count(piece.at) as usize, count(piece.to) as usize)
                .unwrap_or_else(|| panic!("{}: no piece of the text", case.why))
                .to_owned(),
            size: count(piece.size),
            at: count(piece.at),
            next: count(piece.next),
            total_chars: offsets.len() as u64,
        })
        .collect();
    assert_eq!(handed, stated, "{}", case.why);
    assert_eq!(handed.len(), case.outcomes.len(), "{}", case.why);
}

#[test]
fn each_text_is_walked_in_the_pieces_the_table_gives() {
    let mut walks = 0;
    for case in table().cases {
        if let WorkerChunkPlanCasesCasesItem::Pieces(case) = case {
            walks += 1;
            walk_as_the_table_says(&case);
        }
    }
    assert!(
        walks >= 13,
        "the table has fewer walks than it did: a gate that runs less passes on silence"
    );
}

/// What a descent ends in: what it gives, or which reply's failure it raises.
enum Ends<'a> {
    Gives(&'a WorkerChunkPlanCasesResultResult),
    Raises(usize),
}

async fn descend_as_the_table_says(
    why: &str,
    piece: &str,
    overlap: i64,
    replies: &[WorkerChunkPlanCasesRepliesItem],
    spans: &[WorkerChunkPlanCasesAskedItem],
    ends: Ends<'_>,
) {
    let kb = KbDid::new("did:web:descent.example").expect("a knowledge base's DID");
    let mut asked: Vec<String> = Vec::new();
    let (mut counted, mut under_reported) = (Vec::new(), Vec::new());
    // A descent of the table is no kind of job's more than another's: the label is only what telemetry files its calls
    // under.
    let descent = call_chunk_subdividing(
        &kb,
        DetectionLabel::Highlight,
        piece,
        count(overlap),
        |piece: String| {
            let made = asked.len();
            asked.push(piece);
            ready(match replies.get(made) {
                None => panic!("{why}: more calls than the table scripts replies for"),
                Some(WorkerChunkPlanCasesRepliesItem::Fails(reply)) => {
                    Err(failure_of(&reply.fails, made))
                }
                Some(WorkerChunkPlanCasesRepliesItem::Items(reply)) => Ok(ChunkCallResult {
                    items: items_of(&reply.items),
                    // What the provider counted of what it was sent is not scripted: nothing in a plan reads it.
                    usage: reply.output_tokens.map(|output_tokens| TokenUsage {
                        input_tokens: 0,
                        output_tokens: count(output_tokens),
                    }),
                    counted: reply
                        .counted
                        .map(|mentions| Counted::Mentions(count(mentions))),
                }),
            })
        },
        |verdict| under_reported.push(verdict),
        |mentions| counted.push(mentions),
    )
    .await;

    match (descent, ends) {
        (Ok(gave), Ends::Gives(stated)) => {
            assert_eq!(
                gave,
                SubdividedCall {
                    items: items_of(&stated.items),
                    outcome: outcome_of(stated.recovered.as_ref(), stated.output_tokens),
                },
                "{why}"
            );
            // What the descent told as it went: the count of each piece it accepted, and the verdict of each it kept
            // though under-reported.
            let stated_counts: Vec<_> = stated
                .counted
                .iter()
                .map(|mentions| Counted::Mentions(count(*mentions)))
                .collect();
            assert_eq!(counted, stated_counts, "{why}");
            let verdicts: Vec<_> = stated.under_reported.iter().map(verdict_of).collect();
            assert_eq!(under_reported, verdicts, "{why}");
        }
        (Err(raised), Ends::Raises(reply)) => {
            let WorkerChunkPlanCasesRepliesItem::Fails(scripted) = &replies[reply] else {
                panic!("{why}: the table says the descent raises a reply that scripts no failure")
            };
            // Its words say which reply it was, and its kind what it was.
            let scripted = failure_of(&scripted.fails, reply);
            assert_eq!(format!("{raised:?}"), format!("{scripted:?}"), "{why}");
        }
        (Ok(gave), Ends::Raises(_)) => panic!("{why}: it gave {gave:?}"),
        (Err(raised), Ends::Gives(_)) => panic!("{why}: it raised {raised:?}"),
    }

    let offsets = Offsets::of(piece);
    let stated: Vec<&str> = spans
        .iter()
        .map(|span| {
            offsets
                .between(count(span.from) as usize, count(span.to) as usize)
                .unwrap_or_else(|| panic!("{why}: no span of the piece"))
        })
        .collect();
    assert_eq!(asked, stated, "{why}");
    assert_eq!(asked.len(), replies.len(), "{why}");
}

#[tokio::test]
async fn each_piece_is_asked_about_and_descended_into_as_the_table_says() {
    let mut descents = 0;
    for case in &table().cases {
        match case {
            WorkerChunkPlanCasesCasesItem::Result(case) => {
                descents += 1;
                descend_as_the_table_says(
                    &case.why,
                    &case.piece,
                    case.overlap,
                    &case.replies,
                    &case.asked,
                    Ends::Gives(&case.result),
                )
                .await;
            }
            WorkerChunkPlanCasesCasesItem::Raises(case) => {
                descents += 1;
                descend_as_the_table_says(
                    &case.why,
                    &case.piece,
                    case.overlap,
                    &case.replies,
                    &case.asked,
                    Ends::Raises(count(case.raises) as usize),
                )
                .await;
            }
            _ => {}
        }
    }
    assert!(
        descents >= 20,
        "the table has fewer descents than it did: a gate that runs less passes on silence"
    );
}
