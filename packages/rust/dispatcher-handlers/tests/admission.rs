//! Admission below the bus (protocol/contract/JOBS.md § `job:create`,
//! § `job:ask`): what the dispatcher itself makes of a job description,
//! whatever a gateway refused before it. A job's parameters are its
//! motivation's and no others; the job is held with them as they came, and
//! with what the dispatcher adds; what it is made from stands beside it; and
//! its id comes from who asks, about what, under which key, which Protocol's
//! `specs/src/jobs/id-cases.json` holds.

mod support;

use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use support::{ALICE, BOB, LARGEST_MESSAGE};
use xynolog::service_texts::{
    dispatcher_messages_refusals_entity_type_not_registered,
    dispatcher_messages_refusals_job_too_large,
    dispatcher_messages_refusals_tag_schema_not_registered,
    dispatcher_messages_refusals_yield_parameter,
};
use xynolog::testing::as_id;
use xynolog::types::{
    Job, JobAppendCommand, JobAppendOkResponse, JobParams, JobPending, JobRecord, TagSchema,
};
use xynolog_dispatcher_handlers::admission::{admit, admit_asked, job_id};
use xynolog_dispatcher_handlers::archivist::{Archivist, Unrecorded};
use xynolog_dispatcher_handlers::refusal::Refusal;
use xynolog_dispatcher_handlers::room::at_its_largest;
use xynolog_protocol_data::jobs_id_cases;

/// A knowledge base that registers two entity types and one tag schema.
struct Registered;

fn irac() -> TagSchema {
    serde_json::from_value(json!({
        "id": "irac", "name": "IRAC", "description": "Issue, rule, application, conclusion",
        "domain": "legal",
        "tags": [{ "name": "Issue", "description": "The question", "examples": ["Whether"] }],
    }))
    .expect("a tag schema")
}

impl Archivist for Registered {
    async fn entity_types(&self) -> Result<Vec<String>, Refusal> {
        Ok(vec!["Person".to_owned(), "Place".to_owned()])
    }

    async fn tag_schemas(&self) -> Result<Vec<TagSchema>, Refusal> {
        Ok(vec![irac()])
    }

    async fn append(
        &self,
        _: &JobAppendCommand,
        _: Duration,
    ) -> Result<JobAppendOkResponse, Unrecorded> {
        panic!("a job that is asked for has no event of its own")
    }
}

/// Alice asks for `job`.
fn create(job: Value) -> Value {
    json!({ "key": "a-key", "job": job, "_userId": ALICE })
}

fn mark(params: Value) -> Value {
    json!({ "jobType": "mark", "resourceId": "res-1", "params": params })
}

fn context() -> Value {
    json!({
        "focus": { "kind": "resource", "resource": {
            "@context": "https://schema.org", "@id": "res-focus", "name": "The source",
            "representations": [{ "rel": "display", "mediaType": "text/plain", "checksum": "ab12" }],
        } },
        "graph": { "nodes": [], "edges": [] },
        "metadata": {},
    })
}

fn yielding(more: Value) -> Value {
    let mut params = json!({ "yields": "resource", "title": "Ouranos", "storageUri": "file://ouranos.md", "context": context() });
    for (name, value) in more.as_object().expect("an object") {
        params[name] = value.clone();
    }
    json!({ "jobType": "yield", "params": params })
}

/// A job for the text of a PDF.
fn text(more: Value) -> Value {
    let mut params = json!({ "yields": "anchored-text", "mediaType": "application/pdf" });
    for (name, value) in more.as_object().expect("an object") {
        params[name] = value.clone();
    }
    json!({ "jobType": "yield", "resourceId": "res-1", "params": params })
}

async fn recorded(job: Value) -> JobRecord {
    admit(create(job), &Registered, LARGEST_MESSAGE)
        .await
        .expect("the job is admitted")
}

fn waiting(record: JobRecord) -> JobPending {
    match record.job {
        Job::JobPending(job) => job,
        other => panic!("a job that is asked for waits, not {other:?}"),
    }
}

async fn admitted(job: Value) -> JobPending {
    waiting(recorded(job).await)
}

