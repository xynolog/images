//! The two folds a gather waits on: what `weave:applied` and `smelt:settled`
//! have signalled of each resource (protocol/contract/LIBRARIAN.md § The two
//! waits, § Stopping).
//!
//! The clock is tokio's, paused: a wait that runs out takes no time, and an
//! entry's age is the time the test lets pass.

use std::pin::pin;
use std::time::Duration;

use futures::FutureExt as _;
use futures::poll;
use tokio::time::{Instant, advance, sleep_until};
use xynolog::types::SmeltSettledOutcome::{self, Indexed, Skipped};
use xynolog_librarian_answers::progress::{SmeltProgress, WeaveProgress};
use xynolog_librarian_answers::reads::{SmeltWaits, Unsignalled, WeaveWaits};

use crate::doubles::id;

/// A bound no test waits out.
const LONG: Duration = Duration::from_secs(1000);

/// A bound a test waits out, too short to age an entry by.
const SHORT: Duration = Duration::from_millis(10);

const R1: &str = "res-1";
const R2: &str = "res-2";

/// What a wait comes to with no time passing: `None` where it waits.
fn at_once(
    weave: &WeaveProgress,
    resource: &str,
    sequence: u64,
) -> Option<Result<(), Unsignalled>> {
    weave
        .when_applied(&id(resource), sequence, LONG)
        .now_or_never()
}

type Settled = Result<Option<SmeltSettledOutcome>, Unsignalled>;

fn settled_at_once(smelt: &SmeltProgress, resource: &str, checksum: &str) -> Option<Settled> {
    smelt
        .when_settled(&id(resource), checksum, LONG)
        .now_or_never()
}

// ── weave:applied ─────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_wait_for_a_sequence_number_the_fold_has_reached_returns_at_once() {
    let weave = WeaveProgress::new();
    weave.noted(&id(R1), 5);
    assert_eq!(at_once(&weave, R1, 3), Some(Ok(())));
    assert_eq!(at_once(&weave, R1, 5), Some(Ok(())));
}

#[tokio::test(start_paused = true)]
async fn a_signal_wakes_every_wait_at_or_below_it_and_no_wait_above_it() {
    let weave = WeaveProgress::new();
    let r1 = id(R1);
    let mut below = pin!(weave.when_applied(&r1, 6, LONG));
    let mut at = pin!(weave.when_applied(&r1, 8, LONG));
    let mut above = pin!(weave.when_applied(&r1, 9, SHORT));
    assert!(poll!(&mut below).is_pending());
    assert!(poll!(&mut at).is_pending());
    assert!(poll!(&mut above).is_pending());

    weave.noted(&r1, 8);

    assert_eq!(below.now_or_never(), Some(Ok(())));
    assert_eq!(at.now_or_never(), Some(Ok(())));
    assert!(poll!(&mut above).is_pending());
    assert_eq!(above.await, Err(Unsignalled::TimedOut));
}

#[tokio::test(start_paused = true)]
async fn a_signal_of_another_resource_and_a_lower_one_wake_nothing() {
    let weave = WeaveProgress::new();
    let r1 = id(R1);
    let mut waiting = pin!(weave.when_applied(&r1, 7, SHORT));
    assert!(poll!(&mut waiting).is_pending());

    weave.noted(&id(R2), 9);
    weave.noted(&r1, 6);

    assert!(poll!(&mut waiting).is_pending());
    assert_eq!(waiting.await, Err(Unsignalled::TimedOut));
}

#[tokio::test(start_paused = true)]
async fn a_wait_whose_signal_never_comes_runs_out_at_its_bound_and_a_later_signal_is_kept() {
    let weave = WeaveProgress::new();
    let began = Instant::now();

    let ended = weave.when_applied(&id(R1), 1, Duration::from_secs(2)).await;

    assert_eq!(ended, Err(Unsignalled::TimedOut));
    assert_eq!(began.elapsed(), Duration::from_secs(2));
    weave.noted(&id(R1), 1);
    assert_eq!(at_once(&weave, R1, 1), Some(Ok(())));
}

