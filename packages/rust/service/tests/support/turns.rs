//! Turns of the runtime, given to whatever is due.

use tokio::task::yield_now;

/// Give the runtime turns enough for what is due, and whatever that wakes,
/// to run.
pub async fn turns() {
    for _ in 0..20 {
        yield_now().await;
    }
}
