//! The step that sizes the next piece of a text from what the last one
//! cost.
//!
//! A budget picks one opening size for every text from the provider's limits
//! alone. It cannot see the text, so it is sized for a dense one, and a
//! sparse text would pay for that in many small calls. The step moves the
//! size as the unit runs: a piece that left most of the output budget unused
//! grows the next, and one that came near the edge eases it off.
//!
//! It steers one number, how full of the output budget a piece came in.
//! Nothing but a measured under-use grows a piece: no statistic of the text,
//! and no guess at its density. A piece that is cut off or runs out of time
//! is asked again in smaller pieces by the descent, and the next piece is cut
//! at the size the descent found to fit: one overflow teaches the walk what a
//! dense stretch needs. Protocol's `specs/src/worker/chunk-plan-cases.json`
//! holds the rule, as its `step`.

/// What a descent recovered a piece at: the smallest size a piece it cut was
/// cut at, among those it accepted, or `Uncut` where it accepted the piece
/// it was handed, whose size it is not told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovered {
    At(u64),
    Uncut,
}

/// What one piece cost: all the step needs.
///
/// `recovered` is what the descent recovered the piece at, where a call on
/// it failed in a way a smaller piece can fix, and `None` where none did. It
/// answers the next piece's size whatever was counted.
///
/// `output_tokens` is what the provider counted over the piece's calls, and
/// `None` where any call went uncounted. `None` is not zero: a provider that
/// reports no usage would otherwise read as a piece that wrote nothing, and
/// every piece would grow to the ceiling on no evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallOutcome {
    pub recovered: Option<Recovered>,
    pub output_tokens: Option<u64>,
}

/// How far the step may move a piece's size, in tokens, and the output
/// budget a piece's use is measured against. They are worked out for one job
/// from its provider's limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizingBounds {
    pub floor: u64,
    pub ceiling: u64,
    pub output_budget: u64,
}

impl SizingBounds {
    fn held(&self, size: u64) -> u64 {
        size.min(self.ceiling).max(self.floor)
    }
}

/// How hard a piece's size chases the measured use of the output budget.
///
/// Under `grow_below` of the budget a piece left room, and the next grows by
/// `grow_factor`. Over `shrink_above` it came near the edge, and the next
/// shrinks by `shrink_factor`, which is also the step a resumed unit opens
/// under its cursor's size by. Each step is a product, so that a sparse text
/// reaches its ceiling in a few pieces and a wrong step costs one
/// correction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChunkSizingPolicy {
    pub grow_below: f64,
    pub shrink_above: f64,
    pub grow_factor: f64,
    pub shrink_factor: f64,
}

/// The one policy in effect. It is coarse on purpose: the descent forgives a
/// wrong step.
pub const CHUNK_SIZING_POLICY: ChunkSizingPolicy = ChunkSizingPolicy {
    grow_below: 0.5,
    shrink_above: 0.8,
    grow_factor: 1.5,
    shrink_factor: 0.7,
};

/// `size` times `factor`, taken in floating point and rounded down.
fn scaled(size: u64, factor: f64) -> u64 {
    (size as f64 * factor).floor() as u64
}

/// The size of the next piece, from the size `current` the last piece was
/// cut at and what it cost.
///
/// A piece that size-failed answers what its descent recovered it at: the
/// next piece is cut at that size, or at `current` where the descent
/// accepted the piece uncut. Otherwise, with nothing counted, or with no
/// output budget to measure a count against, the size holds. Otherwise the
/// share of the budget used decides: the next piece grows, shrinks or holds.
/// Whatever is answered is brought inside the bounds.
pub fn next_chunk_size(outcome: &CallOutcome, current: u64, bounds: &SizingBounds) -> u64 {
    let policy = CHUNK_SIZING_POLICY;
    let stepped = match (outcome.recovered, outcome.output_tokens) {
        (Some(Recovered::At(size)), _) => size,
        // The piece itself came back whole, at the size it was cut at.
        (Some(Recovered::Uncut), _) => current,
        (None, Some(output_tokens)) if bounds.output_budget > 0 => {
            let used = output_tokens as f64 / bounds.output_budget as f64;
            if used < policy.grow_below {
                scaled(current, policy.grow_factor)
            } else if used > policy.shrink_above {
                scaled(current, policy.shrink_factor)
            } else {
                current
            }
        }
        // Nothing measured moves nothing.
        (None, _) => current,
    };
    bounds.held(stepped)
}

/// The size a resumed unit opens at: one shrink step under the size its
/// cursor states, brought inside the bounds.
///
/// A rule of its own, and not the step's: the attempt that wrote the cursor
/// died and recovered nothing. The same size would cut the same piece and be
/// answered the same way, and the opening size would throw away what that
/// attempt learned.
pub(crate) fn resumed_size(cursor_size: u64, bounds: &SizingBounds) -> u64 {
    bounds.held(scaled(cursor_size, CHUNK_SIZING_POLICY.shrink_factor))
}
