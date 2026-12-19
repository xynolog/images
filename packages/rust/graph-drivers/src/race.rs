//! Sending again what a server rolled back because it lost a race with
//! another write. Each server says so in words of its own, which its own
//! connection reads; how many times it is sent, and how long between, is
//! decided here, once.

use std::time::Duration;

use xynolog_graph::store::GraphError;

/// How many times what loses a race is sent, and how long the first wait
/// before sending it again is. Each wait is twice the one before.
const ATTEMPTS: u32 = 8;
const FIRST_WAIT: Duration = Duration::from_millis(25);

/// Why an attempt failed.
pub(crate) struct Failed {
    /// Whether the server says that the attempt lost a race, and that it
    /// rolled all of it back.
    pub(crate) lost_a_race: bool,
    pub(crate) said: GraphError,
}

impl From<GraphError> for Failed {
    fn from(said: GraphError) -> Failed {
        Failed {
            lost_a_race: false,
            said,
        }
    }
}

/// What `attempt` answers, made again each time it loses a race. A failure
/// of any other kind ends it, and so does the last attempt's.
pub(crate) async fn until_not_lost<T, Attempt>(
    attempt: impl Fn() -> Attempt,
) -> Result<T, GraphError>
where
    Attempt: Future<Output = Result<T, Failed>>,
{
    let mut wait = FIRST_WAIT;
    for _ in 1..ATTEMPTS {
        match attempt().await {
            Err(failed) if failed.lost_a_race => {
                tokio::time::sleep(wait).await;
                wait *= 2;
            }
            ended => return ended.map_err(|failed| failed.said),
        }
    }
    attempt().await.map_err(|failed| failed.said)
}
