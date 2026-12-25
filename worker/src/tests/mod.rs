//! What the binary's parts do around a job's work, over the SDK's doubles
//! (`xynolog_worker_jobs::testing`). What a started Worker says, and the
//! order it starts in, are `tests/boot.rs`'s.

mod agent;
mod config;
mod engine;
mod held_job;
mod knowledge_base;
mod life;
mod telemetry;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Once};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::sync::watch;
use xynolog::service_tables::worker_messages;
use xynolog::types::{InferenceProvider, WorkerEngineConfig};
use xynolog_inference::client::{InferenceClient, InferenceResponse, Limits, StructuredResponse};
use xynolog_inference::error::InferenceError;
use xynolog_logging::testing::logged_by;
use xynolog_worker_jobs::testing::{Rig, SOURCE, job, window};
use xynolog_worker_typst::TypstCompiler;

use crate::agent::channels;
use crate::engine::{EngineAtWork, There};

/// How long what must happen is waited for, where the clock is the test's.
pub(super) const BEFORE_LONG: Duration = Duration::from_secs(5);

/// The text of the one resource here, which has one passage to highlight.
pub(super) const TEXT: &str = "Ada Lovelace wrote the first program, for the Analytical Engine.";

/// The agent, as the gateway here names it.
pub(super) const AGENT: &str = "did:web:test.local:agents:xynolog-worker";

/// A model that answers once its test lets it: the nth call with what it
/// finds nth, and any beyond them with the last.
pub(super) struct Model {
    named: &'static str,
    found: Vec<Vec<Value>>,
    asked: watch::Sender<usize>,
    answering: watch::Sender<bool>,
}

impl Model {
    /// One that finds each of `passages` to highlight, whenever it is asked.
    pub(super) fn finding(passages: &[&str]) -> Arc<Model> {
        Model::finding_in_turn(&[passages])
    }

    /// One that finds the first `passages` when it is first asked, and so on.
    pub(super) fn finding_in_turn(passages: &[&[&str]]) -> Arc<Model> {
        let each = |passages: &&[&str]| {
            passages
                .iter()
                .map(|passage| json!({ "exact": passage }))
                .collect()
        };
        Arc::new(Model {
            named: "a-model",
            found: passages.iter().map(each).collect(),
            asked: watch::Sender::new(0),
            answering: watch::Sender::new(true),
        })
    }

    /// One that finds nothing, and is called `named`.
    pub(super) fn called(named: &'static str) -> Arc<Model> {
        Arc::new(Model {
            named,
            ..Arc::into_inner(Model::finding(&[])).expect("its one holder")
        })
    }

    /// One that is asked and does not answer, until it is let.
    pub(super) fn silent() -> Arc<Model> {
        let model = Model::finding(&[]);
        model.answering.send_replace(false);
        model
    }

    /// Return once it has been asked `times`.
    pub(super) async fn asked(&self, times: usize) {
        let mut asked = self.asked.subscribe();
        before_long(asked.wait_for(|asked| *asked >= times))
            .await
            .expect("the model holds the sender");
    }

    pub(super) fn answer(&self) {
        self.answering.send_replace(true);
    }

    /// Wait to be let, and answer which call this is, from 0.
    async fn let_to_answer(&self) -> usize {
        let mut nth = 0;
        self.asked.send_modify(|asked| {
            nth = *asked;
            *asked += 1;
        });
        let mut answering = self.answering.subscribe();
        answering
            .wait_for(|answering| *answering)
            .await
            .expect("the model holds the sender");
        nth
    }
}

impl InferenceClient for Model {
    fn provider(&self) -> InferenceProvider {
        InferenceProvider::Ollama
    }

    fn model_id(&self) -> &str {
        self.named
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
        Ok(window(8192))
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
        self.let_to_answer().await;
        Ok(InferenceResponse {
            text: "A document.".to_owned(),
            stop_reason: "end_turn".to_owned(),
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
        let nth = self.let_to_answer().await;
        Ok(StructuredResponse {
            items: self.found[nth.min(self.found.len() - 1)].clone(),
            stop_reason: "end_turn".to_owned(),
            usage: None,
        })
    }
}

/// The crypto provider a client's requests are made with, which the binary
/// installs as it starts.
pub(super) fn able_to_ask() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        rustls::crypto::ring::default_provider()
            .install_default()
            .expect("none is installed");
    });
}

/// A key of `algorithm`, made for one test.
pub(super) fn made(algorithm: &[&str]) -> String {
    let made = Command::new("openssl")
        .args(["genpkey", "-quiet", "-algorithm"])
        .args(algorithm)
        .output()
        .expect("openssl runs");
    assert!(made.status.success(), "{made:?}");
    String::from_utf8(made.stdout).expect("a PEM is ASCII")
}

