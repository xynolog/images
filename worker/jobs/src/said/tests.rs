//! Each line here that a row of `logged` in Protocol's `worker/messages`
//! states, against its row: its level, its message, each of its fields as the
//! row forms it, and the facts it carries beside them and no other.
//!
//! The tests of what a job does hold when a line is written.

use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use xynolog::service_tables::worker_messages;
use xynolog::types::{AnchorMethod, JobId, Motivation, ResourceId};
use xynolog_inference::client::StructuredResponse;
use xynolog_logging::Line;
use xynolog_logging::testing::line_of;
use xynolog_worker_typst::Landed;

use super::*;
use crate::chunk_size::SizingBounds;
use crate::failure::{DeterministicJobError, UnderReportedPiece};

/// The rows that are the Worker's binary's to say (`worker/src/said.rs`).
const THE_BINARY_S: [&str; 6] = [
    "refused",
    "trouble",
    "claim-declined",
    "cancel-requested",
    "job-failed",
    "failure-unsent",
];

/// The rows of a model asked something, which are `xynolog-inference`'s to
/// say, or the driver's of the provider a row is of, written yet or not.
const THE_INFERENCE_CRATES: [&str; 25] = [
    "ollama-asked",
    "ollama-thinking",
    "ollama-empty",
    "ollama-answered",
    "asked",
    "asked-structured",
    "answered",
    "answered-structured",
    "anthropic-empty",
    "google-empty",
    "openai-empty",
    "together-empty",
    "together-thinking",
    "together-window",
    "generation-refused",
    "generation-unanswered",
    "generation-failed",
    "not-an-object",
    "several",
    "withheld",
    "unreadable",
    "limits-unlearned",
    "limits-late",
    "limits-missed",
    "limits-unsent",
];

/// Four code points, five UTF-16 code units and seven bytes.
const PIECE: &str = "\u{1f600}abc";

/// `line` as a map, as `line_of` gives what a row states.
fn read(line: Line) -> Map<String, Value> {
    let mut read = Map::new();
    read.insert("level".to_owned(), json!(line.level.as_str()));
    read.insert("message".to_owned(), json!(line.message));
    read.extend(line.fields);
    read
}

