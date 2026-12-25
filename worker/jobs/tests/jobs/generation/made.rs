//! A `yield` job done on the rig, what it uploaded and what it left.

use std::path::Path;

use serde_json::{Value, json};
use xynolog::claims::{Claims, HeldJob, HeldYieldJob};
use xynolog::protocol_data::smelter_extraction_cases;
use xynolog::testing::ContentCall;
use xynolog::types::{GenerationJobParams, PutBinaryRequest, ResourceId, YieldJobResult};
use xynolog_worker_jobs::failure::WorkError;
use xynolog_worker_jobs::generation::generate;
use xynolog_worker_jobs::work::{AtWork, Ended};

use super::compiler::Compiler;
use super::writer::Writer;
use xynolog_worker_jobs::testing::{Rig, SOURCE, instrument, report, sent_between_threads};

/// The id the gateway's double gives the first resource uploaded to it.
pub const NEW: &str = "test-content-1";

/// What a generation may weigh, in bytes: the largest PDF a Smelter reads, as
/// Protocol's `specs/src/smelter/extraction-cases.json` states it.
pub fn budget() -> usize {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let cases = smelter_extraction_cases(&protocol).expect("the table is read as its type");
    usize::try_from(cases.largest_pdf_bytes).expect("a size")
}

/// What is said of one that weighs a byte more.
pub fn over_budget() -> String {
    let budget = budget();
    format!(
        "Generated artifact exceeds the output byte budget: {} bytes > {budget}. Refusing a runaway generation.",
        budget + 1
    )
}

/// What the context shows a model: the source, and one resource beside it.
pub fn context() -> Value {
    json!({
        "focus": {
            "kind": "resource",
            "resource": {
                "@context": "https://schema.org", "@id": SOURCE, "name": "Source Doc",
                "representations": [],
            },
        },
        "graph": {
            "nodes": [
                { "id": SOURCE, "type": "resource", "label": "Source Doc" },
                { "id": "ctx-9", "type": "resource", "label": "Context Doc" },
            ],
            "edges": [],
        },
        "metadata": {},
    })
}

/// A context that shows a model a passage of each of `annotations`, which are
/// on `ctx-9`, so that each may be cited.
pub fn context_showing(annotations: &[&str]) -> Value {
    let passages: Vec<Value> = annotations
        .iter()
        .map(|annotation| {
            json!({
                "text": "A passage.", "resourceId": "ctx-9", "resourceName": "Context Doc",
                "annotationId": annotation, "score": 0.9,
            })
        })
        .collect();
    let mut context = context();
    context["semanticContext"] = json!({ "similar": passages });
    context
}

/// A job about the source that states `stated`, beside what every job does.
pub fn job(stated: Value) -> Value {
    let mut params = json!({
        "title": "Generated", "storageUri": "file://generated/out.md", "context": context(),
    });
    let Value::Object(stated) = stated else {
        panic!("what a job states is an object")
    };
    params.as_object_mut().expect("an object").extend(stated);
    params
}

/// A job for a PDF that states `stated`.
pub fn pdf_job(stated: Value) -> Value {
    let mut params = job(json!({
        "storageUri": "file://generated/out.pdf", "outputMediaType": "application/pdf",
    }));
    let Value::Object(stated) = stated else {
        panic!("what a job states is an object")
    };
    params.as_object_mut().expect("an object").extend(stated);
    params
}

pub fn params_of(job: &Value) -> GenerationJobParams {
    serde_json::from_value(job.clone()).expect("a yield job's params")
}

// ── the reports of a generation ─────────────────────────────────────────

pub fn generating() -> Value {
    report(5, json!({ "code": "generating-resource" }), json!({}))
}

pub fn creating() -> Value {
    report(95, json!({ "code": "creating-resource" }), json!({}))
}

pub fn complete(truncated: bool) -> Value {
    report(
        100,
        json!({ "code": "complete-generated", "truncated": truncated }),
        json!({}),
    )
}

// ── a job, done ─────────────────────────────────────────────────────────

/// How a job a test ran ended.
pub struct Made(pub Result<Ended<YieldJobResult>, WorkError>);

impl Made {
    /// The job's result, as the wire carries it.
    pub fn result(&self) -> Value {
        match &self.0 {
            Ok(Ended::Completed(result)) => serde_json::to_value(result).expect("a result"),
            Ok(Ended::Cancelled(_)) => panic!("the job was cancelled"),
            Err(failure) => panic!("the job failed: {}", failure.words()),
        }
    }

    pub fn failure(&self) -> &WorkError {
        match &self.0 {
            Err(failure) => failure,
            Ok(_) => panic!("the job did not fail"),
        }
    }

