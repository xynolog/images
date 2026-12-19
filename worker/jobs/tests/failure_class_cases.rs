//! The class a job's failure is reported in, held to Protocol's
//! `specs/src/worker/failure-class-cases.json`.
//!
//! It is the table every worker's classification runs, so that a failure is
//! reported in one class whichever language the worker is written in. Each
//! case is a failure raised here as the worker meets it: a failure of the
//! worker's or of a client's as that failure, a status as the gateway's
//! refusal, an abort as the job's task torn down, and something thrown that
//! is no failure as that task panicking with it.

use std::any::Any;
use std::future::pending;
use std::io;
use std::panic::resume_unwind;
use std::path::Path;

use xynolog::errors::{
    BusRequestError, BusRequestErrorCode, TransportError, TransportErrorCode, XynologError,
};
use xynolog::protocol_data::{
    WorkerFailureClassCasesFailure, WorkerFailureClassCasesObject, WorkerFailureClassCasesStatus,
    worker_failure_class_cases,
};
use xynolog::retry::{JOB, RetryFacts};
use xynolog_inference::error::{
    InferenceError, LimitsUnstatedError, OverWindowError, ProviderStatusError,
    ProviderUnansweredError, ProviderWithheldError, StructuredReadError,
    StructuredUnsupportedError,
};
use xynolog_inference::estimate::OverWindow;
use xynolog_worker_jobs::failure::{
    CallError, DeterministicJobError, UnderReportedPiece, WorkError, YieldCollapseError,
};
use xynolog_worker_jobs::inference_call::InferenceTimeoutError;

const SAID: &str = "described by the table";

/// The one case no failure here is: every failure that carries a status
/// carries a number, so text that looks like one has nothing to be put on.
const NOT_RAISED: &str = "a status is a number: text that looks like one is not read as one";

fn inference(failure: impl Into<InferenceError>) -> WorkError {
    WorkError::Call(CallError::Inference(failure.into()))
}

fn refused_by_the_gateway(status: u16) -> WorkError {
    WorkError::Gateway(XynologError::Transport(TransportError::of_status(
        SAID, status, None,
    )))
}

/// The failure of a job whose task its worker tore down with `held` in hand.
async fn torn_down(held: impl Send + 'static) -> WorkError {
    let task = tokio::spawn(async move {
        pending::<()>().await;
        drop(held);
    });
    task.abort();
    WorkError::Task(task.await.expect_err("a task torn down answers nothing"))
}

/// The failure of a job whose task panicked with `thrown`.
async fn panicked(thrown: impl Any + Send) -> WorkError {
    async fn panic_with(thrown: Box<dyn Any + Send>) {
        resume_unwind(thrown)
    }
    WorkError::Task(
        tokio::spawn(panic_with(Box::new(thrown)))
            .await
            .expect_err("a task that panicked answers nothing"),
    )
}

/// The failure a case describes, or `None` where it has text for its status.
/// A description of no failure there is here is refused.
async fn failure_of(described: Option<&WorkerFailureClassCasesFailure>) -> Option<WorkError> {
    let described = match described {
        None => return Some(panicked(()).await),
        Some(WorkerFailureClassCasesFailure::String(text)) => {
            return Some(panicked(text.clone()).await);
        }
        Some(WorkerFailureClassCasesFailure::Object(described)) => described,
    };
    let WorkerFailureClassCasesObject {
        name,
        stop_reason,
        aborted,
        status,
        salvage: None,
        verdict: None,
    } = described
    else {
        panic!("the table describes a failure this runner cannot raise: {described:?}");
    };
    let status = match status {
        None => None,
        Some(WorkerFailureClassCasesStatus::Integer(status)) => {
            Some(u16::try_from(*status).expect("the table states an HTTP status"))
        }
        Some(WorkerFailureClassCasesStatus::String(_)) => return None,
    };
    let said = SAID.to_owned();
    Some(
        match (
            name.as_deref(),
            stop_reason.as_deref(),
            aborted.is_some(),
            status,
        ) {
            (Some("DeterministicJobError"), None, false, None) => {
                WorkError::Call(DeterministicJobError::new(said).into())
            }
            (Some("YieldCollapseError"), None, false, None) => WorkError::Call(
                YieldCollapseError::new(
                    said,
                    Vec::new(),
                    UnderReportedPiece {
                        found: 0,
                        counted: 0,
                        piece_chars: 0,
                    },
                )
                .into(),
            ),
            (Some("InferenceTimeoutError"), None, false, None) => {
                WorkError::Call(InferenceTimeoutError::new(said).into())
            }
            (Some("StructuredUnsupportedError"), None, false, None) => {
                inference(StructuredUnsupportedError::new(said))
            }
            (Some("StructuredReadError"), Some(stop_reason), false, None) => {
                inference(StructuredReadError::new(SAID, stop_reason))
            }
            (Some("ProviderWithheldError"), None, false, None) => {
                inference(ProviderWithheldError::new(said, "refusal".to_owned()))
            }
            (Some("ProviderStatusError"), None, false, Some(status)) => {
                inference(ProviderStatusError::new(said, status))
            }
            (None, None, true, None) => torn_down(()).await,
            // A task torn down says only that it was. The status is the one its work had been refused with.
            (None, None, true, Some(status)) => {
                torn_down(ProviderStatusError::new(said, status)).await
            }
            (None, None, false, Some(status)) => refused_by_the_gateway(status),
            (None, None, false, None) => WorkError::Gateway(XynologError::Transport(
                TransportError::without_response(SAID, TransportErrorCode::Unavailable),
            )),
            _ => panic!("the table describes a failure this runner cannot raise: {described:?}"),
        },
    )
}