#[test]
fn each_line_a_row_states_is_said_as_the_row_states_it_and_every_row_is_someone_s_to_say() {
    let rows = worker_messages()
        .expect("the SDK holds the table of what a Worker says")
        .logged;
    let mut said = BTreeSet::new();
    let mut held = |name: &'static str, line: Line, facts: &[(&str, &str)], carried: Value| {
        let row = rows
            .iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("the table has no {name} row"));
        let Value::Object(carried) = carried else {
            panic!("what a line carries is an object")
        };
        assert_eq!(read(line), line_of(row, facts, carried), "{name}");
        assert!(said.insert(name), "{name} is held once");
    };
    let none = || json!({});
    let failure = CallError::Deterministic(DeterministicJobError::new("it failed".to_owned()));
    let failed = || json!({ "error": "it failed" });

    held(
        "proposals-read",
        proposals_read(Motivation::Commenting, 2, 3),
        &[
            ("motivation", "commenting"),
            ("proposals", "2"),
            ("elements", "3"),
        ],
        none(),
    );
    held(
        "proposal-unfound",
        proposal_not_found(Motivation::Highlighting, "quoted"),
        &[("motivation", "highlighting"), ("exact", "quoted")],
        none(),
    );
    held(
        "tag-unfound",
        tag_not_found("Claim", "quoted"),
        &[("category", "Claim"), ("exact", "quoted")],
        none(),
    );
    held(
        "anchored-in-doubt",
        anchored_in_doubt(DetectionLabel::Tag, "quoted", AnchorMethod::FuzzyMatch),
        &[
            ("label", "tag"),
            ("exact", "quoted"),
            ("anchorMethod", "fuzzy-match"),
        ],
        none(),
    );
    held(
        "mention-malformed",
        no_mention(&json!(["no", "mention"])),
        &[],
        json!({ "entity": ["no", "mention"] }),
    );
    let mention = [("exact", "Ada"), ("entityType", "Person")];
    held(
        "mention-of-another-type",
        mention_of_another_type("Ada", "Person"),
        &mention,
        none(),
    );
    held(
        "mention-unfound",
        mention_not_found("Ada", "Person"),
        &mention,
        none(),
    );

    let budget = DetectionBudget {
        size: 11,
        overlap: 12,
        bounds: SizingBounds {
            floor: 13,
            ceiling: 14,
            output_budget: 15,
        },
    };
    held(
        "extraction-asked",
        extraction_begun("Person", 10, &budget),
        &[
            ("entityType", "Person"),
            ("textLength", "10"),
            ("size", "11"),
            ("ceiling", "14"),
            ("output", "15"),
        ],
        none(),
    );
    let chunk = AdaptiveChunk {
        piece: "the piece it was cut as".to_owned(),
        size: 21,
        at: 22,
        next: 23,
        total_chars: 24,
    };
    held(
        "extraction-answered",
        extraction_answered(&chunk, PIECE, 25),
        &[
            ("at", "22"),
            ("textLength", "24"),
            ("size", "21"),
            ("pieceChars", "4"),
            ("items", "25"),
        ],
        none(),
    );
    held(
        "count-failed",
        count_failed(31, &failure),
        &[("pieceChars", "31")],
        failed(),
    );
    let response = StructuredResponse {
        items: vec![json!({}), json!({})],
        stop_reason: "max_tokens".to_owned(),
        usage: None,
    };
    held(
        "count-unanswered",
        no_count(32, &response),
        &[
            ("pieceChars", "32"),
            ("stopReason", "max_tokens"),
            ("elements", "2"),
        ],
        none(),
    );
    held(
        "piece-halved",
        subdividing(PIECE, 2, 41, &failure),
        &[("depth", "2"), ("pieceChars", "4"), ("size", "41")],
        failed(),
    );
    let tokens = estimate_tokens(PIECE).to_string();
    assert_ne!(tokens, "4", "its length and its tokens are told apart");
    held(
        "piece-asked-again",
        asked_once_more(PIECE, &failure),
        &[("pieceChars", "4"), ("pieceTokens", &tokens)],
        failed(),
    );
    let collapse = YieldCollapseError::new(
        "it failed".to_owned(),
        vec![Value::Null; 5],
        UnderReportedPiece {
            found: 5,
            counted: 50,
            piece_chars: 4,
        },
    );
    held(
        "piece-kept",
        collapse_kept(PIECE, &collapse),
        &[
            ("pieceChars", "4"),
            ("pieceTokens", &tokens),
            ("mentions", "5"),
        ],
        failed(),
    );

    let (resource, annotation) = ("res-1".to_owned(), "ann-1".to_owned());
    held(
        "citation-unshown",
        citation_dropped(&DroppedCitation::ResourceNotShown {
            resource: resource.clone(),
        }),
        &[("resourceId", "res-1")],
        none(),
    );
    held(
        "citation-annotation-unshown",
        citation_dropped(&DroppedCitation::AnnotationNotShown {
            resource: resource.clone(),
            annotation,
        }),
        &[("resourceId", "res-1"), ("annotationId", "ann-1")],
        none(),
    );
    held(
        "citation-unnamed",
        citation_dropped(&DroppedCitation::NotNamed { resource }),
        &[("resourceId", "res-1")],
        none(),
    );
    let cited = ResourceId::new("res-1").expect("a resource's id");
    held(
        "citation-repeated",
        citation_repeated(&cited),
        &[("resourceId", "res-1")],
        none(),
    );
    let unread = AnnotationId::new("ann-1").expect("an annotation's id");
    held(
        "citation-passage-unread",
        passage_unread(&cited, &unread, "Annotation not found"),
        &[("resourceId", "res-1"), ("annotationId", "ann-1")],
        json!({ "reason": "Annotation not found" }),
    );
    held(
        "generation-out-of-time",
        ended_at_the_bound("ollama", "llama3"),
        &[
            ("provider", "ollama"),
            ("model", "llama3"),
            ("boundMs", "600000"),
        ],
        none(),
    );

    held(
        "task-unknown",
        task_of_its_own("Write a limerick."),
        &[("task", "Write a limerick.")],
        none(),
    );
    held(
        "structure-unknown",
        structure_of_its_own("three stanzas"),
        &[("structure", "three stanzas")],
        none(),
    );
    let refused = "é".repeat(501);
    let refusal = || json!({ "error": "é".repeat(500) });
    held(
        "pdf-repaired",
        repairing(1, &refused),
        &[("attempt", "1")],
        refusal(),
    );
    held(
        "citations-unmarked",
        marks_refused(3, &refused),
        &[("citations", "3")],
        refusal(),
    );
    let id = |id: &str| ResourceId::new(id).expect("a resource's id");
    let claim = "é".repeat(81);
    let preview = || json!({ "exactPreview": "é".repeat(80) });
    let unlanded = GenerationCitation {
        resource_id: id("cited-1"),
        annotation_id: None,
        start: 0,
        end: 81,
        exact: claim.clone(),
    };
    held(
        "citation-unlanded",
        claim_not_landed(&unlanded),
        &[("citedResourceId", "cited-1")],
        preview(),
    );
    let (job, made) = (JobId::new("job-1").expect("a job's id"), id("made-1"));
    held(
        "pdf-text-absent",
        no_text_to_cite_in(&job, &made, 3, "not-yet-derived"),
        &[
            ("jobId", "job-1"),
            ("resourceId", "made-1"),
            ("citations", "3"),
        ],
        json!({ "reason": "not-yet-derived" }),
    );
    let unfound = PdfCitation {
        resource_id: id("cited-1"),
        annotation_id: None,
        exact: claim,
        landed: Landed {
            page: 7,
            x: 1.0,
            y: 2.0,
        },
    };
    held(
        "citation-unfound",
        claim_not_found(&job, &made, &unfound),
        &[
            ("jobId", "job-1"),
            ("resourceId", "made-1"),
            ("citedResourceId", "cited-1"),
            ("landedPage", "7"),
        ],
        preview(),
    );
    held(
        "extension-of-another-format",
        location_of_another_format(&job, "file://out.txt", "text/markdown", ".md"),
        &[
            ("jobId", "job-1"),
            ("storageUri", "file://out.txt"),
            ("mediaType", "text/markdown"),
            ("extension", ".md"),
        ],
        none(),
    );

    // A row the table gains fails here until it is said here or is another's to say.
    let every: BTreeSet<&str> = rows.iter().map(|row| row.name.as_str()).collect();
    let elsewhere = THE_BINARY_S.into_iter().chain(THE_INFERENCE_CRATES);
    for name in elsewhere {
        assert!(said.insert(name), "{name} is said here, and is no other's");
    }
    assert_eq!(said, every);
}
