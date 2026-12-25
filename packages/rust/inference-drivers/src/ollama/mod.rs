//! The Ollama driver: a model served by an Ollama, asked over its HTTP API
//! as Protocol's `WORKER-SERVICE.md` states each request.
//!
//! Its limits are the model's one window, which `/api/show` states (M2). A
//! generation is one `/api/generate`, answered whole (D1), with the window
//! it is to be read in stated and sized to it (D3). Neither request is asked
//! again: a failure goes to the caller, which decides whether to ask again.

mod said;

use std::error::Error;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::{Map, Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_not_an_object,
    worker_messages_errors_generation_unanswered, worker_messages_errors_limits_refused,
    worker_messages_errors_limits_unanswered, worker_messages_errors_limits_unstated,
    worker_messages_errors_refused, worker_messages_said_limits_from_ollama,
};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{
    InferenceError, LimitsUnstatedError, OverWindowError, ProviderStatusError,
    ProviderUnansweredError, StructuredReadError,
};
use xynolog_inference::estimate::estimate_that_fits;
use xynolog_inference::once::Once;
use xynolog_inference::said::{
    generation_refused, generation_unanswered, not_an_object, unreadable,
};
use xynolog_inference::structured::read_array;
use xynolog_inference::telemetry::{Generation, Outcome};
use xynolog_inference::tokens::Counts;

use crate::keys::keys;
use crate::requests::{self, Connections, Timeouts};

/// The request for a model's limits. An Ollama answers it from what it holds
/// of the model, without running it.
const DISCOVERY: Timeouts = Timeouts {
    reach: Duration::from_secs(10),
    read: Some(Duration::from_secs(300)),
};

/// A generation. An Ollama sends nothing, not a header, until the whole
/// answer is made, so any bound on reading it would be a ceiling on a
/// generation's length that no caller chose, reported as a failure of the
/// network. Its one bound is its caller, which ends it by dropping it.
const GENERATION: Timeouts = Timeouts {
    reach: Duration::from_secs(10),
    read: None,
};

/// What is added to the estimate of the prompt where the window is sized:
/// one token for every five estimated, since the estimate's error grows with
/// the prompt, and an allowance for the model's chat template. A window too
/// small clips what was sent and says nothing, and one too large only costs
/// memory.
const ESTIMATED_TO_A_SLACK_TOKEN: u64 = 5;
const TEMPLATE_ALLOWANCE: u64 = 64;

const PROVIDER: InferenceProvider = InferenceProvider::Ollama;

/// Why the model stopped, where its provider does not say.
const UNKNOWN: &str = "unknown";

/// A model served by an Ollama.
pub struct OllamaInferenceClient {
    model: String,
    base_url: String,
    discovery: Client,
    generation: Client,
    limits: Once<Limits>,
}

impl OllamaInferenceClient {
    /// The model `model`, served by the Ollama at `base_url`.
    ///
    /// Fails where no client can be made to send its requests with, as
    /// `requests::client` says.
    pub fn new(
        model: &str,
        base_url: &str,
    ) -> Result<OllamaInferenceClient, Box<dyn Error + Send + Sync>> {
        // Neither request is asked again, so neither is sent on a connection that may have died since the last.
        Ok(OllamaInferenceClient {
            model: model.to_owned(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            discovery: requests::client(DISCOVERY, Connections::Closed)?,
            generation: requests::client(GENERATION, Connections::Closed)?,
            limits: Once::default(),
        })
    }

    /// What `read` reads of the model's answer to `prompt`: an array of
    /// `element`s where one is stated, and a text where none is.
    async fn generate<T>(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element: Option<&Map<String, Value>>,
        read: impl FnOnce(InferenceResponse) -> Result<T, StructuredReadError>,
    ) -> Result<T, InferenceError> {
        let model = &self.model;
        let window = self.limits().await?.wire.context_tokens;
        let prompt_tokens = estimate_that_fits(prompt, max_tokens, window)
            .map_err(|over| OverWindowError::new(model, over))?;
        let slack = prompt_tokens.div_ceil(ESTIMATED_TO_A_SLACK_TOKEN) + TEMPLATE_ALLOWANCE;
        let mut asked = json!({
            "model": model,
            "prompt": prompt,
            "stream": false,
            // A model served from Ollama's cloud may reason before it answers all the same, which is logged.
            "think": false,
            "options": {
                "num_predict": max_tokens,
                // Stated with every request: with none an Ollama takes the model's default window, clips a prompt
                // beyond it, and says nothing.
                "num_ctx": (prompt_tokens + max_tokens).saturating_add(slack).min(window),
                "temperature": temperature,
            },
        });
        if let Some(element) = element {
            // The whole schema, not the word `json`: under that a model may answer an object that holds the array.
            asked["format"] = json!({"type": "array", "items": element});
        }

        said::asked(model, prompt, max_tokens, temperature, element.is_some()).write();
        let called = &keys(PROVIDER).called;
        let generation = Generation::begun(PROVIDER, model);
        let url = format!("{}/api/generate", self.base_url);
        let (status, answer) = posted(&self.generation, &url, &asked)
            .await
            .map_err(|ended| {
                let unanswered = worker_messages_errors_generation_unanswered(model, called);
                let failure = ProviderUnansweredError::new(unanswered, ended);
                generation_unanswered(PROVIDER, model, &failure).write();
                failure
            })?;
        if !status.is_success() {
            let message = requests::refused_in(&answer);
            generation_refused(PROVIDER, model, status.as_str(), &message).write();
            let refusal = worker_messages_errors_refused(called, status.as_str(), &message);
            return Err(ProviderStatusError::new(refusal, status.as_u16()).into());
        }
        let answer = serde_json::from_slice(&answer)
            .map(Value::Object)
            .map_err(|unread| {
                not_an_object(PROVIDER, model).write();
                let detail = worker_messages_details_not_an_object();
                StructuredReadError::caused_by(&detail, UNKNOWN, unread)
            })?;

        let counts = Counts::read(Some(&answer), "prompt_eval_count", "eval_count");
        let stop_reason = stop_reason(&answer);
        let thinking_chars = stated(&answer, "thinking").map(|thinking| thinking.chars().count());
        if let Some(thinking_chars) = thinking_chars {
            said::thinking(model, thinking_chars).write();
        }
        let Some(text) = stated(&answer, "response") else {
            // The tokens were spent, though there is nothing to show for them.
            generation.ended(Outcome::Error, counts);
            said::empty(model, stop_reason, thinking_chars).write();
            let detail = worker_messages_details_empty();
            return Err(StructuredReadError::new(&detail, stop_reason).into());
        };
        said::answered(model, text, stop_reason).write();
        let read = read(InferenceResponse {
            text: text.to_owned(),
            stop_reason: stop_reason.to_owned(),
            usage: counts.usage(),
        });
        generation.ended(Outcome::of(&read), counts);
        Ok(read?)
    }
}

impl InferenceClient for OllamaInferenceClient {
    fn provider(&self) -> InferenceProvider {
        PROVIDER
    }

