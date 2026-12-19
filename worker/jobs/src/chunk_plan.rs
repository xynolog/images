//! The pieces of a text a unit asks its model about.
//!
//! It is three things: the budget a unit opens with, the walk over the text,
//! and the descent into a piece whose reply failed.
//!
//! A budget is arithmetic over the provider's limits and the prompt around
//! the text. Nothing about the text enters it: no density, and no expected
//! yield. The walk then cuts each piece only after the one before has
//! answered, so that what a piece cost sizes the next (`chunk_size`). A piece
//! whose reply fails in a way a smaller piece can fix is asked again in
//! smaller pieces where it stands, and a failure a smaller piece cannot fix
//! is raised as it was. Protocol's `specs/src/worker/chunk-plan-cases.json`
//! holds the rule, as its `budget`, `walk` and `descent`.

use serde_json::Value;
use tokio::sync::watch;
use xynolog::service_texts::worker_messages_errors_window_too_small;
use xynolog::text_offsets::Offsets;
use xynolog::types::{KbDid, UnitCursor};
use xynolog_inference::client::{Limits, TokenUsage};
use xynolog_inference::error::InferenceError;
use xynolog_text::{Chunking, chunk_text, cut_chunk, estimate_tokens};

use crate::chunk_size::{CallOutcome, Recovered, SizingBounds, next_chunk_size, resumed_size};
use crate::failure::{CallError, DeterministicJobError, UnderReportedPiece};
use crate::inference_call::INFERENCE_TIMEOUT_SECONDS;
use crate::said;
use crate::telemetry::{DetectionCall, DetectionLabel, DetectionOutcome};

/// What each cut keeps of the piece before, in tokens: 256 code points.
///
/// A span is told from its repeats by up to 64 code points before it and 64
/// after. The overlap lets a span at a cut carry both, and as much again for
/// itself, into the next piece, so that one of the two pieces sees it whole.
const OVERLAP_TOKENS: u64 = 64;

/// The smallest piece worth cutting smaller, in tokens: two overlaps, so
/// that a piece at the floor is still half new text.
///
/// The walk and the descent share it. The walk sizes no piece below it,
/// unless the window is so cramped that a unit opens below it already. A
/// descent halves no piece whose half would be at or under it: a cut-off
/// reply there is asked once more instead. It is a fixed number of tokens,
/// two of the walk's overlaps, and not two of whatever overlap a descent is
/// given.
const SIZE_FLOOR_TOKENS: u64 = 2 * OVERLAP_TOKENS;

/// How many levels a piece descends for a failure its size does not bound.
///
/// There are two: a call that ran out of time, and a reply unreadable from a
/// model that finished. A call that still runs out of time on a quarter of
/// the piece is not failing for its size, and a model that cannot be read at
/// a quarter of it is answering the prompt wrongly everywhere, where every
/// level more reads the same text for the same verdict. A reply that was cut
/// off descends by size instead.
const MAX_SUBDIVISION_DEPTH: u32 = 2;

const SECONDS_PER_HOUR: u64 = 3600;

/// The rate taken of a provider that states none: thirty tokens a second.
///
/// A provider with no stated rate and no bound of this kind would be sized
/// by its window alone, and a model stuck repeating itself would then write
/// until the bound on the call ended it, as a failure that is retried the
/// same way. Under this rate the same model is cut off in minutes, which a
/// smaller piece can fix. It is one rate for every model, and a low one on
/// purpose: local models measure faster, and one slower than half of it is
/// stuck, not working.
const ASSUMED_OUTPUT_TOKENS_PER_HOUR: u64 = 108_000;

