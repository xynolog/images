mod storing;

use super::{Content, InTheWay, Stored, checksum};
use std::ffi::OsString;
use std::fs::Permissions;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use xynolog::service_texts::{
    archivist_messages_refusals_storage_uri_hidden,
    archivist_messages_refusals_storage_uri_outside,
    archivist_messages_refusals_storage_uri_scheme,
};
use xynolog_archivist_record::LAYOUT;
use xynolog_archivist_record::names::Place;
use xynolog_archivist_record::traced::{self, Seen};
use xynolog_archivist_staging::{Bounds, staging_for};

const STROKES: &[u8] = b"a sketch, as its strokes";
const ANOTHERS: &[u8] = b"somebody's own file";
const PLACE: &str = "file://sketches/a.drawing";

/// The content of a temporary working tree, removed when the test ends.
struct Tree {
    root: PathBuf,
    content: Content,
}

impl Tree {
    fn new() -> Tree {
        Tree::staged(false)
    }

    fn staged(git_sync: bool) -> Tree {
        let root = std::env::temp_dir().join(format!("xynolog-content-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).expect("the tree's root is made");
        let bounds = Bounds {
            flush: Duration::ZERO,
            max_wait: Duration::ZERO,
        };
        let content = Content::new(&root, staging_for(&root, git_sync, bounds));
        Tree { root, content }
    }

    /// What git answers in it.
    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .output()
            .expect("git runs");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).expect("git answers in text")
    }

    /// A tree with a directory for `PLACE`, and where in it `PLACE` is.
    fn with_sketches() -> (Tree, PathBuf) {
        let tree = Tree::new();
        let sketches = tree.root.join("sketches");
        std::fs::create_dir(&sketches).expect("the directory is made");
        (tree, sketches.join("a.drawing"))
    }

    async fn store_new(&self) -> Result<Stored, String> {
        self.content
            .store_new(PLACE, STROKES, &checksum(STROKES))
            .await
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A directory in `root` so deep that a file can be in it and no other beside it
/// for a while: the name a file is first written by is longer than its own.
pub fn a_directory_none_is_written_in(root: &Path) -> PathBuf {
    let mut deep = root.to_owned();
    for length in [200, 1] {
        let deeper = "d".repeat(length);
        while std::fs::create_dir_all(deep.join(&deeper).join("x".repeat(41))).is_ok() {
            deep.push(&deeper);
        }
    }
    deep.push("d");
    std::fs::create_dir_all(&deep).expect("it is shorter than one that was made");
    deep
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).expect("the file is read")
}

fn inode(path: &Path) -> u64 {
    std::fs::symlink_metadata(path)
        .expect("something is there")
        .ino()
}

/// Every name in the directory of `path`, the hidden ones among them.
fn names_beside(path: &Path) -> Vec<OsString> {
    let directory = path.parent().expect("a file is in a directory");
    let mut names: Vec<OsString> = std::fs::read_dir(directory)
        .expect("the directory is listed")
        .map(|entry| entry.expect("the entry is read").file_name())
        .collect();
    names.sort();
    names
}

/// The bytes are there before the name is, and the name before the file is
/// answered.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_is_flushed_before_it_is_given_its_name_and_after() {
    let test = "content::tests::a_new_file_is_flushed_before_it_is_given_its_name_and_after";
    let (tree, path) = Tree::with_sketches();
    let Some(seen) = traced::seen(test, &tree.root) else {
        let content = at_the_temporary_directory();
        let stored = content.store_new(PLACE, STROKES, &checksum(STROKES)).await;
        assert_eq!(stored, Ok(Stored::New));
        traced::say("stored");
        return;
    };
    assert_eq!(read(&path), STROKES);

