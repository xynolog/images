//! Locks taken by name, each there only while it is held or waited for.

use crate::archivist::locked;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::OwnedMutexGuard;

/// One lock for each thing held, by its name, for as long as it is held or
/// waited for.
#[derive(Default)]
pub struct Locks(Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>);

impl Locks {
    pub async fn hold(&self, name: &str) -> OwnedMutexGuard<()> {
        let lock = {
            let mut held = locked(&self.0);
            held.retain(|_, lock| lock.strong_count() > 0);
            match held.get(name).and_then(Weak::upgrade) {
                Some(lock) => lock,
                None => {
                    let lock = Arc::new(tokio::sync::Mutex::new(()));
                    held.insert(name.to_owned(), Arc::downgrade(&lock));
                    lock
                }
            }
        };
        lock.lock_owned().await
    }

    /// Hold each of `names`, in their order, which every holder of several
    /// takes them in: none waits for another that waits for it.
    pub async fn hold_all(&self, names: BTreeSet<&str>) -> Vec<OwnedMutexGuard<()>> {
        let mut held = Vec::new();
        for name in names {
            held.push(self.hold(name).await);
        }
        held
    }
}

#[cfg(test)]
mod tests;
