//! Connecting to what a service cannot start without, and how long it waits
//! for an answer.
//!
//! A service that starts connects to what it reads or writes for as long as
//! it runs: its graph database, its vector index. Each is given one minute
//! to answer, the same minute in every service. What has not answered by
//! then ends the start: the service says what did not answer and exits, to
//! be started again by whatever supervises it.

use std::fmt;
use std::future::Future;
use std::time::Duration;

/// How long what a service connects to is given to answer when the service
/// starts. Past it the service exits, to be started again.
pub(crate) const CONNECT_WITHIN: Duration = Duration::from_secs(60);

/// What a service connects to did not answer within the minute a start
/// waits. Its words are what the service says before it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotConnected {
    what: String,
}

impl fmt::Display for NotConnected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The {} did not answer within {} seconds",
            self.what,
            CONNECT_WITHIN.as_secs()
        )
    }
}

impl std::error::Error for NotConnected {}

/// What `connecting` answers, waited for as long as a start waits and no
/// longer.
///
/// `what` is what is being connected to, as the refusal names it after
/// `The`: `graph database`. Where it has not answered in time, what was
/// waiting on it is dropped.
pub async fn connected<T>(
    what: &str,
    connecting: impl Future<Output = T>,
) -> Result<T, NotConnected> {
    tokio::time::timeout(CONNECT_WITHIN, connecting)
        .await
        .map_err(|_| NotConnected {
            what: what.to_owned(),
        })
}
