//! The names of a place. A file may be reached by more than one: where the
//! disk ignores case, or how a letter and its accent are written, and through
//! a link to a directory.

use icu_properties::CodePointSetData;
use icu_properties::props::DefaultIgnorableCodePoint;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{Error, ErrorKind};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

/// The most links followed on one way: what Linux follows.
const MOST_LINKS: usize = 40;

/// Where a path leads.
#[derive(Debug, PartialEq)]
pub struct Place {
    /// Its path, with no link on the way. Its own name may be a link's, and is
    /// not followed: a file that comes to be there replaces the link.
    entry: PathBuf,
    /// The links on the way to it.
    through: Vec<PathBuf>,
    key: String,
}

impl Place {
    /// The place at `path`, which is absolute.
    pub fn of(path: &Path) -> Place {
        Ways::default().place(path)
    }

    /// Its path, with no link on the way to it: git takes no other.
    pub fn path(&self) -> &Path {
        &self.entry
    }

    /// What all its names have in common, whether anything is there or not.
    /// Where the disk tells apart what others take for one, so may places that
    /// are not this one.
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// The ways to places, each directory's followed once.
#[derive(Default)]
pub struct Ways(HashMap<PathBuf, (PathBuf, Vec<PathBuf>)>);

impl Ways {
    /// The place at `path`, which is absolute.
    pub fn place(&mut self, path: &Path) -> Place {
        let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
            return Place {
                entry: path.to_owned(),
                through: Vec::new(),
                key: loose(path.as_os_str()),
            };
        };
        let (directory, through) = self
            .0
            .entry(directory.to_owned())
            .or_insert_with(|| followed(directory));
        let entry = directory.join(name);
        Place {
            key: loose(entry.as_os_str()),
            entry,
            through: through.clone(),
        }
    }
}

/// The disk's error for a path it takes none of: it is too long, or a name in it
/// is.
pub fn too_long(path: &Path) -> Option<Error> {
    let error = std::fs::symlink_metadata(path).err()?;
    (error.kind() == ErrorKind::InvalidFilename).then_some(error)
}

/// Where the links on the way to `directory` lead, and what they are. A link
/// to what is not there is followed as any other, so a directory made since
/// changes nothing. None is from where the path is too long, and it stays so:
/// [`Apart`] tells such a place from no other.
fn followed(directory: &Path) -> (PathBuf, Vec<PathBuf>) {
    if too_long(directory).is_some() {
        return (directory.to_owned(), Vec::new());
    }
    let parts = |path: &Path| -> Vec<OsString> { path.iter().rev().map(OsStr::to_owned).collect() };
    let (mut at, mut through) = (PathBuf::new(), Vec::new());
    let mut left = parts(directory);
    while let Some(part) = left.pop() {
        match Path::new(&part).components().next() {
            Some(Component::Normal(name)) => {
                at.push(name);
                if through.len() == MOST_LINKS {
                    continue;
                }
                match std::fs::read_link(&at) {
                    Ok(target) => {
                        left.extend(parts(&target));
                        through.push(at.clone());
                        at.pop();
                    }
                    Err(error) if error.kind() == ErrorKind::InvalidFilename => {
                        at.extend(left.drain(..).rev());
                    }
                    Err(_) => {}
                }
            }
            Some(Component::ParentDir) => {
                at.pop();
            }
            Some(Component::CurDir) | None => {}
            // It begins the path again.
            Some(Component::RootDir | Component::Prefix(_)) => at.push(&part),
        }
    }
    (at, through)
}

/// A path, without what some disk ignores in its names: case, how letters and
/// their accents are written, whether a letter is a wide one, a small one or
/// another form of the same, and characters that print nothing.
fn loose(path: &OsStr) -> String {
    let prints_nothing = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    path.to_string_lossy()
        .chars()
        .filter(|c| !prints_nothing.contains(*c))
        .nfkd()
        .collect::<String>()
        .to_lowercase()
        .to_uppercase()
        .chars()
        .map(|c| match c {
            // The oldest Georgian letters, which HFS+ has as the capitals of
            // those that Unicode has given other capitals since.
            '\u{10a0}'..='\u{10c5}' => {
                char::from_u32(u32::from(c) + 0xbf0).expect("it is one of those capitals")
            }
            c => c,
        })
        .nfkd()
        .collect()
}

/// Files' places, told apart as the disk they are on tells them apart.
///
/// Each place met has a number, and all its names have the one. Of names that
/// have a key in common it is the disk that says which are one: two directories
/// that are there by which they are, and any others by making them in an empty
/// directory. Nothing that is or was at a place answers for that one, and a disk
/// reached through another machine may answer for a while from what it held
/// before.
///
/// Whoever sends an upload says how long its places' paths are and how many
/// there are. So what is kept grows as they do, and so does what is asked.
#[derive(Default)]
pub struct Apart {
    /// The number of the last place met. The first is 1: 0 is where a path
    /// begins.
    last: usize,
    /// What each name met is, by its own name and its directory's number.
    numbers: HashMap<(usize, OsString), usize>,
    /// The places in a directory whose names have a key in common, until each
    /// is made in the one the disk is asked in.
    alike: HashMap<(usize, String), Vec<(OsString, usize)>>,
    /// Where the disk is asked about the names in a directory.
    asked: HashMap<usize, Asked>,
    files: HashSet<usize>,
    /// The directories the files are in, and the links on the way to them.
    around: HashSet<usize>,
}

