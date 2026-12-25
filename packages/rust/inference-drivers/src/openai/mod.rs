//! The OpenAI driver: a model of OpenAI's, asked over its Responses API as
//! Protocol's WORKER-SERVICE.md states each request (D24, D26), each asking
//! again (F10, F11), and each failure (F3, F4, F12 to F14).
//!
//! The API states nothing of a model. Its limits (M7), whether it holds a
//! reply to a schema, whether it takes a temperature, and the efforts its
//! reasoning is set by are the model catalogue's word, which whoever makes
//! the client hands it.

mod reply;
mod said;

use std::error::Error;

use reqwest::Client;
use serde_json::{Map, Value, json};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::catalogue::{Effort, ModelFacts};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_inference::schema::{Dialect, array_schema};

use crate::hosted::{Answered, Hosted, WHOLE, request_id};
use crate::requests::{self, Connections};

const PROVIDER: InferenceProvider = InferenceProvider::Openai;

/// A model of OpenAI's, asked with a key.
pub struct OpenAiInferenceClient {
    hosted: Hosted,
    client: Client,
    /// Where a generation is asked for.
    address: String,
    api_key: String,
    limits: Limits,
    /// What the model catalogue says of whether the model holds a reply to
    /// a schema.
    structured_output: Option<bool>,
    /// The least effort the model's reasoning can be set to, where it is set
    /// by one. The API has no other way to set it.
    effort: Option<Effort>,
}

impl OpenAiInferenceClient {
    /// The model `model` of the OpenAI API at `base_url`, asked with
    /// `api_key`. `facts` are what a model catalogue says of it.
    ///
    /// Fails where no client can be made to send its requests with, as
    /// `requests::client` says.
    pub fn new(
        model: &str,
        base_url: &str,
        api_key: &str,
        facts: &ModelFacts,
    ) -> Result<OpenAiInferenceClient, Box<dyn Error + Send + Sync>> {
        let effort = facts.efforts.iter().min().copied();
        // The API refuses a temperature beside any effort but none.
        let reasons = effort.is_some_and(|least| least != Effort::None);
        let accepts_temperature = facts.accepts_temperature.map(|takes| takes && !reasons);
        Ok(OpenAiInferenceClient {
            hosted: Hosted {
                provider: PROVIDER,
                model: model.to_owned(),
                wait_in: |_| None,
            },
            // No answer is waited for on a connection that may have died since the last: a generation's wait has no bound.
            client: requests::client(WHOLE, Connections::Closed)?,
            address: format!("{}/responses", base_url.trim_end_matches('/')),
            api_key: api_key.to_owned(),
            limits: Limits {
                wire: InferenceLimits {
                    accepts_temperature,
                    // The most it reads, where the catalogue says it reads less than its window (M7).
                    ..InferenceLimits::new(
                        facts.max_input_tokens.unwrap_or(facts.context_tokens),
                        facts.max_output_tokens,
                    )
                },
                output_tokens_per_hour: None,
            },
            structured_output: facts.structured_output,
            effort,
        })
    }

    /// The request for an answer to `prompt`, of at most `max_tokens`, with
    /// the caller's `temperature` where the model is known to take one.
    ///
    /// `store` is false always: the provider keeps an answer it is not told
    /// to forget.
    fn request(&self, prompt: &str, max_tokens: u64, temperature: f64) -> Value {
        let mut request = json!({
            "model": self.model_id(),
            "input": prompt,
            "max_output_tokens": max_tokens,
            "store": false,
        });
        if let Some(effort) = self.effort {
            request["reasoning"] = json!({"effort": effort});
        }
        if self.sends_temperature() {
            request["temperature"] = json!(temperature);
        }
        request
    }

    /// What the generation `request` is answered with.
    async fn generated(&self, request: &Value) -> Result<Answered, InferenceError> {
        let (said, headers) = self
            .hosted
            .whole(|| {
                self.client
                    .post(&self.address)
                    .bearer_auth(&self.api_key)
                    .json(request)
            })
            .await?;
        let request_id = request_id(&headers, "x-request-id");
        Ok(reply::answered(&self.hosted, &said, request_id))
    }
}

impl InferenceClient for OpenAiInferenceClient {
    fn provider(&self) -> InferenceProvider {
        PROVIDER
    }

    fn model_id(&self) -> &str {
        &self.hosted.model
    }

    fn max_concurrency(&self) -> usize {
        4
    }

    fn verify_detection_yield(&self) -> bool {
        true
    }

    fn sends_temperature(&self) -> bool {
        self.limits.wire.accepts_temperature == Some(true)
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Ok(self.limits.clone())
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        self.hosted.catalogued_to_hold(self.structured_output)
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let request = self.request(prompt, max_tokens, temperature);
        let asking = self.generated(&request);
        self.hosted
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
        let array = array_schema(element_schema, Dialect::ObjectRootAllRequired)?;
        let mut request = self.request(prompt, max_tokens, temperature);
        request["text"] = json!({
            "format": {
                "type": "json_schema",
                "name": "elements",
                "strict": true,
                "schema": array.sent(),
            },
        });
        let asking = self.generated(&request);
        self.hosted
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
