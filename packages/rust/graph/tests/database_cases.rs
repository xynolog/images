//! The database a knowledge base's graph is in, held to Protocol's
//! `specs/src/graph/database-cases.json`: every case, and what the table
//! says of the names as a whole.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use xynolog::protocol_data::{GraphDatabaseCasesCasesItem as Case, graph_database_cases};
use xynolog::types::KbDid;
use xynolog_graph::database::database_name;

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// Whether Neo4j takes `name` as a database's: 3 to 63 characters,
/// beginning with a letter, of the letters, the digits, `.` and `-`.
fn neo4j_takes(name: &str) -> bool {
    (3..=63).contains(&name.len())
        && name.starts_with(|first: char| first.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

#[test]
fn every_knowledge_base_of_the_database_table_has_its_graph_in_the_database_it_states() {
    let table = graph_database_cases(&protocol()).expect("the database table reads as its type");
    assert!(!table.cases.is_empty(), "the database table states no case");
    let mut databases = BTreeSet::new();
    for case in table.cases {
        let Case { why, kb, database } = case;
        let kb = KbDid::new(kb).expect("the table names each knowledge base by its DID");
        let named = database_name(&kb);
        assert_eq!(named, database, "{why}");
        assert!(
            neo4j_takes(&named),
            "{why}: Neo4j takes no database named {named}"
        );
        // Two knowledge bases whose graphs met in one database would read and clear each other's.
        assert!(
            databases.insert(named),
            "{why}: another knowledge base's graph is in its database"
        );
    }
}
