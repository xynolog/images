//! What this crate's source is held to that no type of it says.
//!
//! The graph says what the record says: who a thing is by is who its event
//! records, never who sent the event, which for work a person asked a worker
//! for is the worker. A stored event carries its sender as `userId`, and no
//! line here reads it. The rule's other half, that no clock is read, is
//! `clippy.toml`'s.
//!
//! How far a resource's log was taken is signalled from one place, so a run
//! of events is signalled the same way whatever took it. And the record is
//! read through the Archivist: no line here opens a file.

use std::fs;
use std::path::{Path, PathBuf};

/// Every Rust source of the crate, under `src`.
fn sources(directory: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(directory).expect("the crate's source can be listed") {
        let path = entry.expect("a source's entry can be read").path();
        if path.is_dir() {
            found.extend(sources(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
    found
}

/// Every Rust source of the crate, and its text.
fn texts() -> Vec<(PathBuf, String)> {
    let sources = sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(
        !sources.is_empty(),
        "the crate has no source: this census holds nothing"
    );
    sources
        .into_iter()
        .map(|source| {
            let text = fs::read_to_string(&source).expect("a source can be read");
            (source, text)
        })
        .collect()
}

#[test]
fn nothing_here_reads_who_sent_an_event() {
    for (source, text) in texts() {
        let reads_sender = text
            .split(|character: char| !(character.is_alphanumeric() || character == '_'))
            .any(|word| word == "user_id" || word == "userId");
        assert!(
            !reads_sender,
            "{} reads who sent an event",
            source.display()
        );
    }
}

#[test]
fn how_far_a_log_was_taken_is_emitted_in_one_place() {
    let emitters: usize = texts()
        .iter()
        .map(|(_, text)| text.matches("emit::<").count())
        .sum();
    assert_eq!(emitters, 1);
}

#[test]
fn nothing_here_opens_a_file() {
    for (source, text) in texts() {
        let opens = text.contains("std::fs") || text.contains("tokio::fs");
        assert!(!opens, "{} opens a file", source.display());
    }
}
