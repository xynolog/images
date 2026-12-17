//! The supervisor every Xynolog service image runs its service under when the
//! launcher asks it to (`boot.sh`, under tini). It starts the image's CMD,
//! starts it again when it dies, kills it when it hangs, gives up on it when
//! it refuses to boot, and passes a stop on to it and waits for it.
//!
//! Its input is two variables, and the CMD as its arguments:
//!
//! - `SUPERVISE_NAME`, the service's name, in its events and in the name of
//!   their log's directory;
//! - `SUPERVISE_PROBE`, the URL of the service's health, which the supervisor
//!   asks every ten seconds, and heeds once the service has answered it once.
//!
//! Each life is told where the events log is (`SUPERVISE_EVENTS`), reads
//! nothing, and takes every signal at its default.
#![deny(unsafe_code)]

mod events;
mod policy;
mod probe;
mod signals;

use std::env::{self, VarError};
use std::ffi::OsString;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use tokio::process::{Child, Command};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::time::sleep;
use xynolog::service_environment::{SUPERVISE_EVENTS, SUPERVISE_NAME};
use xynolog::service_texts::service_telemetry_log_lines_supervisor_line;

use events::{Events, now};
use policy::{Counts, Next, SHORT, after_death, died_by};
use probe::Probe;
use signals::{at_defaults, terminate};

/// The URL of the service's health: the supervisor's own input, which no Protocol table states.
const SUPERVISE_PROBE: &str = "SUPERVISE_PROBE";
/// How long the supervisor waits before each probe.
const PROBE_EVERY: Duration = Duration::from_secs(10);
/// Failed probes in a row, after one was answered, that make the service hung.
const PROBE_FAILS: u32 = 3;
/// How long a hung service has after its TERM before it is sent KILL.
const KILL_AFTER: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let Some(name) = required(SUPERVISE_NAME) else {
        return ExitCode::from(2);
    };
    let Some(probe) = required(SUPERVISE_PROBE) else {
        return ExitCode::from(2);
    };
    let command: Vec<OsString> = env::args_os().skip(1).collect();
    if command.is_empty() {
        eprintln!("xynolog-supervisor: no command given — expected the image CMD as arguments");
        return ExitCode::from(1);
    }
    let Some(probe) = Probe::of(&probe) else {
        eprintln!("xynolog-supervisor: {SUPERVISE_PROBE} is no http:// URL: {probe}");
        return ExitCode::from(2);
    };
    let supervised = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(supervise(&name, &probe, &command)));
    supervised.unwrap_or_else(|error| {
        eprintln!("xynolog-supervisor: {error}");
        ExitCode::FAILURE
    })
}

/// The value of `variable`, or `None`, said on stderr, where it is unset or empty.
fn required(variable: &str) -> Option<String> {
    match env::var(variable) {
        Ok(value) if !value.is_empty() => return Some(value),
        Ok(_) | Err(VarError::NotPresent) => {
            eprintln!("xynolog-supervisor: {variable} is required")
        }
        Err(VarError::NotUnicode(_)) => eprintln!("xynolog-supervisor: {variable} is not UTF-8"),
    }
    None
}

