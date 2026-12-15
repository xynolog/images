//! State changed under a lock, and waited on until it is as wanted.

use std::ops::{Deref, DerefMut};
use std::pin::pin;
use std::sync::{Mutex, MutexGuard};
use tokio::sync::Notify;

pub(crate) struct Guarded<S> {
    state: Mutex<S>,
    changed: Notify,
}

/// The state, held. Whoever waits on it looks again once it is let go.
pub(crate) struct Changing<'a, S> {
    state: MutexGuard<'a, S>,
    changed: &'a Notify,
}

impl<S> Guarded<S> {
    pub(crate) fn new(state: S) -> Guarded<S> {
        Guarded {
            state: Mutex::new(state),
            changed: Notify::new(),
        }
    }

    pub(crate) fn lock(&self) -> Changing<'_, S> {
        Changing {
            state: self.held(),
            changed: &self.changed,
        }
    }

    /// Wait until `ready` answers, and answer what it answers. It is asked
    /// again each time the state is let go, and changes the state only
    /// where it answers.
    pub(crate) async fn until<T>(&self, mut ready: impl FnMut(&mut S) -> Option<T>) -> T {
        loop {
            let mut changed = pin!(self.changed.notified());
            changed.as_mut().enable();
            let answered = ready(&mut self.held());
            if let Some(answered) = answered {
                self.changed.notify_waiters();
                return answered;
            }
            changed.await;
        }
    }

    fn held(&self) -> MutexGuard<'_, S> {
        self.state
            .lock()
            .expect("no code panics while it holds the state")
    }
}

impl<S> Deref for Changing<'_, S> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.state
    }
}

impl<S> DerefMut for Changing<'_, S> {
    fn deref_mut(&mut self) -> &mut S {
        &mut self.state
    }
}

impl<S> Drop for Changing<'_, S> {
    fn drop(&mut self) {
        self.changed.notify_waiters();
    }
}
