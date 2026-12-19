//! The step that sizes the next piece of a text from what the last one
//! cost.

/// What a descent recovered a piece at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovered {
    At(u64),
    Uncut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallOutcome {
    pub recovered: Option<Recovered>,
    pub output_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizingBounds {
    pub floor: u64,
    pub ceiling: u64,
    pub output_budget: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChunkSizingPolicy {
    pub grow_below: f64,
    pub shrink_above: f64,
    pub grow_factor: f64,
    pub shrink_factor: f64,
}

pub const CHUNK_SIZING_POLICY: ChunkSizingPolicy = ChunkSizingPolicy {
    grow_below: 0.0,
    shrink_above: 0.0,
    grow_factor: 0.0,
    shrink_factor: 0.0,
};

pub fn next_chunk_size(_outcome: &CallOutcome, current: u64, _bounds: &SizingBounds) -> u64 {
    current
}
