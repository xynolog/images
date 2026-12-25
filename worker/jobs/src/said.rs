//! The lines a job logs as it asks its model, plans its pieces, reads their
//! replies, compiles what it generates and resolves its citations, each
//! written here and nowhere else. A failure is said with what caused it
//! (`xynolog_logging::chain`).
//!
//! Most are the rows Protocol states under `logged` in `worker/messages`,
//! which a reader of a Worker's output relies on. Each of those is built as a
//! value, at the level and in the message its row states, and is written by
//! `Line::write`. Its facts are the row's fields, each in the form the SDK's
//! text of it gives, and the facts the row carries beside them. The few no
//! row states are in words of the Worker's own, and are written here.

use serde_json::{Value, json};
use xynolog::service_texts::{
    worker_messages_logged_anchored_in_doubt_fields_anchor_method,
    worker_messages_logged_anchored_in_doubt_fields_label,
    worker_messages_logged_anchored_in_doubt_fields_text,
    worker_messages_logged_citation_annotation_unshown_fields_annotation_id,
    worker_messages_logged_citation_annotation_unshown_fields_resource_id,
    worker_messages_logged_citation_passage_unread_fields_annotation_id,
    worker_messages_logged_citation_passage_unread_fields_resource_id,
    worker_messages_logged_citation_repeated_fields_resource_id,
    worker_messages_logged_citation_unfound_fields_cited_resource_id,
    worker_messages_logged_citation_unfound_fields_job_id,
    worker_messages_logged_citation_unfound_fields_landed_page,
    worker_messages_logged_citation_unfound_fields_resource_id,
    worker_messages_logged_citation_unlanded_fields_cited_resource_id,
    worker_messages_logged_citation_unnamed_fields_resource_id,
    worker_messages_logged_citation_unshown_fields_resource_id,
    worker_messages_logged_citations_unmarked_fields_citations,
    worker_messages_logged_count_failed_fields_piece_chars,
    worker_messages_logged_count_unanswered_fields_elements,
    worker_messages_logged_count_unanswered_fields_piece_chars,
    worker_messages_logged_count_unanswered_fields_stop_reason,
    worker_messages_logged_extension_of_another_format_fields_expected_extension,
    worker_messages_logged_extension_of_another_format_fields_format,
    worker_messages_logged_extension_of_another_format_fields_job_id,
    worker_messages_logged_extension_of_another_format_fields_storage_uri,
    worker_messages_logged_extraction_answered_fields_at,
    worker_messages_logged_extraction_answered_fields_chunk_size_tokens,
    worker_messages_logged_extraction_answered_fields_items,
    worker_messages_logged_extraction_answered_fields_piece_chars,
    worker_messages_logged_extraction_answered_fields_total_chars,
    worker_messages_logged_extraction_asked_fields_ceiling_chunk_size_tokens,
    worker_messages_logged_extraction_asked_fields_chars,
    worker_messages_logged_extraction_asked_fields_entity_types,
    worker_messages_logged_extraction_asked_fields_opening_chunk_size_tokens,
    worker_messages_logged_extraction_asked_fields_output_budget,
    worker_messages_logged_generation_out_of_time_fields_bound_ms,
    worker_messages_logged_generation_out_of_time_fields_label,
    worker_messages_logged_generation_out_of_time_fields_model,
    worker_messages_logged_generation_out_of_time_fields_provider,
    worker_messages_logged_mention_of_another_type_fields_entity_type,
    worker_messages_logged_mention_of_another_type_fields_text,
    worker_messages_logged_mention_unfound_fields_entity_type,
    worker_messages_logged_mention_unfound_fields_text,
    worker_messages_logged_pdf_repaired_fields_attempt,
    worker_messages_logged_pdf_text_absent_fields_citations,
    worker_messages_logged_pdf_text_absent_fields_job_id,
    worker_messages_logged_pdf_text_absent_fields_resource_id,
    worker_messages_logged_piece_asked_again_fields_piece_chars,
    worker_messages_logged_piece_asked_again_fields_piece_tokens,
    worker_messages_logged_piece_halved_fields_depth,
    worker_messages_logged_piece_halved_fields_next_chunk_size_tokens,
    worker_messages_logged_piece_halved_fields_piece_chars,
    worker_messages_logged_piece_kept_fields_piece_chars,
    worker_messages_logged_piece_kept_fields_piece_tokens,
    worker_messages_logged_piece_kept_fields_salvaged,
    worker_messages_logged_proposal_unfound_fields_motivation,
    worker_messages_logged_proposal_unfound_fields_text,
    worker_messages_logged_proposals_read_fields_elements,
    worker_messages_logged_proposals_read_fields_motivation,
    worker_messages_logged_proposals_read_fields_proposals,
    worker_messages_logged_structure_unknown_fields_structure,
    worker_messages_logged_tag_unfound_fields_category,
    worker_messages_logged_tag_unfound_fields_motivation,
    worker_messages_logged_tag_unfound_fields_text,
    worker_messages_logged_task_unknown_fields_task,
};
use xynolog::text_offsets::Offsets;
use xynolog::timing::INFERENCE_TIMEOUT;
use xynolog::types::{
    AnchorMethod, AnnotationId, GenerationJobParams, JobId, Motivation, ResourceId,
    SupportedMediaType,
};
use xynolog_inference::client::{InferenceResponse, StructuredResponse};
use xynolog_inference::said::line;
use xynolog_logging::{Line, chain, debug};
use xynolog_text::estimate_tokens;

