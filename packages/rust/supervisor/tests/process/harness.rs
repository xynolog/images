//! A supervisor run as an image runs it: its two variables set, and the
//! image's CMD as its arguments. Every line it and its service print, on
//! either stream, is kept with when it came; an endpoint started here answers
//! its probe, or stops answering.

use std::any::Any;
use std::ffi::OsString;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use xynolog::service_environment::{SUPERVISE_EVENTS, SUPERVISE_NAME};
use xynolog::service_texts::service_telemetry_log_lines_supervisor_line;

/// The supervisor's own input: the URL of the service's health, which no Protocol table states.
pub const SUPERVISE_PROBE: &str = "SUPERVISE_PROBE";

/// A probe nothing answers: the service it asks about is never armed for a hang.
pub const NOBODY: &str = "http://127.0.0.1:9/health";

/// How long a test waits for a line it expects: a hung service is killed some
/// forty seconds after its start.
const LONGEST_WAIT: Duration = Duration::from_secs(90);

/// Where the events log goes when the state mount can hold it.
const STATE: &str = "/xynolog-state";

/// One of the two programs a carried rule holds of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    Script,
    Binary,
}

impl Program {
    pub fn label(self) -> &'static str {
        match self {
            Program::Script => "sh shared/supervise.sh",
            Program::Binary => "xynolog-supervisor",
        }
    }

    /// The command line that runs the program, before the image's CMD.
    fn line(self) -> Vec<OsString> {
        match self {
            Program::Script => {
                let script =
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../shared/supervise.sh");
                vec!["sh".into(), script.into()]
            }
            Program::Binary => vec![env!("CARGO_BIN_EXE_xynolog-supervisor").into()],
        }
    }
}

/// Runs `test` on the script and on the binary at once, and fails if it
/// failed on either, saying how it went on each.
pub fn on_both(test: fn(Program)) {
    let runs: Vec<_> = [Program::Script, Program::Binary]
        .into_iter()
        .map(|program| {
            let run = thread::Builder::new()
                .name(program.label().to_owned())
                .spawn(move || test(program))
                .expect("a thread starts");
            (program, run)
        })
        .collect();
    let outcomes: Vec<(Program, Result<(), String>)> = runs
        .into_iter()
        .map(|(program, run)| (program, run.join().map_err(|panic| panicked(&*panic))))
        .collect();
    let report: Vec<String> = outcomes
        .iter()
        .map(|(program, outcome)| match outcome {
            Ok(()) => format!("on {}: held", program.label()),
            Err(why) => format!("on {}: FAILED: {why}", program.label()),
        })
        .collect();
    assert!(
        outcomes.iter().all(|(_, outcome)| outcome.is_ok()),
        "the rule does not hold on every program:\n{}",
        report.join("\n")
    );
}

fn panicked(panic: &(dyn Any + Send)) -> String {
    match (panic.downcast_ref::<String>(), panic.downcast_ref::<&str>()) {
        (Some(message), _) => message.clone(),
        (None, Some(message)) => (*message).to_owned(),
        (None, None) => "it panicked with something that is not a message".to_owned(),
    }
}

/// A name no other test's supervisor has, of one length.
pub fn fresh_name() -> String {
    let random = RandomState::new().hash_one(0_u8);
    format!("test-{:08x}", random & 0xffff_ffff)
}

/// The directory of `name`'s events on the state mount, made writable here as
/// it is where `scripts/test-rust.sh` runs these tests: as root.
pub fn state_directory(name: &str) -> PathBuf {
    fs::create_dir_all(STATE).unwrap_or_else(|error| {
        panic!("{STATE} cannot be made ({error}): these tests run as root, as scripts/test-rust.sh runs them")
    });
    Path::new(STATE).join(format!("{name}-supervisor"))
}

/// The directory of `name`'s events where the state mount cannot hold it.
pub fn fallback_directory(name: &str) -> PathBuf {
    Path::new("/tmp").join(format!("{name}-supervisor"))
}

/// A supervisor that runs, and every line it and its service have printed.
pub struct Supervised {
    program: Program,
    name: Option<String>,
    process: Child,
    lines: Arc<Mutex<Vec<(Instant, String)>>>,
}

impl Supervised {
    /// `program`, under a fresh name, over a child that runs `command` in a shell.
    pub fn start(program: Program, probe: &str, command: &str) -> Supervised {
        Supervised::spawn(
            program,
            Some(&fresh_name()),
            Some(probe),
            &["sh", "-c", command],
        )
    }

