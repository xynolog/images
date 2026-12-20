//! What the Librarian's source is held to that no type of it says: it writes
//! no store, so neither this crate nor the binary names a trait that does, or
//! what makes a store that can be written. The tests do, since they fill the
//! stores in memory.

use std::fs;
use std::path::{Path, PathBuf};

/// The traits a store is written through, and what makes one of either.
const WRITERS: [&str; 4] = [
    "GraphDatabase",
    "VectorStore",
    "create_graph_database",
    "create_vector_store",
];

/// Where this crate's source is, and the binary's, from this crate.
const SOURCES: [&str; 2] = ["src", "../src"];

/// Every Rust source under a directory.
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
    for of in SOURCES {
        let sources = sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join(of));
        assert!(
            !sources.is_empty(),
            "{of} has no source: this census holds nothing of it"
        );
        for source in sources {
            let text = fs::read_to_string(&source).expect("a source can be read");
            let named = text
                .split(|character: char| !(character.is_alphanumeric() || character == '_'))
                .find(|word| WRITERS.contains(word));
            assert_eq!(named, None, "{} names a writer", source.display());
        }
    }
}
