//! The five kinds of mark job, each as a job of one unit over one long text:
//! what is said of every kind is tested of every one.

use serde_json::{Value, json};
use xynolog::types::{AssessingJobParams, CommentingJobParams, HighlightingJobParams, TagSchema};
use xynolog_worker_jobs::answer_formats::AnswerFormat;
use xynolog_worker_jobs::prompts::{
    assessment_prompt, comment_prompt, highlight_prompt, mention_prompt, tag_prompt,
};

use super::ran::textual;

/// A text of many pieces, each of whose sentences names a marker no other
/// does.
pub fn long_text() -> String {
    (1..=40)
        .map(|n| format!("Sentence {n} of the survey names marker {n:03} beside the river. "))
        .collect()
}

/// One kind of mark job, as these tests ask for it: with what the job
/// states, so that each is seen to reach the prompt.
pub struct Kind {
    /// What its calls and its anchors are counted under.
    pub label: &'static str,
    /// What a reply of its kind is called where one is refused.
    pub whose: &'static str,
    /// The name of its one unit.
    pub unit: &'static str,
    /// The job's parameters.
    pub params: fn() -> Value,
    /// The prompt around a piece.
    pub prompt: fn(&str) -> String,
    pub answers: AnswerFormat,
    /// An element that proposes those words, as the kind requires one.
    pub proposes: fn(&str) -> Value,
    /// The body of the annotation of those words, where it has one.
    pub body: fn(&str) -> Option<Value>,
}

fn highlighting() -> Value {
    json!({
        "motivation": "highlighting", "instructions": "Mark every marker.", "density": 2,
        "sourceLanguage": "de",
    })
}

fn commenting() -> Value {
    json!({
        "motivation": "commenting", "instructions": "Explain each marker.", "tone": "scholarly",
        "density": 4, "language": "fr", "sourceLanguage": "en",
    })
}

fn assessing() -> Value {
    json!({
        "motivation": "assessing", "instructions": "Judge each marker.", "tone": "critical",
        "density": 3, "language": "de", "sourceLanguage": "fr",
    })
}

fn schema() -> Value {
    json!({
        "id": "argument", "name": "Argument", "description": "The parts of an argument",
        "domain": "rhetoric",
        "tags": [
            { "name": "Claim", "description": "What is asserted", "examples": ["What is asserted?"] },
            { "name": "Evidence", "description": "What supports it", "examples": ["Why believe it?"] },
        ],
    })
}

fn tagging() -> Value {
    json!({
        "motivation": "tagging", "schemaId": "argument", "categories": ["Claim"],
        "schema": schema(), "language": "fr", "sourceLanguage": "en",
    })
}

fn linking() -> Value {
    json!({
        "motivation": "linking", "entityTypes": ["Marker"], "includeDescriptiveReferences": true,
        "language": "de", "sourceLanguage": "en",
    })
}

fn highlighting_params() -> HighlightingJobParams {
    serde_json::from_value(highlighting()).expect("a highlighting job's")
}

fn commenting_params() -> CommentingJobParams {
    serde_json::from_value(commenting()).expect("a commenting job's")
}

fn assessing_params() -> AssessingJobParams {
    serde_json::from_value(assessing()).expect("an assessing job's")
}

pub const HIGHLIGHT: Kind = Kind {
    label: "highlight",
    whose: "highlight detection",
    unit: "highlighting",
    params: highlighting,
    prompt: |piece| highlight_prompt(piece, &highlighting_params()),
    answers: AnswerFormat::Highlighting,
    proposes: |words| json!({ "exact": words }),
    body: |_| None,
};

pub const COMMENT: Kind = Kind {
    label: "comment",
    whose: "comment detection",
    unit: "commenting",
    params: commenting,
    prompt: |piece| comment_prompt(piece, &commenting_params()),
    answers: AnswerFormat::Commenting,
    proposes: |words| json!({ "exact": words, "comment": format!("Of {words}.") }),
    body: |words| {
        Some(json!([textual(
            &format!("Of {words}."),
            "commenting",
            Some("fr")
        )]))
    },
};

pub const ASSESSMENT: Kind = Kind {
    label: "assessment",
    whose: "assessment detection",
    unit: "assessing",
    params: assessing,
    prompt: |piece| assessment_prompt(piece, &assessing_params()),
    answers: AnswerFormat::Assessing,
    proposes: |words| json!({ "exact": words, "assessment": format!("Of {words}.") }),
    body: |words| Some(textual(&format!("Of {words}."), "assessing", Some("de"))),
};

pub const TAG: Kind = Kind {
    label: "tag",
    whose: "tag detection",
    unit: "Claim",
    params: tagging,
    prompt: |piece| {
        let schema: TagSchema = serde_json::from_value(schema()).expect("a schema");
        tag_prompt(piece, &schema, &schema.tags[0], Some("en"))
    },
    answers: AnswerFormat::Tagging,
    proposes: |words| json!({ "exact": words }),
    body: |_| {
        Some(json!([
            textual("Claim", "tagging", Some("fr")),
            textual("argument", "classifying", None),
        ]))
    },
};

pub const REFERENCE: Kind = Kind {
    label: "reference",
    whose: "Entity extraction",
    unit: "Marker",
    params: linking,
    prompt: |piece| mention_prompt(piece, &["Marker"], true, Some("en")),
    answers: AnswerFormat::Linking,
    proposes: |words| json!({ "exact": words, "entityType": "Marker", "prefix": "names " }),
    body: |_| Some(json!([textual("Marker", "tagging", Some("de"))])),
};

pub const KINDS: [Kind; 5] = [HIGHLIGHT, COMMENT, ASSESSMENT, TAG, REFERENCE];
