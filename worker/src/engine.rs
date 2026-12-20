//! One engine at work at a knowledge base: it claims its own jobs there, and
//! does each with its model, one at a time (WORKER-SERVICE.md § The agent).

use std::pin::pin;
use std::sync::Arc;

use serde_json::json;
use tokio_util::sync::CancellationToken;
use xynolog::claims::Claims;
use xynolog::client::XynologClient;
use xynolog::errors::BusRequestErrorCode;
use xynolog::prelude::JobNamespace;
use xynolog::types::{
    Agent, AgentSoftware, ClaimOptions, Engine, HeldJobStall, KbDid, UserId, WorkerEngineConfig,
    WorkerEngineHealth,
};
use xynolog_inference::client::InferenceClient;
use xynolog_worker_jobs::work::AtWork;
use xynolog_worker_typst::TypstCompiler;

use crate::held_job::hold;
use crate::unserved::Unserved;

/// Where an engine works, and as whom: what every engine of one life of the
/// agent at a knowledge base has in common.
pub(crate) struct There {
    /// The client over the agent's stream there.
    pub(crate) client: Arc<XynologClient>,
    pub(crate) kb: KbDid,
    pub(crate) domain: String,
    /// The agent's DID, as the gateway there names it.
    pub(crate) agent: UserId,
    pub(crate) compiler: Arc<TypstCompiler>,
}

pub(crate) struct EngineAtWork<Model> {
    engine: Engine,
    pub(crate) model: Arc<Model>,
    /// Its claims, of the jobs its document offers it and no other.
    claims: Claims,
}

impl<Model: InferenceClient> EngineAtWork<Model> {
    /// The engine `stated` names, which `model` asks, to claim over `client`.
    /// Nothing is claimed until it is put to work.
    pub(crate) fn new(
        stated: &WorkerEngineConfig,
        model: Arc<Model>,
        client: &XynologClient,
    ) -> EngineAtWork<Model> {
        EngineAtWork {
            engine: stated.engine.clone(),
            model,
            claims: client.job.claim(ClaimOptions::new(stated.jobs.clone())),
        }
    }

    /// What it says of itself: which engine it is, the jobs it claims, and
    /// what its claims say of themselves.
    pub(crate) fn health(&self) -> WorkerEngineHealth {
        self.claims.health(self.engine.clone())
    }

    /// Claim the engine's jobs and do each, until `stopping` is cancelled.
    ///
    /// However it ends, a job still held is failed first, and no other is
    /// claimed.
    pub(crate) async fn work(
        &self,
        there: &There,
        stopping: &CancellationToken,
    ) -> Result<(), Unserved> {
        let ended = self.claim_and_do(there, stopping).await;
        self.claims.stop().await;
        ended
    }

    async fn claim_and_do(
        &self,
        there: &There,
        stopping: &CancellationToken,
    ) -> Result<(), Unserved> {
        // What everything the engine makes says made it: the agent, by its DID, and the engine.
        let generator = Agent::AgentSoftware(AgentSoftware {
            id: Some(there.agent.to_string()),
            provider: Some(self.engine.provider.as_str().to_owned()),
            model: Some(self.engine.model.clone()),
            ..AgentSoftware::new()
        });
        let at = AtWork {
            client: &there.client,
            kb: &there.kb,
            model: &*self.model,
            generator: &generator,
        };
        let mut interrupted = pin!(self.interrupted(stopping));
        loop {
            let handed = tokio::select! {
                biased;
                why = interrupted.as_mut() => return why,
                handed = self.claims.next() => handed,
            };
            match handed {
                None => return Err(nothing_more()),
                Some(Ok(job)) => {
                    let left = hold(
                        &at,
                        &there.compiler,
                        &self.claims,
                        job,
                        interrupted.as_mut(),
                    );
                    if let Some(why) = left.await.break_value() {
                        return why;
                    }
                }
                Some(Err(refusal)) if refusal.code == Some(BusRequestErrorCode::Unauthorized) => {
                    return Err(Unserved::Refused(
                        "a claim there was refused as unauthorized: this worker's grant there is gone"
                            .to_owned(),
                    ));
                }
                Some(Err(refusal)) => xynolog_logging::warn(
                    "Claim declined; parked until the next wake-up",
                    json!({
                        "domain": there.domain,
                        "code": refusal.code,
                        "refusal": refusal.message,
                    }),
                ),
            }
        }
    }

    /// Told to stop, the job held has stalled, or the claiming has ended with
    /// its stream.
    ///
    /// A held job that shows no activity is wedged: an engine that never
    /// settles never claims again.
    async fn interrupted(&self, stopping: &CancellationToken) -> Result<(), Unserved> {
        let mut stalls = self.claims.stalled();
        tokio::select! {
            biased;
            () = stopping.cancelled() => Ok(()),
            stalled = stalls.next() => Err(match stalled {
                Some(Ok(stall)) => Unserved::Trouble(said_of(&stall)),
                // Claiming reports one stall of each job it holds, one job at a time: none is missed.
                Some(Err(missed)) => unreachable!("a stall was missed: {missed:?}"),
                None => nothing_more(),
            }),
        }
    }
}

fn nothing_more() -> Unserved {
    Unserved::Trouble("the stream there ended: nothing more can be claimed".to_owned())
}

fn said_of(stall: &HeldJobStall) -> String {
    format!(
        "the job {} ({}), held since {}, has shown no activity since {}: {} ms, past {} ms",
        stall.job_id,
        stall.job_type.as_str(),
        stall.held_since,
        stall.last_activity_at,
        stall.silent_for_ms,
        stall.threshold_ms
    )
}
