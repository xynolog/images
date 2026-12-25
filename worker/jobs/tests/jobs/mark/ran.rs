//! A mark job done on the rig, how it ended and what it left.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::timeout;
use xynolog::claims::{Claims, HeldJob, HeldMarkJob};
use xynolog::types::MarkJobResult;
use xynolog_worker_jobs::failure::WorkError;
use xynolog_worker_jobs::mark::mark;
use xynolog_worker_jobs::work::{AtWork, Ended, Stood};

use super::model::Model;
use xynolog_worker_jobs::testing::{Rig, SOURCE, instrument, quoted, sent_between_threads};

/// How a job a test ran ended, and where it stood.
pub struct Ran {
    pub ended: Result<Ended<MarkJobResult>, WorkError>,
    /// The finished units and the cursors a failure would carry.
    pub stood: Value,
}

impl Ran {
    /// The job's result, as the wire carries it.
    pub fn result(&self) -> Value {
        match &self.ended {
            Ok(Ended::Completed(result)) => serde_json::to_value(result).expect("a result"),
            Ok(Ended::Cancelled(units)) => panic!("the job was cancelled: {units:?}"),
            Err(failure) => panic!("the job failed: {}", failure.words()),
        }
    }

    /// The units a cancelled job had finished.
    pub fn cancelled(&self) -> &[String] {
        match &self.ended {
            Ok(Ended::Cancelled(units)) => units,
            Ok(Ended::Completed(result)) => panic!("the job completed: {result:?}"),
            Err(failure) => panic!("the job failed: {}", failure.words()),
        }
    }

    pub fn failure(&self) -> &WorkError {
        match &self.ended {
            Err(failure) => failure,
            Ok(_) => panic!("the job did not fail"),
        }
    }
}

/// A mark job done on a rig, and what it left there.
pub trait DoesMarkJobs {
    /// The job, handed over by a real claim, and the claiming it is held by.
    async fn claimed(&self, params: Value, metadata: Value) -> (Claims, HeldMarkJob);

    /// Do a first attempt of a job of these `params`.
    async fn ran(&self, params: Value, model: &Model) -> Ran;

    /// Do a job its record says `metadata` of: the units earlier attempts
    /// finished, and the cursors they left.
    async fn resumed(&self, params: Value, metadata: Value, model: &Model) -> Ran;

    /// Do a job that was cancelled between its claim and its work.
    async fn cancelled_at_once(&self, params: Value, model: &Model) -> Ran;

    async fn done(&self, held: &HeldMarkJob, model: &Model) -> Ran;

    /// Do a job, and give it up after `bound`. Answers where it then stood.
    async fn given_up_after(&self, bound: Duration, params: Value, model: &Model) -> Value;

    /// The batches the record took.
    fn batches(&self) -> Vec<Vec<Value>>;

    /// Every annotation the record took, in order.
    fn committed(&self) -> Vec<Value>;

    /// Each checkpoint: the units finished, and the units' cursors.
    fn checkpoints(&self) -> Vec<(Value, Value)>;
}

impl DoesMarkJobs for Rig {
    async fn claimed(&self, params: Value, metadata: Value) -> (Claims, HeldMarkJob) {
        match self.handed_over("mark", params, metadata).await {
            (claims, HeldJob::Mark(job)) => (claims, job),
            (_, HeldJob::Yield(_)) => panic!("a yield job was handed over"),
        }
    }

    async fn ran(&self, params: Value, model: &Model) -> Ran {
        self.resumed(params, json!({}), model).await
    }

    async fn resumed(&self, params: Value, metadata: Value, model: &Model) -> Ran {
        let (_claims, held) = self.claimed(params, metadata).await;
        self.done(&held, model).await
    }

    async fn cancelled_at_once(&self, params: Value, model: &Model) -> Ran {
        let (_claims, held) = self.claimed(params, json!({})).await;
        self.cancelled(held.cancelled()).await;
        self.done(&held, model).await
    }

    async fn done(&self, held: &HeldMarkJob, model: &Model) -> Ran {
        let instrument = instrument();
        let at = AtWork {
            client: &self.client,
            kb: &self.kb,
            model,
            instrument: &instrument,
        };
        let stood = Stood::of(held.record());
        let ended = sent_between_threads(mark(&at, held, &stood)).await;
        Ran {
            ended,
            stood: serde_json::to_value(stood.reached()).expect("where the job stood"),
        }
    }

    async fn given_up_after(&self, bound: Duration, params: Value, model: &Model) -> Value {
        let (_claims, held) = self.claimed(params, json!({})).await;
        let instrument = instrument();
        let at = AtWork {
            client: &self.client,
            kb: &self.kb,
            model,
            instrument: &instrument,
        };
        let stood = Stood::of(held.record());
        timeout(bound, mark(&at, &held, &stood))
            .await
            .expect_err("the job was not done by then");
        serde_json::to_value(stood.reached()).expect("where the job stood")
    }

    fn batches(&self) -> Vec<Vec<Value>> {
        self.commits()
            .into_iter()
            .map(|(resource, batch)| {
                assert_eq!(resource, SOURCE);
                batch
            })
            .collect()
    }

    fn committed(&self) -> Vec<Value> {
        self.batches().into_iter().flatten().collect()
    }

    fn checkpoints(&self) -> Vec<(Value, Value)> {
        self.sent("job:checkpoint")
            .into_iter()
            .map(|said| (said["completedUnits"].clone(), said["unitCursors"].clone()))
            .collect()
    }
}

pub fn cursor(next: u64, size: u64, found: u64, emitted: u64, errors: u64) -> Value {
    json!({ "next": next, "size": size, "found": found, "emitted": emitted, "errors": errors })
}

/// A body of plain text, with its language where it states one.
pub fn textual(value: &str, purpose: &str, language: Option<&str>) -> Value {
    let mut body = json!({
        "type": "TextualBody", "value": value, "purpose": purpose, "format": "text/plain",
    });
    if let Some(language) = language {
        body["language"] = json!(language);
    }
    body
}

/// The words of each annotation of each batch.
pub fn words_of(batches: &[Vec<Value>]) -> Vec<Vec<&str>> {
    batches
        .iter()
        .map(|batch| batch.iter().map(quoted).collect())
        .collect()
}
