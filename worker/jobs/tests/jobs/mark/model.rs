//! A model a mark job asks, which answers as its test scripts it, and the
//! pieces a job is to ask it about.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::time::sleep;
use xynolog::text_offsets::Offsets;
use xynolog::types::InferenceProvider;
use xynolog_inference::client::{
    InferenceClient, InferenceResponse, Limits, StructuredResponse, TokenUsage,
};
use xynolog_inference::error::InferenceError;
use xynolog_text::{Chunking, Cut, cut_chunk, estimate_tokens};
use xynolog_worker_jobs::answer_formats::AnswerFormat;
use xynolog_worker_jobs::chunk_plan::{DetectionBudget, derive_detection_budget};

use xynolog_worker_jobs::testing::{A_MOMENT, window};

// ── the model ───────────────────────────────────────────────────────────

/// A generation a model was asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub prompt: String,
    pub max_tokens: u64,
    pub temperature: f64,
    pub element: Map<String, Value>,
}

type Items = Box<dyn Fn(usize, &str) -> Vec<Value> + Send + Sync>;
type Counts = Box<dyn Fn(usize) -> Result<StructuredResponse, InferenceError> + Send + Sync>;

/// A model that answers each call for items, and each count where it is
/// given counts, as its test scripts them. Which call of its kind one is,
/// from 0, is what a script answers by. A count is told from a call for
/// items by the element it asks for.
pub struct Model {
    pub window: Limits,
    pub max_concurrency: usize,
    /// How long it takes over each answer.
    pub takes: Duration,
    pub stop_reason: &'static str,
    /// What it counts each answer at, in tokens, where it counts.
    pub output_tokens: Option<u64>,
    items: Items,
    counts: Option<Counts>,
    asked: Mutex<Vec<Asked>>,
    counted: Mutex<Vec<Asked>>,
    in_flight: AtomicUsize,
    most_in_flight: AtomicUsize,
    unanswered: AtomicUsize,
}

/// A model's answer to a count: its one element.
pub fn count_of(count: u64) -> Result<StructuredResponse, InferenceError> {
    Ok(StructuredResponse {
        items: vec![json!({ "count": count })],
        stop_reason: "end_turn".to_owned(),
        usage: None,
    })
}

impl Model {
    /// A model with room for any text here in one piece, which answers the
    /// nth call for items, over its prompt, with what `items` says.
    pub fn answering(items: impl Fn(usize, &str) -> Vec<Value> + Send + Sync + 'static) -> Model {
        Model {
            window: window(8192),
            max_concurrency: 1,
            takes: A_MOMENT,
            stop_reason: "end_turn",
            output_tokens: None,
            items: Box::new(items),
            counts: None,
            asked: Mutex::new(Vec::new()),
            counted: Mutex::new(Vec::new()),
            in_flight: AtomicUsize::new(0),
            most_in_flight: AtomicUsize::new(0),
            unanswered: AtomicUsize::new(0),
        }
    }

    /// A model that answers each call for items with the next of `replies`,
    /// and any beyond them with the last.
    pub fn saying(replies: Vec<Vec<Value>>) -> Model {
        Model::answering(move |nth, _| replies[nth.min(replies.len() - 1)].clone())
    }

    /// A model that finds nothing.
    pub fn finding_nothing() -> Model {
        Model::saying(vec![vec![]])
    }

    /// One that checks its yield, and answers the nth count with what
    /// `counts` says.
    pub fn counting(
        self,
        counts: impl Fn(usize) -> Result<StructuredResponse, InferenceError> + Send + Sync + 'static,
    ) -> Model {
        Model {
            counts: Some(Box::new(counts)),
            ..self
        }
    }

    /// The model with `change` made to how it answers.
    pub fn with(mut self, change: impl FnOnce(&mut Model)) -> Model {
        change(&mut self);
        self
    }

    /// The calls for items made so far, in order.
    pub fn asked(&self) -> Vec<Asked> {
        self.asked.lock().expect("the calls").clone()
    }