    /// `program` with `name` and `probe` set where given, and `arguments` as its CMD.
    pub fn spawn(
        program: Program,
        name: Option<&str>,
        probe: Option<&str>,
        arguments: &[&str],
    ) -> Supervised {
        Supervised::launch(program, program.line(), name, probe, arguments)
    }

    /// As [`Supervised::spawn`], started by a shell that ignores `ignored`
    /// (`HUP QUIT`) and then execs it, so that it starts with them ignored.
    pub fn spawn_ignoring(
        program: Program,
        ignored: &str,
        name: Option<&str>,
        probe: Option<&str>,
        arguments: &[&str],
    ) -> Supervised {
        let trap = format!("trap '' {ignored}; exec \"$@\"");
        let mut line: Vec<OsString> = vec!["sh".into(), "-c".into(), trap.into(), "sh".into()];
        line.extend(program.line());
        Supervised::launch(program, line, name, probe, arguments)
    }

    fn launch(
        program: Program,
        line: Vec<OsString>,
        name: Option<&str>,
        probe: Option<&str>,
        arguments: &[&str],
    ) -> Supervised {
        let mut command = Command::new(&line[0]);
        command
            .args(&line[1..])
            .args(arguments)
            .env_remove(SUPERVISE_NAME)
            .env_remove(SUPERVISE_PROBE)
            .env_remove(SUPERVISE_EVENTS)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(name) = name {
            command.env(SUPERVISE_NAME, name);
        }
        if let Some(probe) = probe {
            command.env(SUPERVISE_PROBE, probe);
        }
        let mut process = command.spawn().expect("the supervisor starts");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let stdout = process.stdout.take().expect("its stdout is piped");
        let stderr = process.stderr.take().expect("its stderr is piped");
        for stream in [Box::new(stdout) as Box<dyn Read + Send>, Box::new(stderr)] {
            let lines = Arc::clone(&lines);
            thread::spawn(move || {
                for line in BufReader::new(stream).lines() {
                    let Ok(line) = line else { break };
                    lines
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((Instant::now(), line));
                }
            });
        }
        Supervised {
            program,
            name: name.map(str::to_owned),
            process,
            lines,
        }
    }

    pub fn name(&self) -> &str {
        self.name
            .as_deref()
            .expect("this supervisor was given a name")
    }

    /// The supervisor's process.
    pub fn pid(&self) -> u32 {
        self.process.id()
    }

