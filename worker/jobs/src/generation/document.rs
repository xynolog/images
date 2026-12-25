//! Asking a model for a document: one generation of text, and the document
//! read out of its answer.

use xynolog::service_texts::worker_messages_errors_over_window;
use xynolog::timing::GENERATION_STALL_ASSUMED_TOKENS_COUNT;
use xynolog::types::{GenerationJobParams, SupportedMediaType};
use xynolog_inference::client::InferenceClient;
use xynolog_text::estimate_tokens;

use super::prompt::{Repair, generation_prompt};
use crate::failure::{CallError, DeterministicJobError, WorkError};
use crate::inference_call::bounded_generate_text;
use crate::said;
use crate::work::AtWork;

/// The temperature a document is asked for at, where the job states none.
const DEFAULT_TEMPERATURE: f64 = 0.7;

/// What a model wrote.
pub(super) struct Written {
    /// The document, in the format asked for.
    pub(super) document: String,
    /// Whether the model was cut off at the length asked for: the document is
    /// then not whole.
    pub(super) truncated: bool,
}

/// How long a document `params` asks for, in tokens: the job's `maxTokens`, or
/// the length the spec assumes of a job that states none.
pub(crate) fn tokens_asked(params: &GenerationJobParams) -> u64 {
    params
        .max_tokens
        .unwrap_or(GENERATION_STALL_ASSUMED_TOKENS_COUNT as u64)
}

/// The temperature the document `params` asks for is written at: the job's, or
/// the one of a job that states none.
pub(crate) fn temperature_asked(params: &GenerationJobParams) -> f64 {
    params.temperature.unwrap_or(DEFAULT_TEMPERATURE)
}

/// The document `params` describes, as `at`'s model writes it in `written_as`.
///
/// The call is one generation of text, at the job's temperature or 0.7,
/// bounded as every call to a model is.
///
/// It is refused as deterministic, with nothing asked of the model, where the
/// provider's one window holds both prompt and answer and the prompt and the
/// length asked for are together over it: they fit on no attempt. A provider
/// with a ceiling of its own on an answer is asked whatever the two come to,
/// and refuses what it will not take.
pub(super) async fn written<Model: InferenceClient>(
    at: &AtWork<'_, Model>,
    params: &GenerationJobParams,
    written_as: SupportedMediaType,
    repair: Option<&Repair>,
) -> Result<Written, WorkError> {
    let max_tokens = tokens_asked(params);
    let temperature = temperature_asked(params);
    said::generating(params, written_as);
    let prompt = generation_prompt(params, written_as, repair)?;

    let limits = at.model.limits().await.map_err(CallError::from)?.wire;
    let prompt_tokens = estimate_tokens(&prompt) as u64;
    let shared = limits.max_output_tokens >= limits.context_tokens;
    if shared && prompt_tokens.saturating_add(max_tokens) > limits.context_tokens {
        return Err(WorkError::Refused(DeterministicJobError::new(
            worker_messages_errors_over_window(
                &prompt_tokens.to_string(),
                &max_tokens.to_string(),
                at.model.model_id(),
                &limits.context_tokens.to_string(),
            ),
        )));
    }

    said::asking(&prompt, temperature, max_tokens);
    let answer = bounded_generate_text(
        at.kb,
        at.model,
        &prompt,
        max_tokens,
        temperature,
        // There is nothing of a generation to measure until it is done, so it says nothing while it is awaited.
        || (),
    )
    .await?;
    said::answered(&answer);
    let document = document_of(&answer.text).to_owned();
    said::read_out(&document);
    Ok(Written {
        document,
        // Any other reason is a model that stopped of itself.
        truncated: answer.stop_reason == "max_tokens",
    })
}

/// The document in a model's answer: the answer less the white space at its
/// ends, and less a code fence around it.
fn document_of(answer: &str) -> &str {
    const FENCE: &str = "```";
    let answer = answer.trim();
    let Some(after) = answer.strip_prefix(FENCE) else {
        return answer;
    };
    let named = ["markdown", "md", "typst"]
        .iter()
        .any(|language| after.starts_with(language));
    let fenced = if named {
        // The line that names the language goes whole, where it ends.
        answer.split_once('\n').map_or(answer, |(_, after)| after)
    } else {
        after
    };
    fenced
        .rsplit_once(FENCE)
        .map_or(fenced, |(document, _)| document)
        .trim()
}