/// Supervises `command` until it is stopped, or given up on.
async fn supervise(name: &str, probe: &Probe, command: &[OsString]) -> io::Result<ExitCode> {
    let events = Events::of(name);
    let mut stops = Stops {
        term: signal(SignalKind::terminate())?,
        int: signal(SignalKind::interrupt())?,
    };
    let mut counts = Counts::default();
    loop {
        let started = Instant::now();
        let rapid = counts.rapid.to_string();
        events.write(&service_telemetry_log_lines_supervisor_line(
            &now(),
            name,
            &rapid,
        ));
        let mut life = Command::new(&command[0]);
        life.args(&command[1..])
            .env(SUPERVISE_EVENTS, events.log())
            .stdin(Stdio::null());
        at_defaults(&mut life);
        let spawned = life.spawn();
        let (status, stopped) = match spawned {
            Ok(child) => live(child, name, probe, &events, &mut stops).await?,
            Err(error) => {
                eprintln!(
                    "xynolog-supervisor: {}: {error}",
                    command[0].to_string_lossy()
                );
                (not_started(&error), false)
            }
        };
        if stopped {
            events.note(&format!("stopped by TERM (exit {status}) — not restarting"));
            return Ok(ExitCode::SUCCESS);
        }
        let lived = started.elapsed();
        events.note(&format!(
            "{name} exited code={status} after {}s",
            lived.as_secs()
        ));
        let next;
        (counts, next) = after_death(counts, lived);
        let pause = match next {
            Next::GiveUp => {
                events.note(&format!(
                    "gave up: {} rapid failures — a deterministic refusal should be visible, not looped",
                    counts.rapid
                ));
                return Ok(ExitCode::FAILURE);
            }
            Next::Restart {
                pause,
                crash_looping,
            } => {
                if crash_looping {
                    // Never the words "starting <name>" here: the restart count counts every line that holds them.
                    events.note(&format!(
                        "{name} is crash-looping: {} {}s after it started; deaths in a row within {}s of a start: {}; the next start is in {}s",
                        died_by(status),
                        lived.as_secs(),
                        SHORT.as_secs(),
                        counts.short,
                        pause.as_secs()
                    ));
                }
                pause
            }
        };
        tokio::select! {
            () = sleep(pause) => {}
            () = stops.next() => {
                events.note("stopped by TERM between lives — not restarting");
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
}

/// TERM and INT, either of which stops the supervisor.
struct Stops {
    term: Signal,
    int: Signal,
}

impl Stops {
    /// The next stop. Dropped before it comes, it loses none.
    async fn next(&mut self) {
        tokio::select! {
            _ = self.term.recv() => {}
            _ = self.int.recv() => {}
        }
    }
}

/// One life of the service, until it exits: a stop is passed on to it as
/// TERM, and waited for; a hung service is sent TERM, and KILL after
/// [`KILL_AFTER`]. Its status, as a shell reports it, and whether it was
/// stopped.
async fn live(
    mut child: Child,
    name: &str,
    probe: &Probe,
    events: &Events,
    stops: &mut Stops,
) -> io::Result<(i32, bool)> {
    let pid = child.id().expect("a child not yet waited on has its pid");
    let mut stopping = false;
    let mut hung = false;
    let mut killed = false;
    let prober = hang(probe);
    tokio::pin!(prober);
    let kill = sleep(Duration::ZERO);
    tokio::pin!(kill);
    loop {
        tokio::select! {
            status = child.wait() => return Ok((shell_status(status?), stopping)),
            () = stops.next() => {
                stopping = true;
                terminate(&child);
            }
            // Once a stop is passed on, the service is on its way down, and no longer probed.
            () = &mut prober, if !hung && !stopping => {
                hung = true;
                events.note(&format!(
                    "{name}'s health probe failed {PROBE_FAILS}x after arming — killing hung child {pid}"
                ));
                terminate(&child);
                kill.as_mut().reset(tokio::time::Instant::now() + KILL_AFTER);
            }
            () = &mut kill, if hung && !killed => {
                killed = true;
                // As `kill -KILL`: a child that has just exited is not reaped
                // yet, and the KILL reaches no other process.
                let _ = child.start_kill();
            }
        }
    }
}

/// Resolves when the service is hung: its probe, once answered, then failed
/// [`PROBE_FAILS`] times in a row. A service whose probe was never answered
/// is never hung, since readiness is the launcher's to judge.
async fn hang(probe: &Probe) {
    let mut armed = false;
    let mut fails = 0;
    loop {
        sleep(PROBE_EVERY).await;
        if probe.answered().await {
            armed = true;
            fails = 0;
        } else if armed {
            fails += 1;
            if fails >= PROBE_FAILS {
                return;
            }
        }
    }
}

/// A status as a shell reports it: a death by a signal is 128 and the signal's number.
fn shell_status(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .expect("a child that has exited did so with a status or by a signal")
}

/// The status a shell gives a command it could not start: 127 for one not
/// found, 126 for any other.
fn not_started(error: &io::Error) -> i32 {
    if error.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}
