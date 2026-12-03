//! Runs every case of protocol/specs/src/archivist/shard-cases.json through this
//! crate's reading of where a key is filed. Python, which the Librarian
//! and the Smelter read and write the same files with, runs the same table
//! (shared/python/service/tests/test_shard_cases.py).

use serde::Deserialize;
use xynolog_archivist_record::shard::shard_path;

#[derive(Deserialize)]
struct Table {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    why: String,
    key: String,
    shard: String,
}

#[test]
fn every_key_is_filed_where_the_shared_table_says() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../protocol/specs/src/archivist/shard-cases.json"
    );
    let table: Table = serde_json::from_str(
        &std::fs::read_to_string(path).expect("the shard table is in protocol/specs/"),
    )
    .expect("the shard table is JSON of cases");
    assert!(
        !table.cases.is_empty(),
        "the shard table has no cases: a gate that runs nothing passes on silence"
    );
    for case in table.cases {
        assert_eq!(shard_path(&case.key), case.shard, "{}", case.why);
    }
}