use crate::chunk_plan::{AdaptiveChunk, DetectionBudget};
use crate::citations::{DroppedCitation, GenerationCitation};
use crate::failure::{CallError, YieldCollapseError};
use crate::generation::PdfCitation;
use crate::telemetry::DetectionLabel;

/// How many of a reply's elements were proposals.
pub(crate) fn proposals_read(motivation: Motivation, proposals: usize, elements: usize) -> Line {
    line(
        "proposals-read",
        [
            (
                "motivation",
                json!(worker_messages_logged_proposals_read_fields_motivation(
                    motivation.as_str()
                )),
            ),
            (
                "proposals",
                json!(worker_messages_logged_proposals_read_fields_proposals(
                    &proposals.to_string()
                )),
            ),
            (
                "elements",
                json!(worker_messages_logged_proposals_read_fields_elements(
                    &elements.to_string()
                )),
            ),
        ],
    )
}

/// A highlight, a comment or an assessment the text does not hold.
pub(crate) fn proposal_not_found(motivation: Motivation, text: &str) -> Line {
    line(
        "proposal-unfound",
        [
            (
                "motivation",
                json!(worker_messages_logged_proposal_unfound_fields_motivation(
                    motivation.as_str()
                )),
            ),
            (
                "text",
                json!(worker_messages_logged_proposal_unfound_fields_text(text)),
            ),
        ],
    )
}

/// A tag of `category` the text does not hold.
pub(crate) fn tag_not_found(category: &str, text: &str) -> Line {
    line(
        "tag-unfound",
        [
            (
                "motivation",
                json!(worker_messages_logged_tag_unfound_fields_motivation()),
            ),
            (
                "category",
                json!(worker_messages_logged_tag_unfound_fields_category(category)),
            ),
            (
                "text",
                json!(worker_messages_logged_tag_unfound_fields_text(text)),
            ),
        ],
    )
}

/// A span whose place may be the wrong one.
pub(crate) fn anchored_in_doubt(label: DetectionLabel, text: &str, method: AnchorMethod) -> Line {
    line(
        "anchored-in-doubt",
        [
            (
                "label",
                json!(worker_messages_logged_anchored_in_doubt_fields_label(
                    label.as_str()
                )),
            ),
            (
                "text",
                json!(worker_messages_logged_anchored_in_doubt_fields_text(text)),
            ),
            (
                "anchorMethod",
                json!(
                    worker_messages_logged_anchored_in_doubt_fields_anchor_method(method.as_str())
                ),
            ),
        ],
    )
}

/// An element of a linking reply that is no mention.
pub(crate) fn no_mention(element: &Value) -> Line {
    line("mention-malformed", [("entity", json!(element))])
}

/// A mention of a type that was not asked for.
pub(crate) fn mention_of_another_type(text: &str, entity_type: &str) -> Line {
    line(
        "mention-of-another-type",
        [
            (
                "text",
                json!(worker_messages_logged_mention_of_another_type_fields_text(
                    text
                )),
            ),
            (
                "entityType",
                json!(
                    worker_messages_logged_mention_of_another_type_fields_entity_type(entity_type)
                ),
            ),
        ],
    )
}

