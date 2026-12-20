//! What the worker tells OpenTelemetry of the jobs it holds: the
//! `job:{jobType}` span and the `xynolog.job.*` metrics of Protocol's
//! `specs/src/service-telemetry/telemetry.json`. What a job's work tells is
//! `xynolog_worker_jobs::telemetry`'s.
//!
//! The service works for several knowledge bases, so each span and each
//! count names the one whose claims handed its job over.

use opentelemetry::trace::SpanKind;
use opentelemetry::{KeyValue, global};
use tokio::time::Instant;
use xynolog::claims::HeldJob;
use xynolog::types::{JobId, KbDid, ResourceId};
use xynolog_worker_jobs::mark::motivation_of;
use xynolog_worker_jobs::telemetry::{of_kb, spanning};

const OUTCOME: &str = "xynolog.job.outcome";
const DURATION: &str = "xynolog.job.duration";

/// How a held job ended. A job that was declined is one that completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobOutcome {
    Completed,
    Failed,
    Cancelled,
}

impl JobOutcome {
    fn as_str(self) -> &'static str {
        match self {
            JobOutcome::Completed => "completed",
            JobOutcome::Failed => "failed",
            JobOutcome::Cancelled => "cancelled",
        }
    }
}

/// A job, as its span and its counts name it.
pub(crate) struct NamedJob {
    job_type: &'static str,
    job_id: JobId,
    resource_id: ResourceId,
    /// What its span and each of its counts are filed under.
    filed: Vec<KeyValue>,
}

impl NamedJob {
    pub(crate) fn of(kb: &KbDid, job: &HeldJob) -> NamedJob {
        let record = job.record();
        let job_type = record.job_type.as_str();
        let mut filed = vec![of_kb(kb), KeyValue::new("job.type", job_type)];
        if let HeldJob::Mark(job) = job {
            filed.push(KeyValue::new(
                "job.motivation",
                motivation_of(job.description()),
            ));
        }
        NamedJob {
            job_type,
            job_id: record.job_id.clone(),
            resource_id: record.resource_id.clone(),
            filed,
        }
    }

    /// `held`, everything done of the job from its claim to its settle, in
    /// the job's span: a failure it ends with is the span's.
    pub(crate) async fn in_its_span<Settled, Failure: std::error::Error + 'static>(
        &self,
        held: impl Future<Output = Result<Settled, Failure>>,
    ) -> Result<Settled, Failure> {
        let mut attributes = self.filed.clone();
        attributes.push(KeyValue::new("job.id", self.job_id.as_str().to_owned()));
        attributes.push(KeyValue::new(
            "resource.id",
            self.resource_id.as_str().to_owned(),
        ));
        let span = format!("job:{}", self.job_type);
        spanning(&span, SpanKind::Consumer, attributes, held).await
    }

    /// The job's counting, from now.
    pub(crate) fn counting(&self) -> Counting<'_> {
        Counting {
            job: self,
            begun: Instant::now(),
            outcome: JobOutcome::Failed,
        }
    }
}

/// A job being held, counted and timed once, when this is dropped: as it was
/// told the job ended, or as failed where it was told nothing.
pub(crate) struct Counting<'a> {
    job: &'a NamedJob,
    begun: Instant,
    outcome: JobOutcome,
}

impl Counting<'_> {
    pub(crate) fn ended(mut self, outcome: JobOutcome) {
        self.outcome = outcome;
    }
}

impl Drop for Counting<'_> {
    fn drop(&mut self) {
        let meter = global::meter(xynolog::telemetry::SCOPE);
        let mut filed = self.job.filed.clone();
        filed.push(KeyValue::new("job.outcome", self.outcome.as_str()));
        meter
            .u64_counter(OUTCOME)
            .with_description("The jobs a worker concluded, by how")
            .build()
            .add(1, &filed);
        meter
            .f64_histogram(DURATION)
            .with_unit("ms")
            .with_description("How long a worker held a job")
            .build()
            .record(self.begun.elapsed().as_secs_f64() * 1000.0, &filed);
    }
}
