//! What this crate's source is held to that no type of it says: a Librarian
//! writes no store, so nothing here names a trait that does. The tests do,
//! since they fill the stores in memory.

use std::fs;
use std::path::{Path, PathBuf};

/// The traits a store is written through.
const WRITERS: [&str; 2] = ["GraphDatabase", "VectorStore"];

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
fn nothing_here_names_what_writes_a_store() {
    let sources = sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"));
    assert!(
        !sources.is_empty(),
        "the crate has no source: this census holds nothing"
    );
    for source in sources {
        let text = fs::read_to_string(&source).expect("a source can be read");
        let named = text
            .split(|character: char| !(character.is_alphanumeric() || character == '_'))
            .find(|word| WRITERS.contains(word));
        assert_eq!(named, None, "{} names a writer", source.display());
    }
}
