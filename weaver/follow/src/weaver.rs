//! The Weaver: what follows the record, applies it to the graph, and repairs
//! what the graph lost (protocol/contract/WEAVER.md). Only its shape is here
//! yet: it does nothing from its start to its close.

use std::sync::Arc;

use xynolog::timing::ClientTiming;
use xynolog::transport::Transport;
use xynolog::types::{
    FollowerFollowing, FollowerFollowingSweep, KbDid, WeaverHealth, WeaverHealthReconcile,
    WeaverHealthReconcilePhase,
};
use xynolog_graph::store::GraphDatabase;
use xynolog_service::archivist::AnnotationReads;
use xynolog_service::follower::{Cursors, Record};

/// What a Weaver is handed.
pub struct Parts<G, A> {
    pub graph: Arc<G>,
    pub archivist: Arc<A>,
    pub transport: Arc<dyn Transport>,
    pub timing: ClientTiming,
    pub cursors: Cursors,
}

/// The channels a Weaver's stream names.
pub fn channels() -> Vec<&'static str> {
    Vec::new()
}

/// A Weaver, following from `start` until `close`.
pub struct Weaver<G, A> {
    _parts: Parts<G, A>,
}

impl<G: GraphDatabase + 'static, A: Record + AnnotationReads> Weaver<G, A> {
    pub fn start(parts: Parts<G, A>) -> Weaver<G, A> {
        Weaver { _parts: parts }
    }

    pub async fn close(self) {}

    pub fn health(&self, kb: KbDid) -> impl Fn() -> WeaverHealth + Send + Sync + 'static {
        move || {
            WeaverHealth::new(
                kb.clone(),
                FollowerFollowing {
                    sweep: FollowerFollowingSweep::Pending,
                    stopped: 0,
                    refused: 0,
                    stream_drops: 0,
                },
                WeaverHealthReconcile::new(WeaverHealthReconcilePhase::Pending),
            )
        }
    }

    pub async fn reconciled(&self) {}

    pub async fn settled(&self) {}
}