/// Refuse a reply the model was cut off in, whatever it carried: a
/// `stop_reason` of `max_tokens`.
///
/// A reply cut off mid-array can still read as an array, of fewer elements
/// than the model had to give. Taken as it is, it would under-report without
/// a word, so it fails instead. The same text is cut off the same way again,
/// which is why the failure is one no retry is spent on, and one a smaller
/// piece can fix.
///
/// `label` says whose reply it was, and `at` the offset of the piece in a
/// text of `total_chars` code points.
pub fn assert_not_truncated(
    stop_reason: &str,
    label: &str,
    at: u64,
    total_chars: u64,
    output_budget: u64,
) -> Result<(), DeterministicJobError> {
    if stop_reason == "max_tokens" {
        return Err(DeterministicJobError::new(format!(
            "{label} response truncated (max_tokens) on the piece at offset {at} of a text of \
             {total_chars} code points, despite the derived output budget of {output_budget} \
             tokens — failing the job rather than under-reporting annotations."
        )));
    }
    Ok(())
}

/// What a unit opens with, in tokens.
///
/// `size` is what the first piece is cut at, and `overlap` what every cut
/// keeps. The size is where the walk opens, and the step moves it within
/// `bounds` as the text reports what it costs. `bounds.output_budget` is the
/// most one call may answer: it is what every call of the unit is given as
/// its limit, and what a piece's use is measured against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectionBudget {
    pub size: u64,
    pub overlap: u64,
    pub bounds: SizingBounds,
}

/// The budget of a unit, from its provider's limits and the prompt around
/// the text.
///
/// `scaffold_tokens` is the tokens of the prompt around an empty text.
/// `types_per_call`, one or more, is how many families of span one call asks
/// for: the reply a call needs grows with each, so the text it may carry
/// shrinks.
///
/// Refused when the window leaves the text one overlap or less: a piece of
/// it would read nothing new, and the same window refuses the same job on
/// every attempt.
pub fn derive_detection_budget(
    limits: &Limits,
    scaffold_tokens: usize,
    types_per_call: usize,
) -> Result<DetectionBudget, DeterministicJobError> {
    // Signed, since a scaffold can be more than the window, and wide enough for any product of two counts. A quotient
    // is rounded down, under 0 too.
    let context_tokens = i128::from(limits.wire.context_tokens);
    let max_output_tokens = i128::from(limits.wire.max_output_tokens);
    let scaffold_tokens = scaffold_tokens as i128;
    let available = context_tokens - scaffold_tokens;

    // One window for prompt and reply: a third of what the scaffold leaves is text, and the rest is reply. A reply
    // repeats each span of the text with its context, so it needs the larger share.
    let shared = (available.div_euclid(3), available - available.div_euclid(3));
    let (mut input_budget, mut output_budget) = if max_output_tokens >= context_tokens {
        shared
    } else {
        // A reply ceiling of its own.
        let beside = context_tokens - max_output_tokens - scaffold_tokens;
        // Where the ceiling nearly fills the window: the shared split, and not a text of nothing.
        if beside <= 0 {
            shared
        } else {
            (beside, max_output_tokens)
        }
    };

    // A call must end inside the bound on it. Half the bound, at the provider's rate: at the whole bound the slowest
    // honest reply would end exactly as the bound does, and at half it ends only a call twice as slow as the provider's
    // own worst. The text shrinks by the same factor, so the two keep their proportion.
    let rate = match limits.output_tokens_per_hour {
        Some(stated) => stated,
        None => ASSUMED_OUTPUT_TOKENS_PER_HOUR,
    };
    let duration_safe_output =
        i128::from(rate) * i128::from(INFERENCE_TIMEOUT_SECONDS / 2) / i128::from(SECONDS_PER_HOUR);
    if output_budget > duration_safe_output {
        let kept = duration_safe_output as f64 / output_budget as f64;
        input_budget = (input_budget as f64 * kept).floor() as i128;
        output_budget = duration_safe_output;
    }

    // The most text that leaves the whole reply room beside it. It is the one hard bound on the text there is, and so
    // the step's ceiling: the split above and the rule below are guesses at what a piece will demand, which the step
    // replaces with what pieces are measured to cost.
    let capacity_input = context_tokens - scaffold_tokens - output_budget;

    // The reply must have room to repeat every span of the text, for each family of span asked for: a piece over half
    // the reply is a call whose honest answer cannot fit.
    input_budget = input_budget.min(output_budget.div_euclid(2 * types_per_call as i128));

    if input_budget <= i128::from(OVERLAP_TOKENS) {
        return Err(DeterministicJobError::new(
            worker_messages_errors_window_too_small(
                &context_tokens.to_string(),
                &scaffold_tokens.to_string(),
                &input_budget.to_string(),
            ),
        ));
    }

    let tokens = |count: i128| {
        u64::try_from(count)
            .expect("a window that leaves a text room leaves counts over 0, and none over its own")
    };
    let size = tokens(input_budget);
    Ok(DetectionBudget {
        size,
        overlap: OVERLAP_TOKENS,
        bounds: SizingBounds {
            // Never above the opening size, which a cramped window can put below even the size floor.
            floor: size.min(SIZE_FLOOR_TOKENS),
            // Never below the opening size, which a cramped window can leave above what fits.
            ceiling: tokens(input_budget.max(capacity_input)),
            output_budget: tokens(output_budget),
        },
    })
}

