//! The failures Protocol's `worker/failure-class-cases` names of a driver,
//! each built from what a case states, and the words each says
//! (`test_interface.py`). And those it names of none, which a worker leaves
//! unclassed: what each says, and what each keeps of its cause.
//!
//! Which class a worker reports a failure as is the worker's to hold, by the
//! same table, in its own tests: here are only the names and the members.

use std::collections::BTreeSet;
use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::json;
use xynolog::protocol_data::{
    WorkerFailureClassCasesFailure, WorkerFailureClassCasesStatus, worker_failure_class_cases,
};
use xynolog::service_texts::{
    worker_messages_details_not_json, worker_messages_errors_generation_failed,
    worker_messages_errors_limits_unstated, worker_messages_errors_no_structured_outputs,
    worker_messages_errors_over_window, worker_messages_errors_refused,
    worker_messages_errors_unreadable, worker_messages_errors_withheld,
};
use xynolog_inference::error::{
    InferenceError, LimitsUnstatedError, OverWindowError, ProviderFailedError, ProviderStatusError,
    ProviderUnansweredError, ProviderWithheldError, StructuredReadError,
    StructuredUnsupportedError,
};
use xynolog_inference::estimate::OverWindow;
use xynolog_inference::schema::{Dialect, array_schema};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// The failures the table names that are the worker's own, and no driver's.
const OF_THE_WORKER: [&str; 3] = [
    "DeterministicJobError",
    "YieldCollapseError",
    "InferenceTimeoutError",
];

/// The name the table gives `failure`. A failure that is no driver's
/// classed one has none.
fn named(failure: &InferenceError) -> Option<&'static str> {
    let named = match failure {
        InferenceError::StructuredRead(_) => std::any::type_name::<StructuredReadError>(),
        InferenceError::StructuredUnsupported(_) => {
            std::any::type_name::<StructuredUnsupportedError>()
        }
        InferenceError::ProviderStatus(_) => std::any::type_name::<ProviderStatusError>(),
        InferenceError::ProviderWithheld(_) => std::any::type_name::<ProviderWithheldError>(),
        InferenceError::OverWindow(_) => std::any::type_name::<OverWindowError>(),
        InferenceError::ProviderUnanswered(_)
        | InferenceError::ProviderFailed(_)
        | InferenceError::LimitsUnstated(_)
        | InferenceError::ElementSchema(_) => return None,
    };
    named.rsplit("::").next()
}

#[test]
fn the_failures_the_failure_class_table_names_of_a_driver_are_the_ones_declared_here() {
    let cases = worker_failure_class_cases(&protocol())
        .expect("the failure-class table is read as its type")
        .cases;
    let described: Vec<_> = cases
        .into_iter()
        .filter_map(|case| match case.failure {
            Some(WorkerFailureClassCasesFailure::Object(failure)) => Some(failure),
            _ => None,
        })
        .collect();
    let of_a_driver: BTreeSet<String> = described
        .iter()
        .filter_map(|failure| failure.name.clone())
        .filter(|name| !OF_THE_WORKER.contains(&name.as_str()))
        .collect();
    assert!(
        !of_a_driver.is_empty(),
        "the table names no failure of a driver: this gate reads nothing"
    );

    // Each is built from what a case states, and is the variant the table names.
    let mut built = BTreeSet::new();
    for failure in &described {
        let error: InferenceError = match failure.name.as_deref() {
            Some("ProviderStatusError") => {
                let Some(WorkerFailureClassCasesStatus::Integer(status)) = failure.status else {
                    panic!("a refusal states its status as a number: {failure:?}");
                };
                let status = u16::try_from(status).expect("a status is an HTTP status");
                let refused = ProviderStatusError::new("refused".to_owned(), status);
                assert_eq!(refused.status, status);
                refused.into()
            }
            Some("StructuredReadError") => {
                let stop_reason = failure
                    .stop_reason
                    .as_deref()
                    .expect("an unread reply states why the model stopped");
                let unread =
                    StructuredReadError::new(&worker_messages_details_not_json(), stop_reason);
                assert_eq!(unread.stop_reason, stop_reason);
                unread.into()
            }
            Some("ProviderWithheldError") => {
                let withheld =
                    ProviderWithheldError::new("refusal".to_owned(), "refusal".to_owned());
                assert_eq!(withheld.reason, "refusal");
                withheld.into()
            }
            Some("StructuredUnsupportedError") => {
                StructuredUnsupportedError::new(worker_messages_errors_no_structured_outputs("m"))
                    .into()
            }
            Some("OverWindowError") => OverWindowError::new(
                "m",
                OverWindow {
                    prompt_tokens: 1549,
                    max_tokens: 500,
                    context_tokens: 2048,
                },
            )
            .into(),
            Some(name) if OF_THE_WORKER.contains(&name) => continue,
            Some(name) => panic!("the table names {name}, which is declared nowhere here"),
            None => continue,
        };
        let name = named(&error).expect("a failure the table names is a classed one");
        assert_eq!(Some(name), failure.name.as_deref());
        built.insert(name.to_owned());
    }
    assert_eq!(built, of_a_driver);
}

