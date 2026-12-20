//! The Anthropic driver: a Claude model, asked over Anthropic's HTTP API as
//! Protocol's WORKER-SERVICE.md states each request (M5, D20, Y9), each
//! asking again (F10, F11) and each failure (F3, F4, F12 to F14).
//!
//! Its requests are its own, and it reads each answer itself: the API's two
//! facts of a model, and a message, whole or streamed.

mod reply;
mod said;

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Map, Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_errors_generation_failed,
    worker_messages_errors_no_structured_outputs, worker_messages_errors_withheld,
    worker_messages_said_limits_from_anthropic, worker_messages_stop_details_category,
    worker_messages_stop_details_explanation,
};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{
    InferenceError, ProviderFailedError, ProviderWithheldError, StructuredReadError,
    StructuredUnsupportedError,
};
use xynolog_inference::once::Once;
use xynolog_inference::said::{generation_failed, withheld};
use xynolog_inference::structured::read_array;

use crate::hosted::{Answered, Failure, Hosted, segment, unanswered};
use crate::keys::keys;
use crate::requests::{self, Connections, Failed, Timeouts};
use reply::{Answer, Reply};

const PROVIDER: InferenceProvider = InferenceProvider::Anthropic;

/// The version of the API every request names.
const VERSION: &str = "2026-10-21";

/// The provider's own worst-case rate, by which its libraries reckon how
/// long an answer can take.
const OUTPUT_TOKENS_PER_HOUR: u64 = 128_000;

/// The longest answer asked for whole: ten minutes of writing at that rate.
/// A longer one is asked for as a stream.
const LONGEST_WHOLE: u64 = OUTPUT_TOKENS_PER_HOUR / 6;

const TIMEOUTS: Timeouts = Timeouts {
    reach: Duration::from_secs(5),
    read: Some(Duration::from_secs(600)),
};

/// A model of Anthropic's, asked with a key.
pub struct AnthropicInferenceClient {
    api: Arc<Api>,
    learned: Once<Learned>,
}

/// What the Models API says of a model.
#[derive(Clone)]
struct Learned {
    limits: Limits,
    /// Whether it is known to hold a reply to a schema.
    holds_to_a_schema: bool,
}

impl AnthropicInferenceClient {
    /// The model `model` of the Anthropic API at `base_url`, asked with
    /// `api_key`.
    ///
    /// Fails where no client can be made to send its requests with, as
    /// `requests::client` says.
    pub fn new(
        model: &str,
        base_url: &str,
        api_key: &str,
    ) -> Result<AnthropicInferenceClient, Box<dyn Error + Send + Sync>> {
        let client = requests::client(TIMEOUTS, Connections::Kept)?;
        Ok(AnthropicInferenceClient {
            api: Arc::new(Api {
                hosted: Hosted {
                    provider: PROVIDER,
                    model: model.to_owned(),
                    wait_in: |_| None,
                },
                client,
                base_url: base_url.trim_end_matches('/').to_owned(),
                api_key: api_key.to_owned(),
            }),
            learned: Once::default(),
        })
    }

    async fn learned(&self) -> Result<Learned, InferenceError> {
        self.learned
            .get(|| {
                let api = Arc::clone(&self.api);
                async move { api.learn().await }
            })
            .await
    }
}

impl InferenceClient for AnthropicInferenceClient {
    fn provider(&self) -> InferenceProvider {
        PROVIDER
    }

    fn model_id(&self) -> &str {
        &self.api.hosted.model
    }

    fn max_concurrency(&self) -> usize {
        4
    }

    fn verify_detection_yield(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Ok(self.learned().await?.limits)
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let request = request(self.model_id(), prompt, max_tokens);
        let asking = self.api.message(&request);
        self.api
            .hosted
            .text(prompt, max_tokens, temperature, asking)
            .await
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let model = self.model_id();
        if !self.learned().await?.holds_to_a_schema {
            let refusal = worker_messages_errors_no_structured_outputs(model);
            return Err(StructuredUnsupportedError::new(refusal).into());
        }
        let mut request = request(model, prompt, max_tokens);
        request["output_config"] = json!({
            "format": {
                "type": "json_schema",
                "schema": {"type": "array", "items": element_schema},
            },
        });
        let asking = self.api.message(&request);
        self.api
            .hosted
            .array(prompt, max_tokens, temperature, asking, read_array)
            .await
    }
}

