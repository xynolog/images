//! What a model's reply to a linking job is read as: the mentions of the
//! entity types asked for, and the count each reply's yield is checked
//! against.
//!
//! What is handed on is each mention as the model wrote it, not yet
//! anchored: where the text has it is settled by whoever makes the
//! annotations.
//!
//! A reply can read cleanly and still carry a fraction of the mentions its
//! piece holds, and nothing in the reply says so. So of a provider that asks
//! for it, each reply that was read is followed by a second, small call that
//! asks how many mentions the same piece holds. A reply that found under half
//! of that count is taken to have missed mentions, which only a smaller piece
//! can mend. Protocol's `specs/src/worker/parser-cases.json` holds the reading
//! and the count.

use serde_json::Value;
use xynolog::text_offsets::Offsets;
use xynolog::types::QuotedText;
use xynolog_inference::client::StructuredResponse;

use crate::chunk_plan::Counted;
use crate::failure::{CallError, UnderReportedPiece, YieldCollapseError};
use crate::parsers::quoted_of;
use crate::said;

/// How far under a count of the same piece a reply may fall and not be taken
/// to have missed mentions.
///
/// A reply that found fewer than one part in this many of what the count
/// reports is flagged. A model counts sometimes by entity and sometimes by
/// mention on the same text, and that honest spread has to fall inside the
/// band: at two, sound replies do and collapsed ones do not.
const YIELD_COLLAPSE_BAND: u64 = 2;

/// A mention of an entity type, as the model wrote it: the words it quoted,
/// with what it said stands beside them, and the type.
///
/// It is not anchored. Whether the text holds the words, and where, is for
/// `xynolog::annotations::reconcile` to say of `quoted`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub quoted: QuotedText,
    pub entity_type: String,
}

/// What a linking reply is read as: the mentions of a type asked for, and how
/// many were of another, which a job counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionsRead {
    pub mentions: Vec<Mention>,
    pub dropped: u64,
}

/// The mentions of `entity_types` a linking reply proposes.
///
/// An element that quotes no words, or whose `entityType` is not text, is no
/// mention and is passed over. A mention of a type nobody asked for is not
/// one of the type that was: it makes no annotation, and it is counted, where
/// passing it on would give it out as the type asked for.
pub fn read_mentions(elements: &[Value], entity_types: &[&str]) -> MentionsRead {
    let mut mentions = Vec::new();
    let mut dropped = 0;
    for element in elements {
        let entity_type = element.get("entityType").and_then(Value::as_str);
        let (Some(quoted), Some(entity_type)) = (quoted_of(element), entity_type) else {
            said::no_mention(element).write();
            continue;
        };
        if !entity_types.contains(&entity_type) {
            said::mention_of_another_type(&quoted.exact, entity_type).write();
            dropped += 1;
            continue;
        }
        mentions.push(Mention {
            quoted,
            entity_type: entity_type.to_owned(),
        });
    }
    MentionsRead { mentions, dropped }
}

/// The count a reply states: the `count` of its one element, a whole number
/// of 0 or more. `None` for any other reply.
///
/// A reply cut off is no count, though it reads as a whole array: an array
/// cut off part-way is still an array. A reply of no element, or of more than
/// one, does not say which is the count. A schema that is only advice to its
/// model can be answered otherwise.
fn count_of(response: &StructuredResponse) -> Option<u64> {
    match response.items.as_slice() {
        [element] if response.stop_reason != "max_tokens" => element.get("count")?.as_u64(),
        _ => None,
    }
}

/// Hold what a reply found of `piece`, `items`, to what `asked`, the count
/// asked of the same piece and the same types, ended in.
///
/// Answers the count, where the reply found half of it or more. Fails where
/// it found less: the reply is taken to have missed mentions, and what it did
/// find rides on the failure.
///
/// A count that failed, or that answers no count, checks nothing, and
/// `Counted::Nothing` says so: what was read stands. The count is a check on a
/// reading, and its own failure is not the reading's, but a reading left
/// unchecked is said.
pub fn held_to_count(
    asked: Result<StructuredResponse, CallError>,
    piece: &str,
    items: &[Value],
) -> Result<Counted, YieldCollapseError> {
    let piece_chars = Offsets::of(piece).len() as u64;
    let response = match asked {
        Ok(response) => response,
        Err(failure) => {
            said::count_failed(piece_chars, &failure).write();
            return Ok(Counted::Nothing);
        }
    };
    let Some(counted) = count_of(&response) else {
        said::no_count(piece_chars, &response).write();
        return Ok(Counted::Nothing);
    };
    let found = items.len() as u64;
    if found * YIELD_COLLAPSE_BAND < counted {
        return Err(YieldCollapseError::new(
            format!(
                "Extraction found {found} entities where a count call reports ~{counted} mentions \
                 (band ×{YIELD_COLLAPSE_BAND}) on a chunk of {piece_chars} code points — silent \
                 yield collapse: deterministic — a same-size retry returns the identical \
                 under-report."
            ),
            items.to_vec(),
            UnderReportedPiece {
                found,
                counted,
                piece_chars,
            },
        ));
    }
    Ok(Counted::Mentions(counted))
}
