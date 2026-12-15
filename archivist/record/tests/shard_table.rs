//! Runs every case of protocol/specs/src/archivist/shard-cases.json through this
//! crate's reading of where a key is filed. Python, which the Librarian
//! and the Smelter read and write the same files with, runs the same table
//! (shared/python/service/tests/test_shard_cases.py).

use std::path::Path;
use xynolog::protocol_data::archivist_shard_cases;
use xynolog_archivist_record::shard::shard_path;

#[test]
fn every_key_is_filed_where_the_shared_table_says() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table = archivist_shard_cases(&protocol).expect("the shard table is read as its type");
    assert!(
        !table.cases.is_empty(),
        "the shard table has no cases: a gate that runs nothing passes on silence"
    );
    for case in table.cases {
        assert_eq!(shard_path(&case.key), case.shard, "{}", case.why);
    }
}
