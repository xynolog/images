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

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use serde_json::{Map, Value, json};
use xynolog::service_texts::{
    worker_messages_details_empty, worker_messages_details_not_an_object,
    worker_messages_errors_generation_failed, worker_messages_errors_generation_unanswered,
    worker_messages_errors_limits_refused, worker_messages_errors_limits_unanswered,
    worker_messages_errors_limits_unstated, worker_messages_errors_no_structured_outputs,
    worker_messages_errors_refused, worker_messages_errors_wait_stated,
    worker_messages_errors_withheld, worker_messages_said_limits_from_anthropic,
    worker_messages_stop_details_category, worker_messages_stop_details_explanation,
    worker_messages_waits_milliseconds, worker_messages_waits_seconds,
};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{
    InferenceError, LimitsUnstatedError, ProviderFailedError, ProviderStatusError,
    ProviderUnansweredError, ProviderWithheldError, StructuredReadError,
    StructuredUnsupportedError,
};
use xynolog_inference::once::Once;
use xynolog_inference::said::{
    answered, answered_structured, asked, asked_structured, generation_failed, generation_refused,
    generation_unanswered, not_an_object, unreadable, withheld,
};
use xynolog_inference::structured::read_array;
use xynolog_inference::telemetry::{Generation, Outcome};

use crate::keys::keys;
use crate::requests::{self, Again, Connections, Failed, GaveUp, StatedWait, Timeouts};
use reply::{Answer, Ended, Reply, UNKNOWN};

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

/// Three askings in all, of a request refused for now or left unanswered.
const AGAIN: Again = Again {
    waits: &[Duration::from_millis(375), Duration::from_millis(750)],
    refused: |status| matches!(status.as_u16(), 408 | 409 | 429 | 500..),
    unanswered: true,
    longest_stated: Duration::from_secs(120),
};

/// What a model's name keeps as it is in a path: the characters an address
/// reserves for nothing.
const IN_A_PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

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
                client,
                base_url: base_url.trim_end_matches('/').to_owned(),
                api_key: api_key.to_owned(),
                model: model.to_owned(),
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

    /// What `read` reads of the text `request` is answered with, as one
    /// generation, counted once however many times it is asked.
    async fn generated<T>(
        &self,
        request: &Value,
        read: impl FnOnce(&Reply, &str) -> Result<T, StructuredReadError>,
    ) -> Result<T, InferenceError> {
        let model = &self.api.model;
        let generation = Generation::begun(self.provider(), model);
        let reply = self.api.message(request).await?;
        let read = text_of(model, &reply)
            .and_then(|text| read(&reply, text).map_err(InferenceError::from));
        generation.ended(Outcome::of(&read), reply.counts);
        read
    }
}

impl InferenceClient for AnthropicInferenceClient {
    fn provider(&self) -> InferenceProvider {
        PROVIDER
    }