/// Where a unit's walk stands once a piece is committed, and how it is
/// cutting: the two members of a unit's cursor a walk can state.
///
/// The tallies of a unit's cursor are whoever makes the annotations' to
/// count. A walk counts pieces and no annotations, and a zero it made up
/// would read as one it had counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkCursor {
    pub next: u64,
    pub size: u64,
}

/// One piece the walk hands out, with where it stands in the text. Each
/// position is an offset: it counts the text's code points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdaptiveChunk {
    pub piece: String,
    /// The size the piece was cut at, in tokens: what the unit's cursor
    /// records, for a resume to seed its next cut from.
    ///
    /// Not what a descent into the piece halves. The piece can be much
    /// shorter than the size it was cut at: the last piece of a text ends
    /// where the text does, and after the walk has grown the size every
    /// piece is cut at more than the one before. A descent halves the
    /// piece's own size.
    pub size: u64,
    /// Where the piece starts.
    pub at: u64,
    /// Where the next piece starts, or the length of the text after the
    /// last. The unit's cursor records it once the piece is committed.
    pub next: u64,
    /// The length of the text.
    pub total_chars: u64,
}

/// A walk over a text in pieces, each cut only after the one before has
/// answered.
///
/// Whoever asks about the pieces holds the walk's place: it takes the first
/// piece, asks about it, and takes the one after it by what it cost, until
/// there is none. So whatever it makes of a piece is done before the next is
/// cut, and a walk it leaves stands at the piece that failed.
///
/// `cancelled` is whether a cancellation has named the job the walk works
/// for: a held job's own (the SDK's `HeldJob::cancelled`). The walk reads it
/// before each cut, and cuts nothing once it is so. So a cancelled job stops
/// between pieces and never inside one, and a call to a model that is under
/// way is not ended. The walk then ends as it does at the end of the text:
/// its caller tells the two apart by reading `cancelled` itself.
#[derive(Debug, Clone, Copy)]
pub struct ChunkWalk<'a> {
    pub text: &'a str,
    pub budget: &'a DetectionBudget,
    pub cancelled: &'a watch::Receiver<bool>,
}

