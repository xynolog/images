//! What storing a file asks of a file system, which is no hard link: `make
//! test-no-hard-links` runs these where there is none. What needs a link of any
//! kind is tested in the module above.

use super::{
    ANOTHERS, PLACE, STROKES, Tree, a_directory_none_is_written_in, inode, names_beside, read,
};
use crate::content::{InTheWay, Stored, checksum, give_name, replace_empty};
use std::fs::File;
use std::io::ErrorKind;

#[tokio::test]
async fn a_new_file_is_stored_where_nothing_is() {
    let (tree, path) = Tree::with_sketches();
    assert_eq!(tree.store_new().await, Ok(Stored::New));
    assert_eq!(read(&path), STROKES);
    assert_eq!(names_beside(&path), ["a.drawing"]);
}

#[tokio::test]
async fn a_new_file_does_not_replace_one_of_other_bytes() {
    let (tree, path) = Tree::with_sketches();
    std::fs::write(&path, ANOTHERS).expect("somebody's file is written");
    let there = inode(&path);
    assert_eq!(
        tree.store_new().await,
        Ok(Stored::Barred(InTheWay::Another))
    );
    assert_eq!(read(&path), ANOTHERS);
    assert_eq!(inode(&path), there);
    assert_eq!(names_beside(&path), ["a.drawing"]);
}

/// Whoever made it may be about to fill it, or an Archivist that ended may have
/// left it there, with the file that was to replace it: which, nothing tells.
#[tokio::test]
async fn a_new_file_does_not_replace_an_empty_one() {
    let (tree, path) = Tree::with_sketches();
    let unnamed = path.with_file_name(format!(".{}.tmp", uuid::Uuid::new_v4()));
    std::fs::write(unnamed, STROKES).expect("one is left before it is named");
    std::fs::write(&path, "").expect("the empty file is made");
    let (there, names) = (inode(&path), names_beside(&path));
    let barred = InTheWay::Empty;
    let in_the_way = tree.content.in_the_way(PLACE, &checksum(STROKES)).await;
    assert_eq!(in_the_way, Ok(Some(barred)));
    assert_eq!(tree.store_new().await, Ok(Stored::Barred(barred)));
    assert_eq!((inode(&path), names_beside(&path)), (there, names));
    assert_eq!(read(&path), b"");
}

/// Somebody took the empty file that was made for it away, and made another in
/// its stead, empty or not, or filled the very one.
#[test]
fn a_file_replaces_only_the_very_empty_one_that_was_made_for_it() {
    for (is_taken_away, bytes) in [(true, &b""[..]), (true, ANOTHERS), (false, ANOTHERS)] {
        let (_tree, path) = Tree::with_sketches();
        let made = File::create_new(&path).expect("the empty file is made");
        if is_taken_away {
            std::fs::remove_file(&path).expect("somebody takes it away");
        }
        std::fs::write(&path, bytes).expect("somebody writes there");
        let there = inode(&path);
        let beside = path.with_file_name(".stored.tmp");
        std::fs::write(&beside, STROKES).expect("the file to go there is written");
        let refused = replace_empty(&beside, &path, made).map_err(|error| error.kind());
        assert_eq!(refused, Err(ErrorKind::AlreadyExists));
        assert_eq!((read(&path), inode(&path)), (bytes.to_vec(), there));
    }
}

/// The empty file that was made for it goes too, or it would bar the place.
#[test]
fn a_file_that_cannot_be_given_its_name_leaves_no_empty_one() {
    let (_tree, path) = Tree::with_sketches();
    let nothing = path.with_file_name(".stored.tmp");
    let failed = give_name(&nothing, &path).map_err(|error| error.kind());
    assert_eq!(failed, Err(ErrorKind::NotFound));
    assert!(names_beside(&path).is_empty());
}

/// As long as a file system lets a name be, so that nothing can be added to it.
#[tokio::test]
async fn a_new_file_of_the_longest_name_is_stored() {
    let (tree, path) = Tree::with_sketches();
    let name = "x".repeat(255);
    let place = format!("file://sketches/{name}");
    let sum = checksum(STROKES);
    let stored = tree.content.store_new(&place, STROKES, &sum).await;
    assert_eq!(stored, Ok(Stored::New));
    assert_eq!(read(&path.with_file_name(name)), STROKES);
}

