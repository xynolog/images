//! Bookmarks: Neo4j's name for the state a committed transaction left.
//!
//! COMMIT hands one back, and so does a statement run on its own. BEGIN, or
//! a RUN on its own, waits for the bookmarks it is handed before it runs.

/// A bookmark, as Neo4j wrote it. The client never parses one: only Neo4j
/// reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bookmark(String);

impl Bookmark {
    /// A bookmark as Neo4j wrote it, kept elsewhere (by another process,
    /// for one) and handed back to Neo4j.
    pub fn new(text: String) -> Bookmark {
        Bookmark(text)
    }

    /// The bookmark as Neo4j wrote it, to keep elsewhere.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