#[tokio::test]
async fn a_failure_is_classed_as_the_table_says() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let cases = worker_failure_class_cases(&protocol)
        .expect("the table is read as its type")
        .cases;
    assert!(
        cases.len() >= 25,
        "the table has fewer cases than it did: a gate that runs less passes on silence"
    );

    let mut not_raised = Vec::new();
    let mut otherwise = Vec::new();
    for case in &cases {
        let Some(failure) = failure_of(case.failure.as_ref()).await else {
            not_raised.push(case.why.as_str());
            continue;
        };
        let class = failure.class();
        let class = class.as_ref().map(|class| class.as_str());
        let stated = case.failure_class.as_ref().map(|class| class.as_str());
        if class != stated {
            otherwise.push(format!("{}: {class:?}, not {stated:?}", case.why));
        }
    }
    assert_eq!(otherwise, Vec::<String>::new());
    assert_eq!(not_raised, [NOT_RAISED]);
}

#[test]
fn every_status_is_classed_by_the_job_rule_and_by_no_second_list() {
    for status in 100..600 {
        let retried = JOB.retryable(&RetryFacts {
            status: Some(status),
            method: None,
            keyed: false,
            code: None,
        });
        let stated = if retried {
            Some("transient")
        } else if status >= 400 {
            Some("deterministic")
        } else {
            None
        };
        for failure in [
            inference(ProviderStatusError::new(SAID.to_owned(), status)),
            refused_by_the_gateway(status),
        ] {
            assert_eq!(
                failure.class().as_ref().map(|class| class.as_str()),
                stated,
                "{status}: {failure:?}"
            );
        }
    }
}

/// The table has no such failure: WORKER-SERVICE.md says its class (Y2).
#[test]
fn a_generation_over_its_model_s_window_is_not_asked_for_again() {
    let over = OverWindow {
        prompt_tokens: 100,
        max_tokens: 30,
        context_tokens: 128,
    };
    let class = inference(OverWindowError::new("m", over)).class();
    assert_eq!(
        class.as_ref().map(|class| class.as_str()),
        Some("deterministic")
    );
}

#[test]
fn a_failure_no_part_of_the_rule_names_is_not_classed() {
    for failure in [
        inference(ProviderUnansweredError::new(
            SAID.to_owned(),
            io::Error::from(io::ErrorKind::ConnectionReset),
        )),
        inference(LimitsUnstatedError::new(SAID.to_owned())),
        WorkError::Gateway(XynologError::Bus(BusRequestError::new(
            BusRequestErrorCode::Timeout,
            SAID,
        ))),
    ] {
        assert!(failure.class().is_none(), "{failure:?}");
    }
}

#[test]
fn a_failure_s_words_are_its_own_and_those_of_what_failed_beneath_it_each_once() {
    let unanswered = inference(ProviderUnansweredError::new(
        "the provider did not answer".to_owned(),
        io::Error::other("connection reset by peer"),
    ));
    assert_eq!(
        unanswered.words(),
        "the provider did not answer: connection reset by peer"
    );

    let refused = inference(ProviderStatusError::new(
        "401: invalid x-api-key".to_owned(),
        401,
    ));
    assert_eq!(refused.words(), "401: invalid x-api-key");

    assert_eq!(refused_by_the_gateway(503).words(), SAID);
}
