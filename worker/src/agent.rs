//! The service's agent at one knowledge base, for one life of it: signed in
//! there, the knowledge base confirmed, and put to work over a stream of its
//! own (WORKER-SERVICE.md § The agent).

use std::convert::Infallible;
use std::future::pending;
use std::sync::Arc;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use xynolog::bus::reply_channels_for;
use xynolog::channels::{BrowseResourceRequested, Channel, JobLimitsRequested, PrincipalProfile};
use xynolog::claims::{JOB_CLAIM_CHANNELS, JOB_COMMIT_CHANNELS};
use xynolog::retry::{REFRESH, RetryFacts};
use xynolog::types::{Envelope, PrincipalProfileCommand};
use xynolog_http_transport::agent::AgentSignInError;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::limits_report::answer_limits_requests;

use crate::engine::{EngineAtWork, There};
use crate::unserved::Unserved;

/// What the agent's stream names: what claiming and committing read, the
/// replies of what a job asks, and the request the agent answers.
pub(crate) fn channels() -> Vec<&'static str> {
    JOB_CLAIM_CHANNELS
        .into_iter()
        .chain(JOB_COMMIT_CHANNELS)
        .chain(reply_channels_for(&[BrowseResourceRequested::NAME]))
        .chain([JobLimitsRequested::NAME])
        .collect()
}

/// Work `there` with `engines`, as the agent `called` so, until `stopping` is
/// cancelled.
///
/// The limits of the engines are answered for from before the agent says what
/// it is called, and then each engine claims and works in a task of its own:
/// what one does with its processor holds up no other. Whatever ends one
/// engine's work ends the others', and each fails the job it holds before
/// this answers.
pub(crate) async fn work<Model: InferenceClient + 'static>(
    there: &Arc<There>,
    called: &str,
    engines: &[Arc<EngineAtWork<Model>>],
    stopping: &CancellationToken,
) -> Result<(), Unserved> {
    let models: Vec<Arc<Model>> = engines.iter().map(|engine| engine.model.clone()).collect();
    let answering = async {
        answer_limits_requests::<JobLimitsRequested, _>(there.client.wire(), &models)
            .await
            .expect("the agent's stream names the request it answers");
        // The stream has ended, which the engines say as they find it.
        pending::<Infallible>().await
    };
    let working = async {
        let profile = PrincipalProfileCommand::new(called.to_owned());
        let saying = there
            .client
            .wire()
            .emit::<PrincipalProfile>(&profile, Envelope::default());
        match stopping.run_until_cancelled(saying).await {
            None => return Ok(()),
            Some(Ok(_)) => {}
            Some(Err(unsaid)) => {
                return Err(Unserved::Trouble(format!(
                    "what the agent is called could not be said there: {}",
                    xynolog_logging::chain(&unsaid)
                )));
            }
        }
        every_engine(there, engines, stopping).await
    };
    tokio::select! {
        biased;
        never = answering => match never {},
        ended = working => ended,
    }
}

/// Every engine at work, until all have ended: answers what ended the first.
async fn every_engine<Model: InferenceClient + 'static>(
    there: &Arc<There>,
    engines: &[Arc<EngineAtWork<Model>>],
    stopping: &CancellationToken,
) -> Result<(), Unserved> {
    let ending = stopping.child_token();
    let mut working = JoinSet::new();
    for engine in engines {
        let (engine, there, ending) = (engine.clone(), there.clone(), ending.clone());
        working.spawn(async move { engine.work(&there, &ending).await });
    }
    let mut first = Ok(());
    while let Some(ended) = working.join_next().await {
        let ended = ended.expect("nothing aborts an engine, and a panic ends the process");
        if ended.is_err() {
            ending.cancel();
        }
        first = first.and(ended);
    }
    first
}

/// A sign-in there that failed: refused, or trouble, as the SDK's own renewal
/// takes one.
///
/// An answer the `refresh` rule does not try again is a verdict, which the
/// same account gets again. No answer, and one the rule tries again, is
/// trouble.
pub(crate) fn unsigned(failure: &AgentSignInError) -> Unserved {
    let status = match failure {
        AgentSignInError::SignIn(refused) => refused.retry_facts().status,
        AgentSignInError::Unreachable(_) => None,
        AgentSignInError::Refused { status } | AgentSignInError::CredentialRefused { status } => {
            Some(*status)
        }
        // An answer, and not one that names an agent.
        AgentSignInError::Malformed(_) => Some(200),
    };
    let said = xynolog_logging::chain(failure);
    let facts = RetryFacts {
        status,
        ..RetryFacts::default()
    };
    if REFRESH.retryable(&facts) {
        Unserved::Trouble(said)
    } else {
        Unserved::Refused(said)
    }
}
