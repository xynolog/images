//! The storage-uri index: which resource holds the file at a place in the
//! working tree.

use crate::ahead::{ahead, found};
use crate::log::listed;
use crate::names::Ways;
use crate::shard::{hashed, shard_path};
use crate::{Object, RecordError, failed, indented, read_object, write_if_changed, write_whole};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::DirEntry;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use xynolog::service_texts::archivist_derived_files_storage_uri_path;
use xynolog::types::ResourceId;

pub struct UriIndex {
    root: PathBuf,
    state_dir: PathBuf,
    dir: PathBuf,
    /// The places there are entries for, by what all names of each have in
    /// common. An entry is found on disk by one name alone.
    alike: HashMap<String, BTreeSet<String>>,
}

/// The one URI of the path a storage URI names, however it spells it:
/// `file://` and the path from the working tree's root, with no empty part and
/// no `.`. A place that has other paths has a URI for each. None for a URI of
/// another scheme, which names no place.
pub fn place_of(uri: &str) -> Option<String> {
    let parts: Vec<&str> = uri
        .strip_prefix("file://")?
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    Some(format!("file://{}", parts.join("/")))
}

/// What the file of a place's entry says.
fn entry(place: &str, resource_id: &str) -> String {
    let mut entry = Object::new();
    entry.insert("uri".into(), json!(place));
    entry.insert("resourceId".into(), json!(resource_id));
    indented(&entry)
}

/// Delete whatever is below `dir` and is none of the files `kept`, and each
/// directory that leaves empty. Answers whether anything is left.
fn sweep(dir: &Path, kept: &HashSet<PathBuf>) -> Result<bool, RecordError> {
    let mut left = false;
    for found in listed(dir)? {
        left |= delete_unless_kept(&found, kept)?;
    }
    Ok(left)
}

/// Delete what was found in a directory, unless it is one of the files `kept` or
/// a directory that holds one. Answers whether it is left.
fn delete_unless_kept(found: &DirEntry, kept: &HashSet<PathBuf>) -> Result<bool, RecordError> {
    let path = found.path();
    let kind = found
        .file_type()
        .map_err(|error| failed("cannot look at", &path, error))?;
    let removed = if kind.is_dir() {
        if sweep(&path, kept)? {
            return Ok(true);
        }
        std::fs::remove_dir(&path)
    } else if kind.is_file() && kept.contains(&path) {
        return Ok(true);
    } else {
        std::fs::remove_file(&path)
    };
    removed.map_err(|error| failed("cannot remove", &path, error))?;
    Ok(false)
}

impl UriIndex {
    /// The index in `state_dir` of the working tree at `root`.
    pub fn new(root: &Path, state_dir: &Path) -> UriIndex {
        UriIndex {
            root: root.to_path_buf(),
            state_dir: state_dir.to_path_buf(),
            dir: state_dir.join("projections").join("storage-uri"),
            alike: HashMap::new(),
        }
    }

    /// The entry of `place`, the one URI of a path.
    fn path(&self, place: &str) -> PathBuf {
        self.state_dir
            .join(archivist_derived_files_storage_uri_path(
                &shard_path(place),
                &hashed(place),
            ))
    }

