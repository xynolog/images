//! What follows a death: the supervisor's policy, as a function of what it
//! counts and how long the life lived. It reads no clock and runs no process.
//!
//! Two kinds of short life. A service that dies within [`RAPID`] of its start
//! refused to boot: the same refusal comes every time, so after [`MAX_RAPID`]
//! in a row the supervisor gives up, and the failure is seen. A service that
//! lives longer than that and still dies within [`SHORT`] booted and then
//! failed at its work, and may be making progress between deaths: it is
//! started again, after a wait that doubles each time up to [`MAX_WAIT`], and
//! each death says it is crash-looping. A life of [`SHORT`] or more ends both
//! counts.

use std::time::Duration;

/// A death sooner than this after a start is a refusal to boot.
pub const RAPID: Duration = Duration::from_secs(10);
/// Refusals to boot in a row, after which the supervisor gives up.
pub const MAX_RAPID: u32 = 5;
/// A death sooner than this after a start, past [`RAPID`], is a crash loop's.
pub const SHORT: Duration = Duration::from_secs(60);
/// The pause before the next start, after any death but a crash loop's.
pub const PAUSE: Duration = Duration::from_secs(2);
/// A crash loop's first wait, which each death in a row doubles.
pub const FIRST_WAIT: Duration = Duration::from_secs(2);
/// The longest wait before a crash-looping service is started again.
pub const MAX_WAIT: Duration = Duration::from_secs(60);

/// What the supervisor counts from one life to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Refusals to boot in a row: the count each start line carries.
    pub rapid: u32,
    /// Crash-loop deaths in a row.
    pub short: u32,
    /// The last crash loop's wait, or zero when there was none since a long life.
    pub backoff: Duration,
}

/// What the supervisor does after a death.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// The service is started again after `pause`. `crash_looping` when the
    /// death was a crash loop's, which the supervisor says.
    Restart {
        pause: Duration,
        crash_looping: bool,
    },
    /// [`MAX_RAPID`] refusals to boot in a row: the supervisor gives up.
    GiveUp,
}

/// The counts after a death `lived` after its start, and what follows it.
pub fn after_death(counts: Counts, lived: Duration) -> (Counts, Next) {
    if lived < RAPID {
        let counts = Counts {
            rapid: counts.rapid + 1,
            ..counts
        };
        if counts.rapid >= MAX_RAPID {
            return (counts, Next::GiveUp);
        }
        return (
            counts,
            Next::Restart {
                pause: PAUSE,
                crash_looping: false,
            },
        );
    }
    if lived < SHORT {
        let backoff = if counts.backoff.is_zero() {
            FIRST_WAIT
        } else {
            (counts.backoff * 2).min(MAX_WAIT)
        };
        let counts = Counts {
            rapid: 0,
            short: counts.short + 1,
            backoff,
        };
        return (
            counts,
            Next::Restart {
                pause: backoff,
                crash_looping: true,
            },
        );
    }
    (
        Counts::default(),
        Next::Restart {
            pause: PAUSE,
            crash_looping: false,
        },
    )
}