/// A mention the text does not hold.
pub(crate) fn mention_not_found(text: &str, entity_type: &str) -> Line {
    line(
        "mention-unfound",
        [
            (
                "text",
                json!(worker_messages_logged_mention_unfound_fields_text(text)),
            ),
            (
                "entityType",
                json!(worker_messages_logged_mention_unfound_fields_entity_type(
                    entity_type
                )),
            ),
        ],
    )
}

/// The extraction of a linking job's entity type, as it begins: the size its
/// walk opens at, and how far a piece's cost may move it. How many pieces
/// there will be is not known until the walk reaches the end of the text.
pub(crate) fn extraction_begun(entity_type: &str, chars: usize, budget: &DetectionBudget) -> Line {
    line(
        "extraction-asked",
        [
            (
                "entityTypes",
                json!(worker_messages_logged_extraction_asked_fields_entity_types(
                    entity_type
                )),
            ),
            (
                "chars",
                json!(worker_messages_logged_extraction_asked_fields_chars(
                    &chars.to_string()
                )),
            ),
            (
                "openingChunkSizeTokens",
                json!(
                    worker_messages_logged_extraction_asked_fields_opening_chunk_size_tokens(
                        &budget.size.to_string()
                    )
                ),
            ),
            (
                "ceilingChunkSizeTokens",
                json!(
                    worker_messages_logged_extraction_asked_fields_ceiling_chunk_size_tokens(
                        &budget.bounds.ceiling.to_string()
                    )
                ),
            ),
            (
                "outputBudget",
                json!(
                    worker_messages_logged_extraction_asked_fields_output_budget(
                        &budget.bounds.output_budget.to_string()
                    )
                ),
            ),
        ],
    )
}

/// What one reply of an extraction carried, over `piece` of `chunk`.
pub(crate) fn extraction_answered(chunk: &AdaptiveChunk, piece: &str, items: usize) -> Line {
    line(
        "extraction-answered",
        [
            (
                "at",
                json!(worker_messages_logged_extraction_answered_fields_at(
                    &chunk.at.to_string()
                )),
            ),
            (
                "totalChars",
                json!(
                    worker_messages_logged_extraction_answered_fields_total_chars(
                        &chunk.total_chars.to_string()
                    )
                ),
            ),
            (
                "chunkSizeTokens",
                json!(
                    worker_messages_logged_extraction_answered_fields_chunk_size_tokens(
                        &chunk.size.to_string()
                    )
                ),
            ),
            (
                "pieceChars",
                json!(
                    worker_messages_logged_extraction_answered_fields_piece_chars(&length(piece))
                ),
            ),
            (
                "items",
                json!(worker_messages_logged_extraction_answered_fields_items(
                    &items.to_string()
                )),
            ),
        ],
    )
}

/// A count that failed, and so checked nothing.
pub(crate) fn count_failed(piece_chars: u64, failure: &CallError) -> Line {
    line(
        "count-failed",
        [
            (
                "pieceChars",
                json!(worker_messages_logged_count_failed_fields_piece_chars(
                    &piece_chars.to_string()
                )),
            ),
            ("error", json!(chain(failure))),
        ],
    )
}

/// A count's reply that answers no count, and so checked nothing.
pub(crate) fn no_count(piece_chars: u64, response: &StructuredResponse) -> Line {
    line(
        "count-unanswered",
        [
            (
                "pieceChars",
                json!(worker_messages_logged_count_unanswered_fields_piece_chars(
                    &piece_chars.to_string()
                )),
            ),
            (
                "stopReason",
                json!(worker_messages_logged_count_unanswered_fields_stop_reason(
                    &response.stop_reason
                )),
            ),
            (
                "elements",
                json!(worker_messages_logged_count_unanswered_fields_elements(
                    &response.items.len().to_string()
                )),
            ),
        ],
    )
}

/// A piece asked about again in smaller pieces, `depth` levels down, each cut
/// at `size` tokens.
pub(crate) fn subdividing(piece: &str, depth: u32, size: u64, failure: &CallError) -> Line {
    line(
        "piece-halved",
        [
            (
                "depth",
                json!(worker_messages_logged_piece_halved_fields_depth(
                    &depth.to_string()
                )),
            ),
            (
                "pieceChars",
                json!(worker_messages_logged_piece_halved_fields_piece_chars(
                    &length(piece)
                )),
            ),
            (
                "nextChunkSizeTokens",
                json!(
                    worker_messages_logged_piece_halved_fields_next_chunk_size_tokens(
                        &size.to_string()
                    )
                ),
            ),
            ("error", json!(chain(failure))),
        ],
    )
}

