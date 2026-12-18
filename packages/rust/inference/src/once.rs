//! What a driver learns once for every caller: its model's limits, and
//! whatever it learns with them.

use std::future::Future;
use std::marker::PhantomData;

use crate::error::InferenceError;

/// One thing learned by asking, at the first call, and kept.
///
/// Callers that ask while it is being learned share the one asking. A
/// failure is not kept: the next call asks again, so an outage that passes
/// does not go on failing every later call.
///
/// The asking is no caller's own. A caller dropped while it waits leaves at
/// once, and the asking goes on for the others and for the next call.
pub struct Once<T> {
    learned: PhantomData<T>,
}

impl<T> Default for Once<T> {
    fn default() -> Once<T> {
        Once {
            learned: PhantomData,
        }
    }
}

impl<T: Clone + Send + Sync + 'static> Once<T> {
    /// What was learned; or, where nothing is, what `learn` learns, asked
    /// once for every caller that asks while it is being learned.
    pub async fn get<F>(&self, learn: impl FnOnce() -> F) -> Result<T, InferenceError>
    where
        F: Future<Output = Result<T, InferenceError>> + Send + 'static,
    {
        let _ = learn;
        todo!()
    }
}