#[test]
fn a_reply_that_cannot_be_read_says_why_and_carries_the_stop_reason() {
    let unread = StructuredReadError::new(&worker_messages_details_not_json(), "max_tokens");
    assert_eq!(
        unread.to_string(),
        worker_messages_errors_unreadable(&worker_messages_details_not_json(), "max_tokens")
    );
    assert_eq!(unread.stop_reason, "max_tokens");
    assert_eq!(
        InferenceError::from(unread.clone()).to_string(),
        unread.to_string()
    );
}

#[test]
fn a_structured_generation_a_model_is_not_known_to_hold_to_a_schema_is_refused_in_its_drivers_words_and_carries_nothing_else()
 {
    let refusal = worker_messages_errors_no_structured_outputs("claude-legacy");
    let unsupported = StructuredUnsupportedError::new(refusal.clone());
    assert_eq!(unsupported.to_string(), refusal);
    // Whoever has it holds the client, which says its model: the failure carries its words and nothing else.
    assert_eq!(size_of::<StructuredUnsupportedError>(), size_of::<String>());
    assert_eq!(InferenceError::from(unsupported).to_string(), refusal);
}

#[test]
fn a_refusal_carries_the_status_as_a_number() {
    let refusal = worker_messages_errors_refused("Ollama", "503", "loading");
    let refused = ProviderStatusError::new(refusal.clone(), 503);
    assert_eq!(refused.to_string(), refusal);
    assert_eq!(refused.status, 503);
    assert_eq!(InferenceError::from(refused).to_string(), refusal);
}

#[test]
fn an_answer_withheld_carries_the_providers_word_for_what_it_did() {
    let withheld = worker_messages_errors_withheld(
        "refusal",
        " (cyber): This request could enable cyber harm.",
    );
    let error = ProviderWithheldError::new(withheld.clone(), "refusal".to_owned());
    assert_eq!(error.to_string(), withheld);
    assert_eq!(error.reason, "refusal");
    assert_eq!(InferenceError::from(error).to_string(), withheld);
}

#[test]
fn a_request_that_went_unanswered_says_what_was_asked_and_keeps_what_ended_it_as_its_source() {
    // Its words are its own, and the cause's are its source's alone: a log line that follows the
    // chain says each once.
    let ended = io::Error::new(io::ErrorKind::ConnectionReset, "connection reset by peer");
    let unanswered =
        ProviderUnansweredError::new("the window of m was asked for".to_owned(), ended);
    assert_eq!(unanswered.to_string(), "the window of m was asked for");

    let failure = InferenceError::from(unanswered);
    assert_eq!(failure.to_string(), "the window of m was asked for");
    let cause = failure.source().expect("what ended the request is kept");
    assert_eq!(cause.to_string(), "connection reset by peer");
    assert_eq!(
        cause.downcast_ref::<io::Error>().map(io::Error::kind),
        Some(io::ErrorKind::ConnectionReset)
    );
}

#[test]
fn a_generation_its_provider_says_failed_says_so_in_its_drivers_words_with_no_cause() {
    let failed = worker_messages_errors_generation_failed("Anthropic", "overloaded_error", "");
    let failure = InferenceError::from(ProviderFailedError::new(failed.clone()));
    assert_eq!(failure.to_string(), failed);
    assert!(failure.source().is_none(), "{:?}", failure.source());
}

#[test]
fn limits_a_provider_did_not_state_fail_in_its_drivers_words_with_no_cause() {
    let unstated = worker_messages_errors_limits_unstated("m", "Ollama's /api/show");
    let error = LimitsUnstatedError::new(unstated.clone());
    assert_eq!(error.to_string(), unstated);
    assert_eq!(size_of::<LimitsUnstatedError>(), size_of::<String>());

    let failure = InferenceError::from(error);
    assert_eq!(failure.to_string(), unstated);
    assert!(failure.source().is_none(), "{:?}", failure.source());
}

#[test]
fn a_schema_no_provider_is_sent_says_what_of_it_is_not_with_no_cause() {
    let element =
        json!({"type": "object", "properties": {"kind": {"type": "string", "const": "a"}}});
    let element = element.as_object().expect("a schema");
    let unsent = array_schema(element, Dialect::AsWrittenPlainEnums).expect_err("a const");
    let failure = InferenceError::from(unsent.clone());
    assert_eq!(failure.to_string(), unsent.to_string());
    assert!(failure.source().is_none(), "{:?}", failure.source());
}

#[test]
fn a_generation_over_its_models_window_says_what_was_over_with_no_cause() {
    let over = OverWindow {
        prompt_tokens: 1549,
        max_tokens: 500,
        context_tokens: 2048,
    };
    let failure = InferenceError::from(OverWindowError::new("m", over));
    assert_eq!(
        failure.to_string(),
        worker_messages_errors_over_window("1549", "500", "m", "2048")
    );
    assert!(failure.source().is_none(), "{:?}", failure.source());
}