/// How a service died, as a clause of the line that says it is
/// crash-looping. `status` is as a shell reports it: a death by a signal is
/// 128 and the signal's number.
pub fn died_by(status: i32) -> String {
    match status - 128 {
        9 => "killed by signal 9, which under a memory ceiling is almost always running out of memory".to_owned(),
        signal if signal > 0 => format!("killed by signal {signal}"),
        _ => format!("exited with status {status}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, Next, after_death, died_by};
    use std::time::Duration;

    fn seconds(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    /// The pause after each of `deaths`, each `lived` after its start, from no counts.
    fn pauses(deaths: usize, lived: Duration) -> Vec<Next> {
        let mut counts = Counts::default();
        (0..deaths)
            .map(|_| {
                let next;
                (counts, next) = after_death(counts, lived);
                next
            })
            .collect()
    }

    #[test]
    fn five_deaths_in_a_row_within_ten_seconds_of_their_starts_are_given_up_on() {
        let restart = Next::Restart {
            pause: seconds(2.0),
            crash_looping: false,
        };
        assert_eq!(
            pauses(5, seconds(0.0)),
            [restart, restart, restart, restart, Next::GiveUp]
        );
        let mut counts = Counts::default();
        for rapid in 1..=5 {
            (counts, _) = after_death(counts, seconds(3.0));
            assert_eq!(counts.rapid, rapid);
        }
    }

    #[test]
    fn a_refusal_to_boot_leaves_the_crash_loops_counts_as_they_were() {
        let looping = Counts {
            rapid: 0,
            short: 2,
            backoff: seconds(4.0),
        };
        let (counts, next) = after_death(looping, seconds(1.0));
        assert_eq!(
            counts,
            Counts {
                rapid: 1,
                ..looping
            }
        );
        assert_eq!(
            next,
            Next::Restart {
                pause: seconds(2.0),
                crash_looping: false
            }
        );
    }

    #[test]
    fn a_death_within_a_minute_is_a_crash_loops_and_its_wait_doubles() {
        let refused = Counts {
            rapid: 3,
            short: 0,
            backoff: Duration::ZERO,
        };
        let (counts, next) = after_death(refused, seconds(11.0));
        assert_eq!(
            counts,
            Counts {
                rapid: 0,
                short: 1,
                backoff: seconds(2.0)
            }
        );
        assert_eq!(
            next,
            Next::Restart {
                pause: seconds(2.0),
                crash_looping: true
            }
        );
        let (counts, next) = after_death(counts, seconds(30.0));
        assert_eq!(
            counts,
            Counts {
                rapid: 0,
                short: 2,
                backoff: seconds(4.0)
            }
        );
        assert_eq!(
            next,
            Next::Restart {
                pause: seconds(4.0),
                crash_looping: true
            }
        );
    }

    #[test]
    fn a_crash_loops_wait_is_never_more_than_a_minute() {
        let waits: Vec<u64> = pauses(8, seconds(20.0))
            .into_iter()
            .map(|next| match next {
                Next::Restart {
                    pause,
                    crash_looping: true,
                } => pause.as_secs(),
                other => panic!("a crash loop's death was followed by {other:?}"),
            })
            .collect();
        assert_eq!(waits, [2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn a_life_of_a_minute_or_more_ends_both_counts() {
        let looping = Counts {
            rapid: 0,
            short: 4,
            backoff: seconds(16.0),
        };
        let (counts, next) = after_death(looping, seconds(60.0));
        assert_eq!(counts, Counts::default());
        assert_eq!(
            next,
            Next::Restart {
                pause: seconds(2.0),
                crash_looping: false
            }
        );
        let (counts, _) = after_death(looping, seconds(3600.0));
        assert_eq!(counts, Counts::default());
    }

    #[test]
    fn ten_and_sixty_seconds_are_the_boundaries_however_close_a_life_comes() {
        let kind = |lived: f64| match after_death(Counts::default(), seconds(lived)) {
            (counts, _) if counts.rapid == 1 => "refusal",
            (counts, _) if counts.short == 1 => "crash loop",
            (counts, _) if counts == Counts::default() => "long life",
            (counts, next) => panic!("a life of {lived}s left {counts:?} and {next:?}"),
        };
        assert_eq!(kind(9.999), "refusal");
        assert_eq!(kind(10.0), "crash loop");
        assert_eq!(kind(59.999), "crash loop");
        assert_eq!(kind(60.0), "long life");
    }

    #[test]
    fn how_a_service_died_is_read_from_its_status() {
        assert_eq!(
            died_by(137),
            "killed by signal 9, which under a memory ceiling is almost always running out of memory"
        );
        assert_eq!(died_by(143), "killed by signal 15");
        assert_eq!(died_by(3), "exited with status 3");
        assert_eq!(died_by(128), "exited with status 128");
    }
}
