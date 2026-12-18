//! Which database of a graph store holds a knowledge base's graph.
//! Protocol's `specs/src/graph/database-cases.json` states it, and
//! `tests/database_cases.rs` holds `database_name` to every case.

use xynolog::types::KbDid;

/// The database a knowledge base's graph is in.
pub fn database_name(kb: &KbDid) -> String {
    todo!("{kb:?}")
}