    pub fn prompts(&self) -> Vec<String> {
        self.asked().into_iter().map(|call| call.prompt).collect()
    }

    /// The counts asked for so far, in order.
    pub fn counted(&self) -> Vec<Asked> {
        self.counted.lock().expect("the counts").clone()
    }

    /// How many calls for items were with it at once, at the most.
    pub fn most_in_flight(&self) -> usize {
        self.most_in_flight.load(Ordering::SeqCst)
    }

    /// How many calls for items were ended before it answered them.
    pub fn unanswered(&self) -> usize {
        self.unanswered.load(Ordering::SeqCst)
    }
}

/// A call for items that is with the model: ended without an answer, it is
/// counted as one.
struct InFlight<'a>(&'a Model, bool);

impl<'a> InFlight<'a> {
    fn begun(model: &'a Model) -> InFlight<'a> {
        let now = model.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        model.most_in_flight.fetch_max(now, Ordering::SeqCst);
        InFlight(model, false)
    }
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.0.in_flight.fetch_sub(1, Ordering::SeqCst);
        if !self.1 {
            self.0.unanswered.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl InferenceClient for Model {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        "stand-in"
    }

    fn max_concurrency(&self) -> usize {
        self.max_concurrency
    }

    fn verify_detection_yield(&self) -> bool {
        self.counts.is_some()
    }

    fn sends_temperature(&self) -> bool {
        true
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        Ok(self.window.clone())
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        Ok(())
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        panic!("a mark job asks its model for no text")
    }

    async fn generate_structured(
        &self,
        prompt: &str,
        max_tokens: u64,
        temperature: f64,
        element: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        let call = Asked {
            prompt: prompt.to_owned(),
            max_tokens,
            temperature,
            element: element.clone(),
        };
        if element == AnswerFormat::Count.element() {
            let counts = self.counts.as_ref().expect("no count is asked of it");
            let nth = {
                let mut counted = self.counted.lock().expect("the counts");
                counted.push(call);
                counted.len() - 1
            };
            return counts(nth);
        }
        let nth = {
            let mut asked = self.asked.lock().expect("the calls");
            asked.push(call);
            asked.len() - 1
        };
        let mut in_flight = InFlight::begun(self);
        let items = (self.items)(nth, prompt);
        sleep(self.takes).await;
        in_flight.1 = true;
        Ok(StructuredResponse {
            items,
            stop_reason: self.stop_reason.to_owned(),
            usage: self.output_tokens.map(|output_tokens| TokenUsage {
                input_tokens: 1,
                output_tokens,
            }),
        })
    }
}

// ── the pieces a job is to ask about ────────────────────────────────────

/// The pieces of `text` a unit's walk cuts from `at`, at one size
/// throughout, each with the offset it was cut from: the size holds from
/// piece to piece where the provider counts no tokens.
pub fn cuts_of(text: &str, budget: &DetectionBudget, at: u64, size: u64) -> Vec<(u64, Cut)> {
    let chunking = Chunking::new(size, budget.overlap).expect("a chunking");
    let (mut at, end) = (at as usize, Offsets::of(text).len());
    let mut cuts = Vec::new();
    while at < end {
        let cut = cut_chunk(text, at, &chunking).expect("a piece");
        let next = cut.next;
        cuts.push((at as u64, cut));
        at = next;
    }
    cuts
}

/// A window that leaves `room` tokens beside a prompt whose words around a
/// piece are `scaffold`: a third of the room is a piece.
pub fn room_beside(scaffold: &str, room: u64) -> Limits {
    window(estimate_tokens(scaffold) as u64 + room)
}

/// The budget of a unit whose prompt has `scaffold` around each piece.
pub fn budget_of(limits: &Limits, scaffold: &str) -> DetectionBudget {
    derive_detection_budget(limits, estimate_tokens(scaffold), 1).expect("a budget")
}