impl ChunkWalk<'_> {
    /// The first piece: at the start of the text, at the budget's opening
    /// size.
    ///
    /// `resume` is where an earlier attempt left the unit. The walk then
    /// begins at the cursor's `next`, one shrink step under the cursor's
    /// `size`. There is no piece where that is the end of the text.
    pub fn first(&self, resume: Option<&UnitCursor>) -> Option<AdaptiveChunk> {
        match resume {
            None => self.cut(0, self.budget.size),
            Some(cursor) => self.cut(cursor.next, resumed_size(cursor.size, &self.budget.bounds)),
        }
    }

    /// The piece after `last`, which cost `outcome`: at `last`'s `next`, at
    /// the size the step gives. There is none where `last` reached the end of
    /// the text.
    pub fn after(&self, last: &AdaptiveChunk, outcome: &CallOutcome) -> Option<AdaptiveChunk> {
        self.cut(
            last.next,
            next_chunk_size(outcome, last.size, &self.budget.bounds),
        )
    }

    fn cut(&self, at: u64, size: u64) -> Option<AdaptiveChunk> {
        let total_chars = Offsets::of(self.text).len() as u64;
        if at >= total_chars || *self.cancelled.borrow() {
            return None;
        }
        let chunking = Chunking::new(size, self.budget.overlap)
            .expect("a budget sizes no piece under its floor, which is at least 1");
        let cut = cut_chunk(self.text, at as usize, &chunking)
            .expect("a cut is made before the text's end");
        Some(AdaptiveChunk {
            piece: cut.piece,
            size,
            at,
            next: cut.next as u64,
            total_chars,
        })
    }
}

/// What a count of a piece came to, where one was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counted {
    /// How many mentions it reported.
    Mentions(u64),
    /// Nothing: the count failed, or was answered with none. The piece is
    /// accepted as it was read, unchecked.
    Nothing,
}

/// What one call about one piece answered.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkCallResult {
    /// The elements the model wrote, as parsed.
    pub items: Vec<Value>,
    /// What the provider counted, where it counted. It is never estimated.
    pub usage: Option<TokenUsage>,
    /// What a count of the same piece came to, where one was asked for.
    pub counted: Option<Counted>,
}

/// What a piece gave over however many calls its descent took, and what it
/// cost.
#[derive(Debug, Clone, PartialEq)]
pub struct SubdividedCall {
    /// Those of every piece that was accepted, in order.
    pub items: Vec<Value>,
    /// What the step sizes the next piece from: what the descent recovered
    /// the piece at, where a call failed for its size, and what the provider
    /// counted over the calls that answered.
    pub outcome: CallOutcome,
}