/// A piece too small to cut whose reply was cut off.
pub(crate) fn asked_once_more(piece: &str, failure: &CallError) -> Line {
    line(
        "piece-asked-again",
        [
            (
                "pieceChars",
                json!(worker_messages_logged_piece_asked_again_fields_piece_chars(
                    &length(piece)
                )),
            ),
            (
                "pieceTokens",
                json!(
                    worker_messages_logged_piece_asked_again_fields_piece_tokens(
                        &estimate_tokens(piece).to_string()
                    )
                ),
            ),
            ("error", json!(chain(failure))),
        ],
    )
}

/// A piece too small to cut, kept though it under-reports.
pub(crate) fn collapse_kept(piece: &str, collapse: &YieldCollapseError) -> Line {
    line(
        "piece-kept",
        [
            (
                "pieceChars",
                json!(worker_messages_logged_piece_kept_fields_piece_chars(
                    &length(piece)
                )),
            ),
            (
                "pieceTokens",
                json!(worker_messages_logged_piece_kept_fields_piece_tokens(
                    &estimate_tokens(piece).to_string()
                )),
            ),
            (
                "salvaged",
                json!(worker_messages_logged_piece_kept_fields_salvaged(
                    &collapse.salvage.len().to_string()
                )),
            ),
            ("error", json!(chain(collapse))),
        ],
    )
}

/// A citation that cites nothing, by why.
pub(crate) fn citation_dropped(dropped: &DroppedCitation) -> Line {
    match dropped {
        DroppedCitation::ResourceNotShown { resource } => line(
            "citation-unshown",
            [(
                "resourceId",
                json!(worker_messages_logged_citation_unshown_fields_resource_id(
                    resource
                )),
            )],
        ),
        DroppedCitation::AnnotationNotShown {
            resource,
            annotation,
        } => line(
            "citation-annotation-unshown",
            [
                (
                    "resourceId",
                    json!(
                        worker_messages_logged_citation_annotation_unshown_fields_resource_id(
                            resource
                        )
                    ),
                ),
                (
                    "annotationId",
                    json!(
                        worker_messages_logged_citation_annotation_unshown_fields_annotation_id(
                            annotation
                        )
                    ),
                ),
            ],
        ),
        DroppedCitation::NotNamed { resource } => line(
            "citation-unnamed",
            [(
                "resourceId",
                json!(worker_messages_logged_citation_unnamed_fields_resource_id(
                    resource
                )),
            )],
        ),
    }
}

/// A citation that is another of its document's over again.
pub(crate) fn citation_repeated(resource_id: &ResourceId) -> Line {
    line(
        "citation-repeated",
        [(
            "resourceId",
            json!(worker_messages_logged_citation_repeated_fields_resource_id(
                resource_id.as_str()
            )),
        )],
    )
}

/// A citation of an annotation that could not be read, which names the
/// annotation's resource and no passage of it.
pub(crate) fn passage_unread(
    resource_id: &ResourceId,
    annotation_id: &AnnotationId,
    reason: &str,
) -> Line {
    line(
        "citation-passage-unread",
        [
            (
                "resourceId",
                json!(
                    worker_messages_logged_citation_passage_unread_fields_resource_id(
                        resource_id.as_str()
                    )
                ),
            ),
            (
                "annotationId",
                json!(
                    worker_messages_logged_citation_passage_unread_fields_annotation_id(
                        annotation_id.as_str()
                    )
                ),
            ),
            ("reason", json!(reason)),
        ],
    )
}

/// A call to a model given up at its bound.
pub(crate) fn ended_at_the_bound(provider: &str, model: &str) -> Line {
    line(
        "generation-out-of-time",
        [
            (
                "provider",
                json!(worker_messages_logged_generation_out_of_time_fields_provider(provider)),
            ),
            (
                "model",
                json!(worker_messages_logged_generation_out_of_time_fields_model(
                    model
                )),
            ),
            (
                "label",
                json!(worker_messages_logged_generation_out_of_time_fields_label(
                    provider, model
                )),
            ),
            (
                "boundMs",
                json!(
                    worker_messages_logged_generation_out_of_time_fields_bound_ms(
                        &INFERENCE_TIMEOUT.as_millis().to_string()
                    )
                ),
            ),
        ],
    )
}