    fn model_id(&self) -> &str {
        &self.api.model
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
        let model = &self.api.model;
        asked(model, prompt, max_tokens, temperature).write();
        self.generated(&request(model, prompt, max_tokens), |reply, text| {
            answered(
                model,
                text,
                reply.stop_reason(),
                reply.request_id.as_deref(),
            )
            .write();
            Ok(InferenceResponse {
                text: text.to_owned(),
                stop_reason: reply.stop_reason().to_owned(),
                usage: reply.counts.usage(),
            })
        })
        .await
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let model = &self.api.model;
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
        asked_structured(model, prompt, max_tokens, temperature).write();
        self.generated(&request, |reply, text| {
            let items = read_array(text, reply.stop_reason()).inspect_err(|unread| {
                unreadable(model, text, unread).write();
            })?;
            let request_id = reply.request_id.as_deref();
            answered_structured(model, items.len(), reply.stop_reason(), request_id).write();
            Ok(StructuredResponse {
                items,
                stop_reason: reply.stop_reason().to_owned(),
                usage: reply.counts.usage(),
            })
        })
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
    client: Client,
    base_url: String,
    api_key: String,
    model: String,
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
        let model = utf8_percent_encode(&self.model, IN_A_PATH);
        let path = format!("/v1/models/{model}");
        let body = requests::answered(&AGAIN, || async {
            let response = sent(self.request(Method::GET, &path)).await?;
            response.bytes().await.map_err(unanswered)
        })
        .await
        .map_err(|gave_up| self.unlearned(gave_up))?;
        // A body that is not JSON states nothing.
        let info = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let stated = (
            info["max_input_tokens"].as_u64(),
            info["max_tokens"].as_u64(),
        );
        let (Some(context_tokens), Some(max_output_tokens)) = stated else {
            let unstated = worker_messages_errors_limits_unstated(
                &self.model,
                &worker_messages_said_limits_from_anthropic(),
            );
            return Err(LimitsUnstatedError::new(unstated).into());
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

    /// The reply to `request`. A stream that has begun is not asked for
    /// again: the provider answered, and may have written most of it.
    async fn message(&self, request: &Value) -> Result<Reply, InferenceError> {
        let streams = request["stream"] == true;
        let answer = requests::answered(&AGAIN, || async {
            let response = sent(self.request(Method::POST, "/v1/messages").json(request)).await?;
            if streams {
                reply::streamed(response)
                    .await
                    .map_err(|ended| Failed::Final(Box::new(Failure::Unanswered(ended))))
            } else {
                reply::whole(response).await.map_err(unanswered)
            }
        })
        .await
        .map_err(|gave_up| self.unwritten(gave_up))?;
        match answer {
            Answer::Reply(reply) => Ok(reply),
            Answer::NoObject(unread) => {
                not_an_object(PROVIDER, &self.model).write();
                let detail = worker_messages_details_not_an_object();
                Err(StructuredReadError::caused_by(&detail, UNKNOWN, unread).into())
            }
            Answer::Failed { code, message } => {
                generation_failed(PROVIDER, &self.model, &code).write();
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

    /// Why the model's limits were not learned.
    fn unlearned(&self, gave_up: GaveUp<Box<Failure>>) -> InferenceError {
        let source = worker_messages_said_limits_from_anthropic();
        match *gave_up.failure {
            Failure::Refused { status, message } => {
                let refusal = worker_messages_errors_limits_refused(
                    &self.model,
                    &source,
                    status.as_str(),
                    &message,
                );
                refused(status, refusal, gave_up.unwaited)
            }
            Failure::Unanswered(ended) => ProviderUnansweredError::new(
                worker_messages_errors_limits_unanswered(&self.model, &source),
                ended,
            )
            .into(),
        }
    }

    /// Why a generation came to no reply.
    fn unwritten(&self, gave_up: GaveUp<Box<Failure>>) -> InferenceError {
        let called = &keys(PROVIDER).called;
        match *gave_up.failure {
            Failure::Refused { status, message } => {
                generation_refused(PROVIDER, &self.model, status.as_str(), &message).write();
                let refusal = worker_messages_errors_refused(called, status.as_str(), &message);
                refused(status, refusal, gave_up.unwaited)
            }
            Failure::Unanswered(ended) => {
                let failure = ProviderUnansweredError::new(
                    worker_messages_errors_generation_unanswered(&self.model, called),
                    ended,
                );
                generation_unanswered(PROVIDER, &self.model, &failure).write();
                failure.into()
            }
        }
    }
}

/// A refusal of `status`, in the words `refusal`, and in those of the wait
/// it stated where that was too long to wait.
fn refused(status: StatusCode, refusal: String, unwaited: Option<StatedWait>) -> InferenceError {
    let stated = unwaited.map(|wait| match wait {
        StatedWait::RetryAfterMs(milliseconds) => worker_messages_waits_milliseconds(&milliseconds),
        StatedWait::RetryAfter(seconds) => worker_messages_waits_seconds(&seconds),
    });
    let message = match stated {
        Some(stated) => worker_messages_errors_wait_stated(&refusal, &stated),
        None => refusal,
    };
    ProviderStatusError::new(message, status.as_u16()).into()
}

/// How one asking of a request failed.
enum Failure {
    /// The provider refused it, in the words `message`.
    Refused { status: StatusCode, message: String },
    /// It ended with no status refusing it.
    Unanswered(Ended),
}

/// The failure of an asking that `failure` ended. One that could not be
/// made into a request is the same however often it is asked.
fn unanswered(failure: reqwest::Error) -> Failed<Box<Failure>> {
    let unsendable = failure.is_builder();
    let failure = Box::new(Failure::Unanswered(Ended::Connection(failure)));
    if unsendable {
        Failed::Final(failure)
    } else {
        Failed::Unanswered(failure)
    }
}

/// The provider's answer to `request`, where its status refuses nothing.
async fn sent(request: RequestBuilder) -> Result<Response, Failed<Box<Failure>>> {
    let mut response = request.send().await.map_err(unanswered)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let headers = response.headers().clone();
    // Its status is its refusal, however much of its body comes.
    let mut body = Vec::new();
    while let Ok(Some(more)) = response.chunk().await {
        body.extend_from_slice(&more);
    }
    let message = requests::refused_in(&body);
    Err(Failed::Refused {
        status,
        headers,
        failure: Box::new(Failure::Refused { status, message }),
    })
}
