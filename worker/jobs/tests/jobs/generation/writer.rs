//! A model a `yield` job asks, which writes what its test says.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::time::sleep;
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;

use xynolog_worker_jobs::testing::{A_MOMENT, window};

/// A generation a model was asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub prompt: String,
    pub max_tokens: u64,
    pub temperature: f64,
}

/// What it writes of the nth asking, from 0, and why it stopped there.
type Writes = Box<dyn Fn(usize) -> (String, &'static str) + Send + Sync>;

pub struct Writer {
    pub limits: Result<Limits, InferenceError>,
    /// How long it takes over each answer.
    pub takes: Duration,
    writes: Writes,
    asked: Mutex<Vec<Asked>>,
    unanswered: AtomicUsize,
}

impl Writer {
    /// One with room for any prompt here, which answers the nth asking with
    /// what `writes` says.
    pub fn answering(
        writes: impl Fn(usize) -> (String, &'static str) + Send + Sync + 'static,
    ) -> Writer {
        Writer {
            limits: Ok(window(8192)),
            takes: A_MOMENT,
            writes: Box::new(writes),
            asked: Mutex::new(Vec::new()),
            unanswered: AtomicUsize::new(0),
        }
    }

    /// One that writes each of `documents` in turn, whole, and the last of
    /// them from then on.
    pub fn writing(documents: &[&str]) -> Writer {
        let documents: Vec<String> = documents.iter().map(|&text| text.to_owned()).collect();
        Writer::answering(move |nth| {
            let nth = nth.min(documents.len() - 1);
            (documents[nth].clone(), "end_turn")
        })
    }

    /// One cut off at the length asked for, having written `document`.
    pub fn cut_off(document: &str) -> Writer {
        Writer::stopped_for("max_tokens", document)
    }

    /// One that writes `document`, and stops there for `stop_reason`.
    pub fn stopped_for(stop_reason: &'static str, document: &str) -> Writer {
        let document = document.to_owned();
        Writer::answering(move |_| (document.clone(), stop_reason))
    }

    /// The writer with `change` made to how it answers.
    pub fn with(mut self, change: impl FnOnce(&mut Writer)) -> Writer {
        change(&mut self);
        self
    }

    /// The askings made so far, in order.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("the askings").clone()
    }

    pub fn prompts(&self) -> Vec<String> {
        self.asked()
            .into_iter()
            .map(|asking| asking.prompt)
            .collect()
    }

    /// How many askings were ended before it answered them.
    pub fn unanswered(&self) -> usize {
        self.unanswered.load(Ordering::SeqCst)
    }
}

/// An asking that is with the model: dropped so, it is counted as unanswered.
struct WithTheModel<'a>(&'a AtomicUsize);

impl Drop for WithTheModel<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl InferenceClient for Writer {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "stand-in"
    }

    fn max_concurrency(&self) -> usize {
        1
    }

    fn verify_detection_yield(&self) -> bool {
        false
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        self.limits.clone()
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        panic!("a yield job asks its model for no array")
    }

    async fn generate_text(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        let nth = {
            let mut asked = self.asked.lock().expect("the askings");
            asked.push(Asked {
                prompt: prompt.to_owned(),
                max_tokens,
                temperature,
            });
            asked.len() - 1
        };
        let with_the_model = WithTheModel(&self.unanswered);
        let (text, stop_reason) = (self.writes)(nth);
        sleep(self.takes).await;
        std::mem::forget(with_the_model);
        Ok(InferenceResponse {
            text,
            stop_reason: stop_reason.to_owned(),
            usage: None,
        })
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        panic!("a yield job asks its model for no array")
    }
}
