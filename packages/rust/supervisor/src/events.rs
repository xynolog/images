//! The supervisor's events: each one line, printed to stdout and appended to
//! a small log that outlives the container where the state mount holds it.
//!
//! The service writes to stdout as it would unsupervised, so the runtime's
//! own log keeps every life. Only the supervisor's events also go to the
//! log, so that a death's record survives a torn-down container.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use jiff::Timestamp;

/// Past this many bytes, the log keeps only the newest half of its lines.
const CAP: usize = 262_144;

/// Where the events go.
pub struct Events {
    log: PathBuf,
}

impl Events {
    /// The log of `name`'s events: under `/xynolog-state`, the state mount,
    /// where its directory can be made there, else under `/tmp`.
    pub fn of(name: &str) -> Events {
        let durable = PathBuf::from(format!("/xynolog-state/{name}-supervisor"));
        let directory = if fs::create_dir_all(&durable).is_ok() {
            durable
        } else {
            let fallback = PathBuf::from(format!("/tmp/{name}-supervisor"));
            if let Err(error) = fs::create_dir_all(&fallback) {
                eprintln!("xynolog-supervisor: {}: {error}", fallback.display());
            }
            fallback
        };
        Events {
            log: directory.join("events.log"),
        }
    }

    /// The log's path, which each life is told.
    pub fn log(&self) -> &Path {
        &self.log
    }

    /// The event `text`, timed now.
    pub fn note(&self, text: &str) {
        self.write(&format!("[supervise {}] {text}", now()));
    }

    /// One whole line: printed, then appended to the log, which is trimmed
    /// when it is past its cap. A log that cannot be written is said on
    /// stderr, and the service is supervised still.
    pub fn write(&self, line: &str) {
        // Stdout gone is no reason to stop supervising: the log keeps the event.
        let _ = writeln!(io::stdout().lock(), "{line}");
        if let Err(error) = self.append(line) {
            eprintln!("xynolog-supervisor: {}: {error}", self.log.display());
        }
    }

    fn append(&self, line: &str) -> io::Result<()> {
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)?;
        writeln!(log, "{line}")?;
        let length = log.metadata()?.len();
        if usize::try_from(length).is_ok_and(|length| length <= CAP) {
            return Ok(());
        }
        let whole = fs::read(&self.log)?;
        let kept = newest_lines(&whole, CAP / 2);
        let trimmed = self.log.with_extension("log.tmp");
        fs::write(&trimmed, kept)?;
        fs::rename(&trimmed, &self.log)
    }
}

/// The newest whole lines of `log` that fit in `at_most` bytes.
fn newest_lines(log: &[u8], at_most: usize) -> &[u8] {
    let cut = log.len().saturating_sub(at_most);
    if cut == 0 || log[cut - 1] == b'\n' {
        return &log[cut..];
    }
    match log[cut..].iter().position(|byte| *byte == b'\n') {
        Some(end_of_cut_line) => &log[cut + end_of_cut_line + 1..],
        None => &[],
    }
}

/// Now, in UTC, to the second.
pub fn now() -> String {
    Timestamp::now().strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}
