//! The order a service that follows the record works in: one lane for each
//! log it follows.
//!
//! What is put on a lane is done one at a time, in the order it was put
//! there, and the lanes work beside each other. So a resource's events are
//! applied in the order they were recorded, and one resource's slow work
//! holds up no other. Whatever else touches a resource is done in its log's
//! lane too, so an event that arrives while its resource is being rebuilt
//! waits for the rebuild, and is not applied into the middle of it.
//!
//! One piece of work is done with no lane working (`alone`): work that
//! touches everything at once.
//!
//! A lane lives while it has work. With none left it is gone, so a service
//! that has followed a million resources holds no lane for them.

use crate::guarded::Guarded;
use futures::FutureExt;
use futures::future::BoxFuture;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::future::Future;
use std::mem;
use std::sync::Arc;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use xynolog_core::streams::StreamName;

/// The lanes are closed: the service is stopping, and nothing more is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopping;

impl fmt::Display for Stopping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the service is stopping: nothing more is done")
    }
}

impl std::error::Error for Stopping {}

/// One piece of a lane's work. What it failed at is its own to say.
type Work = BoxFuture<'static, ()>;

/// The lanes. See the module's documentation.
pub struct Lanes {
    state: Arc<Guarded<State>>,
}

#[derive(Default)]
struct State {
    waiting: HashMap<StreamName, VecDeque<Work>>,
    working: HashMap<StreamName, JoinHandle<()>>,
    /// How many lanes are in the middle of a piece of work.
    beside: usize,
    /// Whether something is working, or waiting to work, with no lane working.
    alone: bool,
    closed: bool,
}

impl Default for Lanes {
    fn default() -> Lanes {
        Lanes {
            state: Arc::new(Guarded::new(State::default())),
        }
    }
}

impl Lanes {
    /// Put a piece of work at the end of a lane. On closed lanes it is
    /// dropped: nothing more is done.
    pub fn put(&self, lane: &StreamName, work: impl Future<Output = ()> + Send + 'static) {
        let mut state = self.state.lock();
        if state.closed {
            return;
        }
        state
            .waiting
            .entry(lane.clone())
            .or_default()
            .push_back(work.boxed());
        if !state.working.contains_key(lane) {
            let working = tokio::spawn(work_in(self.state.clone(), lane.clone()));
            state.working.insert(lane.clone(), working);
        }
    }

    /// Do `work` in a lane, in its turn, and answer what it answers.
    /// `Stopping` where the lanes are closed, or close before it is done.
    pub async fn run<T: Send + 'static>(
        &self,
        lane: &StreamName,
        work: impl Future<Output = T> + Send + 'static,
    ) -> Result<T, Stopping> {
        let (answer, answered) = oneshot::channel();
        self.put(lane, async move {
            // Nobody hears the answer of one who stopped waiting for it.
            let _ = answer.send(work.await);
        });
        answered.await.map_err(|_| Stopping)
    }

    /// Work with no lane working: every lane finishes what it is in the
    /// middle of, and starts nothing until the answer is let go.
    pub async fn alone(&self) -> Alone<'_> {
        self.state
            .until(|state| (!state.alone).then(|| state.alone = true))
            .await;
        let alone = Alone { state: &self.state };
        self.state
            .until(|state| (state.beside == 0).then_some(()))
            .await;
        alone
    }

    /// Wait until every lane has done all it was given.
    pub async fn settled(&self) {
        self.state
            .until(|state| state.working.is_empty().then_some(()))
            .await;
    }

    /// Stop: what a lane is in the middle of is given up, and what was
    /// waiting is dropped. Whoever waits on it hears `Stopping`.
    pub async fn aclose(&self) {
        let (waiting, working) = {
            let mut state = self.state.lock();
            state.closed = true;
            (mem::take(&mut state.waiting), mem::take(&mut state.working))
        };
        drop(waiting);
        for working in working.values() {
            working.abort();
        }
        for (_, working) in working {
            // Given up on purpose: its end says nothing.
            let _ = working.await;
        }
    }
}

/// Working with no lane working, until this is let go.
pub struct Alone<'a> {
    state: &'a Guarded<State>,
}

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        self.state.lock().alone = false;
    }
}

/// A lane: its work, a piece at a time, until it has none left.
async fn work_in(state: Arc<Guarded<State>>, lane: StreamName) {
    let mut leaving = Leaving {
        state: &state,
        lane: &lane,
        left: false,
    };
    loop {
        let work = {
            let mut held = state.lock();
            match held.waiting.get_mut(&lane).and_then(VecDeque::pop_front) {
                Some(work) => work,
                None => {
                    // No turn is given up between finding the lane empty and
                    // leaving it: nothing can be put on it in between.
                    held.waiting.remove(&lane);
                    held.working.remove(&lane);
                    leaving.left = true;
                    return;
                }
            }
        };
        state
            .until(|state| (!state.alone).then(|| state.beside += 1))
            .await;
        let beside = Beside { state: &state };
        work.await;
        drop(beside);
    }
}

/// A lane in the middle of a piece of work, until it is let go.
struct Beside<'a> {
    state: &'a Guarded<State>,
}

impl Drop for Beside<'_> {
    fn drop(&mut self) {
        self.state.lock().beside -= 1;
    }
}

/// A lane given up before it found itself empty, as it is when its work
/// panics, leaves as one that did.
struct Leaving<'a> {
    state: &'a Guarded<State>,
    lane: &'a StreamName,
    left: bool,
}

impl Drop for Leaving<'_> {
    fn drop(&mut self) {
        if !self.left {
            let mut state = self.state.lock();
            state.waiting.remove(self.lane);
            state.working.remove(self.lane);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Lanes;
    use xynolog::types::ResourceId;
    use xynolog_core::streams::StreamName;

    #[tokio::test]
    async fn a_lane_with_no_work_left_is_gone() {
        let lanes = Lanes::default();
        for lane in 0..100 {
            let id = ResourceId::new(format!("res-{lane}")).expect("an id");
            lanes
                .run(&StreamName::Resource(id), async {})
                .await
                .expect("the lanes are open");
        }
        lanes.settled().await;
        {
            let state = lanes.state.lock();
            assert!(state.working.is_empty());
            assert!(state.waiting.is_empty());
        }
        lanes.aclose().await;
    }
}