    fn model_id(&self) -> &str {
        &self.model
    }

    /// One: how fast one local model generates is its hardware's, so calls
    /// made at once queue, or split it, and are no faster together.
    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        true
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        self.limits
            .get(|| {
                let client = self.discovery.clone();
                learned(
                    client,
                    format!("{}/api/show", self.base_url),
                    self.model.clone(),
                )
            })
            .await
    }

    // An Ollama is sent a schema whatever model it serves, and refuses none.
    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Ok(())
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        self.generate(prompt, max_tokens, temperature, None, Ok)
            .await
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let element = Some(element_schema);
        self.generate(prompt, max_tokens, temperature, element, |answer| {
            // A model served locally is held to the schema. One served from Ollama's cloud takes it as advice.
            let items = read_array(&answer.text, &answer.stop_reason)
                .inspect_err(|unread| unreadable(&self.model, &answer.text, unread).write())?;
            Ok(StructuredResponse {
                items,
                stop_reason: answer.stop_reason,
                usage: answer.usage,
            })
        })
        .await
    }
}

/// `body` posted to `url`: the status it was answered with, and the whole of
/// the answer.
async fn posted(
    client: &Client,
    url: &str,
    body: &Value,
) -> Result<(StatusCode, Vec<u8>), reqwest::Error> {
    let answer = client.post(url).json(body).send().await?;
    let status = answer.status();
    Ok((status, answer.bytes().await?.into()))
}

/// The limits of `model`, as the `/api/show` at `url` states them.
async fn learned(client: Client, url: String, model: String) -> Result<Limits, InferenceError> {
    let source = worker_messages_said_limits_from_ollama();
    let (status, answer) = posted(&client, &url, &json!({"model": model}))
        .await
        .map_err(|ended| {
            let unanswered = worker_messages_errors_limits_unanswered(&model, &source);
            ProviderUnansweredError::new(unanswered, ended)
        })?;
    if !status.is_success() {
        let message = requests::refused_in(&answer);
        let refusal =
            worker_messages_errors_limits_refused(&model, &source, status.as_str(), &message);
        return Err(ProviderStatusError::new(refusal, status.as_u16()).into());
    }
    let context_tokens = context_length(&answer).ok_or_else(|| {
        LimitsUnstatedError::new(worker_messages_errors_limits_unstated(&model, &source))
    })?;
    Ok(Limits {
        wire: InferenceLimits {
            context_tokens,
            // What goes in and what comes out draw on the one window, and nothing else bounds what comes out.
            max_output_tokens: context_tokens,
            accepts_temperature: Some(true),
        },
        output_tokens_per_hour: None,
    })
}

/// The context length an answer of `/api/show` states, or `None` where it
/// states none: the `model_info` member of the model's own architecture,
/// and, where that states none, any other that does.
fn context_length(answer: &[u8]) -> Option<u64> {
    const MEMBER: &str = ".context_length";
    let answer: Value = serde_json::from_slice(answer).ok()?;
    let model_info = answer.get("model_info")?.as_object()?;
    let length = |stated: &Value| stated.as_u64().filter(|length| *length > 0);
    model_info
        .get("general.architecture")
        .and_then(Value::as_str)
        .and_then(|architecture| model_info.get(&format!("{architecture}{MEMBER}")))
        .and_then(length)
        .or_else(|| {
            model_info
                .iter()
                .filter(|(name, _)| name.ends_with(MEMBER))
                .find_map(|(_, stated)| length(stated))
        })
}

/// Why the model stopped, in the client's words.
fn stop_reason(answer: &Value) -> &str {
    match stated(answer, "done_reason") {
        Some("stop") => "end_turn",
        Some("length") => "max_tokens",
        Some(other) => other,
        None => UNKNOWN,
    }
}

/// The text `answer` states as its `member`, or `None` where it states none
/// or an empty one.
fn stated<'a>(answer: &'a Value, member: &str) -> Option<&'a str> {
    answer
        .get(member)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}
