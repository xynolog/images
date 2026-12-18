//! BEGIN and RUN byte for byte, with the bookmarks they wait for and
//! without, and the bookmark a SUCCESS must carry. The live leg holds the
//! same messages against Neo4j; these hold their bytes, and an answer no
//! Neo4j gives: a SUCCESS that ends a transaction without a bookmark.

use std::collections::BTreeMap;

use super::{Start, begin, bookmark, run};
use crate::bookmark::Bookmark;
use crate::error::BoltError;
use crate::value::Value;

/// The bookmarks of the documentation's example of BEGIN: one past a tiny
/// string's 15 bytes, so each is written as an 8-bit string.
fn documented() -> [Bookmark; 2] {
    [
        Bookmark::new("example-bookmark:1".to_owned()),
        Bookmark::new("example-bookmark2".to_owned()),
    ]
}

fn bytes(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

/// `RETURN $x AS x` with `{x: 1}`: RUN's marker and signature, then its
/// query and parameters, before its extra.
fn run_head() -> Vec<u8> {
    bytes(&[
        &[0xB3, 0x10, 0x8E],
        b"RETURN $x AS x",
        &[0xA1, 0x81],
        b"x",
        &[0x01],
    ])
}

fn x_is_one() -> BTreeMap<String, Value> {
    BTreeMap::from([("x".to_owned(), Value::Integer(1))])
}

#[test]
fn begin_without_bookmarks_names_only_the_database() {
    let start = Start {
        database: "neo4j",
        bookmarks: &[],
    };
    assert_eq!(
        begin(&start).expect("BEGIN"),
        bytes(&[&[0xB1, 0x11, 0xA1, 0x82], b"db", &[0x85], b"neo4j"])
    );
}

#[test]
fn begin_with_bookmarks_lists_them_before_the_database() {
    let bookmarks = documented();
    let start = Start {
        database: "neo4j",
        bookmarks: &bookmarks,
    };
    assert_eq!(
        begin(&start).expect("BEGIN"),
        bytes(&[
            &[0xB1, 0x11, 0xA2, 0x89],
            b"bookmarks",
            &[0x92, 0xD0, 0x12],
            b"example-bookmark:1",
            &[0xD0, 0x11],
            b"example-bookmark2",
            &[0x82],
            b"db",
            &[0x85],
            b"neo4j",
        ])
    );
}

#[test]
fn a_run_on_its_own_without_bookmarks_names_only_the_database() {
    let start = Start {
        database: "neo4j",
        bookmarks: &[],
    };
    assert_eq!(
        run("RETURN $x AS x", &x_is_one(), Some(&start)).expect("RUN"),
        bytes(&[&run_head(), &[0xA1, 0x82], b"db", &[0x85], b"neo4j"])
    );
}

#[test]
fn a_run_on_its_own_with_a_bookmark_lists_it_before_the_database() {
    let bookmarks = [Bookmark::new("FB:kcwQ".to_owned())];
    let start = Start {
        database: "neo4j",
        bookmarks: &bookmarks,
    };
    assert_eq!(
        run("RETURN $x AS x", &x_is_one(), Some(&start)).expect("RUN"),
        bytes(&[
            &run_head(),
            &[0xA2, 0x89],
            b"bookmarks",
            &[0x91, 0x87],
            b"FB:kcwQ",
            &[0x82],
            b"db",
            &[0x85],
            b"neo4j",
        ])
    );
}

#[test]
fn a_run_in_a_transaction_carries_nothing_in_its_extra() {
    assert_eq!(
        run("RETURN $x AS x", &x_is_one(), None).expect("RUN"),
        bytes(&[&run_head(), &[0xA0]])
    );
}

#[test]
fn a_bookmark_is_read_as_neo4j_wrote_it() {
    let metadata = BTreeMap::from([
        ("bookmark".to_owned(), Value::String("FB:kcwQ".to_owned())),
        ("db".to_owned(), Value::String("neo4j".to_owned())),
    ]);
    assert_eq!(
        bookmark(&metadata, "COMMIT's SUCCESS").expect("a bookmark"),
        Bookmark::new("FB:kcwQ".to_owned())
    );
}

#[test]
fn a_success_without_a_bookmark_is_refused() {
    for metadata in [
        BTreeMap::new(),
        BTreeMap::from([("bookmark".to_owned(), Value::Null)]),
        BTreeMap::from([("bookmark".to_owned(), Value::List(Vec::new()))]),
    ] {
        let refused = bookmark(&metadata, "COMMIT's SUCCESS");
        assert!(
            matches!(refused, Err(BoltError::Protocol(_))),
            "{refused:?}"
        );
    }
}
