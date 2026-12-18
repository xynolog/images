//! What this crate's source is held to that no type of it says.
//!
//! The graph says what the record says: who a thing is by is who its event
//! records, never who sent the event, which for work a person asked a worker
//! for is the worker. A stored event carries its sender as `userId`, and no
//! line here reads it. The rule's other half, that no clock is read, is
//! `clippy.toml`'s.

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

#[test]
fn nothing_here_reads_who_sent_an_event() {
    let sources = sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(
        !sources.is_empty(),
        "the crate has no source: this census holds nothing"
    );
    for source in sources {
        let text = fs::read_to_string(&source).expect("a source can be read");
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
