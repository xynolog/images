//! The Together driver: a model Together serves, asked over its Chat
//! Completions API as Protocol's WORKER-SERVICE.md states each request (D25,
//! D26), each asking again (F10, F11), and each failure (F3, F4, F13, F14).
//!
//! The API states a model's window, in the one list of every model it
//! serves, and nothing else of it (M8). The most it writes, its window where
//! the list leaves that out, whether it holds a reply to a schema, whether
//! it takes a temperature, and how its thinking is set are the model
//! catalogue's word, which whoever makes the client hands it.
//!
//! Together keeps the prompts it is sent and the answers it gives unless the
//! organisation a key belongs to has it set otherwise. No request can ask
//! for that, and none reports it.

mod reply;
mod said;

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Client;
use serde_json::{Map, Value, json};
use xynolog::service_texts::worker_messages_said_limits_from_together;
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference::once::Once;
use xynolog_inference::schema::{Dialect, array_schema};

use crate::hosted::{Answered, Hosted, REACH, WHOLE};
use crate::requests::{self, Connections, Timeouts};

const PROVIDER: InferenceProvider = InferenceProvider::Together;

/// What the request for the list of models is bounded by.
const LIMITS: Timeouts = Timeouts {
    reach: REACH,
    read: Some(Duration::from_secs(60)),
};

/// A model Together serves, asked with a key.
pub struct TogetherInferenceClient {
    api: Arc<Api>,
    limits: Once<Limits>,
}

impl TogetherInferenceClient {
    /// The model `model` of the Together API at `base_url`, asked with
    /// `api_key`. `facts` are what a model catalogue says of it.
    ///
    /// Fails where no client can be made to send its requests with, as
    /// `requests::client` says.
    pub fn new(
        model: &str,
        base_url: &str,
        api_key: &str,
        facts: &ModelFacts,
    ) -> Result<TogetherInferenceClient, Box<dyn Error + Send + Sync>> {
        // No answer is waited for on a connection that may have died since the last: a generation's wait has no bound.
        let client = |timeouts| requests::client(timeouts, Connections::Closed);
        Ok(TogetherInferenceClient {
            api: Arc::new(Api {
                hosted: Hosted {
                    provider: PROVIDER,
                    model: model.to_owned(),
                    wait_in: |_| None,
                },
                discovery: client(LIMITS)?,
                generation: client(WHOLE)?,
                address: base_url.trim_end_matches('/').to_owned(),
                api_key: api_key.to_owned(),
                facts: facts.clone(),
            }),
            limits: Once::default(),
        })
    }

    /// The request for an answer to `prompt`, of at most `max_tokens`, with
    /// the caller's `temperature` where the model is known to take one.
    ///
    /// Thinking that can be turned off is, and no effort is sent beside
    /// that: what the API makes of the two is stated nowhere.
    fn request(&self, prompt: &str, max_tokens: u64, temperature: f64) -> Value {
        let facts = &self.api.facts;
        let mut request = json!({
            "model": self.model_id(),
            "messages": [{"role": "user", "content": prompt}],
            "max_tokens": max_tokens,
        });
        if self.sends_temperature() {
            request["temperature"] = json!(temperature);
        }
        if facts.thinking_off {
            request["reasoning"] = json!({"enabled": false});
        } else if let Some(least) = facts.efforts.iter().min() {
            request["reasoning_effort"] = json!(least);
        }
        request
    }
}

impl InferenceClient for TogetherInferenceClient {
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

    fn sends_temperature(&self) -> bool {
        self.api.facts.accepts_temperature == Some(true)
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        self.limits
            .get(|| {
                let api = Arc::clone(&self.api);
                async move { api.limits().await }
            })
            .await
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        let Api { hosted, facts, .. } = &*self.api;
        hosted.catalogued_to_hold(facts.structured_output)
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let request = self.request(prompt, max_tokens, temperature);
        let asking = self.api.generated(&request);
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
        self.holds_to_a_schema().await?;
        let array = array_schema(element_schema, Dialect::AsWritten)?;
        let mut request = self.request(prompt, max_tokens, temperature);
        request["response_format"] = json!({
            "type": "json_schema",
            "json_schema": {"name": "elements", "schema": array.sent()},
        });
        let asking = self.api.generated(&request);
        self.api
            .hosted
            .array(
                prompt,
                max_tokens,
                temperature,
                asking,
                |text, stop_reason| array.read(text, stop_reason),
            )
            .await
    }
}

/// The API as one model of it is asked.
struct Api {
    hosted: Hosted,
    discovery: Client,
    generation: Client,
    address: String,
    api_key: String,
    /// What the catalogue says of the model.
    facts: ModelFacts,
}

impl Api {
    /// The model's limits, its window found in the API's list of models. One
    /// the list does not have has none: the catalogue still lists a model
    /// Together no longer serves.
    async fn limits(&self) -> Result<Limits, InferenceError> {
        let source = worker_messages_said_limits_from_together();
        let stated = self
            .hosted
            .facts(&source, || {
                self.discovery
                    .get(format!("{}/models", self.address))
                    .bearer_auth(&self.api_key)
            })
            .await?;
        let mut models = stated.as_array().into_iter().flatten();
        let Some(listed) = models.find(|listed| listed["id"] == self.hosted.model) else {
            return Err(self.hosted.unstated(&source));
        };
        let context_tokens = self.most_input(listed);
        Ok(Limits {
            wire: InferenceLimits {
                accepts_temperature: self.facts.accepts_temperature,
                ..InferenceLimits::new(
                    context_tokens,
                    self.facts.max_output_tokens.min(context_tokens),
                )
            },
            output_tokens_per_hour: None,
        })
    }

    /// The most the model `listed` so reads: its window, which is the
    /// catalogue's where the list states none, or less where the catalogue
    /// says it reads less (M8).
    fn most_input(&self, listed: &Value) -> u64 {
        let stated = listed["context_length"].as_u64();
        let window = stated.filter(|window| *window > 0).unwrap_or_else(|| {
            let window = self.facts.context_tokens;
            said::window(&self.hosted.model, window).write();
            window
        });
        self.facts
            .max_input_tokens
            .map_or(window, |input| input.min(window))
    }

    /// What the generation `request` is answered with.
    async fn generated(&self, request: &Value) -> Result<Answered, InferenceError> {
        let (said, _) = self
            .hosted
            .whole(|| {
                self.generation
                    .post(format!("{}/chat/completions", self.address))
                    .bearer_auth(&self.api_key)
                    .json(request)
            })
            .await?;
        Ok(reply::answered(
            &self.hosted,
            &said,
            self.facts.thinking_off,
        ))
    }
}
