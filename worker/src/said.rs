//! The lines a Worker logs, beside its jobs' own, that a reader of its output
//! relies on: rows Protocol states under `logged` in `worker/messages`.
//!
//! Each is built as a value, at the level and in the message its row states,
//! and written by `Line::write`. Its facts are the row's fields, each in the
//! form the SDK's text of it gives, and the facts the row carries beside
//! them.

use std::time::Duration;

use serde_json::json;
use xynolog::errors::XynologError;
use xynolog::service_texts::{
    worker_messages_logged_cancel_requested_fields_job_id,
    worker_messages_logged_claim_declined_fields_domain,
    worker_messages_logged_failure_unsent_fields_job_id,
    worker_messages_logged_job_failed_fields_job_id, worker_messages_logged_refused_fields_domain,
    worker_messages_logged_trouble_fields_domain,
};
use xynolog::types::{ClaimRefusal, JobId};
use xynolog_inference::said::line;
use xynolog_logging::{Line, chain};
use xynolog_worker_jobs::failure::WorkError;

/// The knowledge base of `domain` refused the worker.
pub(crate) fn refused(domain: &str, reason: &str) -> Line {
    line(
        "refused",
        [
            (
                "domain",
                json!(worker_messages_logged_refused_fields_domain(domain)),
            ),
            ("reason", json!(reason)),
        ],
    )
}

/// There is trouble at the knowledge base of `domain`, which is started again
/// after `wait`.
pub(crate) fn trouble(domain: &str, trouble: &str, wait: Duration) -> Line {
    line(
        "trouble",
        [
            (
                "domain",
                json!(worker_messages_logged_trouble_fields_domain(domain)),
            ),
            ("error", json!(trouble)),
            ("waitMs", json!(wait.as_millis())),
        ],
    )
}

/// The knowledge base of `domain` declined a claim, and not for who asked.
pub(crate) fn claim_declined(domain: &str, refusal: &ClaimRefusal) -> Line {
    line(
        "claim-declined",
        [
            (
                "domain",
                json!(worker_messages_logged_claim_declined_fields_domain(domain)),
            ),
            ("code", json!(refusal.code)),
            ("refusal", json!(refusal.message)),
        ],
    )
}

/// A cancellation named the job held.
pub(crate) fn cancel_requested(job_id: &JobId) -> Line {
    line(
        "cancel-requested",
        [(
            "jobId",
            json!(worker_messages_logged_cancel_requested_fields_job_id(
                job_id.as_str()
            )),
        )],
    )
}

/// What stopped a job's work, or its settling.
pub(crate) fn job_failed(job_id: &JobId, failure: &WorkError) -> Line {
    line(
        "job-failed",
        [
            (
                "jobId",
                json!(worker_messages_logged_job_failed_fields_job_id(
                    job_id.as_str()
                )),
            ),
            ("error", json!(failure.words())),
            ("failureClass", json!(failure.class())),
        ],
    )
}

/// A `job:fail` the gateway did not take.
pub(crate) fn failure_unsent(job_id: &JobId, unsaid: &XynologError) -> Line {
    line(
        "failure-unsent",
        [
            (
                "jobId",
                json!(worker_messages_logged_failure_unsent_fields_job_id(
                    job_id.as_str()
                )),
            ),
            ("error", json!(chain(unsaid))),
        ],
    )
}
