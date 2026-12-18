//! What a driver learns once for every caller: its model's limits, and
//! whatever it learns with them.

use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};

use crate::error::InferenceError;

/// Nothing learned, an asking every caller shares, or what it learned.
enum Knowledge<T> {
    Unknown,
    Asking(Shared<BoxFuture<'static, Result<T, InferenceError>>>),
    Known(T),
}

/// One thing learned by asking, at the first call, and kept.
///
/// Callers that ask while it is being learned share the one asking. A
/// failure is not kept: the next call asks again, so an outage that passes
/// does not go on failing every later call.
///
/// The asking is no caller's own. A caller dropped while it waits leaves at
/// once, and the asking goes on for the others and for the next call.
pub struct Once<T> {
    knowledge: Arc<Mutex<Knowledge<T>>>,
}

impl<T> Default for Once<T> {
    fn default() -> Once<T> {
        Once {
            knowledge: Arc::new(Mutex::new(Knowledge::Unknown)),
        }
    }
}

fn locked<T>(knowledge: &Mutex<Knowledge<T>>) -> MutexGuard<'_, Knowledge<T>> {
    knowledge
        .lock()
        .expect("no holder of what is learned panicked holding it")
}

impl<T: Clone + Send + Sync + 'static> Once<T> {
    /// What was learned; or, where nothing is, what `learn` learns, asked
    /// once for every caller that asks while it is being learned.
    pub async fn get<F>(&self, learn: impl FnOnce() -> F) -> Result<T, InferenceError>
    where
        F: Future<Output = Result<T, InferenceError>> + Send + 'static,
    {
        let learning = {
            let mut knowledge = locked(&self.knowledge);
            match &*knowledge {
                Knowledge::Known(known) => return Ok(known.clone()),
                Knowledge::Asking(asking) => asking.clone(),
                Knowledge::Unknown => {
                    let keeping = Arc::clone(&self.knowledge);
                    let asking = learn();
                    // The asking ends in its own task, which keeps what it learned or forgets that it asked,
                    // whoever waits.
                    let asked = tokio::spawn(async move {
                        let answered = asking.await;
                        *locked(&keeping) = match &answered {
                            Ok(known) => Knowledge::Known(known.clone()),
                            Err(_) => Knowledge::Unknown,
                        };
                        answered
                    });
                    let learning = async move { asked.await.expect("the asking runs to its end") }
                        .boxed()
                        .shared();
                    *knowledge = Knowledge::Asking(learning.clone());
                    learning
                }
            }
        };
        learning.await
    }
}
