//! The runtime's clock, moved ahead by a test: what is due in an hour is due
//! once the test says an hour has passed.

use crate::turns::turns;
use std::time::Duration;

/// Move the paused clock `ahead`, a `step` at a time. What came due at a
/// step runs before the next. No real time is waited.
pub async fn pass_time(ahead: Duration, step: Duration) {
    let mut passed = Duration::ZERO;
    while passed < ahead {
        let this_step = step.min(ahead - passed);
        tokio::time::advance(this_step).await;
        passed += this_step;
        turns().await;
    }
}