    /// Every line printed that `holds` accepts, with when it came.
    pub fn printed_when(&self, holds: impl Fn(&str) -> bool) -> Vec<(Instant, String)> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|(_, line)| holds(line))
            .cloned()
            .collect()
    }

    /// Every line printed that `holds` accepts.
    pub fn said(&self, holds: impl Fn(&str) -> bool) -> Vec<String> {
        self.printed_when(holds)
            .into_iter()
            .map(|(_, line)| line)
            .collect()
    }

    /// Everything printed so far.
    pub fn printed(&self) -> String {
        self.said(|_| true).join("\n")
    }

    /// When the `count`th line that `holds` accepts came. Fails if it does not come in time.
    pub fn when(&self, holds: impl Fn(&str) -> bool, count: usize) -> Instant {
        let deadline = Instant::now() + LONGEST_WAIT;
        loop {
            let came = self.printed_when(&holds);
            if let Some((at, _)) = came.get(count - 1) {
                return *at;
            }
            assert!(
                Instant::now() < deadline,
                "{} did not print what was waited for:\n{}",
                self.program.label(),
                self.printed()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Sends the supervisor `signal`, by its name (`TERM`, `INT`).
    pub fn signal(&mut self, signal: &str) {
        if !matches!(self.process.try_wait(), Ok(None)) {
            return;
        }
        let sent = Command::new("kill")
            .args(["-s", signal, &self.process.id().to_string()])
            .status()
            .expect("kill runs");
        assert!(sent.success(), "kill -s {signal} failed");
    }

    /// How the supervisor exited, once it has, as a shell reports a status.
    ///
    /// Its last lines may still be on their way: a process it started may hold
    /// its output open after it has gone. Wait for a line with `when`, never
    /// for the output to close.
    pub fn ended(&mut self) -> i32 {
        let deadline = Instant::now() + LONGEST_WAIT;
        loop {
            if let Some(status) = self
                .process
                .try_wait()
                .expect("the supervisor can be waited on")
            {
                return shell_status(status);
            }
            assert!(
                Instant::now() < deadline,
                "{} did not exit:\n{}",
                self.program.label(),
                self.printed()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// The events log the supervisor writes: on the state mount where it
    /// could make its directory there, else in /tmp.
    pub fn events(&self) -> PathBuf {
        let durable = Path::new(STATE).join(format!("{}-supervisor", self.name()));
        let directory = if durable.is_dir() {
            durable
        } else {
            fallback_directory(self.name())
        };
        directory.join("events.log")
    }

    /// Every line of the events log.
    pub fn logged(&self) -> Vec<String> {
        let events = self.events();
        fs::read_to_string(&events)
            .unwrap_or_else(|error| panic!("{} is not readable: {error}", events.display()))
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

impl Drop for Supervised {
    /// Stops the supervisor if it still runs, and takes away what it wrote under its name.
    fn drop(&mut self) {
        if matches!(self.process.try_wait(), Ok(None)) {
            self.signal("TERM");
            let deadline = Instant::now() + Duration::from_secs(10);
            while matches!(self.process.try_wait(), Ok(None)) && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
        if let Some(name) = &self.name {
            for written in [
                Path::new(STATE).join(format!("{name}-supervisor")),
                fallback_directory(name),
            ] {
                let _ = fs::remove_dir_all(&written).or_else(|_| fs::remove_file(&written));
            }
        }
    }
}

fn shell_status(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .expect("a process that has exited did so with a status or by a signal")
}

/// The time and the text of one of the supervisor's events,
/// `[supervise <%Y-%m-%dT%H:%M:%SZ>] <text>`, or `None` for any other line.
pub fn event(line: &str) -> Option<(Timestamp, &str)> {
    let (time, text) = line.strip_prefix("[supervise ")?.split_once("] ")?;
    let at: Timestamp = time.parse().ok()?;
    (at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string() == time).then_some((at, text))
}

/// The text of an event, or `None` for any other line.
pub fn text(line: &str) -> Option<&str> {
    event(line).map(|(_, text)| text)
}

/// Whether `line` is Protocol's line for a start of `name`, at any time, and
/// after `count` refusals when it is given.
pub fn a_start(line: &str, name: &str, count: Option<usize>) -> bool {
    let shape = service_telemetry_log_lines_supervisor_line("\u{1}", name, "\u{2}");
    let (before_time, rest) = shape.split_once('\u{1}').expect("the line has a time");
    let (between, after_count) = rest.split_once('\u{2}').expect("the line has a count");
    let Some(inner) = line
        .strip_prefix(before_time)
        .and_then(|inner| inner.strip_suffix(after_count))
    else {
        return false;
    };
    let Some((time, said)) = inner.split_once(between) else {
        return false;
    };
    let timed = time
        .parse::<Timestamp>()
        .is_ok_and(|at| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string() == time);
    let counted = !said.is_empty() && said.bytes().all(|byte| byte.is_ascii_digit());
    timed && counted && count.is_none_or(|count| said == count.to_string())
}

/// The seconds a life lived, from its `<name> exited code=<code> after <lived>s` line.
pub fn lived(line: &str) -> u64 {
    text(line)
        .and_then(|text| text.rsplit_once(" after "))
        .and_then(|(_, lived)| lived.strip_suffix('s'))
        .and_then(|lived| lived.parse().ok())
        .unwrap_or_else(|| panic!("{line:?} does not say how long a life lived"))
}

/// An endpoint the probe asks: it answers 200 to its first `healthy` requests,
/// and 503 to every one after.
pub struct Health {
    pub url: String,
    asked: Arc<AtomicUsize>,
}

impl Health {
    /// It answers once, and never again.
    pub fn answering_once() -> Health {
        Health::serve(1)
    }

    /// It never answers.
    pub fn never_answering() -> Health {
        Health::serve(0)
    }

    fn serve(healthy: usize) -> Health {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port is free");
        let port = listener.local_addr().expect("it has an address").port();
        let asked = Arc::new(AtomicUsize::new(0));
        let counting = Arc::clone(&asked);
        thread::spawn(move || {
            for connection in listener.incoming() {
                let Ok(mut connection) = connection else {
                    continue;
                };
                let _ = connection.set_read_timeout(Some(Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut byte = [0_u8; 1];
                while !head.ends_with(b"\r\n\r\n") && matches!(connection.read(&mut byte), Ok(1)) {
                    head.push(byte[0]);
                }
                let status = if counting.fetch_add(1, Ordering::SeqCst) < healthy {
                    "200 OK"
                } else {
                    "503 Service Unavailable"
                };
                let _ = write!(
                    connection,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        Health {
            url: format!("http://127.0.0.1:{port}/health"),
            asked,
        }
    }

    /// The requests it has had.
    pub fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}
