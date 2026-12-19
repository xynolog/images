//! The lines a job logs as it plans its pieces, reads their replies and
//! resolves its citations, each written here and nowhere else. A failure is
//! said with what caused it (`xynolog_logging::chain`).

use serde_json::{Value, json};
use xynolog::text_offsets::Offsets;
use xynolog::types::{AnchorMethod, Motivation};
use xynolog_inference::client::StructuredResponse;
use xynolog_logging::{chain, debug, warn};
use xynolog_text::estimate_tokens;

use crate::citations::DroppedCitation;
use crate::failure::{CallError, YieldCollapseError};
use crate::telemetry::DetectionLabel;

/// How many of a reply's elements were proposals.
pub(crate) fn proposals_read(motivation: Motivation, proposals: usize, elements: usize) {
    debug(
        "Read the proposals of a reply",
        json!({"motivation": motivation.as_str(), "proposals": proposals, "elements": elements}),
    );
}

/// A proposal the text does not hold, by whose it was.
pub(crate) fn proposal_not_found(motivation: Motivation, category: Option<&str>, text: &str) {
    let mut facts = json!({"motivation": motivation.as_str(), "text": text});
    if let Some(category) = category {
        facts["category"] = json!(category);
    }
    warn("Proposal dropped — text not found in source", facts);
}

/// A span whose place may be the wrong one.
pub(crate) fn anchored_in_doubt(label: DetectionLabel, text: &str, method: AnchorMethod) {
    warn(
        "Annotation anchored via degraded method",
        json!({"label": label.as_str(), "text": text, "anchorMethod": method.as_str()}),
    );
}

/// An element of a linking reply that is no mention.
pub(crate) fn no_mention(element: &Value) {
    debug("Dropped malformed LLM entity", json!({"entity": element}));
}

/// A mention of a type that was not asked for.
pub(crate) fn mention_of_another_type(text: &str, entity_type: &str) {
    warn(
        "Mention dropped — not of an entity type that was asked for",
        json!({"text": text, "entityType": entity_type}),
    );
}

/// A count that failed, and so checked nothing.
pub(crate) fn count_failed(piece_chars: u64, failure: &CallError) {
    warn(
        "Count-verifier call failed — yield check skipped for this chunk",
        json!({"pieceChars": piece_chars, "error": chain(failure)}),
    );
}

/// A count's reply that answers no count, and so checked nothing.
pub(crate) fn no_count(piece_chars: u64, response: &StructuredResponse) {
    warn(
        "Count-verifier answer carried no count — yield check skipped for this chunk",
        json!({
            "pieceChars": piece_chars,
            "stopReason": response.stop_reason,
            "elements": response.items.len(),
        }),
    );
}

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

/// A citation that cites nothing, by why.
pub(crate) fn citation_dropped(dropped: &DroppedCitation) {
    match dropped {
        DroppedCitation::ResourceNotShown { resource } => warn(
            "Citation token references an id absent from the provided context — dropped",
            json!({"resourceId": resource}),
        ),
        DroppedCitation::AnnotationNotShown {
            resource,
            annotation,
        } => warn(
            "Citation token references an annotation absent from the provided context — dropped",
            json!({"resourceId": resource, "annotationId": annotation}),
        ),
        DroppedCitation::NotNamed { resource } => warn(
            "Citation token names a source the context gave no name but its id — dropped",
            json!({"resourceId": resource}),
        ),
    }
}