/// The request for an answer of `model` to `prompt`, of at most
/// `max_tokens`.
///
/// It sends no temperature: this version of the API refuses one on every
/// model.
fn request(model: &str, prompt: &str, max_tokens: u64) -> Value {
    let mut request = json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": [{"role": "user", "content": prompt}],
    });
    if max_tokens > LONGEST_WHOLE {
        request["stream"] = json!(true);
    }
    request
}

/// The text `model` answered in `reply`. Whatever a reply carries that the
/// provider withheld is no answer.
fn text_of<'a>(model: &str, reply: &'a Reply) -> Result<&'a str, InferenceError> {
    let stop_reason = reply.stop_reason();
    if stop_reason == "refusal" {
        let category = reply.stop_detail("category");
        let explanation = reply.stop_detail("explanation");
        withheld(model, stop_reason, category).write();
        let why: String = [
            category.map(worker_messages_stop_details_category),
            explanation.map(worker_messages_stop_details_explanation),
        ]
        .into_iter()
        .flatten()
        .collect();
        let refusal = worker_messages_errors_withheld(stop_reason, &why);
        return Err(ProviderWithheldError::new(refusal, stop_reason.to_owned()).into());
    }
    reply.text().ok_or_else(|| {
        said::empty(model, reply).write();
        StructuredReadError::new(&worker_messages_details_empty(), stop_reason).into()
    })
}

/// The API as one model of it is asked.
struct Api {
    hosted: Hosted,
    client: Client,
    base_url: String,
    api_key: String,
}

impl Api {
    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("{}{path}", self.base_url))
            .bearer_auth(&self.api_key)
            .header("anthropic-version", VERSION)
    }

    /// What the Models API says of the model.
    async fn learn(&self) -> Result<Learned, InferenceError> {
        let source = worker_messages_said_limits_from_anthropic();
        let path = format!("/v1/models/{}", segment(&self.hosted.model));
        let info = self
            .hosted
            .facts(&source, || self.request(Method::GET, &path))
            .await?;
        let stated = (
            info["max_input_tokens"].as_u64(),
            info["max_tokens"].as_u64(),
        );
        let (Some(context_tokens), Some(max_output_tokens)) = stated else {
            return Err(self.hosted.unstated(&source));
        };
        Ok(Learned {
            limits: Limits {
                wire: InferenceLimits {
                    accepts_temperature: Some(false),
                    ..InferenceLimits::new(context_tokens, max_output_tokens)
                },
                output_tokens_per_hour: Some(OUTPUT_TOKENS_PER_HOUR),
            },
            holds_to_a_schema: info["capabilities"]["structured_outputs"]["supported"] == true,
        })
    }

    /// The message `request` is answered with. A stream that has begun is
    /// not asked for again: the provider answered, and may have written most
    /// of it.
    async fn message(&self, request: &Value) -> Result<Answered, InferenceError> {
        let model = &self.hosted.model;
        let streams = request["stream"] == true;
        let answer = self
            .hosted
            .generation(
                || self.request(Method::POST, "/v1/messages").json(request),
                |response| async move {
                    if streams {
                        reply::streamed(response)
                            .await
                            .map_err(|ended| Failed::Final(Failure::unanswered(ended)))
                    } else {
                        reply::whole(response).await.map_err(unanswered)
                    }
                },
            )
            .await?;
        match answer {
            Answer::Reply(reply) => Ok(Answered {
                text: text_of(model, &reply).map(str::to_owned),
                stop_reason: reply.stop_reason().to_owned(),
                request_id: reply.request_id,
                counts: reply.counts,
            }),
            Answer::NoObject(unread) => Err(self.hosted.no_object(unread)),
            Answer::Failed { code, message } => {
                generation_failed(PROVIDER, model, &code).write();
                let why = message.as_deref();
                let failure = worker_messages_errors_generation_failed(
                    &keys(PROVIDER).called,
                    &code,
                    &why.map_or_else(String::new, worker_messages_stop_details_explanation),
                );
                Err(ProviderFailedError::new(failure).into())
            }
        }
    }
}