    let place = PLACE.strip_prefix("file:/").expect("a place in the tree");
    let on_its_way = |seen: &Seen| match seen {
        Seen::Call(name, path) if path.ends_with(".tmp") => traced::call(name, "the hidden file"),
        seen => seen.clone(),
    };
    assert_eq!(
        seen.iter().map(on_its_way).collect::<Vec<_>>(),
        [
            traced::call("write", "the hidden file"),
            traced::call("fdatasync", "the hidden file"),
            traced::call("rename", place),
            traced::call("fsync", "/sketches"),
            traced::call("fsync", ""),
            Seen::Said("stored".to_owned()),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_whose_name_cannot_be_flushed_is_not_left_there() {
    let test = "content::tests::a_new_file_whose_name_cannot_be_flushed_is_not_left_there";
    let failing = [
        "strace",
        "-f",
        "-qq",
        "-o",
        "/dev/null",
        "-e",
        "inject=fsync:error=EIO",
    ];
    if traced::passed_again(test, &failing) {
        return;
    }
    let (tree, path) = Tree::with_sketches();
    let stored = tree.store_new().await;
    assert!(stored.is_err(), "{stored:?}");
    assert_eq!(names_beside(&path), Vec::<OsString>::new());
}

/// Two names of one place, of which only the first has `HELD` on its way.
const BY_ONE_NAME: &str = "file://sketches/inner/a.drawing";
const BY_ANOTHER: &str = "file://linked/a.drawing";
const HELD: &str = "sketches";

/// Runs the test named `test` again where the flush of `HELD` takes a second
/// and then fails, and answers whether this is the process it was called in
/// first. In the other, the working tree is the temporary directory.
fn passed_where_a_flush_is_held_and_fails(test: &str) -> bool {
    let tree = Tree::new();
    let held = tree.root.join(HELD);
    std::fs::create_dir_all(held.join("inner")).expect("the directories are made");
    symlink("sketches/inner", tree.root.join("linked")).expect("a link to one is made");
    let holding = [
        "strace",
        "-f",
        "-qq",
        "-o",
        "/dev/null",
        "-P",
        held.to_str().expect("a path of letters"),
        "-e",
        "inject=fsync:error=EIO:delay_enter=1s",
    ];
    let Some(ran) = traced::again(test, &holding, &tree.root) else {
        return false;
    };
    let printed = String::from_utf8_lossy(&ran.stdout);
    assert!(
        ran.status.success() && printed.contains("1 passed"),
        "{printed}{}",
        String::from_utf8_lossy(&ran.stderr)
    );
    true
}

/// Stores a file by one name of its place, whose flush is held and fails, and
/// has `meanwhile` done once the file has that name. Answers what came of both.
async fn stored_and_meanwhile<T>(
    content: &Content,
    meanwhile: impl Future<Output = T>,
) -> (Result<Stored, String>, T) {
    let path = content.resolve(BY_ONE_NAME).expect("a place in the tree");
    let once_it_is_named = async {
        while std::fs::metadata(&path).map_or(0, |there| there.len()) == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        meanwhile.await
    };
    let sum = checksum(STROKES);
    tokio::join!(
        content.store_new(BY_ONE_NAME, STROKES, &sum),
        once_it_is_named
    )
}

fn at_the_temporary_directory() -> Content {
    let root = std::env::temp_dir();
    let bounds = Bounds {
        flush: Duration::ZERO,
        max_wait: Duration::ZERO,
    };
    Content::new(&root, staging_for(&root, false, bounds))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_store_that_fails_leaves_the_file_another_has_stored_by_another_name() {
    let test =
        "content::tests::a_store_that_fails_leaves_the_file_another_has_stored_by_another_name";
    if passed_where_a_flush_is_held_and_fails(test) {
        return;
    }
    let content = at_the_temporary_directory();
    let sum = checksum(STROKES);
    let (failed, taken_in) = stored_and_meanwhile(&content, async {
        content.store_new(BY_ANOTHER, STROKES, &sum).await?;
        content.register(BY_ANOTHER, Some(&sum)).await
    })
    .await;
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(taken_in, Ok(sum));
    let path = content.resolve(BY_ANOTHER).expect("a place in the tree");
    assert_eq!(read(&path), STROKES);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_taken_out_again_is_not_taken_into_the_record_first() {
    let test = "content::tests::a_file_that_is_taken_out_again_is_not_taken_into_the_record_first";
    if passed_where_a_flush_is_held_and_fails(test) {
        return;
    }
    let content = at_the_temporary_directory();
    let (failed, taken_in) =
        stored_and_meanwhile(&content, content.register(BY_ANOTHER, None)).await;
    assert!(failed.is_err(), "{failed:?}");
    let path = content.resolve(BY_ANOTHER).expect("a place in the tree");
    assert_eq!(names_beside(&path), Vec::<OsString>::new());
    assert!(taken_in.is_err(), "{taken_in:?}");
}

#[tokio::test]
async fn a_new_file_neither_replaces_nor_follows_a_link_to_nothing() {
    let (tree, path) = Tree::with_sketches();
    symlink("nothing-is-here", &path).expect("the link is made");
    assert_eq!(
        tree.store_new().await,
        Ok(Stored::Barred(InTheWay::Another))
    );
    assert_eq!(
        std::fs::read_link(&path).expect("it is a link still"),
        Path::new("nothing-is-here")
    );
    assert_eq!(names_beside(&path), ["a.drawing"]);
}

#[tokio::test]
async fn a_place_is_free_unless_something_else_is_there_or_in_the_way() {
    let tree = Tree::new();
    let at = |name: &str| tree.root.join(name);
    std::fs::write(at("same"), STROKES).expect("a file of the same bytes is written");
    std::fs::write(at("other"), ANOTHERS).expect("a file of other bytes is written");
    std::fs::create_dir(at("directory")).expect("a directory is made");
    let made = Command::new("mkfifo").arg(at("pipe")).status();
    assert!(made.expect("mkfifo runs").success());
    symlink("nothing-is-here", at("gone")).expect("a link to nothing is made");
    symlink("directory", at("linked")).expect("a link to a directory is made");
    symlink("looped", at("looped")).expect("a link to itself is made");
    symlink("same", at("to-same")).expect("a link to a file is made");
    symlink("other", at("to-other")).expect("a link to a file is made");

    for (what, uri, taken) in [
        ("nothing", "file://free", false),
        ("a file of the same bytes", "file://same", false),
        ("a link to one of the same bytes", "file://to-same", false),
        ("a file of other bytes", "file://other", true),
        ("a link to one of other bytes", "file://to-other", true),
        ("a directory", "file://directory", true),
        ("a pipe, which is never opened", "file://pipe", true),
        ("a link to nothing", "file://gone", true),
        ("a link to itself", "file://looped", true),
        ("a file as its directory", "file://same/a", true),
        ("a pipe as its directory", "file://pipe/a", true),
        ("a file further above it", "file://same/deep/a", true),
        ("a link to nothing as its directory", "file://gone/a", true),
        ("a link to itself as its directory", "file://looped/a", true),
        (
            "a link to nothing further above",
            "file://gone/deep/a",
            true,
        ),
        ("a link to a directory above it", "file://linked/a", false),
        ("no directory yet", "file://not/there/yet/a", false),
    ] {
        assert_eq!(
            tree.content.in_the_way(uri, &checksum(STROKES)).await,
            Ok(taken.then_some(InTheWay::Another)),
            "{what}: {uri}"
        );
    }
}

/// Nothing is kept from root, so the test runs itself again as somebody else
/// where root runs it.
#[tokio::test]
async fn a_place_we_may_not_look_at_is_an_error_and_not_another_files() {
    const NOBODY: u32 = 65534;
    let tree = Tree::new();
    // Not by whose the tree is: some file systems call every file root's.
    let who = Command::new("id").arg("-u").output().expect("id runs");
    if who.stdout == b"0\n" {
        let ran = Command::new(std::env::current_exe().expect("this program"))
            .args([
                "content::tests::a_place_we_may_not_look_at_is_an_error_and_not_another_files",
                "--exact",
            ])
            .uid(NOBODY)
            .gid(NOBODY)
            .output()
            .expect("this program runs");
        let wrote = String::from_utf8_lossy(&ran.stdout);
        assert!(
            ran.status.success() && wrote.contains("1 passed"),
            "{wrote}"
        );
        return;
    }
    let at = |name: &str| tree.root.join(name);
    let let_in = |mode: u32| {
        std::fs::set_permissions(at("locked"), Permissions::from_mode(mode))
            .expect("the directory is ours");
    };
    std::fs::create_dir_all(at("locked/inner")).expect("the directories are made");
    symlink("locked/inner", at("through")).expect("a link into them is made");
    let_in(0o000);
    let mut answers = Vec::new();
    for uri in ["file://locked/inner/a", "file://through/a"] {
        let answer = tree.content.in_the_way(uri, &checksum(STROKES)).await;
        answers.push((uri, answer));
    }
    let_in(0o700);
    for (uri, answer) in answers {
        assert!(answer.is_err(), "{uri}: {answer:?}");
    }
}

/// To open a pipe is to wait for whoever writes to it, and every upload would
/// wait too.
#[tokio::test]
async fn a_pipe_is_not_taken_into_the_record_nor_waited_for() {
    let tree = Tree::new();
    let made = Command::new("mkfifo").arg(tree.root.join("pipe")).status();
    assert!(made.expect("mkfifo runs").success());
    let refused = tree.content.register("file://pipe", None).await;
    let why = "cannot read file://pipe: it is not a file";
    assert_eq!(refused, Err(why.to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_staged_by_a_name_that_leads_through_a_link() {
    let tree = Tree::staged(true);
    tree.git(&["init", "--quiet"]);
    let at = |name: &str| tree.root.join(name);
    std::fs::create_dir(at("sketches")).expect("the directory is made");
    symlink("sketches", at("linked")).expect("a link to it is made");
    std::fs::write(at("sketches/a.drawing"), STROKES).expect("the file is written");
    let uri = "file://linked/a.drawing";

    let registered = tree.content.register(uri, None).await;
    assert_eq!(registered, Ok(checksum(STROKES)));
    tree.content.staging.flush().await;
    assert_eq!(tree.git(&["ls-files"]), "sketches/a.drawing\n");
}

// Paths are compared as text: as paths, one with a `/` at its end, an empty
// part or a `.` is equal to the one without.

#[test]
fn a_place_is_one_path_however_its_uri_spells_it() {
    let tree = Tree::new();
    let path = tree.root.join("a/b.png").into_os_string();
    for uri in [
        "file://a/b.png",
        "file://a/b.png/",
        "file:///a//b.png",
        "file://a/./b.png",
    ] {
        assert_eq!(
            tree.content.resolve(uri).map(PathBuf::into_os_string),
            Ok(path.clone()),
            "{uri}"
        );
    }
}

#[test]
fn a_uri_that_names_the_root_or_what_is_outside_it_names_no_file() {
    let tree = Tree::new();
    for uri in [
        "file://",
        "file:///",
        "file://.",
        "file://../outside.drawing",
        "file://sketches/../../outside.drawing",
    ] {
        let refusal = archivist_messages_refusals_storage_uri_outside(uri);
        assert_eq!(tree.content.resolve(uri), Err(refusal), "{uri}");
    }
}

#[test]
fn a_file_is_added_at_the_one_path_of_its_place() {
    let tree = Tree::new();
    for uri in [
        "file://a/b.png",
        "file://a/b.png/",
        "file:///a//b.png",
        "file://a/./b.png",
    ] {
        assert_eq!(
            tree.content.place_sent(uri),
            Ok(Place::of(&tree.root.join("a/b.png"))),
            "{uri}"
        );
    }
}

#[test]
fn a_file_is_added_neither_at_the_root_nor_outside_it() {
    let tree = Tree::new();
    for uri in [
        "file://",
        "file:///",
        "file://../outside.drawing",
        "file://sketches/../../outside.drawing",
    ] {
        let refusal = archivist_messages_refusals_storage_uri_outside(uri);
        assert_eq!(tree.content.place_sent(uri), Err(refusal), "{uri}");
    }
    for uri in ["sketches/a.drawing", "https://sketches/a.drawing"] {
        let refusal = archivist_messages_refusals_storage_uri_scheme(uri);
        assert_eq!(tree.content.place_sent(uri), Err(refusal), "{uri}");
    }
}

#[test]
fn a_caller_names_no_hidden_place() {
    let tree = Tree::new();
    for path in [
        ".page.md",
        "docs/.page.md",
        "docs/.pages/page.md",
        "docs/..page.md",
        "docs/\u{feff}.pages/page.md",
        "docs/\u{200c}\u{202a}.page.md",
        &LAYOUT.files.project_file.path,
        ".git/config",
    ] {
        for uri in [format!("file://{path}"), format!("file:///./{path}")] {
            let refusal = archivist_messages_refusals_storage_uri_hidden(&uri);
            assert_eq!(tree.content.resolve_sent(&uri), Err(refusal.clone()));
            assert_eq!(tree.content.place_sent(&uri), Err(refusal));
        }
    }
}

#[test]
fn a_part_that_is_a_dot_alone_or_has_one_further_on_hides_nothing() {
    let tree = Tree::new();
    for uri in [
        "file://docs/v1.0/page..md",
        "file:///docs/v1.0/page..md",
        "file://./docs/./v1.0/page..md",
    ] {
        assert_eq!(
            tree.content.resolve_sent(uri),
            Ok(tree.root.join("docs/v1.0/page..md")),
            "{uri}"
        );
    }
    let joined = "docs/\u{feff}a\u{200d}.md";
    assert_eq!(
        tree.content.resolve_sent(&format!("file://{joined}")),
        Ok(tree.root.join(joined))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_archivist_itself_puts_and_finds_a_file_in_a_hidden_place() {
    let tree = Tree::new();
    let (uri, bytes) = ("file://docs/.page.md", b"a page");
    let stored = tree.content.store_new(uri, bytes, &checksum(bytes)).await;
    assert_eq!(stored, Ok(Stored::New));
    assert_eq!(tree.content.exists(uri).await, Ok(true));
    assert_eq!(tree.content.register(uri, None).await, Ok(checksum(bytes)));
}