async fn refused(job: Value) -> String {
    admit(create(job), &Registered, LARGEST_MESSAGE)
        .await
        .expect_err("the job is refused")
        .message
}

/// The parameters a job is held with that are not a property of its own:
/// the ones its `job:create` gave it.
fn as_sent(job: &JobPending) -> Value {
    Value::Object(job.params.rest.clone())
}

#[tokio::test]
async fn a_mark_job_is_held_with_its_parameters_as_they_came_and_its_resource() {
    let params = json!({ "motivation": "assessing", "tone": "critical", "density": 3 });
    let job = admitted(mark(params.clone())).await;
    assert_eq!(job.metadata.r#type.as_str(), "mark");
    assert_eq!(job.metadata.max_retries, 1);
    assert_eq!(job.metadata.revision, 1);
    assert_eq!(job.params.resource_id, "res-1");
    assert_eq!(as_sent(&job), params);
    assert_eq!(job.params.schema, None);
}

#[tokio::test]
async fn a_parameter_a_mark_job_does_not_take_is_refused_and_says_which() {
    for (params, unknown) in [
        (
            json!({ "motivation": "linking", "entityTypes": ["Person"], "instructions": "x" }),
            "instructions",
        ),
        (
            json!({ "motivation": "highlighting", "tone": "scholarly" }),
            "tone",
        ),
    ] {
        let message = refused(mark(params)).await;
        assert!(
            message.starts_with("a job:create that is not a JobCreateCommand: ")
                && message.contains(&format!("unknown field `{unknown}`")),
            "{message}"
        );
    }
}

#[tokio::test]
async fn a_mark_job_that_lacks_what_its_motivation_needs_or_states_none_is_refused() {
    for (params, why) in [
        (
            json!({ "motivation": "tagging", "categories": ["Issue"] }),
            "missing field `schemaId`",
        ),
        (
            json!({ "motivation": "linking" }),
            "missing field `entityTypes`",
        ),
        (json!({}), "a MarkJobParams states a `motivation`"),
        (
            json!({ "motivation": "bookmarking" }),
            "a MarkJobParams states a `motivation`",
        ),
    ] {
        let message = refused(mark(params)).await;
        assert!(message.contains(why), "{message}");
    }
}

#[tokio::test]
async fn a_tagging_job_is_held_with_its_schema_beside_its_schema_id() {
    let params = json!({ "motivation": "tagging", "schemaId": "irac", "categories": ["Issue"] });
    let job = admitted(mark(params.clone())).await;
    assert_eq!(job.params.resource_id, "res-1");
    assert_eq!(job.params.schema, Some(irac()));
    // What the caller sent is held as it came, its `schemaId` with it.
    assert_eq!(as_sent(&job), params);

    assert_eq!(
        refused(mark(
            json!({ "motivation": "tagging", "schemaId": "nope", "categories": ["Issue"] })
        ))
        .await,
        dispatcher_messages_refusals_tag_schema_not_registered("nope")
    );
}

/// What the dispatcher adds to a job it holds is its own to state: a caller
/// that states one of them, whatever the job, is refused. The names are the
/// generated type's, so one the spec adds is asked here too.
#[tokio::test]
async fn a_caller_states_nothing_the_dispatcher_adds_to_the_job_it_holds() {
    let held = JobParams {
        schema: Some(irac()),
        ..JobParams::new("res-caller".parse().expect("a resource id"))
    };
    let Value::Object(added) = serde_json::to_value(held).expect("held params serialize") else {
        panic!("held params are an object");
    };
    assert_eq!(added.len(), 2, "its resource and its schema: {added:?}");

    for (name, value) in added {
        let mut tagging =
            json!({ "motivation": "tagging", "schemaId": "irac", "categories": ["Issue"] });
        tagging[&name] = value.clone();
        let message = refused(mark(tagging)).await;
        assert!(
            message.contains(&format!("unknown field `{name}`")),
            "{message}"
        );

        let mut stated = serde_json::Map::new();
        stated.insert(name.clone(), value);
        assert_eq!(
            refused(yielding(Value::Object(stated))).await,
            dispatcher_messages_refusals_yield_parameter(&name)
        );
    }
}

#[tokio::test]
async fn a_linking_jobs_entity_types_are_the_knowledge_bases() {
    admitted(mark(
        json!({ "motivation": "linking", "entityTypes": ["Place", "Person"] }),
    ))
    .await;
    assert_eq!(
        refused(mark(
            json!({ "motivation": "linking", "entityTypes": ["Person", "Unicorn", "Dragon"] })
        ))
        .await,
        dispatcher_messages_refusals_entity_type_not_registered("Unicorn, Dragon")
    );
}

#[tokio::test]
async fn a_yield_job_is_about_its_contexts_focus_and_its_context_stands_beside_it() {
    let record = recorded(yielding(
        json!({ "prompt": "in one page", "maxTokens": 800 }),
    ))
    .await;
    assert_eq!(json!(record.context), context());
    let job = waiting(record);
    assert_eq!(job.metadata.r#type.as_str(), "yield");
    assert_eq!(job.metadata.max_retries, 1);
    assert_eq!(job.params.resource_id, "res-focus");
    assert_eq!(job.params.annotation_id, None);
    assert_eq!(job.params.schema, None);
    assert_eq!(
        as_sent(&job),
        json!({ "yields": "resource", "title": "Ouranos", "storageUri": "file://ouranos.md", "prompt": "in one page", "maxTokens": 800 })
    );
}

/// The annotation is the reference the resource is made for.
#[tokio::test]
async fn a_yield_job_whose_context_focuses_on_an_annotation_is_held_with_its_id() {
    let job = admitted(yielding(json!({ "context": {
        "focus": {
            "kind": "annotation",
            "annotation": {
                "@context": "http://www.w3.org/ns/anno.jsonld", "type": "Annotation",
                "id": "ann-1", "motivation": "linking", "target": "res-focus",
                "created": "2026-10-07T00:00:00.000Z",
            },
            "sourceResource": context()["focus"]["resource"],
        },
        "graph": { "nodes": [], "edges": [] },
        "metadata": {},
    } })))
    .await;
    assert_eq!(job.params.resource_id, "res-focus");
    assert_eq!(json!(job.params)["annotationId"], "ann-1");
    assert_eq!(
        as_sent(&job),
        json!({ "yields": "resource", "title": "Ouranos", "storageUri": "file://ouranos.md" })
    );
}

#[tokio::test]
async fn a_parameter_a_job_for_a_resource_does_not_take_is_refused_by_name() {
    assert_eq!(
        refused(yielding(json!({ "referenceId": "ann-1" }))).await,
        dispatcher_messages_refusals_yield_parameter("referenceId")
    );
    assert_eq!(
        refused(yielding(
            json!({ "resourceId": "res-caller", "schemaId": "irac" })
        ))
        .await,
        dispatcher_messages_refusals_yield_parameter("resourceId, schemaId")
    );
    let beside = {
        let mut payload = yielding(json!({}));
        payload["resourceId"] = json!("res-caller");
        payload
    };
    let message = refused(beside).await;
    assert!(message.contains("names a resourceId"), "{message}");
    assert_eq!(
        refused(yielding(json!({ "entityTypes": ["Unicorn"] }))).await,
        dispatcher_messages_refusals_entity_type_not_registered("Unicorn")
    );
}

/// Of a text that was made before.
const CHECKSUM: &str = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

#[tokio::test]
async fn a_job_for_a_text_is_about_the_resource_it_names_and_is_tried_again() {
    let job = admitted(text(json!({ "replaces": CHECKSUM }))).await;
    assert_eq!(job.metadata.r#type.as_str(), "yield");
    assert_eq!(job.metadata.max_retries, 1);
    assert_eq!(job.metadata.rule, None);
    assert_eq!(job.params.resource_id, "res-1");
    let sent =
        json!({ "yields": "anchored-text", "mediaType": "application/pdf", "replaces": CHECKSUM });
    assert_eq!(as_sent(&job), sent);

    let mut of_none = text(json!({}));
    of_none
        .as_object_mut()
        .expect("an object")
        .remove("resourceId");
    let message = refused(of_none).await;
    assert!(message.contains("names no resourceId"), "{message}");
}

const RULES_JOB: &str = "job-0123456789abcdef0123456789abcdef";

/// The Steward's command for `job`, which nobody is behind.
fn ask(job: Value) -> Value {
    json!({
        "_userId": "did:web:example.org:users:the-steward",
        "jobId": RULES_JOB, "requester": ALICE, "rule": "resource-text", "job": job,
    })
}

#[tokio::test]
async fn a_job_a_rule_asks_for_has_the_id_and_the_requester_the_ask_names_and_says_which_rule() {
    let asked = admit_asked(ask(text(json!({}))), &Registered, LARGEST_MESSAGE)
        .await
        .expect("the job is admitted");
    let asked = waiting(asked);
    assert_eq!(asked.metadata.id, RULES_JOB);
    assert_eq!(asked.metadata.user_id, ALICE);
    assert_eq!(json!(asked.metadata)["rule"], "resource-text");

    // In all else it is the job its requester would have asked for.
    let mut created = admitted(text(json!({}))).await;
    created.metadata.id = asked.metadata.id.clone();
    created.metadata.rule = asked.metadata.rule;
    created.metadata.created = asked.metadata.created.clone();
    assert_eq!(asked, created);
}

#[tokio::test]
async fn an_ask_is_refused_as_the_same_create_would_be() {
    for job in [
        yielding(json!({ "referenceId": "ann-1" })),
        mark(json!({ "motivation": "linking", "entityTypes": ["Unicorn"] })),
        mark(json!({ "motivation": "tagging", "schemaId": "nope", "categories": ["Issue"] })),
    ] {
        let refusal = admit_asked(ask(job.clone()), &Registered, LARGEST_MESSAGE)
            .await
            .expect_err("the job is refused");
        assert_eq!(refusal.message, refused(job).await);
    }
    let message = admit_asked(
        json!({ "job": text(json!({})) }),
        &Registered,
        LARGEST_MESSAGE,
    )
    .await
    .expect_err("the ask is refused")
    .message;
    assert!(
        message.starts_with("a job:ask that is not a JobAskCommand: "),
        "{message}"
    );
}

#[tokio::test]
async fn a_create_that_says_a_rule_asked_is_refused() {
    let mut stated = create(text(json!({})));
    stated["rule"] = json!("resource-text");
    let message = admit(stated, &Registered, LARGEST_MESSAGE)
        .await
        .expect_err("the job is refused")
        .message;
    assert!(message.contains("unknown field `rule`"), "{message}");
}

#[tokio::test]
async fn a_job_says_whom_it_was_asked_of_by_name() {
    let mut asking = create(text(json!({})));
    asking["askedOf"] = json!(BOB);
    let record = admit(asking, &Registered, LARGEST_MESSAGE).await;
    let job = waiting(record.expect("the job is admitted"));
    assert_eq!(job.metadata.asked_of, Some(as_id(BOB)));
    assert_eq!(admitted(text(json!({}))).await.metadata.asked_of, None);
}

#[test]
fn a_jobs_id_comes_from_who_asks_about_what_under_which_key() {
    let table = jobs_id_cases(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol"))
        .expect("the table reads as its type");
    assert!(!table.cases.is_empty(), "the table states no case");
    for case in &table.cases {
        assert_eq!(
            job_id(
                &as_id(&case.requester),
                &as_id(&case.resource_id),
                &case.key
            ),
            case.id.as_str(),
            "{}",
            case.why
        );
    }
}

/// Whoever holds a job is answered with all of it, however long it gets: one
/// that a message could not carry by its end is not admitted.
#[tokio::test]
async fn a_job_that_could_outgrow_a_message_by_its_end_is_refused() {
    let categories = |many: usize| {
        let named: Vec<String> = (0..many).map(|n| format!("category-{n}")).collect();
        mark(json!({ "motivation": "tagging", "schemaId": "irac", "categories": named }))
    };
    let record = recorded(categories(8)).await;
    let largest = at_its_largest(&record);
    assert!(at_its_largest(&recorded(categories(9)).await) > largest);
    let within = |largest| admit(create(categories(8)), &Registered, largest);
    // Two are admitted at different times, which are written as long.
    within(largest).await.expect("it is carried");
    assert_eq!(
        within(largest - 1).await.expect_err("it is not").message,
        dispatcher_messages_refusals_job_too_large()
    );
}