    /// Holds that a cancellation stopped the job. It has no units to name.
    pub fn was_cancelled(&self) {
        match &self.0 {
            Ok(Ended::Cancelled(units)) => assert_eq!(units, &Vec::<String>::new()),
            Ok(Ended::Completed(result)) => panic!("the job completed: {result:?}"),
            Err(failure) => panic!("the job failed: {}", failure.words()),
        }
    }
}

/// A `yield` job done on a rig, and what it left there.
pub trait DoesYieldJobs {
    /// The job, handed over by a real claim, and the claiming it is held by.
    async fn yielding(&self, params: Value) -> (Claims, HeldYieldJob);

    /// Do a job for a text: one the compiler has no part in.
    async fn written(&self, params: Value, writer: &Writer) -> Made;

    /// Do a job, for a PDF that `compiler` makes.
    async fn compiled(&self, params: Value, writer: &Writer, compiler: &Compiler) -> Made;

    /// Do the job `held` is.
    async fn generated(&self, held: &HeldYieldJob, writer: &Writer, compiler: &Compiler) -> Made;

    /// Each upload, with the bytes it sent.
    fn uploads(&self) -> Vec<(PutBinaryRequest, Vec<u8>)>;

    /// The one upload.
    fn uploaded(&self) -> (PutBinaryRequest, Vec<u8>);

    /// The text of the one upload.
    fn document(&self) -> String;

    /// The annotations committed on the new resource: its citations.
    fn citations(&self) -> Vec<Value>;

    /// How often a PDF's text was asked for, each time the new resource's.
    fn text_asks(&self) -> usize;
}

impl DoesYieldJobs for Rig {
    async fn yielding(&self, params: Value) -> (Claims, HeldYieldJob) {
        match self.handed_over("yield", params, json!({})).await {
            (claims, HeldJob::Yield(job)) => (claims, job),
            (_, HeldJob::Mark(_)) => panic!("a mark job was handed over"),
        }
    }

    async fn written(&self, params: Value, writer: &Writer) -> Made {
        self.compiled(params, writer, &Compiler::recording()).await
    }

    async fn compiled(&self, params: Value, writer: &Writer, compiler: &Compiler) -> Made {
        let (_claims, held) = self.yielding(params).await;
        self.generated(&held, writer, compiler).await
    }

    async fn generated(&self, held: &HeldYieldJob, writer: &Writer, compiler: &Compiler) -> Made {
        let instrument = instrument();
        let at = AtWork {
            client: &self.client,
            kb: &self.kb,
            model: writer,
            instrument: &instrument,
        };
        Made(sent_between_threads(generate(&at, held, &compiler.program)).await)
    }

    fn uploads(&self) -> Vec<(PutBinaryRequest, Vec<u8>)> {
        self.content
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                ContentCall::PutBinary { request, bytes, .. } => Some((*request, bytes.to_vec())),
                _ => None,
            })
            .collect()
    }

    fn uploaded(&self) -> (PutBinaryRequest, Vec<u8>) {
        let [upload] = &self.uploads()[..] else {
            panic!("the job uploads once")
        };
        upload.clone()
    }

    fn document(&self) -> String {
        String::from_utf8(self.uploaded().1).expect("a text is UTF-8")
    }

    fn citations(&self) -> Vec<Value> {
        self.commits()
            .into_iter()
            .filter(|(resource, _)| resource == NEW)
            .flat_map(|(_, batch)| batch)
            .collect()
    }

    fn text_asks(&self) -> usize {
        let asked: Vec<ResourceId> = self
            .content
            .calls()
            .into_iter()
            .filter_map(|call| match call {
                ContentCall::GetAnchoredText(resource) => Some(resource),
                _ => None,
            })
            .collect();
        assert!(asked.iter().all(|resource| resource.as_str() == NEW));
        asked.len()
    }
}

/// The body of a citation of `resource`: of `passage` of it, or of the whole.
pub fn citing(resource: &str, passage: Option<&Value>) -> Value {
    let mut body = json!({ "type": "SpecificResource", "source": resource, "purpose": "linking" });
    if let Some(passage) = passage {
        body["selector"] = passage.clone();
    }
    body
}

/// How many citations a job's `result` says it made, and how many it says it
/// did not.
pub fn counted(result: &Value) -> (u64, u64) {
    let count = |of: &str| result[of].as_u64().expect("a count");
    (count("citations"), count("citationsDropped"))
}

/// The resource each citation cites, with its words.
pub fn cited(citations: &[Value]) -> Vec<(&str, &str)> {
    citations
        .iter()
        .map(|citation| {
            let cited = citation["body"]["source"].as_str().expect("a source");
            (cited, xynolog_worker_jobs::testing::quoted(citation))
        })
        .collect()
}