/// `expected`, which is over before long.
pub(super) async fn before_long<Expected: Future>(expected: Expected) -> Expected::Output {
    tokio::time::timeout(BEFORE_LONG, expected)
        .await
        .expect("it is over before long")
}

/// Let everything that can go on without time passing go on, and a little
/// time pass: what the gateway takes over a few replies.
pub(super) async fn a_little_passes() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// A knowledge base over the agent's own stream, with its one resource.
pub(super) fn knowledge_base() -> Rig {
    let rig = Rig::naming(&channels());
    rig.text("text/markdown", TEXT);
    rig
}

/// A job `id` to mark what `motivation` names.
pub(super) fn marking(id: &str, motivation: &str) -> Value {
    job(id, "mark", json!({ "motivation": motivation }), json!({}))
}

/// A job `id` to write a document of its own about the resource.
pub(super) fn generating(id: &str) -> Value {
    let source = json!({
        "@context": "https://schema.org",
        "@id": SOURCE,
        "name": "Source Doc",
        "representations": [],
    });
    let params = json!({
        "title": "Generated",
        "storageUri": format!("file://generated/{id}.md"),
        "context": {
            "focus": { "kind": "resource", "resource": source },
            "graph": { "nodes": [], "edges": [] },
            "metadata": {},
        },
    });
    job(id, "yield", params, json!({}))
}

/// The compiler of a job that makes no PDF.
pub(super) fn no_compiler() -> TypstCompiler {
    TypstCompiler::running(PathBuf::from("/no/compiler/is/here"))
}

/// Where the engines of the agent work, at the knowledge base of `rig`.
pub(super) fn at(rig: &Rig) -> Arc<There> {
    Arc::new(There {
        client: rig.client.clone(),
        kb: rig.kb.clone(),
        domain: "test.local".to_owned(),
        compiler: Arc::new(no_compiler()),
    })
}

/// The marks of `motivation`, as an entry of a knowledge base's `engines`
/// offers an engine them.
pub(super) fn marks(motivation: &str) -> Value {
    json!({ "jobType": "mark", "params": { "motivation": motivation } })
}

/// The engine `model` is, offered `jobs` at `rig`'s knowledge base.
pub(super) fn engine(rig: &Rig, model: &Arc<Model>, jobs: Value) -> Arc<EngineAtWork<Model>> {
    let stated: WorkerEngineConfig = serde_json::from_value(json!({
        "engine": { "provider": model.provider(), "model": model.named },
        "jobs": [jobs],
        "baseUrl": "http://127.0.0.1:1",
    }))
    .expect("an engine's entry");
    Arc::new(EngineAtWork::new(&stated, model.clone(), &rig.client))
}

/// The ids of the jobs `channel` was sent of, in order.
pub(super) fn jobs_of(rig: &Rig, channel: &str) -> Vec<String> {
    rig.sent(channel)
        .iter()
        .map(|said| said["jobId"].as_str().expect("a job's id").to_owned())
        .collect()
}

/// Every channel something was sent on, in order, reports of progress aside:
/// each is sent beside the job's other messages.
pub(super) fn sequence(rig: &Rig) -> Vec<String> {
    rig.transport
        .emitted()
        .into_iter()
        .map(|frame| frame.bus_frame.channel)
        .filter(|channel| channel != "job:report-progress")
        .collect()
}

/// The lines of the row named `row` of `logged` in Protocol's
/// `worker/messages`, of those `test` logged, as `saying` gives them. Each is
/// at the level its row states, and says what the row does and no more.
pub(super) fn said(test: &str, row: &str) -> Vec<Value> {
    let messages = worker_messages().expect("the SDK holds the table of what a Worker says");
    let row = messages
        .logged
        .iter()
        .find(|stated| stated.name == row)
        .unwrap_or_else(|| panic!("the table has no {row} row"));
    let stated: BTreeSet<&str> = row
        .fields
        .keys()
        .chain(&row.carries)
        .map(String::as_str)
        .chain(["level"])
        .collect();
    let lines = saying(test, &row.message);
    for line in &lines {
        let facts = line.as_object().expect("a line is an object");
        assert_eq!(line["level"], row.level.as_str(), "{}", row.name);
        assert_eq!(
            facts.keys().map(String::as_str).collect::<BTreeSet<_>>(),
            stated,
            "{}",
            row.name
        );
    }
    lines
}

/// The lines whose message is `message`, of those `test` logged: the level and
/// the facts of each, without the trace it was logged in.
pub(super) fn saying(test: &str, message: &str) -> Vec<Value> {
    logged_by(&format!("tests::{test}"))
        .into_iter()
        .filter(|line| line["message"] == message)
        .map(|mut line| {
            for aside in ["message", "trace_id", "span_id"] {
                line.remove(aside);
            }
            Value::Object(line)
        })
        .collect()
}
