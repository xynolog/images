//! Each knowledge base the service serves, apart from every other: where it
//! stands, what it says of itself, and its work, life after life
//! (WORKER-SERVICE.md § Knowledge bases).
//!
//! A knowledge base is, at any moment, `starting` (the agent signs in there,
//! it is asked which it is, or it waits to be started again), `working` (it is
//! confirmed, and its engines claim), or `refused`. A refusal is said once,
//! and the knowledge base stays refused until the service is started again.
//! Trouble is said with the wait before the knowledge base is started again.

use std::mem::replace;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::json;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use xynolog::service_texts::{
    worker_messages_logged_refused_fields_domain, worker_messages_logged_trouble_fields_domain,
};
use xynolog::timing::MAX_RECONNECT;
use xynolog::types::{UserId, WorkerKnowledgeBaseHealth, WorkerKnowledgeBaseHealthState};
use xynolog_inference::client::InferenceClient;
use xynolog_service::knowledge_base::log_confirmed;

use crate::engine::EngineAtWork;
use crate::unserved::Unserved;

enum Stands<Model> {
    Starting,
    Working {
        did: UserId,
        engines: Vec<Arc<EngineAtWork<Model>>>,
    },
    Refused,
}

pub(crate) struct KnowledgeBase<Model> {
    domain: String,
    stands: Mutex<Stands<Model>>,
    /// Told once any knowledge base of the service is confirmed.
    confirmed: watch::Sender<bool>,
}

impl<Model: InferenceClient> KnowledgeBase<Model> {
    pub(crate) fn new(domain: String, confirmed: watch::Sender<bool>) -> KnowledgeBase<Model> {
        KnowledgeBase {
            domain,
            stands: Mutex::new(Stands::Starting),
            confirmed,
        }
    }

    /// What the health endpoint says of it: its domain and how it stands,
    /// and, while it is working, the agent's DID there and its engines.
    pub(crate) fn health(&self) -> WorkerKnowledgeBaseHealth {
        let state = |state| WorkerKnowledgeBaseHealth::new(self.domain.clone(), state);
        match &*self.stands() {
            Stands::Starting => state(WorkerKnowledgeBaseHealthState::Starting),
            Stands::Refused => state(WorkerKnowledgeBaseHealthState::Refused),
            Stands::Working { did, engines } => WorkerKnowledgeBaseHealth {
                did: Some(did.to_string()),
                engines: Some(engines.iter().map(|engine| engine.health()).collect()),
                ..state(WorkerKnowledgeBaseHealthState::Working)
            },
        }
    }

    /// The knowledge base said it is the one of its domain, where the agent
    /// is `did`: its `engines` are put to work.
    pub(crate) fn confirmed(&self, did: &UserId, engines: Vec<Arc<EngineAtWork<Model>>>) {
        log_confirmed(&self.domain, did.as_str());
        self.now(Stands::Working {
            did: did.clone(),
            engines,
        });
        self.confirmed.send_replace(true);
    }

    /// Have the agent at work here until the knowledge base refuses it or
    /// `stopping` is cancelled.
    ///
    /// `live` is one life of the agent, from its sign-in. Trouble ends it, and
    /// another begins after `reconnect`, twice that where the life that ended
    /// was not confirmed either, and so on up to the SDK's ceiling.
    pub(crate) async fn served(
        &self,
        reconnect: Duration,
        stopping: &CancellationToken,
        live: impl AsyncFn() -> Result<(), Unserved>,
    ) {
        let mut wait = reconnect;
        loop {
            match live().await {
                Ok(()) => return,
                Err(Unserved::Refused(reason)) => {
                    self.now(Stands::Refused);
                    xynolog_logging::error(
                        "Knowledge base refused the worker",
                        json!({
                            "domain": worker_messages_logged_refused_fields_domain(&self.domain),
                            "reason": reason,
                        }),
                    );
                    return;
                }
                Err(Unserved::Trouble(trouble)) => {
                    if let Stands::Working { .. } = self.now(Stands::Starting) {
                        wait = reconnect;
                    }
                    xynolog_logging::warn(
                        "Knowledge base in trouble \u{2014} starting it again",
                        json!({
                            "domain": worker_messages_logged_trouble_fields_domain(&self.domain),
                            "error": trouble,
                            "waitMs": wait.as_millis(),
                        }),
                    );
                }
            }
            let waited = stopping.run_until_cancelled(tokio::time::sleep(wait));
            if waited.await.is_none() {
                return;
            }
            wait = (wait * 2).min(MAX_RECONNECT);
        }
    }

    /// It stands so from now on: answers how it stood.
    fn now(&self, stands: Stands<Model>) -> Stands<Model> {
        replace(&mut *self.stands(), stands)
    }

    fn stands(&self) -> MutexGuard<'_, Stands<Model>> {
        self.stands
            .lock()
            .expect("nothing panics while it holds this")
    }
}
