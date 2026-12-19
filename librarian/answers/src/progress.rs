//! The two things a gather waits on, each as a fold: what `weave:applied`
//! and `smelt:settled` have signalled of each resource
//! (protocol/contract/LIBRARIAN.md § The two waits).
//!
//! A fold is told of each signal (`noted`) and knows no bus. It keeps the
//! last of each resource in the process's memory, and nothing is lost when
//! that is gone: a wait is only ever for a signal that is still to come, and
//! one for an entry that was forgotten waits out its bound.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::time::{Instant, timeout};
use xynolog::types::{ResourceId, SmeltSettledOutcome};

use crate::reads::{SmeltWaits, Unsignalled, WeaveWaits};

/// How old an entry is when it may be forgotten.
pub(crate) const KEPT_FOR: Duration = Duration::from_secs(5 * 60);

/// The least time between two sweeps for old entries.
pub(crate) const SWEPT_EVERY: Duration = Duration::from_secs(60);

/// What a signal says of a resource.
trait Signal: Sized {
    /// What a wait is for.
    type Wanted: Send;
    /// What a wait that is over is told.
    type Answer: Send;

    /// What this says to a wait: `None` where it is not what the wait is for.
    fn answers(&self, wanted: &Self::Wanted) -> Option<Self::Answer>;

    /// What is kept of this and what was kept before it.
    fn after(self, kept: Self) -> Self;
}

struct Kept<S> {
    signal: S,
    at: Instant,
}

struct Waiting<S: Signal> {
    resource: ResourceId,
    wanted: S::Wanted,
    woken: oneshot::Sender<S::Answer>,
}

struct Folded<S: Signal> {
    kept: HashMap<ResourceId, Kept<S>>,
    swept: Instant,
    waiting: Vec<Waiting<S>>,
    stopped: bool,
}

impl<S: Signal> Folded<S> {
    /// Forget the old entries, where a minute has passed since they last
    /// were.
    fn sweep(&mut self, now: Instant) {
        if now - self.swept >= SWEPT_EVERY {
            self.swept = now;
            self.kept.retain(|_, entry| now - entry.at < KEPT_FOR);
        }
    }
}

struct Fold<S: Signal>(Mutex<Folded<S>>);

impl<S: Signal> Fold<S> {
    fn new() -> Fold<S> {
        Fold(Mutex::new(Folded {
            kept: HashMap::new(),
            swept: Instant::now(),
            waiting: Vec::new(),
            stopped: false,
        }))
    }

    fn folded(&self) -> MutexGuard<'_, Folded<S>> {
        self.0.lock().expect("no holder of the lock panicked")
    }

    /// Keep a signal, and answer each wait it is for with what it says: a
    /// wait is not told to look again, since another signal may have come by
    /// then.
    fn noted(&self, resource_id: &ResourceId, signal: S) {
        let mut folded = self.folded();
        if folded.stopped {
            return;
        }
        let now = Instant::now();
        folded.sweep(now);
        let signal = match folded.kept.remove(resource_id) {
            Some(entry) => signal.after(entry.signal),
            None => signal,
        };
        for waiting in std::mem::take(&mut folded.waiting) {
            let answer = (waiting.resource == *resource_id)
                .then(|| signal.answers(&waiting.wanted))
                .flatten();
            match answer {
                // A wait that was dropped meanwhile is told nothing.
                Some(answer) => drop(waiting.woken.send(answer)),
                None => folded.waiting.push(waiting),
            }
        }
        folded
            .kept
            .insert(resource_id.clone(), Kept { signal, at: now });
    }

    /// What a wait comes to: `None` where the fold was stopped.
    async fn when(
        &self,
        resource_id: &ResourceId,
        wanted: S::Wanted,
        within: Duration,
    ) -> Result<Option<S::Answer>, Unsignalled> {
        let answered = {
            let mut folded = self.folded();
            if folded.stopped {
                return Ok(None);
            }
            let kept = folded.kept.get(resource_id);
            if let Some(answer) = kept.and_then(|entry| entry.signal.answers(&wanted)) {
                return Ok(Some(answer));
            }
            // A wait that ran out or was dropped has nobody left to tell.
            folded.waiting.retain(|waiting| !waiting.woken.is_closed());
            let (woken, answered) = oneshot::channel();
            folded.waiting.push(Waiting {
                resource: resource_id.clone(),
                wanted,
                woken,
            });
            answered
        };
        match timeout(within, answered).await {
            Ok(answer) => Ok(answer.ok()),
            Err(_) => Err(Unsignalled::TimedOut),
        }
    }

    /// Let every wait go, and each that is made from now on. What is kept is
    /// forgotten.
    fn stop(&self) {
        let mut folded = self.folded();
        folded.stopped = true;
        folded.waiting.clear();
        folded.kept.clear();
    }
}

/// How far the Weaver has applied a resource's events.
struct Applied(u64);

impl Signal for Applied {
    type Wanted = u64;
    type Answer = ();

    fn answers(&self, wanted: &u64) -> Option<()> {
        (self.0 >= *wanted).then_some(())
    }

    /// A sequence number that is kept only ever rises.
    fn after(self, kept: Applied) -> Applied {
        Applied(self.0.max(kept.0))
    }
}

/// What the Smelter decided of a resource's bytes.
struct Decision {
    checksum: String,
    outcome: SmeltSettledOutcome,
}

impl Signal for Decision {
    type Wanted = String;
    type Answer = SmeltSettledOutcome;

    /// A decision is of exactly the bytes its checksum is of.
    fn answers(&self, wanted: &String) -> Option<SmeltSettledOutcome> {
        (self.checksum == *wanted).then_some(self.outcome)
    }

    fn after(self, _kept: Decision) -> Decision {
        self
    }
}

/// The highest sequence number `weave:applied` has signalled of each
/// resource.
pub struct WeaveProgress(Fold<Applied>);

impl WeaveProgress {
    #[expect(
        clippy::new_without_default,
        reason = "a fold begins at the moment it is made"
    )]
    pub fn new() -> WeaveProgress {
        WeaveProgress(Fold::new())
    }

    pub fn noted(&self, resource_id: &ResourceId, sequence: u64) {
        self.0.noted(resource_id, Applied(sequence));
    }

    /// Stop: every wait ends as if its signal had come.
    pub fn stop(&self) {
        self.0.stop();
    }
}

impl WeaveWaits for WeaveProgress {
    async fn when_applied(
        &self,
        resource_id: &ResourceId,
        sequence: u64,
        within: Duration,
    ) -> Result<(), Unsignalled> {
        let (Some(()) | None) = self.0.when(resource_id, sequence, within).await?;
        Ok(())
    }
}

/// The last decision `smelt:settled` has signalled of each resource.
pub struct SmeltProgress(Fold<Decision>);

impl SmeltProgress {
    #[expect(
        clippy::new_without_default,
        reason = "a fold begins at the moment it is made"
    )]
    pub fn new() -> SmeltProgress {
        SmeltProgress(Fold::new())
    }

    pub fn noted(&self, resource_id: &ResourceId, checksum: &str, outcome: SmeltSettledOutcome) {
        let checksum = checksum.to_owned();
        self.0.noted(resource_id, Decision { checksum, outcome });
    }

    /// Stop: every wait ends with no decision.
    pub fn stop(&self) {
        self.0.stop();
    }
}

impl SmeltWaits for SmeltProgress {
    async fn when_settled(
        &self,
        resource_id: &ResourceId,
        checksum: &str,
        within: Duration,
    ) -> Result<Option<SmeltSettledOutcome>, Unsignalled> {
        self.0.when(resource_id, checksum.to_owned(), within).await
    }
}
