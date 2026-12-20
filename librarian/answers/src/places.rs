//! How much a Librarian takes on at once
//! (protocol/contract/LIBRARIAN.md § Order).
//!
//! Each kind of request has places of its own: so many are in hand at once,
//! and so many more wait. One that waits is begun when a place is free, the
//! first that came first. Work that takes its turn by something, as the
//! gathers of one resource do, waits for the one before it of the same turn
//! too, and what is behind it and waits for none is begun before it. Work
//! for which no place is left is told so, and waits for nothing.

use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::task::JoinSet;

/// No place is left: as many wait as may.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

/// One piece of work that waits for a place, or for its turn.
struct Waiting {
    turn: Option<String>,
    work: BoxFuture<'static, ()>,
}

/// The work of one kind.
#[derive(Default)]
struct Kind {
    in_hand: usize,
    /// The turns of what is in hand.
    taken: HashSet<String>,
    waiting: VecDeque<Waiting>,
}

impl Kind {
    /// Whether work of this turn begins at once. Whatever waits while a
    /// place is free waits for its turn, so none of it is passed over but
    /// for that.
    fn begins(&self, at_once: usize, turn: Option<&str>) -> bool {
        self.in_hand < at_once && turn.is_none_or(|turn| !self.taken.contains(turn))
    }

    /// The first that waits and can begin.
    fn next(&mut self, at_once: usize) -> Option<Waiting> {
        let first = self
            .waiting
            .iter()
            .position(|waiting| self.begins(at_once, waiting.turn.as_deref()))?;
        self.waiting.remove(first)
    }
}

#[derive(Default)]
struct State {
    kinds: HashMap<&'static str, Kind>,
    doing: JoinSet<()>,
    closed: bool,
}

/// The places of each kind of work. See the module's documentation.
#[derive(Clone)]
pub struct Places {
    at_once: usize,
    waiting: usize,
    state: Arc<Mutex<State>>,
}

impl Places {
    /// Of each kind, `at_once` in hand, and `waiting` more.
    pub fn new(at_once: usize, waiting: usize) -> Places {
        Places {
            at_once,
            waiting,
            state: Arc::default(),
        }
    }

    fn held(&self) -> MutexGuard<'_, State> {
        self.state.lock().expect("no holder of the lock panicked")
    }

    /// Do `work` of `kind`, at once or when its place and its turn come. It
    /// is handed `Full` where no place is left, and is then done at once. On
    /// closed places nothing is done.
    pub fn put<Fut>(
        &self,
        kind: &'static str,
        turn: Option<&str>,
        work: impl FnOnce(Result<(), Full>) -> Fut,
    ) where
        Fut: Future<Output = ()> + Send + 'static,
    {
        let mut state = self.held();
        if state.closed {
            return;
        }
        // What is done is let go of.
        while state.doing.try_join_next().is_some() {}
        let of_kind = state.kinds.entry(kind).or_default();
        let begins = of_kind.begins(self.at_once, turn);
        if !begins && of_kind.waiting.len() >= self.waiting {
            state.doing.spawn(work(Err(Full)));
            return;
        }
        let waiting = Waiting {
            turn: turn.map(str::to_owned),
            work: work(Ok(())).boxed(),
        };
        if begins {
            self.begin(&mut state, kind, waiting);
        } else {
            of_kind.waiting.push_back(waiting);
        }
    }

    fn begin(&self, state: &mut State, kind: &'static str, begun: Waiting) {
        let Waiting { turn, work } = begun;
        let of_kind = state.kinds.entry(kind).or_default();
        of_kind.in_hand += 1;
        of_kind.taken.extend(turn.clone());
        let places = self.clone();
        state.doing.spawn(async move {
            // Work that panics gives its place back as any other does: what it panicked at is already told.
            let _ = AssertUnwindSafe(work).catch_unwind().await;
            places.done(kind, turn.as_deref());
        });
    }

    /// Give back the place of what is done, and its turn, and begin what
    /// waited for either.
    fn done(&self, kind: &'static str, turn: Option<&str>) {
        let mut state = self.held();
        if state.closed {
            return;
        }
        let of_kind = state.kinds.entry(kind).or_default();
        of_kind.in_hand -= 1;
        if let Some(turn) = turn {
            of_kind.taken.remove(turn);
        }
        while let Some(next) = state
            .kinds
            .get_mut(kind)
            .and_then(|of_kind| of_kind.next(self.at_once))
        {
            self.begin(&mut state, kind, next);
        }
    }

    /// Stop: what is in hand is given up, and what waits is dropped.
    pub async fn aclose(&self) {
        let mut doing = {
            let mut state = self.held();
            state.closed = true;
            state.kinds.clear();
            std::mem::take(&mut state.doing)
        };
        doing.shutdown().await;
    }
}