/// How long `text` is, in code points, in decimal digits.
fn length(text: &str) -> String {
    Offsets::of(text).len().to_string()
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
pub(crate) fn task_of_its_own(task: &str) -> Line {
    line(
        "task-unknown",
        [(
            "task",
            json!(worker_messages_logged_task_unknown_fields_task(task)),
        )],
    )
}

/// A structure that is none of the canonical three.
pub(crate) fn structure_of_its_own(structure: &str) -> Line {
    line(
        "structure-unknown",
        [(
            "structure",
            json!(worker_messages_logged_structure_unknown_fields_structure(
                structure
            )),
        )],
    )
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
pub(crate) fn repairing(attempt: usize, refused: &str) -> Line {
    line(
        "pdf-repaired",
        [
            (
                "attempt",
                json!(worker_messages_logged_pdf_repaired_fields_attempt(
                    &attempt.to_string()
                )),
            ),
            ("error", json!(beginning(refused, 500))),
        ],
    )
}

/// A source that compiles, and does not with the end of each of its
/// `citations` claims marked.
pub(crate) fn marks_refused(citations: usize, refused: &str) -> Line {
    line(
        "citations-unmarked",
        [
            (
                "citations",
                json!(worker_messages_logged_citations_unmarked_fields_citations(
                    &citations.to_string()
                )),
            ),
            ("error", json!(beginning(refused, 500))),
        ],
    )
}

/// A claim the compiler laid out and placed nowhere.
pub(crate) fn claim_not_landed(citation: &GenerationCitation) -> Line {
    line(
        "citation-unlanded",
        [
            (
                "citedResourceId",
                json!(
                    worker_messages_logged_citation_unlanded_fields_cited_resource_id(
                        citation.resource_id.as_str()
                    )
                ),
            ),
            ("exactPreview", json!(beginning(&citation.exact, 80))),
        ],
    )
}

/// A location whose extension is not the one its format is stored under.
pub(crate) fn location_of_another_format(
    job_id: &JobId,
    storage_uri: &str,
    format: &str,
    extension: &str,
) -> Line {
    line(
        "extension-of-another-format",
        [
            (
                "jobId",
                json!(
                    worker_messages_logged_extension_of_another_format_fields_job_id(
                        job_id.as_str()
                    )
                ),
            ),
            (
                "storageUri",
                json!(
                    worker_messages_logged_extension_of_another_format_fields_storage_uri(
                        storage_uri
                    )
                ),
            ),
            (
                "format",
                json!(worker_messages_logged_extension_of_another_format_fields_format(format)),
            ),
            (
                "expectedExtension",
                json!(
                    worker_messages_logged_extension_of_another_format_fields_expected_extension(
                        extension
                    )
                ),
            ),
        ],
    )
}

/// A PDF whose text is not to be had, which its `citations` citations needed.
pub(crate) fn no_text_to_cite_in(
    job_id: &JobId,
    resource_id: &ResourceId,
    citations: usize,
    reason: &str,
) -> Line {
    line(
        "pdf-text-absent",
        [
            (
                "jobId",
                json!(worker_messages_logged_pdf_text_absent_fields_job_id(
                    job_id.as_str()
                )),
            ),
            (
                "resourceId",
                json!(worker_messages_logged_pdf_text_absent_fields_resource_id(
                    resource_id.as_str()
                )),
            ),
            (
                "citations",
                json!(worker_messages_logged_pdf_text_absent_fields_citations(
                    &citations.to_string()
                )),
            ),
            ("reason", json!(reason)),
        ],
    )
}

/// A claim that is at no place of the PDF's text where it ended.
pub(crate) fn claim_not_found(
    job_id: &JobId,
    resource_id: &ResourceId,
    citation: &PdfCitation,
) -> Line {
    line(
        "citation-unfound",
        [
            (
                "jobId",
                json!(worker_messages_logged_citation_unfound_fields_job_id(
                    job_id.as_str()
                )),
            ),
            (
                "resourceId",
                json!(worker_messages_logged_citation_unfound_fields_resource_id(
                    resource_id.as_str()
                )),
            ),
            (
                "citedResourceId",
                json!(
                    worker_messages_logged_citation_unfound_fields_cited_resource_id(
                        citation.resource_id.as_str()
                    )
                ),
            ),
            (
                "landedPage",
                json!(worker_messages_logged_citation_unfound_fields_landed_page(
                    &citation.landed.page.to_string()
                )),
            ),
            ("exactPreview", json!(beginning(&citation.exact, 80))),
        ],
    )
}

#[cfg(test)]
mod tests;