impl Apart {
    /// Whether `place` can be a file beside every one that was asked for
    /// before and could: it is none of theirs, nor inside or around one, nor a
    /// link on the way to one.
    pub fn has_room_for(&mut self, place: &Place) -> Result<bool, Error> {
        let (mut around, file) = self.way_to(&place.entry)?;
        for link in &place.through {
            let (above, link) = self.way_to(link)?;
            around.extend(above);
            around.push(link);
        }
        if self.files.contains(&file)
            || self.around.contains(&file)
            || around.iter().any(|at| self.files.contains(at))
        {
            return Ok(false);
        }
        self.files.insert(file);
        self.around.extend(around);
        Ok(true)
    }

    /// The number of `place`, which no other has.
    pub fn number_of(&mut self, place: &Place) -> Result<usize, Error> {
        Ok(self.way_to(&place.entry)?.1)
    }

    /// The numbers of the directories on the way to `path`, and its own. None of
    /// a path that is too long, which is an error.
    fn way_to(&mut self, path: &Path) -> Result<(Vec<usize>, usize), Error> {
        if let Some(error) = too_long(path) {
            return Err(error);
        }
        let (mut above, mut at) = (Vec::new(), 0);
        let mut directory = PathBuf::new();
        for name in path {
            above.push(at);
            at = self.number_in(at, &directory, name)?;
            directory.push(name);
        }
        Ok((above, at))
    }

    /// The number of `name` in `directory`, whose own is `at`.
    fn number_in(&mut self, at: usize, directory: &Path, name: &OsStr) -> Result<usize, Error> {
        let named = (at, name.to_owned());
        if let Some(number) = self.numbers.get(&named) {
            return Ok(*number);
        }
        let next = self.last + 1;
        let number = match self.alike.entry((at, loose(name))) {
            Entry::Vacant(alike) => {
                alike.insert(vec![(name.to_owned(), next)]);
                next
            }
            Entry::Occupied(alike) => {
                let alike = alike.into_mut();
                let are_one = match &alike[..] {
                    [(met, _)] => are_one(&directory.join(met), &directory.join(name)),
                    _ => None,
                };
                match are_one {
                    Some(true) => alike[0].1,
                    Some(false) => {
                        alike.push((name.to_owned(), next));
                        next
                    }
                    None => {
                        let asked = match self.asked.entry(at) {
                            Entry::Vacant(asked) => asked.insert(Asked::beside(directory)?),
                            Entry::Occupied(asked) => asked.into_mut(),
                        };
                        for (met, number) in alike.drain(..) {
                            asked.number_of(&met, number)?;
                        }
                        asked.number_of(name, next)?
                    }
                }
            }
        };
        self.last = self.last.max(number);
        self.numbers.insert(named, number);
        Ok(number)
    }
}

/// Whether two names are one directory's, when each is a directory that is
/// there. A link to one is none: a file that comes to be there replaces it.
fn are_one(one: &Path, other: &Path) -> Option<bool> {
    let open = |path| {
        // A link would be followed, and a pipe waited for.
        let there = std::fs::symlink_metadata(path).ok()?;
        there.is_dir().then(|| File::open(path).ok())?
    };
    // As long as both are open, the disk calls no other by their numbers.
    let (one, other) = (open(one)?, open(other)?);
    let (one, other) = (one.metadata().ok()?, other.metadata().ok()?);
    Some((one.dev(), one.ino()) == (other.dev(), other.ino()))
}

/// An empty directory the disk is asked in, removed with what is made there: a
/// directory for each place, in which its number is another. Git shows none.
struct Asked(PathBuf);

impl Asked {
    /// One in `directory`, or in the nearest above it that is there.
    fn beside(directory: &Path) -> Result<Asked, Error> {
        let above: Vec<&Path> = directory.ancestors().collect();
        let nearest = above.partition_point(|above| !above.is_dir());
        let there = above.get(nearest).ok_or(ErrorKind::NotFound)?;
        let asked = there.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        std::fs::create_dir(&asked)?;
        Ok(Asked(asked))
    }

    /// The number of the place `name` is there: `number`, unless the disk has
    /// one by that name already.
    fn number_of(&self, name: &OsStr, number: usize) -> Result<usize, Error> {
        let made = self.0.join(name);
        match std::fs::create_dir(&made) {
            Ok(()) => std::fs::create_dir(made.join(number.to_string())).map(|()| number),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                let inside = std::fs::read_dir(&made)?.next();
                let number = inside.ok_or(ErrorKind::NotFound)??.file_name();
                let number = number.to_str().and_then(|number| number.parse().ok());
                number.ok_or_else(|| Error::other("the disk has a name that was not made"))
            }
            // No path to it is too long but by the name itself, so the disk takes
            // no such name, and has none that is one with it.
            Err(_) if too_long(&self.0.with_file_name(name)).is_some() => Ok(number),
            Err(error) => Err(error),
        }
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests;