#[tokio::test(start_paused = true)]
async fn a_signal_that_comes_as_the_bound_runs_out_is_a_signal_that_came() {
    let weave = WeaveProgress::new();
    let r1 = id(R1);
    let mut waiting = pin!(weave.when_applied(&r1, 7, SHORT));
    assert!(poll!(&mut waiting).is_pending());

    advance(SHORT).await;
    weave.noted(&r1, 7);

    assert_eq!(waiting.await, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn what_is_kept_only_rises() {
    let weave = WeaveProgress::new();
    weave.noted(&id(R1), 9);
    weave.noted(&id(R1), 4);
    assert_eq!(at_once(&weave, R1, 9), Some(Ok(())));
    assert_eq!(at_once(&weave, R1, 10), None);
}

#[tokio::test(start_paused = true)]
async fn a_wait_that_is_dropped_is_gone_and_the_signal_is_kept() {
    let weave = WeaveProgress::new();
    assert_eq!(at_once(&weave, R1, 7), None);
    weave.noted(&id(R1), 7);
    assert_eq!(at_once(&weave, R1, 7), Some(Ok(())));
}

#[tokio::test(start_paused = true)]
async fn an_applied_entry_five_minutes_old_is_forgotten_at_most_once_a_minute() {
    let began = Instant::now();
    let at = |seconds: u64| sleep_until(began + Duration::from_secs(seconds));
    let weave = WeaveProgress::new();
    weave.noted(&id(R1), 1);
    at(2).await;
    weave.noted(&id(R2), 1);

    // Five minutes and a second on, a signal sweeps: the first entry is that old, and the second is not.
    at(301).await;
    weave.noted(&id("res-3"), 1);
    assert_eq!(at_once(&weave, R1, 1), None);
    assert_eq!(at_once(&weave, R2, 1), Some(Ok(())));

    // Two seconds later the second is old enough, and no minute has passed since the sweep.
    at(303).await;
    weave.noted(&id("res-4"), 1);
    assert_eq!(at_once(&weave, R2, 1), Some(Ok(())));

    // A minute after the sweep the next signal sweeps again.
    at(361).await;
    weave.noted(&id("res-5"), 1);
    assert_eq!(at_once(&weave, R2, 1), None);
    assert_eq!(at_once(&weave, "res-3", 1), Some(Ok(())));
}

#[tokio::test(start_paused = true)]
async fn a_signal_that_states_nothing_new_makes_its_entry_new() {
    let began = Instant::now();
    let weave = WeaveProgress::new();
    weave.noted(&id(R1), 3);

    sleep_until(began + Duration::from_secs(240)).await;
    weave.noted(&id(R1), 3);
    weave.noted(&id(R1), 2);

    // A sweep finds the entry a minute old, and keeps it, as high as it was.
    sleep_until(began + Duration::from_secs(301)).await;
    weave.noted(&id(R2), 1);
    assert_eq!(at_once(&weave, R1, 3), Some(Ok(())));
}

#[tokio::test(start_paused = true)]
async fn a_stopped_weave_fold_lets_every_wait_go_as_if_the_signal_had_come() {
    let weave = WeaveProgress::new();
    let r1 = id(R1);
    let mut waiting = pin!(weave.when_applied(&r1, 7, LONG));
    assert!(poll!(&mut waiting).is_pending());

    weave.stop();

    assert_eq!(waiting.now_or_never(), Some(Ok(())));
    assert_eq!(at_once(&weave, R2, 99), Some(Ok(())));
    // Stopping twice is stopping once.
    weave.stop();
    weave.noted(&r1, 7);
    assert_eq!(at_once(&weave, R1, 8), Some(Ok(())));
}

// ── smelt:settled ─────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_wait_for_the_decision_the_fold_keeps_is_answered_at_once() {
    let smelt = SmeltProgress::new();
    smelt.noted(&id(R1), "cs-a", Indexed);
    smelt.noted(&id(R2), "cs-b", Skipped);
    assert_eq!(settled_at_once(&smelt, R1, "cs-a"), Some(Ok(Some(Indexed))));
    assert_eq!(settled_at_once(&smelt, R2, "cs-b"), Some(Ok(Some(Skipped))));
}

#[tokio::test(start_paused = true)]
async fn a_wait_is_answered_with_the_decision_of_its_bytes_and_by_no_other() {
    for outcome in [Indexed, Skipped] {
        let smelt = SmeltProgress::new();
        let r1 = id(R1);
        let mut waiting = pin!(smelt.when_settled(&r1, "cs-new", LONG));
        assert!(poll!(&mut waiting).is_pending());

        smelt.noted(&r1, "cs-old", Indexed);
        smelt.noted(&id(R2), "cs-new", Indexed);
        assert!(poll!(&mut waiting).is_pending());

        smelt.noted(&r1, "cs-new", outcome);
        assert_eq!(waiting.now_or_never(), Some(Ok(Some(outcome))));
    }
}

#[tokio::test(start_paused = true)]
async fn a_decision_another_follows_before_the_wait_runs_is_still_its_answer() {
    let smelt = SmeltProgress::new();
    let r1 = id(R1);
    let mut waiting = pin!(smelt.when_settled(&r1, "cs-a", LONG));
    assert!(poll!(&mut waiting).is_pending());

    smelt.noted(&r1, "cs-a", Skipped);
    smelt.noted(&r1, "cs-b", Indexed);

    assert_eq!(waiting.now_or_never(), Some(Ok(Some(Skipped))));
}

#[tokio::test(start_paused = true)]
async fn the_last_decision_of_a_resource_is_the_one_kept() {
    let smelt = SmeltProgress::new();
    smelt.noted(&id(R1), "cs-v1", Indexed);
    smelt.noted(&id(R1), "cs-v2", Skipped);
    assert_eq!(
        settled_at_once(&smelt, R1, "cs-v2"),
        Some(Ok(Some(Skipped)))
    );
    assert_eq!(settled_at_once(&smelt, R1, "cs-v1"), None);
}

#[tokio::test(start_paused = true)]
async fn a_wait_whose_decision_never_comes_runs_out_at_its_bound_and_a_later_decision_is_kept() {
    let smelt = SmeltProgress::new();
    let began = Instant::now();

    let ended = smelt
        .when_settled(&id(R1), "cs-a", Duration::from_secs(2))
        .await;

    assert_eq!(ended, Err(Unsignalled::TimedOut));
    assert_eq!(began.elapsed(), Duration::from_secs(2));
    smelt.noted(&id(R1), "cs-a", Indexed);
    assert_eq!(settled_at_once(&smelt, R1, "cs-a"), Some(Ok(Some(Indexed))));
}

#[tokio::test(start_paused = true)]
async fn a_decision_that_comes_as_the_bound_runs_out_is_a_decision_that_came() {
    let smelt = SmeltProgress::new();
    let r1 = id(R1);
    let mut waiting = pin!(smelt.when_settled(&r1, "cs-a", SHORT));
    assert!(poll!(&mut waiting).is_pending());

    advance(SHORT).await;
    smelt.noted(&r1, "cs-a", Indexed);

    assert_eq!(waiting.await, Ok(Some(Indexed)));
}

#[tokio::test(start_paused = true)]
async fn a_settled_entry_five_minutes_old_is_forgotten_at_most_once_a_minute() {
    let began = Instant::now();
    let at = |seconds: u64| sleep_until(began + Duration::from_secs(seconds));
    let smelt = SmeltProgress::new();
    smelt.noted(&id(R1), "cs-1", Indexed);
    at(2).await;
    smelt.noted(&id(R2), "cs-2", Skipped);

    at(301).await;
    smelt.noted(&id("res-3"), "cs-3", Indexed);
    assert_eq!(settled_at_once(&smelt, R1, "cs-1"), None);
    assert_eq!(settled_at_once(&smelt, R2, "cs-2"), Some(Ok(Some(Skipped))));

    at(303).await;
    smelt.noted(&id("res-4"), "cs-4", Indexed);
    assert_eq!(settled_at_once(&smelt, R2, "cs-2"), Some(Ok(Some(Skipped))));

    at(361).await;
    smelt.noted(&id("res-5"), "cs-5", Indexed);
    assert_eq!(settled_at_once(&smelt, R2, "cs-2"), None);
    assert_eq!(
        settled_at_once(&smelt, "res-3", "cs-3"),
        Some(Ok(Some(Indexed)))
    );
}

#[tokio::test(start_paused = true)]
async fn a_stopped_smelt_fold_lets_every_wait_go_with_no_decision() {
    let smelt = SmeltProgress::new();
    let r1 = id(R1);
    smelt.noted(&id(R2), "cs-b", Indexed);
    let mut waiting = pin!(smelt.when_settled(&r1, "cs-a", LONG));
    assert!(poll!(&mut waiting).is_pending());

    smelt.stop();

    assert_eq!(waiting.now_or_never(), Some(Ok(None)));
    // A wait made after it has stopped has no decision, also of bytes it kept one of.
    assert_eq!(settled_at_once(&smelt, R2, "cs-b"), Some(Ok(None)));
    smelt.stop();
    smelt.noted(&r1, "cs-a", Indexed);
    assert_eq!(settled_at_once(&smelt, R1, "cs-a"), Some(Ok(None)));
}
