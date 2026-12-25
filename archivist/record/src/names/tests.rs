use super::{Apart, Place, loose, too_long};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

/// A temporary directory, removed when the test ends.
struct Tree(PathBuf);

impl Tree {
    /// One in which `linked`, `dotted` and `Sketches` are links to the directory
    /// `sketches`, `later` is one to `drawings`, which is not there, and
    /// `a-link` one to a file. A disk that ignores case has `Sketches` already.
    fn new() -> Tree {
        let tree = std::env::temp_dir().join(format!("xynolog-names-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(tree.join("sketches")).expect("the directory is made");
        std::fs::write(tree.join("sketches/a-file"), "").expect("the file is written");
        for (target, link) in [
            ("sketches", "linked"),
            ("./sketches", "dotted"),
            ("sketches", "Sketches"),
            ("drawings", "later"),
            ("sketches/a-file", "a-link"),
            ("round", "round"),
        ] {
            match symlink(target, tree.join(link)) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!("{link}: {error}"),
            }
        }
        Tree(tree)
    }

    fn place(&self, path: &str) -> Place {
        Place::of(&self.0.join(path))
    }

    /// Whether the disk has one place for two names, by its own refusal to
    /// make the second.
    fn has_one_for(&self, one: &str, other: &str) -> bool {
        let asked = self.0.join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir(&asked).expect("the directory is made");
        std::fs::create_dir(asked.join(one)).expect("the first name is made");
        match std::fs::create_dir(asked.join(other)) {
            Ok(()) => false,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => true,
            Err(error) => panic!("{error}"),
        }
    }

    /// A directory in it whose path has `length` bytes.
    fn directory_of(&self, length: usize) -> PathBuf {
        let mut path = self.0.clone();
        while path.as_os_str().len() < length {
            let left = length - path.as_os_str().len() - 1;
            path.push("d".repeat(if left > 200 { 100 } else { left }));
        }
        std::fs::create_dir_all(&path).expect("the directory is made");
        path
    }

    /// How many names there are in `directory`.
    fn names_in(&self, directory: &str) -> usize {
        std::fs::read_dir(self.0.join(directory))
            .expect("the directory is listed")
            .count()
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn same(one: &Place, other: &Place) -> bool {
    let mut places = Apart::default();
    let [one, other] = [one, other].map(|place| places.number_of(place));
    one.expect("the disk answers") == other.expect("the disk answers")
}

/// Names some disk takes for one.
const ALIKE: [(&str, &str); 14] = [
    ("a.drawing", "A.DRAWING"),
    ("stra\u{df}e", "STRASSE"),
    ("stra\u{df}e", "STRA\u{1e9e}E"),
    ("caf\u{e9}", "cafe\u{301}"),
    ("caf\u{e9}", "CAFE\u{301}"),
    ("k", "\u{212a}"),
    ("s", "\u{17f}"),
    ("fi", "\u{fb01}"),
    ("\u{3c3}\u{3b1}\u{3c2}", "\u{3a3}\u{391}\u{3a3}"),
    ("\u{ac00}", "\u{1100}\u{1161}"),
    ("sketch", "sk\u{200b}et\u{ad}ch"),
    ("\u{10d0}", "\u{10a0}"),
    ("x\u{b2}", "x2"),
    ("\u{ff21}", "a"),
];

/// Names no disk does.
const UNLIKE: [(&str, &str); 2] = [("a", "b"), ("cafe", "caf\u{e9}")];

#[test]
fn names_are_one_where_the_disk_has_them_so() {
    let tree = Tree::new();
    for (one, other) in ALIKE.into_iter().chain(UNLIKE) {
        for (one, other) in [(one, other), (other, one)] {
            for (one, other) in [
                (format!("sketches/{one}"), format!("sketches/{other}")),
                (format!("{one}/new/a"), format!("{other}/new/a")),
            ] {
                let expected = tree.has_one_for(
                    one.trim_start_matches("sketches/")
                        .trim_end_matches("/new/a"),
                    other
                        .trim_start_matches("sketches/")
                        .trim_end_matches("/new/a"),
                );
                let (one, other) = (tree.place(&one), tree.place(&other));
                assert_eq!(same(&one, &other), expected, "{one:?} {other:?}");
            }
        }
    }
    assert_eq!(
        tree.names_in("sketches"),
        1,
        "nothing it asked with is left"
    );
}

/// Whatever this disk takes for one: another may take more.
#[test]
fn every_character_has_its_key_in_common_with_what_a_disk_may_take_for_it() {
    let key = |name: &str| loose(OsStr::new(name));
    for (one, other) in ALIKE {
        assert_eq!(key(one), key(other), "{one:?} {other:?}");
    }
    for (one, other) in UNLIKE {
        assert_ne!(key(one), key(other), "{one:?} {other:?}");
    }
    for c in (0..=0x10_ffff).filter_map(char::from_u32) {
        let name = c.to_string();
        for other in [
            name.nfd().collect(),
            name.nfkd().collect(),
            name.to_lowercase(),
            name.to_uppercase(),
            name.to_uppercase().to_lowercase(),
        ] {
            assert_eq!(key(&name), key(&other), "{c:?}");
        }
    }
}

#[test]
fn a_link_on_the_way_is_followed_and_a_places_own_name_is_not() {
    let tree = Tree::new();
    let real = |path: &str| tree.0.canonicalize().expect("it is there").join(path);
    for (path, entry) in [
        ("sketches/a", "sketches/a"),
        ("linked/a", "sketches/a"),
        ("dotted/a", "sketches/a"),
        ("linked/new/a", "sketches/new/a"),
        ("later/a", "drawings/a"),
        ("linked", "linked"),
        ("a-link", "a-link"),
    ] {
        // As text: as paths, one with a `.` in it is equal to the one without.
        let place = tree.place(path);
        assert_eq!(place.entry.as_os_str(), real(entry).as_os_str(), "{path}");
        assert_eq!(place.key(), tree.place(entry).key(), "{path}");
    }
    // One that leads to itself ends all the same.
    let round = tree.place("round/a").entry;
    assert_eq!(round.file_name(), Some(OsStr::new("a")));
}

/// The Archivist makes a directory when it stores a file there.
#[test]
fn a_place_is_the_same_once_the_directory_a_link_leads_to_is_made() {
    let tree = Tree::new();
    let before = (tree.place("later/a"), tree.place("drawings/a"));
    std::fs::create_dir(tree.0.join("drawings")).expect("the directory is made");
    assert_eq!((tree.place("later/a"), tree.place("drawings/a")), before);
    assert!(same(&before.0, &before.1));
}

#[test]
fn a_place_has_room_only_apart_from_the_others_and_from_the_links_on_the_way_to_them() {
    let tree = Tree::new();
    for (one, other, room) in [
        ("sketches/a", "sketches/b", true),
        ("sketches/a", "linked/a", false),
        ("sketches/a", "linked/a/b", false),
        ("sketches/a/b", "linked/a", false),
        ("sketches/a", "sketches/ab", true),
        ("sketches/a/b", "linked/a/c", true),
        ("linked", "linked/a", false),
        ("linked", "sketches/a", true),
        ("a-link", "sketches/a-file", true),
        ("later/a", "drawings/a", false),
    ] {
        for (one, other) in [(one, other), (other, one)] {
            let mut places = Apart::default();
            let mut has_room = |path| {
                let answer = places.has_room_for(&tree.place(path));
                answer.expect("the disk answers")
            };
            assert!(has_room(one));
            assert_eq!(has_room(other), room, "{one} {other}");
        }
    }
}

/// On a disk that keeps case apart, `Sketches` is a link beside the directory
/// it leads to, and a file that comes to be there replaces the link.
#[test]
fn a_link_is_told_apart_from_the_directory_it_leads_to_whatever_its_name() {
    let tree = Tree::new();
    let folds = tree.has_one_for("a", "A");
    for (one, other) in [("Sketches", "sketches/a"), ("sketches/a", "Sketches")] {
        let mut places = Apart::default();
        for (path, room) in [(one, true), (other, !folds)] {
            let answer = places.has_room_for(&tree.place(path));
            assert_eq!(answer.expect("the disk answers"), room, "{one} {other}");
        }
    }
}

/// Whoever opens a pipe waits for somebody to write to it.
#[test]
fn a_pipe_is_not_opened_to_tell_names_apart() {
    let tree = Tree::new();
    let folds = tree.has_one_for("a", "A");
    let made = Command::new("mkfifo").arg(tree.0.join("notes")).status();
    assert!(made.expect("mkfifo runs").success());
    // Beside a directory, where the disk keeps case apart.
    assert_eq!(std::fs::create_dir(tree.0.join("Notes")).is_err(), folds);
    let places = [tree.place("Notes"), tree.place("notes")];
    let (answered, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut told = Apart::default();
        answered.send(places.map(|place| told.has_room_for(&place).expect("the disk answers")))
    });
    let answer = answer.recv_timeout(Duration::from_secs(10));
    assert_eq!(answer.expect("it waits for nobody"), [true, !folds]);
}

/// Every spelling of eight letters in capitals and small ones.
#[test]
fn the_disk_is_asked_in_one_directory_however_many_the_spellings() {
    let tree = Tree::new();
    let folds = tree.has_one_for("a", "A");
    let mut places = Apart::default();
    let before = tree.names_in("sketches");
    for spelling in 0..256_u32 {
        let name: String = ('a'..='h')
            .enumerate()
            .map(|(at, c)| {
                if spelling >> at & 1 == 1 {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect();
        let place = tree.place(&format!("sketches/{name}"));
        let has_room = places.has_room_for(&place).expect("the disk answers");
        assert_eq!(has_room, spelling == 0 || !folds, "{name}");
        let asked_in = tree.names_in("sketches") - before;
        assert_eq!(asked_in, usize::from(spelling > 0), "{name}");
    }
    drop(places);
    assert_eq!(tree.names_in("sketches"), before);
}

/// Asked in, their directory would have to be one the Archivist may write. From
/// the third on it is asked all the same: opening every one there is for each
/// would never end.
#[test]
fn two_directories_that_are_there_are_told_apart_without_making_any() {
    let tree = Tree::new();
    let folds = tree.has_one_for("a", "A");
    for name in ["new", "NEW", "New"] {
        std::fs::create_dir_all(tree.0.join(name)).expect("the directory is made");
    }
    let before = tree.names_in(".");
    let mut places = Apart::default();
    for (path, room, asks) in [
        ("new/a", true, false),
        ("NEW/a", !folds, false),
        ("New/a", !folds, !folds),
    ] {
        let answer = places.has_room_for(&tree.place(path));
        assert_eq!(answer.expect("the disk answers"), room, "{path}");
        let asked_in = tree.names_in(".") - before;
        assert_eq!(asked_in, usize::from(asks), "{path}");
    }
}

/// Written with their accents apart, ninety letters are a name too long for most
/// disks, and none for a Mac's.
#[test]
fn a_name_too_long_for_the_disk_is_no_others_and_changes_no_answer() {
    let tree = Tree::new();
    let short = "\u{e9}".repeat(90);
    let mixed = short.replacen('\u{e9}', "e\u{301}", 1);
    let long: String = short.nfd().collect();
    let takes_it = std::fs::create_dir(tree.0.join(&long)).is_ok();
    let is_one = tree.has_one_for(&short, &mixed);
    for directory in ["sketches", "not-there"] {
        for names in [[&short, &long, &mixed], [&long, &short, &mixed]] {
            let mut places = Apart::default();
            let numbers = HashMap::from(names.map(|name| {
                let place = tree.place(&format!("{directory}/{name}"));
                (name, places.number_of(&place).ok())
            }));
            let what = format!("{directory}, a name of {} bytes first", names[0].len());
            assert!(numbers[&short].is_some(), "{what}");
            assert!(numbers[&mixed].is_some(), "{what}");
            assert_eq!(numbers[&short] == numbers[&mixed], is_one, "{what}");
            let has_it_too = numbers[&short] == numbers[&long];
            assert_eq!(has_it_too, takes_it && is_one, "{what}");
        }
    }
    assert_eq!(
        tree.names_in("sketches"),
        1,
        "nothing it asked with is left"
    );
}

/// It is asked in a directory beside them, on a longer path.
#[test]
fn names_the_disk_cannot_be_asked_about_are_an_error() {
    let tree = Tree::new();
    let takes = |bytes: usize| too_long(Path::new(&"/".repeat(bytes))).is_none();
    let longest = (1..)
        .find(|bytes| !takes(bytes + 1))
        .expect("it has an end");
    let (short, long) = ("\u{e9}".repeat(30), "e\u{301}".repeat(30));
    let (small, capital) = ("n".repeat(30), "N".repeat(30));
    for (left, one, other) in [
        // Only the longer name is on too long a path there.
        (115, &long, &short),
        (115, &short, &long),
        // The directory is itself.
        (35, &small, &capital),
    ] {
        let directory = tree.directory_of(longest - left);
        let mut places = Apart::default();
        let [one, other] = [one, other].map(|name| Place::of(&directory.join(name)));
        assert!(places.has_room_for(&one).expect("no other is met"));
        let error = places.has_room_for(&other).expect_err("they may be one");
        assert_eq!(error.kind(), ErrorKind::InvalidFilename, "{left} left");
    }
}

/// Each link is on a path the disk takes, and leads on to a longer one. `back`
/// leads through a longer one to `sketches`.
#[test]
fn a_place_on_a_path_too_long_for_the_disk_is_an_error() {
    let tree = Tree::new();
    let deep: PathBuf = std::iter::repeat_n("d".repeat(200), 4).collect();
    let mut way = PathBuf::new();
    for _ in 0..6 {
        let at = tree.0.join(&way);
        std::fs::create_dir_all(at.join(&deep)).expect("the directories are made");
        symlink(&deep, at.join("on")).expect("the link is made");
        way.push("on");
    }
    let back = way.with_file_name("back");
    let up = "../".repeat(6 * deep.iter().count());
    symlink(deep.join(up).join("linked"), tree.0.join(&back)).expect("the link is made");
    assert!(tree.0.join(&back).join("a-file").exists());
    for path in [way.join("a"), back.join("a"), "d/".repeat(4000).into()] {
        let mut places = Apart::default();
        let answer = places.has_room_for(&Place::of(&tree.0.join(path)));
        let error = answer.expect_err("the disk is not asked by it");
        assert_eq!(error.kind(), ErrorKind::InvalidFilename);
    }
}