    /// The resource that holds the file at `uri`, however it spells its place,
    /// if the index names one.
    pub fn resolve(&self, uri: &str) -> Result<Option<String>, RecordError> {
        let Some(place) = place_of(uri) else {
            return Ok(None);
        };
        Ok(read_object(&self.path(&place))?.and_then(|entry| {
            entry
                .get("resourceId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        }))
    }

    /// The places there are entries for that have `key`, what all names of a
    /// place have in common: each by the URI its entry is under.
    pub fn alike(&self, key: &str) -> Vec<String> {
        let alike = self.alike.get(key).into_iter().flatten();
        alike.cloned().collect()
    }

    fn put(&mut self, place: &str, resource_id: &str, ways: &mut Ways) -> Result<(), RecordError> {
        write_whole(&self.path(place), &entry(place, resource_id))?;
        self.remember(place, ways);
        Ok(())
    }

    fn remember(&mut self, place: &str, ways: &mut Ways) {
        let path = place.strip_prefix("file://").expect("it is a place's URI");
        let key = ways.place(&self.root.join(path)).key().to_owned();
        self.alike.entry(key).or_default().insert(place.to_owned());
    }

    fn drop(&mut self, place: &str) -> Result<(), RecordError> {
        let path = self.path(place);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(failed("cannot remove", &path, error)),
        }
        self.alike.retain(|_, places| {
            places.remove(place);
            !places.is_empty()
        });
        Ok(())
    }

    /// Know the places of the entries there are: for an index that is kept as
    /// it was found. Answers the entries that could not be read, and the
    /// directories of entries that could not be listed.
    pub fn load(&mut self) -> Vec<PathBuf> {
        let mut unread = Vec::new();
        let mut ways = Ways::default();
        let mut pending = vec![self.dir.clone()];
        while let Some(path) = pending.pop() {
            match std::fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        match entry {
                            Ok(entry) => pending.push(entry.path()),
                            Err(_) => unread.push(path.clone()),
                        }
                    }
                }
                Err(error) if error.kind() == ErrorKind::NotADirectory => {
                    if path.extension().is_none_or(|extension| extension != "json") {
                        continue;
                    }
                    let entry = read_object(&path).ok().flatten();
                    let uri = entry.as_ref().and_then(|entry| entry.get("uri")?.as_str());
                    match uri.and_then(place_of) {
                        Some(place) => self.remember(&place, &mut ways),
                        None => unread.push(path),
                    }
                }
                // Nothing has been entered in it yet.
                Err(error) if error.kind() == ErrorKind::NotFound && path == self.dir => {}
                Err(_) => unread.push(path),
            }
        }
        unread
    }

    /// Make the index say which resource has each of the places `held`, and
    /// nothing else: for a rebuild from the log. Answers the resources whose
    /// entries could not be written, each with why.
    pub fn rebuild(
        &mut self,
        held: &BTreeMap<String, ResourceId>,
    ) -> Result<Vec<(ResourceId, RecordError)>, RecordError> {
        self.alike.clear();
        if std::fs::symlink_metadata(&self.dir).is_ok_and(|found| !found.is_dir()) {
            std::fs::remove_file(&self.dir)
                .map_err(|error| failed("cannot remove", &self.dir, error))?;
        }
        let kept = held.keys().map(|place| self.path(place)).collect();
        // A thread sweeps the whole of a shard.
        ahead(
            &listed(&self.dir)?,
            |shard| delete_unless_kept(shard, &kept),
            |_, left| left.map(drop),
        )?;
        let mut written = Vec::with_capacity(held.len());
        let mut unwritten = Vec::new();
        ahead(
            &held.iter().collect::<Vec<_>>(),
            |(place, _)| found(&self.path(place)),
            |(place, resource_id), found| {
                match write_if_changed(&self.path(place), &entry(place, resource_id), found) {
                    Ok(()) => written.push(*place),
                    Err(error) => unwritten.push(((*resource_id).clone(), error)),
                }
                Ok::<_, RecordError>(())
            },
        )?;
        let mut ways = Ways::default();
        for place in written {
            self.remember(place, &mut ways);
        }
        Ok(unwritten)
    }

    /// Follow a resource's view as it changes: each place its files were at
    /// `before` and are not at `after` loses its entry, unless another
    /// resource has it by now, and each place they are newly at gains one.
    pub fn follow(
        &mut self,
        resource_id: &str,
        before: &BTreeSet<String>,
        after: &BTreeSet<String>,
        ways: &mut Ways,
    ) -> Result<(), RecordError> {
        for left in before.difference(after) {
            if self.resolve(left)?.as_deref() == Some(resource_id) {
                self.drop(left)?;
            }
        }
        for taken in after.difference(before) {
            self.put(taken, resource_id, ways)?;
        }
        Ok(())
    }
}