/// Ask about one piece of a walk, and ask again in smaller pieces when its
/// reply fails in a way a smaller piece can fix.
///
/// `call` asks the model about the piece it is given, and `overlap` is what
/// each smaller piece keeps of the one before. `kb` and `label` are what the
/// descent's calls are filed under in telemetry. A reply that answers is
/// accepted. Four failures are ones a smaller piece can fix: a reply that was
/// cut off, one unreadable for a reason the provider did not state, one
/// unreadable from a model that finished, and a call that ran out of time.
/// Any other is raised as it was.
///
/// For one of the four the piece is cut whole at half its own size, with the
/// same overlap, and each smaller piece is asked about in turn, one level
/// down. Its own size, and never the size it was cut at: a piece shorter than
/// that would otherwise be judged too small to cut before it had been cut. A
/// reply cut off, or unreadable for no stated reason, descends for as long as
/// the half size is over the size floor: what a piece demands halves with its
/// size. One that ran out of time, or was unreadable from a model that
/// finished, descends two levels at most, and only where the piece has a half
/// to cut it at: a quarter of the piece that still fails is not failing for
/// its size, and a piece of one token has no half.
///
/// A piece that does not descend is settled where it stands. A yield
/// collapse is accepted with what it found, and its verdict reported. Any
/// other cut-off reply is asked for once more, and that answer or failure
/// stands. Anything else is raised.
///
/// The descent tells its caller two things as it goes. `on_counted` is told
/// what the count of each piece came to as it is accepted: of an answer one
/// was asked of, and of a collapse that is kept. A piece that descends tells
/// none: its smaller pieces' counts stand in its place. `on_under_report` is
/// told the verdict of each collapse that is kept. Both are told at once, and
/// not when the descent ends, so what was accepted before a later piece
/// failed has still been told.
///
/// Once a call fails in one of the four ways, the outcome says what the
/// descent recovered the piece at: the smallest size a piece it cut was cut
/// at, among the pieces it accepted, or `Uncut` where the one piece it
/// accepted is the one it was handed. A piece is cut at half the size of the
/// one it was cut from, so a short piece where that one ends is cut at its
/// siblings' size, whatever its own length. The descent is not told the size
/// `chunk` was cut at: the step, which is, answers `Uncut`.
pub async fn call_chunk_subdividing<Answering>(
    kb: &KbDid,
    label: DetectionLabel,
    chunk: &str,
    overlap: u64,
    call: impl FnMut(String) -> Answering,
    mut on_under_report: impl FnMut(UnderReportedPiece),
    on_counted: impl FnMut(Counted),
) -> Result<SubdividedCall, CallError>
where
    Answering: Future<Output = Result<ChunkCallResult, CallError>>,
{
    let mut calls = Calls {
        kb,
        label,
        call,
        on_counted,
        answered: 0,
        counted_by_the_provider: 0,
        output_tokens: 0,
    };
    let mut items = Vec::new();
    let mut size_failed = false;
    let mut accepted_at: Vec<Option<u64>> = Vec::new();

    // The pieces still to ask about, the next one last: the smaller pieces of one that descends stand in its place, in
    // their order.
    let mut left = vec![Part {
        piece: chunk.to_owned(),
        depth: 0,
        cut_at: None,
    }];
    while let Some(part) = left.pop() {
        let failure = match calls.ask(&part, false).await {
            Ok(answered) => {
                items.extend(answered);
                accepted_at.push(part.cut_at);
                continue;
            }
            Err(failure) => failure,
        };
        let half = estimate_tokens(&part.piece) as u64 / 2;
        let descends = match smaller_fixes(&failure) {
            None => return Err(failure),
            // What a piece demands halves with its size, so this ends, and a text dense with spans goes as deep as it
            // needs.
            Some(Smaller::BySize) => half > SIZE_FLOOR_TOKENS,
            // A piece of one token has no half, and no chunking of size 0 can be made.
            Some(Smaller::ByDepth) => part.depth < MAX_SUBDIVISION_DEPTH && half > 0,
        };
        // The size was wrong, whether or not the descent recovers the piece: the next piece of the walk is cut at what
        // the descent recovers it at, and not at a size this one has paid to find too large.
        size_failed = true;

        if descends {
            said::subdividing(&part.piece, part.depth + 1, half, &failure);
            let halves =
                Chunking::new(half, overlap).expect("a piece descends where its half is over 0");
            left.extend(
                chunk_text(&part.piece, &halves)
                    .into_iter()
                    .rev()
                    .map(|piece| Part {
                        piece,
                        depth: part.depth + 1,
                        cut_at: Some(half),
                    }),
            );
            continue;
        }
        match failure {
            // Kept, and said: one piece does not discard its unit's work, and asking again gives the same collapse.
            CallError::YieldCollapse(collapse) => {
                said::collapse_kept(&part.piece, &collapse);
                on_under_report(collapse.verdict);
                (calls.on_counted)(Counted::Mentions(collapse.verdict.counted));
                items.extend(collapse.salvage);
            }
            // At the size floor an honest reply fits, so a cut-off one is a model repeating itself: once more, and no
            // more.
            failure if cut_off(&failure) => {
                said::asked_once_more(&part.piece, &failure);
                items.extend(calls.ask(&part, true).await?);
            }
            failure => return Err(failure),
        }
        accepted_at.push(part.cut_at);
    }

    let smallest_cut = accepted_at.into_iter().flatten().min();
    Ok(SubdividedCall {
        items,
        outcome: CallOutcome {
            recovered: size_failed.then_some(smallest_cut.map_or(Recovered::Uncut, Recovered::At)),
            output_tokens: calls.output_tokens(),
        },
    })
}

/// A piece of a descent: how many levels it is below the one the descent
/// was handed, and the size it was cut at, which that one has none of.
struct Part {
    piece: String,
    depth: u32,
    cut_at: Option<u64>,
}

/// The calls of one descent, and what they have cost.
struct Calls<'a, Call, OnCounted> {
    kb: &'a KbDid,
    label: DetectionLabel,
    call: Call,
    on_counted: OnCounted,
    answered: u64,
    counted_by_the_provider: u64,
    output_tokens: u64,
}

