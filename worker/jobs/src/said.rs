//! The lines a job logs as it plans its pieces, each written here and
//! nowhere else. A failure is said with what caused it
//! (`xynolog_logging::chain`).

use serde_json::json;
use xynolog::text_offsets::Offsets;
use xynolog_logging::{chain, warn};
use xynolog_text::estimate_tokens;

use crate::failure::{CallError, YieldCollapseError};

/// A piece asked about again in smaller pieces, `depth` levels down, each cut
/// at `size` tokens.
pub(crate) fn subdividing(piece: &str, depth: u32, size: u64, failure: &CallError) {
    warn(
        "Chunk call failed at a size-shaped bound — subdividing and retrying smaller",
        json!({
            "depth": depth,
            "pieceChars": Offsets::of(piece).len(),
            "nextChunkSizeTokens": size,
            "error": chain(failure),
        }),
    );
}

/// A piece too small to cut whose reply was cut off.
pub(crate) fn asked_once_more(piece: &str, failure: &CallError) {
    warn(
        "Floor-size piece truncated — re-rolling once before giving up",
        json!({
            "pieceChars": Offsets::of(piece).len(),
            "pieceTokens": estimate_tokens(piece),
            "error": chain(failure),
        }),
    );
}

/// A piece too small to cut, kept though it under-reports.
pub(crate) fn collapse_kept(piece: &str, collapse: &YieldCollapseError) {
    warn(
        "Floor-size piece still flagged as collapsed — accepting its under-reported salvage and continuing",
        json!({
            "pieceChars": Offsets::of(piece).len(),
            "pieceTokens": estimate_tokens(piece),
            "salvaged": collapse.salvage.len(),
            "error": chain(collapse),
        }),
    );
}
