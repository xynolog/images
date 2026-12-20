//! The Google driver: a Gemini model, asked over the Gemini Developer API's
//! `generateContent` as Protocol's WORKER-SERVICE.md states each request
//! (M6, D22, D23, D26), each asking again (F10, F11), and each failure (F3,
//! F4, F12 to F14).
//!
//! The API states a model's two ceilings, and no more of it. Whether the
//! model holds a reply to a schema, whether it takes a temperature, and how
//! its thinking is set is the model catalogue's word, which whoever makes
//! the client hands it.

mod reply;
mod said;

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderValue, InvalidHeaderValue};
use reqwest::{Client, Method, RequestBuilder};
use serde_json::{Map, Value, json};
use xynolog::service_texts::{
    worker_messages_errors_catalogue_no_structured_outputs, worker_messages_said_limits_from_google,
};
use xynolog::types::{InferenceLimits, InferenceProvider};
use xynolog_inference::catalogue::{Effort, ModelFacts};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::{InferenceError, StructuredUnsupportedError};
use xynolog_inference::once::Once;
use xynolog_inference::schema::{Dialect, array_schema};

use crate::hosted::{Answered, Hosted, segment};
use crate::requests::{self, Connections, Timeouts};

const PROVIDER: InferenceProvider = InferenceProvider::Google;

/// How long the provider is given to take a connection.
const REACH: Duration = Duration::from_secs(10);

/// What the request for a model's limits is bounded by.
const LIMITS: Timeouts = Timeouts {
    reach: REACH,
    read: Some(Duration::from_secs(60)),
};

/// What a generation is bounded by. It is answered whole, once it is all
/// written, so a bound on its answer would be one on its length that no
/// caller chose.
const GENERATION: Timeouts = Timeouts {
    reach: REACH,
    read: None,
};

/// A model of Google's, asked with a key.
pub struct GoogleInferenceClient {
    api: Arc<Api>,
    limits: Once<Limits>,
    holds_to_a_schema: bool,
    /// The `thinkingConfig` each request carries, where the model's thinking
    /// is set at all.
    thinking: Option<Value>,
}

/// Why no client is made of a model.
#[derive(Debug)]
pub enum Unmade {
    /// The least effort the catalogue names of the model is this one, which
    /// the API has no level for.
    Effort(Effort),
    /// No client can be made to send requests with, as `requests::client`
    /// says.
    Client(Box<dyn Error + Send + Sync>),
}

impl GoogleInferenceClient {
    /// The model `model` of the Gemini Developer API at `base_url`, asked
    /// with `api_key`. `facts` are what a model catalogue says of it.
    pub fn new(
        model: &str,
        base_url: &str,
        api_key: &str,
        facts: &ModelFacts,
    ) -> Result<GoogleInferenceClient, Unmade> {
        let thinking = least_thinking(facts).map_err(Unmade::Effort)?;
        // No answer is waited for on a connection that may have died since the last: a generation's wait has no bound.
        let client =
            |timeouts| requests::client(timeouts, Connections::Closed).map_err(Unmade::Client);
        Ok(GoogleInferenceClient {
            api: Arc::new(Api {
                hosted: Hosted {
                    provider: PROVIDER,
                    model: model.to_owned(),
                    wait_in: reply::wait_in,
                },
                discovery: client(LIMITS)?,
                generation: client(GENERATION)?,
                address: format!(
                    "{}/v1beta/models/{}",
                    base_url.trim_end_matches('/'),
                    segment(model)
                ),
                key: Key(api_key.to_owned()),
                accepts_temperature: facts.accepts_temperature,
            }),
            limits: Once::default(),
            holds_to_a_schema: facts.structured_output == Some(true),
            thinking,
        })
    }

    /// The request for an answer to `prompt`, of at most `max_tokens`, with
    /// the caller's `temperature` where the model is known to take one.
    ///
    /// `store` is false always: nothing of the request is to be kept,
    /// whatever the key's project is set to.
    fn request(&self, prompt: &str, max_tokens: u64, temperature: f64) -> Value {
        let mut config = json!({"maxOutputTokens": max_tokens});
        if self.api.accepts_temperature == Some(true) {
            config["temperature"] = json!(temperature);
        }
        if let Some(thinking) = &self.thinking {
            config["thinkingConfig"] = thinking.clone();
        }
        json!({
            "contents": [{"role": "user", "parts": [{"text": prompt}]}],
            "store": false,
            "generationConfig": config,
        })
    }
}

