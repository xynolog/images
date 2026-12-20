//! What a Librarian reads from a model's reply: a text as it is, and from a
//! structured one the scores and the suggestions two of its prompts ask for.
//!
//! A provider holds a reply to the shape of a schema, and to nothing a
//! schema of this kind cannot say: that a number is whole, or from 0 to 1,
//! or the number of a candidate that was shown. So an element is read for
//! what it has, and one that is not what was asked for gives nothing and is
//! no error (Protocol's `specs/src/librarian/reply-cases.json`).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use serde_json::{Map, Value};
use xynolog::service_tables::librarian_answer_formats;
use xynolog_inference::client::{InferenceClient, StructuredResponse};
use xynolog_inference::error::InferenceError;

use crate::prompts::Prompt;

/// The most suggestions read from a reply.
const SUGGESTIONS: usize = 3;

/// The JSON Schema Protocol states for an element of the reply to `prompt`.
fn element_of(prompt: &str) -> Map<String, Value> {
    librarian_answer_formats()
        .expect("the SDK embeds Protocol's table of the Librarian's answer formats")
        .formats
        .into_iter()
        .find(|row| row.name == prompt)
        .and_then(|row| match row.element {
            Value::Object(schema) => Some(schema),
            _ => None,
        })
        .unwrap_or_else(|| panic!("Protocol's table states no schema for an element of {prompt}"))
}

/// One element of a reply to a score prompt: a candidate's number in the
/// prompt, and its score.
pub static SCORE_ELEMENT: LazyLock<Map<String, Value>> = LazyLock::new(|| element_of("score"));

/// One element of a reply to a reference-suggestions prompt: one suggestion.
pub static SUGGESTION_ELEMENT: LazyLock<Map<String, Value>> =
    LazyLock::new(|| element_of("reference-suggestions"));

/// Why a model gave no elements.
#[derive(Debug, Clone)]
pub enum Unanswered {
    Inference(InferenceError),
    /// The model stopped at its token limit before its array was whole. What
    /// it had written is lost, and is not read as fewer elements.
    CutOff {
        max_tokens: u64,
    },
}

impl fmt::Display for Unanswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unanswered::Inference(failure) => failure.fmt(f),
            Unanswered::CutOff { max_tokens } => write!(
                f,
                "the model stopped at its limit of {max_tokens} tokens before its reply was whole"
            ),
        }
    }
}

impl std::error::Error for Unanswered {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Unanswered::Inference(failure) => failure.source(),
            Unanswered::CutOff { .. } => None,
        }
    }
}

/// The text a model answers a prompt with.
pub async fn ask_for_text(
    model: &impl InferenceClient,
    prompt: &Prompt,
) -> Result<String, InferenceError> {
    let reply = model
        .generate_text(&prompt.text, prompt.max_tokens, prompt.temperature)
        .await?;
    Ok(reply.text)
}

/// Whether a model stopped at its token limit before its array was whole.
pub(crate) fn cut_off(reply: &StructuredResponse) -> bool {
    reply.stop_reason == "max_tokens"
}

/// The elements a model answers a prompt with, each held by its provider to
/// `element`.
pub async fn ask_for_elements(
    model: &impl InferenceClient,
    prompt: &Prompt,
    element: &Map<String, Value>,
) -> Result<Vec<Value>, Unanswered> {
    let reply = model
        .generate_structured(&prompt.text, prompt.max_tokens, prompt.temperature, element)
        .await
        .map_err(Unanswered::Inference)?;
    if cut_off(&reply) {
        return Err(Unanswered::CutOff {
            max_tokens: prompt.max_tokens,
        });
    }
    Ok(reply.items)
}

/// The number of a candidate an element names: a whole number from 1 to
/// `candidates`, written with a fraction of nothing or with none.
fn candidate_number(stated: &Value, candidates: usize) -> Option<usize> {
    let number = stated.as_f64()?;
    (1..=candidates).find(|candidate| *candidate as f64 == number)
}

/// The score a reply to a score prompt gives each candidate, by the
/// candidate's number in the prompt, which counts from 1 to `candidates`.
/// Where two elements score one candidate, the later is read. A candidate no
/// element scores is not in the answer.
pub fn read_scores(elements: &[Value], candidates: usize) -> BTreeMap<usize, f64> {
    elements
        .iter()
        .filter_map(|element| {
            let number = candidate_number(element.get("candidate")?, candidates)?;
            let score = element.get("score")?.as_f64()?;
            (0.0..=1.0).contains(&score).then_some((number, score))
        })
        .collect()
}

/// The suggestions a reply to a reference-suggestions prompt gives: its
/// first three that have anything in them, each without the white space at
/// its two ends. `None` where none is left.
pub fn read_suggestions(elements: &[Value]) -> Option<Vec<String>> {
    let said: Vec<String> = elements
        .iter()
        .filter_map(|element| element.get("suggestion")?.as_str())
        .map(str::trim)
        .filter(|suggestion| !suggestion.is_empty())
        .take(SUGGESTIONS)
        .map(str::to_owned)
        .collect();
    (!said.is_empty()).then_some(said)
}
