//! How every runner reads Protocol's tables and says which cases failed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use xynolog::{Held, read_as};

pub fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

/// An object of a table, read as the SDK reads one off the bus: the table
/// cannot state one the bus could not carry.
pub fn read<T: Held + DeserializeOwned>(stated: &Value) -> T {
    read_as(stated.clone())
        .unwrap_or_else(|unread| panic!("{stated} is not what its table says it is: {unread}"))
}

/// A value as the wire writes it.
pub fn wire<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("it writes as JSON")
}

/// A count a table states.
pub fn count(stated: i64) -> usize {
    usize::try_from(stated).expect("a table counts from 0")
}

/// Hold a table to the cases it had, each told from the others by its `why`:
/// a runner of fewer passes on silence.
pub fn holds(least: usize, whys: &[&str]) {
    assert!(
        whys.len() >= least,
        "the table has {} cases, and had {least}",
        whys.len()
    );
    let told: BTreeSet<&&str> = whys.iter().collect();
    assert_eq!(told.len(), whys.len(), "two cases have one `why`");
}

/// What each case of a run came to, so that one that fails hides no other.
#[derive(Default)]
pub struct Verdicts {
    ran: usize,
    failed: Vec<String>,
}

impl Verdicts {
    /// Note a case, and what is wrong with it: nothing, where it passed.
    pub fn note(&mut self, why: &str, wrong: Vec<String>) {
        self.ran += 1;
        if !wrong.is_empty() {
            self.failed
                .push(format!("{why}\n    {}", wrong.join("\n    ")));
        }
    }

    pub fn given(self) {
        assert!(
            self.failed.is_empty(),
            "{} of {} cases failed:\n{}",
            self.failed.len(),
            self.ran,
            self.failed.join("\n")
        );
    }
}

/// What is wrong where `got` is not what a case states.
pub fn differs<T: PartialEq + std::fmt::Debug>(
    wrong: &mut Vec<String>,
    what: &str,
    got: &T,
    stated: &T,
) {
    if got != stated {
        wrong.push(format!("{what}: {got:?}, where the case states {stated:?}"));
    }
}