#[tokio::test]
async fn a_file_is_taken_back_unless_somebody_has_saved_another_there_since() {
    let (tree, path) = Tree::with_sketches();
    let sum = checksum(STROKES);
    assert_eq!(tree.store_new().await, Ok(Stored::New));
    assert_eq!(tree.content.take_back(PLACE, &sum).await, Ok(()));
    assert!(names_beside(&path).is_empty());
    assert_eq!(tree.store_new().await, Ok(Stored::New));
    std::fs::write(&path, ANOTHERS).expect("somebody saves there");
    let kept = tree.content.take_back(PLACE, &sum).await;
    let why = "another file is there by now";
    assert_eq!(kept, Err(format!("cannot take back {PLACE}: {why}")));
    assert_eq!(read(&path), ANOTHERS);
}

#[tokio::test]
async fn a_new_file_whose_bytes_are_there_already_leaves_the_file_that_holds_them() {
    let (tree, path) = Tree::with_sketches();
    std::fs::write(&path, STROKES).expect("a file of the same bytes is written");
    let there = inode(&path);
    assert_eq!(tree.store_new().await, Ok(Stored::There));
    assert_eq!(read(&path), STROKES);
    assert_eq!(inode(&path), there, "it is the same file");
    assert_eq!(names_beside(&path), ["a.drawing"]);
}

#[tokio::test]
async fn of_two_files_stored_at_one_place_at_once_neither_replaces_the_other() {
    let (tree, path) = Tree::with_sketches();
    let (strokes, anothers) = (checksum(STROKES), checksum(ANOTHERS));
    let (one, other) = tokio::join!(
        tree.content.store_new(PLACE, STROKES, &strokes),
        tree.content.store_new(PLACE, ANOTHERS, &anothers),
    );
    let there = match (one, other) {
        (Ok(Stored::New), Ok(Stored::Barred(InTheWay::Another))) => STROKES,
        (Ok(Stored::Barred(InTheWay::Another)), Ok(Stored::New)) => ANOTHERS,
        both => panic!("one is stored and the other is not: {both:?}"),
    };
    assert_eq!(read(&path), there);
    assert_eq!(names_beside(&path), ["a.drawing"]);
}

#[tokio::test]
async fn a_new_file_makes_the_directories_it_goes_in() {
    let tree = Tree::new();
    let uri = "file://not/there/yet/a.drawing";
    let stored = tree
        .content
        .store_new(uri, STROKES, &checksum(STROKES))
        .await;
    assert_eq!(stored, Ok(Stored::New));
    assert_eq!(read(&tree.root.join("not/there/yet/a.drawing")), STROKES);
}

#[tokio::test]
async fn a_file_that_cannot_be_stored_is_refused_by_its_uri_and_leaves_no_file() {
    let (tree, path) = Tree::with_sketches();
    std::fs::write(&path, ANOTHERS).expect("a file in the way is written");
    let inside = "file://sketches/a.drawing/deep/b";
    let stored = tree
        .content
        .store_new(inside, STROKES, &checksum(STROKES))
        .await;
    assert_eq!(stored, Ok(Stored::Barred(InTheWay::Another)));
    let long = format!("file://sketches/{}", "x".repeat(300));
    let refusal = tree
        .content
        .store_new(&long, STROKES, &checksum(STROKES))
        .await
        .expect_err("no disk has a name this long");
    assert!(refusal.contains(&long), "{refusal}");
    assert_eq!(read(&path), ANOTHERS);
    assert_eq!(names_beside(&path), ["a.drawing"]);
}

/// What is there is this very file, so nothing else is in its way.
#[tokio::test]
async fn a_file_that_cannot_be_written_again_is_refused_for_that_and_not_for_its_place() {
    let tree = Tree::new();
    let path = a_directory_none_is_written_in(&tree.root).join("a");
    std::fs::write(&path, STROKES).expect("the file is written");
    let uri = tree.content.uri_of(&path).expect("it is in the tree");
    let refusal = tree
        .content
        .store_new(&uri, STROKES, &checksum(STROKES))
        .await
        .expect_err("nothing is written beside it");
    assert!(
        refusal.starts_with(&format!("cannot write {uri}: ")),
        "{refusal}"
    );
}
