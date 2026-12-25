//! What a job is said to be done with (WORKER-SERVICE.md G6), held to the
//! requests that Protocol's `specs/src/worker/prompt-cases.json` states of
//! the same job: a temperature where the request carries one, and of a
//! document the length it asks for.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};
use xynolog::protocol_data::{
    WorkerPromptCasesCasesItem as Case, WorkerPromptCasesRequestsItem as Request,
    worker_prompt_cases,
};
use xynolog::types::{InferenceProvider, Instrument, InstrumentSettingsValue, JobType};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_worker_jobs::instrument::instrument;
use xynolog_worker_jobs::testing::Rig;

const MODEL: &str = "a-model";

/// A model that says what it is, and is asked nothing.
struct Unasked {
    provider: InferenceProvider,
    sends_temperature: bool,
}

impl InferenceClient for Unasked {
    fn provider(&self) -> InferenceProvider {
        self.provider
    }

    fn model_id(&self) -> &str {
        MODEL
    }

    fn max_concurrency(&self) -> usize {
        unreachable!("nothing is asked of it")
    }

    fn verify_detection_yield(&self) -> bool {
        unreachable!("nothing is asked of it")
    }

    fn sends_temperature(&self) -> bool {
        self.sends_temperature
    }

    async fn limits(&self) -> Result<Limits, InferenceError> {
        unreachable!("nothing is asked of it")
    }

    async fn holds_to_a_schema(&self) -> Result<(), InferenceError> {
        unreachable!("nothing is asked of it")
    }

    async fn generate_text(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
    ) -> Result<InferenceResponse, InferenceError> {
        unreachable!("nothing is asked of it")
    }

    async fn generate_structured(
        &self,
        _prompt: &str,
        _max_tokens: u64,
        _temperature: f64,
        _element_schema: &Map<String, Value>,
    ) -> Result<StructuredResponse, InferenceError> {
        unreachable!("nothing is asked of it")
    }
}

/// A job of each case: its type, its params, and the requests it is asked
/// with.
fn jobs() -> Vec<(String, JobType, Value, Vec<Request>)> {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    worker_prompt_cases(&protocol)
        .expect("the table is read as its type")
        .cases
        .into_iter()
        .map(|case| match case {
            Case::Mark(case) => (case.name, JobType::Mark, case.params, case.requests),
            Case::Yield(case) => (case.name, JobType::Yield, case.params, case.requests),
        })
        .collect()
}

/// Whose request `asked` is, the temperature it carries, and the length it
/// asks for.
fn carried_by(asked: &Request) -> (InferenceProvider, Option<f64>, i64) {
    match asked {
        Request::Ollama(asked) => (
            InferenceProvider::Ollama,
            Some(asked.options.temperature),
            asked.options.num_predict,
        ),
        Request::Anthropic(asked) => (InferenceProvider::Anthropic, None, asked.max_tokens),
    }
}

#[tokio::test(start_paused = true)]
async fn a_job_is_done_with_its_engine_s_model_at_the_temperature_and_the_length_it_is_asked_with()
{
    let mut said_of = BTreeSet::new();
    for (name, job_type, params, requests) in jobs() {
        let rig = Rig::for_a_job();
        let (_claims, job) = rig.handed_over(job_type.as_str(), params, json!({})).await;
        for asked in &requests {
            let (provider, temperature, max_tokens) = carried_by(asked);
            let mut settings = BTreeMap::new();
            if let Some(temperature) = temperature {
                let temperature = InstrumentSettingsValue::Number(temperature);
                settings.insert("temperature".to_owned(), temperature);
            }
            // A detection asks for another length with each piece of its text, and states none.
            if job_type == JobType::Yield {
                let max_tokens = InstrumentSettingsValue::Number(max_tokens as f64);
                settings.insert("maxTokens".to_owned(), max_tokens);
            }
            said_of.insert(settings.keys().cloned().collect::<Vec<_>>().join(" "));
            let model = Unasked {
                provider,
                sends_temperature: temperature.is_some(),
            };
            assert_eq!(
                instrument(&model, &job),
                [Instrument {
                    name: MODEL.to_owned(),
                    provider: Some(provider.as_str().to_owned()),
                    version: None,
                    settings: (!settings.is_empty()).then_some(settings),
                }],
                "{name}"
            );
        }
    }
    // The cases are of a job of each type, with a model of each kind.
    let each = ["", "maxTokens", "maxTokens temperature", "temperature"];
    assert_eq!(said_of, BTreeSet::from(each.map(str::to_owned)));
}
