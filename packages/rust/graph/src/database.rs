//! Which database of a graph store holds a knowledge base's graph.
//! Protocol's `specs/src/graph/database-cases.json` states it, and
//! `tests/database_cases.rs` holds `database_name` to every case.

use sha2::{Digest, Sha256};
use xynolog::types::KbDid;

/// How many of the digest's hexadecimal digits a name keeps: `kb-` and
/// these are 63 characters, the longest name Neo4j takes.
const DIGITS: usize = 60;

/// The database a knowledge base's graph is in: `kb-` and the first 60
/// lower-case hexadecimal digits of the SHA-256 of the DID's UTF-8 bytes.
/// The DID is hashed and not written in, since a DID may hold what no
/// database's name may, and may be longer than any.
pub fn database_name(kb: &KbDid) -> String {
    let digits: String = Sha256::digest(kb.as_str().as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("kb-{}", &digits[..DIGITS])
}