impl<Call, Answering, OnCounted> Calls<'_, Call, OnCounted>
where
    Call: FnMut(String) -> Answering,
    Answering: Future<Output = Result<ChunkCallResult, CallError>>,
    OnCounted: FnMut(Counted),
{
    /// Ask about `part`, and take what an answer says of its cost and its
    /// count. An answer is always accepted.
    ///
    /// The call is recorded however it ends, here where its depth and whether
    /// it is a second asking are known. One that failed still cost what it
    /// was sent and the time it took, and so did one its caller cancelled.
    async fn ask(&mut self, part: &Part, reroll: bool) -> Result<Vec<Value>, CallError> {
        let recorded = DetectionCall::begun(self.kb, self.label, part.depth, reroll);
        let answer = match (self.call)(part.piece.clone()).await {
            Ok(answer) => answer,
            Err(failure) => {
                recorded.failed(outcome_of(&failure));
                return Err(failure);
            }
        };
        recorded.answered(answer.items.len(), answer.usage);
        self.answered += 1;
        if let Some(usage) = answer.usage {
            self.counted_by_the_provider += 1;
            self.output_tokens += usage.output_tokens;
        }
        if let Some(counted) = answer.counted {
            (self.on_counted)(counted);
        }
        Ok(answer.items)
    }

    /// What the provider counted over the calls that answered, where at least
    /// one did and every one was counted.
    ///
    /// A sum that is missing a call under-counts, and under-counting argues
    /// for a larger piece: the one step that costs a cut-off reply to find was
    /// wrong.
    fn output_tokens(&self) -> Option<u64> {
        (self.answered > 0 && self.answered == self.counted_by_the_provider)
            .then_some(self.output_tokens)
    }
}

/// Whether a reply was cut off: read and found to be, or unreadable for
/// having been. A yield collapse is taken as one: the same text asked again
/// gives the same.
fn cut_off(failure: &CallError) -> bool {
    match failure {
        CallError::Deterministic(_) | CallError::YieldCollapse(_) => true,
        CallError::Inference(InferenceError::StructuredRead(unread)) => {
            unread.stop_reason == "max_tokens"
        }
        CallError::TimedOut(_) | CallError::Inference(_) => false,
    }
}

/// How far a failure a smaller piece can fix descends.
enum Smaller {
    /// For as long as a piece's half is over the size floor.
    BySize,
    /// Two levels.
    ByDepth,
}

/// Whether a smaller piece can fix a failure, and how far it descends.
fn smaller_fixes(failure: &CallError) -> Option<Smaller> {
    if cut_off(failure) {
        return Some(Smaller::BySize);
    }
    match failure {
        CallError::TimedOut(_) => Some(Smaller::ByDepth),
        CallError::Inference(InferenceError::StructuredRead(unread)) => {
            match unread.stop_reason.as_str() {
                // The provider did not say why the model stopped. It goes with size: it comes beside cut-off replies
                // that smaller pieces cure, and the same piece asked again gives the same reply. At the size floor it
                // is not asked for again, since nothing of it can be kept.
                "unknown" => Some(Smaller::BySize),
                // The model finished. A smaller piece can fix it where the text set the model off, which the same piece
                // asked again cannot; where the model answers the prompt wrongly everywhere, none does.
                "end_turn" => Some(Smaller::ByDepth),
                _ => None,
            }
        }
        _ => None,
    }
}

/// How a call that failed is filed: the kinds of failure ask for opposite
/// things, so the record tells them apart.
fn outcome_of(failure: &CallError) -> DetectionOutcome {
    match failure {
        CallError::YieldCollapse(_) => DetectionOutcome::Collapsed,
        failure if cut_off(failure) => DetectionOutcome::Truncated,
        CallError::TimedOut(_) => DetectionOutcome::Timeout,
        _ => DetectionOutcome::Error,
    }
}
