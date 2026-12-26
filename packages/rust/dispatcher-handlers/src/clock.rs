//! The times a job's record states, and how long ago one was.

use jiff::Timestamp;
use std::time::Duration;

/// Now, as the record writes times: ISO 8601, milliseconds, UTC. Times
/// written so are in the order of their text.
pub fn now() -> String {
    format!("{:.3}", Timestamp::now())
}

/// How long ago `then` was: no time at all for one still to come.
pub fn since(then: Timestamp) -> Duration {
    Duration::try_from(Timestamp::now() - then).unwrap_or(Duration::ZERO)
}

/// How long ago an ISO 8601 time was; `None` when it does not parse.
pub fn age_of(time: &str) -> Option<Duration> {
    time.parse().ok().map(since)
}