impl InferenceClient for GoogleInferenceClient {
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
        self.limits
            .get(|| {
                let api = Arc::clone(&self.api);
                async move { api.limits().await }
            })
            .await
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
        if !self.holds_to_a_schema {
            let refusal = worker_messages_errors_catalogue_no_structured_outputs(self.model_id());
            return Err(StructuredUnsupportedError::new(refusal).into());
        }
        // The API ignores a `const`, and an `enum` of more than text and numbers, and says nothing of it.
        let array = array_schema(element_schema, Dialect::AsWrittenPlainEnums)?;
        let mut request = self.request(prompt, max_tokens, temperature);
        request["generationConfig"]["responseMimeType"] = json!("application/json");
        request["generationConfig"]["responseJsonSchema"] = array.sent().clone();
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

/// The least thinking `facts` allow the model, as the `thinkingConfig` a
/// request carries, and none where they state no way to set it. Fails with
/// the least effort they name, where that is one the API has no level for.
///
/// Thinking is turned off where it can be, which this API says by a budget
/// of nothing. A level and a budget are never sent together: the API refuses
/// the two in one request.
fn least_thinking(facts: &ModelFacts) -> Result<Option<Value>, Effort> {
    if facts.thinking_off || facts.least_budget == Some(0) {
        return Ok(Some(json!({"thinkingBudget": 0})));
    }
    if let Some(&least) = facts.efforts.iter().min() {
        let level = match least {
            Effort::None | Effort::Max => return Err(least),
            Effort::Minimal | Effort::Low | Effort::Medium | Effort::High | Effort::Xhigh => {
                least.to_string().to_uppercase()
            }
        };
        return Ok(Some(json!({"thinkingLevel": level})));
    }
    Ok(facts
        .least_budget
        .map(|least| json!({"thinkingBudget": least})))
}

/// The API as one model of it is asked.
struct Api {
    hosted: Hosted,
    discovery: Client,
    generation: Client,
    /// The model's own, which a generation is asked at by a method of it.
    address: String,
    key: Key,
    /// What the catalogue says of it, for whoever asks the model's limits.
    accepts_temperature: Option<bool>,
}

impl Api {
    fn request(&self, client: &Client, method: Method, of_the_model: &str) -> RequestBuilder {
        client
            .request(method, format!("{}{of_the_model}", self.address))
            .header("x-goog-api-key", &self.key)
    }

    /// The model's two ceilings, as the API states them. One it leaves out,
    /// and one of nothing, is not stated, and is not taken from the other.
    async fn limits(&self) -> Result<Limits, InferenceError> {
        let source = worker_messages_said_limits_from_google();
        let stated = self
            .hosted
            .facts(&source, || self.request(&self.discovery, Method::GET, ""))
            .await?;
        let ceiling = |named: &str| stated[named].as_u64().filter(|ceiling| *ceiling > 0);
        let (Some(context_tokens), Some(max_output_tokens)) =
            (ceiling("inputTokenLimit"), ceiling("outputTokenLimit"))
        else {
            return Err(self.hosted.unstated(&source));
        };
        Ok(Limits {
            wire: InferenceLimits {
                accepts_temperature: self.accepts_temperature,
                ..InferenceLimits::new(context_tokens, max_output_tokens)
            },
            output_tokens_per_hour: None,
        })
    }

    /// What the generation `request` is answered with.
    async fn generated(&self, request: &Value) -> Result<Answered, InferenceError> {
        let said = self
            .hosted
            .whole(|| {
                self.request(&self.generation, Method::POST, ":generateContent")
                    .json(request)
            })
            .await?;
        Ok(reply::answered(&self.hosted.model, &said))
    }
}

/// The key, as the header that carries it: one whose value nothing prints.
struct Key(String);

impl TryFrom<&Key> for HeaderValue {
    type Error = InvalidHeaderValue;

    fn try_from(Key(key): &Key) -> Result<HeaderValue, InvalidHeaderValue> {
        let mut value = HeaderValue::from_str(key)?;
        value.set_sensitive(true);
        Ok(value)
    }
}
