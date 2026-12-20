//! The lines a job logs as it asks its model, plans its pieces, reads their
//! replies, compiles what it generates and resolves its citations, each
//! written here and nowhere else. A failure is said with what caused it
//! (`xynolog_logging::chain`).

use serde_json::{Value, json};
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    AnchorMethod, GenerationJobParams, JobId, Motivation, ResourceId, SupportedMediaType,
};
use xynolog_inference::client::{InferenceResponse, StructuredResponse};
use xynolog_logging::{chain, debug, error, warn};
use xynolog_text::estimate_tokens;

use crate::chunk_plan::{AdaptiveChunk, DetectionBudget};
use crate::citations::{DroppedCitation, GenerationCitation};
use crate::failure::{CallError, YieldCollapseError};
use crate::generation::PdfCitation;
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

/// A mention the text does not hold.
pub(crate) fn mention_not_found(text: &str, entity_type: &str) {
    error(
        "Entity dropped — text not found in source",
        json!({"text": text, "entityType": entity_type}),
    );
}

/// The extraction of a linking job's entity type, as it begins: the size its
/// walk opens at, and how far a piece's cost may move it. How many pieces
/// there will be is not known until the walk reaches the end of the text.
pub(crate) fn extraction_begun(entity_type: &str, chars: usize, budget: &DetectionBudget) {
    debug(
        "Sending entity extraction request",
        json!({
            "entityTypes": entity_type,
            "chars": chars,
            "openingChunkSizeTokens": budget.size,
            "ceilingChunkSizeTokens": budget.bounds.ceiling,
            "outputBudget": budget.bounds.output_budget,
        }),
    );
}

/// What one reply of an extraction carried, over `piece` of `chunk`.
pub(crate) fn extraction_answered(chunk: &AdaptiveChunk, piece: &str, items: usize) {
    debug(
        "Got entity extraction response",
        json!({
            "at": chunk.at,
            "totalChars": chunk.total_chars,
            "chunkSizeTokens": chunk.size,
            "pieceChars": Offsets::of(piece).len(),
            "items": items,
        }),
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

/// A call to a model given up at its bound. Answers what the call is named
/// by: its provider and its model.
pub(crate) fn ended_at_the_bound(provider: &str, model: &str, bound_ms: u64) -> String {
    let label = format!("{provider}:{model}");
    warn(
        "Aborting in-flight inference call at the timeout bound",
        json!({"provider": provider, "model": model, "label": label, "boundMs": bound_ms}),
    );
    label
}

// ── a generation ────────────────────────────────────────────────────────

/// The first `count` code points of `text`: as much of it as a line carries.
fn beginning(text: &str, count: usize) -> String {
    text.chars().take(count).collect()
}

/// What a document is asked for by.
pub(crate) fn generating(params: &GenerationJobParams, written_as: SupportedMediaType) {
    debug(
        "Generating resource from topic",
        json!({
            "topicPreview": beginning(&params.title, 100),
            "entityTypes": params.entity_types,
            "hasUserPrompt": params.prompt.as_ref().is_some_and(|prompt| !prompt.is_empty()),
            "locale": params.language,
            "sourceLanguage": params.source_language,
            "temperature": params.temperature,
            "maxTokens": params.max_tokens,
            "outputMediaType": written_as.as_str(),
            "task": params.task,
            "structure": params.structure,
        }),
    );
}

/// A task that is none of the canonical three.
pub(crate) fn task_of_its_own(task: &str) {
    warn(
        "Unknown task — using it verbatim as the framing instruction",
        json!({"task": task}),
    );
}

/// A structure that is none of the canonical three.
pub(crate) fn structure_of_its_own(structure: &str) {
    warn(
        "Unknown structure — passing it through as freeform organization guidance",
        json!({"structure": structure}),
    );
}

/// A document's prompt, as it is sent.
pub(crate) fn asking(prompt: &str, temperature: f64, max_tokens: u64) {
    debug(
        "Sending prompt to inference",
        json!({
            "promptLength": Offsets::of(prompt).len(),
            "temperature": temperature,
            "maxTokens": max_tokens,
        }),
    );
}

/// What the model answered it with.
pub(crate) fn answered(answer: &InferenceResponse) {
    debug(
        "Got response from inference",
        json!({"responseLength": Offsets::of(&answer.text).len(), "stopReason": answer.stop_reason}),
    );
}

/// The document read out of that.
pub(crate) fn read_out(document: &str) {
    debug(
        "Parsed response",
        json!({"hasContent": !document.is_empty(), "contentLength": Offsets::of(document).len()}),
    );
}

/// A source the compiler refused, as the model is asked for its `attempt`th
/// repair.
pub(crate) fn repairing(attempt: usize, refused: &str) {
    warn(
        "Typst compile failed — feeding the error back for repair",
        json!({"attempt": attempt, "error": beginning(refused, 500)}),
    );
}

/// A source that compiles, and does not with the end of each of its
/// `citations` claims marked.
pub(crate) fn marks_refused(citations: usize, refused: &str) {
    warn(
        "PDF citations dropped — the source does not compile with each claim's end marked",
        json!({"citations": citations, "error": beginning(refused, 500)}),
    );
}

/// A claim the compiler laid out and placed nowhere.
pub(crate) fn claim_not_landed(citation: &GenerationCitation) {
    warn(
        "PDF citation dropped — the compiler gave no point on its page for where the claim ended",
        json!({
            "citedResourceId": citation.resource_id,
            "exactPreview": beginning(&citation.exact, 80),
        }),
    );
}

/// A location whose extension is not the one its format is stored under.
pub(crate) fn location_of_another_format(
    job_id: &JobId,
    storage_uri: &str,
    format: &str,
    extension: &str,
) {
    warn(
        "Storage URI extension does not match the generated format — writing it as requested",
        json!({
            "jobId": job_id,
            "storageUri": storage_uri,
            "format": format,
            "expectedExtension": extension,
        }),
    );
}

/// A PDF whose text is not to be had, which its `citations` citations needed.
pub(crate) fn no_text_to_cite_in(
    job_id: &JobId,
    resource_id: &ResourceId,
    citations: usize,
    reason: &str,
) {
    warn(
        "PDF citations dropped — the generated artifact's text is not to be had",
        json!({
            "jobId": job_id,
            "resourceId": resource_id,
            "citations": citations,
            "reason": reason,
        }),
    );
}

/// A claim that is at no place of the PDF's text where it ended.
pub(crate) fn claim_not_found(job_id: &JobId, resource_id: &ResourceId, citation: &PdfCitation) {
    warn(
        "PDF citation dropped — the claim is not in the rendered text where the compiler says it ended",
        json!({
            "jobId": job_id,
            "resourceId": resource_id,
            "citedResourceId": citation.resource_id,
            "exactPreview": beginning(&citation.exact, 80),
            "landedPage": citation.landed.page,
        }),
    );
}
