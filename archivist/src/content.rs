//! The working tree: a resource's content is a file in it, named by a
//! storage URI, `file://` and the file's path from the root.

use icu_properties::CodePointSetData;
use icu_properties::props::DefaultIgnorableCodePoint;
use ring::digest::{Context, SHA256};
use serde_json::Value;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::AsyncWriteExt;
use xynolog::service_texts::{
    archivist_messages_refusals_checksum_mismatch, archivist_messages_refusals_storage_uri_hidden,
    archivist_messages_refusals_storage_uri_outside,
    archivist_messages_refusals_storage_uri_scheme,
};
use xynolog::types::ResourceId;
use xynolog_archivist_record::disk;
use xynolog_archivist_record::names::Place;
use xynolog_archivist_staging::Staging;

/// What came of storing a file where nothing was to be.
#[derive(Debug, PartialEq)]
pub enum Stored {
    New,
    /// A file of the same bytes was there, and is left there.
    There,
    /// Something else was, and is left there.
    Barred(InTheWay),
}

/// What keeps a file from its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InTheWay {
    /// An empty file, which an Archivist may have left as it stored one there.
    Empty,
    Another,
}

pub struct Content {
    root: PathBuf,
    staging: Arc<dyn Staging>,
    /// Held while a file is given its name, until that name is flushed or the
    /// file is taken out again. Whoever looks with it held finds neither the
    /// empty file that is there for a moment nor a file that may yet go, by
    /// whatever name of its place, one that nobody knows among them.
    naming: Arc<Mutex<()>>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The path from the working tree's root that a storage URI names. A URI that
/// is not `file://`, or that names the root or a place outside it, names none.
fn below_the_root(uri: &str) -> Result<PathBuf, String> {
    let Some(path) = uri.strip_prefix("file://") else {
        return Err(archivist_messages_refusals_storage_uri_scheme(uri));
    };
    // By its names, so with no `/` at its end: a path that ends in one is a
    // directory's.
    let mut below = PathBuf::new();
    for part in Path::new(path.trim_start_matches('/')).components() {
        match part {
            Component::Normal(name) => below.push(name),
            Component::CurDir => {}
            _ => return Err(archivist_messages_refusals_storage_uri_outside(uri)),
        }
    }
    if below.as_os_str().is_empty() {
        return Err(archivist_messages_refusals_storage_uri_outside(uri));
    }
    Ok(below)
}

/// Whether a file or a directory of this name is a hidden one, on some disk if
/// not on this: there are disks that pass over what prints nothing in a name.
fn is_hidden(name: &OsStr) -> bool {
    let prints_nothing = CodePointSetData::new::<DefaultIgnorableCodePoint>();
    name.to_string_lossy()
        .chars()
        .find(|c| !prints_nothing.contains(*c))
        == Some('.')
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub fn checksum(bytes: &[u8]) -> String {
    let mut context = Context::new(&SHA256);
    context.update(bytes);
    hex(context.finish().as_ref())
}

/// The id of the resource that two strings name: the first half of the
/// checksum of the two, as compact JSON.
pub fn named_by(names: [&str; 2]) -> ResourceId {
    let named = serde_json::to_vec(&names).expect("two strings serialize");
    ResourceId::new(&checksum(&named)[..32]).expect("32 hexadecimal digits are a ResourceId")
}

/// `value` as canonical JSON: the members of each object in the order of their
/// names by code point, no white space, and each string and number as RFC 8785
/// writes it. Two values that say the same are the same text.
pub fn canonical(mut value: Value) -> String {
    value.sort_all_objects();
    xynolog::json_number::to_string(&value).expect("a JSON value holds only finite numbers")
}

/// Write `bytes`, which are for `target`, the file at `uri`, to a file of
/// another name in its directory, which is made when it is not there, and
/// flush them. The name is hidden, and no longer than any other's, however
/// long the target's is.
async fn written_beside(uri: &str, target: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let directory = target
        .parent()
        .ok_or_else(|| archivist_messages_refusals_storage_uri_outside(uri))?;
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(|e| format!("cannot make the directory of {uri}: {e}"))?;
    let beside = directory.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    let written = async {
        let mut file = tokio::fs::File::create_new(&beside).await?;
        file.write_all(bytes).await?;
        file.flush().await?;
        file.sync_data().await
    }
    .await;
    if let Err(error) = written {
        let _ = tokio::fs::remove_file(&beside).await;
        return Err(format!("cannot write {uri}: {error}"));
    }
    Ok(beside)
}

/// Give the file at `beside` the name `target`, where nothing has it, or remove
/// it. A rename replaces what has the name, so the name is taken first, by an
/// empty file that is made only where nothing is. Git takes its own locks so,
/// and a file system that holds a clone offers both; some offer no hard link.
fn give_name(beside: &Path, target: &Path) -> std::io::Result<()> {
    File::create_new(target)
        .and_then(|made| replace_empty(beside, target, made))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(beside);
        })
}

/// Rename the file at `beside` onto the one at `target`, where that is `made`
/// still, and empty.
fn replace_empty(beside: &Path, target: &Path, made: File) -> std::io::Result<()> {
    let number = |file: &Metadata| (file.dev(), file.ino());
    let ours = number(&made.metadata()?);
    let is_there_still = || -> std::io::Result<bool> {
        let there = std::fs::symlink_metadata(target)?;
        Ok(there.len() == 0 && number(&there) == ours)
    };
    if !is_there_still()? {
        return Err(ErrorKind::AlreadyExists.into());
    }
    // Not before the look, or another file could have its number by then; and
    // not after the renaming, which some file systems refuse while it is open.
    drop(made);
    std::fs::rename(beside, target).inspect_err(|_| {
        if is_there_still().unwrap_or(false) {
            let _ = std::fs::remove_file(target);
        }
    })
}

/// Open the file at `path`. A pipe is none: opening one waits for whoever
/// writes to it.
fn open_file(path: &Path) -> std::io::Result<File> {
    match std::fs::metadata(path)?.is_file() {
        true => File::open(path),
        false => Err(std::io::Error::other("it is not a file")),
    }
}

/// The checksum of what `file` holds, read through.
fn checksum_of(mut file: File) -> std::io::Result<String> {
    let mut context = Context::new(&SHA256);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(hex(context.finish().as_ref())),
            Ok(read) => context.update(&buffer[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Take out the file at `path`, whose checksum is to be `checksum`, unless
/// somebody has saved another there since.
fn take_out(path: &Path, checksum: &str) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    if open_file(path).and_then(checksum_of).map_err(failed)? != checksum {
        return Err("another file is there by now".to_owned());
    }
    std::fs::remove_file(path).map_err(failed)
}

/// What the file at `target`, which is another than the one to go there, is in
/// its way as.
fn as_what_it_is_in_the_way(target: &Path) -> InTheWay {
    match std::fs::symlink_metadata(target) {
        Ok(there) if there.is_file() && there.len() == 0 => InTheWay::Empty,
        _ => InTheWay::Another,
    }
}

impl Content {
    pub fn new(root: &Path, staging: Arc<dyn Staging>) -> Content {
        Content {
            root: root.to_owned(),
            staging,
            naming: Arc::default(),
        }
    }

    /// The file a storage URI names.
    pub fn resolve(&self, uri: &str) -> Result<PathBuf, String> {
        Ok(self.root.join(below_the_root(uri)?))
    }

    /// The file a storage URI names that a caller sent, in an upload or a
    /// command. A caller names no hidden place: the event log, the project file
    /// and git's own files are in such places.
    pub fn resolve_sent(&self, uri: &str) -> Result<PathBuf, String> {
        let below = below_the_root(uri)?;
        if below.iter().any(is_hidden) {
            return Err(archivist_messages_refusals_storage_uri_hidden(uri));
        }
        Ok(self.root.join(below))
    }

    /// The place a storage URI names, by any name of it.
    pub fn place(&self, uri: &str) -> Result<Place, String> {
        let path = self.resolve(uri)?;
        Ok(tokio::task::block_in_place(|| Place::of(&path)))
    }

    /// The place a storage URI that a caller sent names, by any name of it.
    pub fn place_sent(&self, uri: &str) -> Result<Place, String> {
        let path = self.resolve_sent(uri)?;
        Ok(tokio::task::block_in_place(|| Place::of(&path)))
    }

    /// What is at `uri`, or on the way to it, that is not a file of the bytes
    /// whose checksum is `checksum`.
    pub async fn in_the_way(&self, uri: &str, checksum: &str) -> Result<Option<InTheWay>, String> {
        let place = self.resolve(uri)?;
        match tokio::fs::metadata(&place).await {
            Ok(there) if there.is_file() => {
                if self.checksum_at(uri).await? == checksum {
                    return Ok(None);
                }
                self.while_none_is_named(move || as_what_it_is_in_the_way(&place))
                    .await
                    .map(Some)
                    .map_err(|e| format!("cannot read {uri}: {e}"))
            }
            Ok(_) => Ok(Some(InTheWay::Another)),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let is_barred = self.has_a_link_to_nothing(&place).await;
                Ok(is_barred.then_some(InTheWay::Another))
            }
            // A file is where a directory would be, or a link leads to itself.
            Err(error)
                if error.kind() == ErrorKind::NotADirectory
                    || error.raw_os_error() == Some(libc::ELOOP) =>
            {
                Ok(Some(InTheWay::Another))
            }
            Err(error) => Err(format!("cannot read {uri}: {error}")),
        }
    }

    /// Do what must not meet a file that is just being given its name. It must
    /// not wait for anybody: whoever stores a file waits for it.
    async fn while_none_is_named<T: Send + 'static>(
        &self,
        act: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, tokio::task::JoinError> {
        let naming = self.naming.clone();
        tokio::task::spawn_blocking(move || {
            // It guards no value, so one who panicked with it left none broken.
            let _alone = naming.lock().unwrap_or_else(PoisonError::into_inner);
            act()
        })
        .await
    }

    /// Whether `place`, where nothing is found, is a link to nothing or is
    /// below one: the nearest name there is leads nowhere.
    async fn has_a_link_to_nothing(&self, place: &Path) -> bool {
        for name in place.ancestors().take_while(|name| *name != self.root) {
            if let Ok(nearest) = tokio::fs::symlink_metadata(name).await {
                return nearest.is_symlink()
                    && tokio::fs::metadata(name)
                        .await
                        .is_err_and(|error| error.kind() == ErrorKind::NotFound);
            }
        }
        false
    }

    /// The storage URI of a file of the working tree.
    pub fn uri_of(&self, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(&self.root).ok()?;
        Some(format!("file://{}", relative.to_string_lossy()))
    }

    /// Put `bytes`, whose checksum is `checksum`, at `uri` where nothing is. A
    /// file whose name cannot be flushed is taken out again, so that the next
    /// one is given it anew, and before anybody can have taken it into the
    /// record.
    pub async fn store_new(
        &self,
        uri: &str,
        bytes: &[u8],
        checksum: &str,
    ) -> Result<Stored, String> {
        let target = self.resolve(uri)?;
        let beside = match written_beside(uri, &target, bytes).await {
            Ok(beside) => beside,
            Err(why) => {
                return match self.in_the_way(uri, checksum).await {
                    Ok(Some(what)) => Ok(Stored::Barred(what)),
                    _ => Err(why),
                };
            }
        };
        let (root, sum) = (self.root.clone(), checksum.to_owned());
        let named = self
            .while_none_is_named(move || -> std::io::Result<std::io::Result<()>> {
                give_name(&beside, &target)?;
                Ok(disk::flush_name(&root, &target).inspect_err(|_| {
                    let _ = take_out(&target, &sum);
                }))
            })
            .await
            .map_err(|e| format!("cannot write {uri}: {e}"))?;
        match named {
            Ok(Ok(())) => Ok(Stored::New),
            Ok(Err(error)) => Err(format!("cannot flush the name of {uri}: {error}")),
            // Something has it, whatever a look says: only its bytes tell what.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                if self
                    .checksum_at(uri)
                    .await
                    .is_ok_and(|there| there == checksum)
                {
                    return Ok(Stored::There);
                }
                match self.in_the_way(uri, checksum).await {
                    Ok(Some(what)) => Ok(Stored::Barred(what)),
                    _ => Ok(Stored::Barred(InTheWay::Another)),
                }
            }
            Err(error) => Err(format!("cannot write {uri}: {error}")),
        }
    }

    /// Have a file of `bytes`, whose checksum is `checksum`, at `uri`, a place
    /// the Archivist chose, and stage it. What is there that is not those bytes
    /// is replaced: no sender names such a place, so a crash left it, or a hand
    /// changed it. Whoever reads there finds the one or the other whole.
    pub async fn keep(&self, uri: &str, bytes: &[u8], checksum: &str) -> Result<(), String> {
        let target = self.resolve(uri)?;
        let is_there = self
            .checksum_at(uri)
            .await
            .is_ok_and(|there| there == checksum);
        let beside = match is_there {
            true => None,
            false => Some(written_beside(uri, &target, bytes).await?),
        };
        let root = self.root.clone();
        let kept = tokio::task::spawn_blocking(move || {
            match &beside {
                Some(beside) => std::fs::rename(beside, &target).inspect_err(|_| {
                    let _ = std::fs::remove_file(beside);
                })?,
                None => disk::flush_file(&target)?,
            }
            disk::flush_name(&root, &target)
        });
        kept.await
            .unwrap_or_else(|error| Err(error.into()))
            .map_err(|e| format!("cannot store {uri}: {e}"))?;
        self.staging.stage(self.place(uri)?.path());
        Ok(())
    }

    /// Take out the file of this checksum that [`Content::store_new`] put at
    /// `uri`, unless somebody has saved another there since. The caller has had
    /// the working tree's files alone since before it was put there, and has
    /// recorded nothing, so no resource holds it.
    pub async fn take_back(&self, uri: &str, checksum: &str) -> Result<(), String> {
        let (path, sum) = (self.resolve(uri)?, checksum.to_owned());
        tokio::task::spawn_blocking(move || take_out(&path, &sum))
            .await
            .unwrap_or_else(|error| Err(error.to_string()))
            .map_err(|why| format!("cannot take back {uri}: {why}"))
    }

    /// The checksum of what is at `uri`, read through.
    async fn checksum_at(&self, uri: &str) -> Result<String, String> {
        let path = self.resolve(uri)?;
        tokio::task::spawn_blocking(move || open_file(&path).and_then(checksum_of))
            .await
            .unwrap_or_else(|error| Err(error.into()))
            .map_err(|e| format!("cannot read {uri}: {e}"))
    }

    /// The file at `uri`, which nobody who stored it takes out again.
    async fn open_settled(&self, uri: &str) -> Result<File, String> {
        let path = self.resolve(uri)?;
        self.while_none_is_named(move || open_file(&path))
            .await
            .unwrap_or_else(|error| Err(error.into()))
            .map_err(|e| format!("cannot read {uri}: {e}"))
    }

    /// Take the file already at `uri` into the record: it must be the
    /// checksum expected, and is then flushed, with its name, and staged.
    /// Answers its checksum.
    pub async fn register(&self, uri: &str, expected: Option<&str>) -> Result<String, String> {
        let file = self.open_settled(uri).await?;
        let checksum = tokio::task::spawn_blocking(move || checksum_of(file))
            .await
            .unwrap_or_else(|error| Err(error.into()))
            .map_err(|e| format!("cannot read {uri}: {e}"))?;
        if let Some(expected) = expected
            && expected != checksum
        {
            let head = |checksum: &str| checksum.chars().take(8).collect::<String>();
            return Err(archivist_messages_refusals_checksum_mismatch(
                uri,
                &head(expected),
                &head(&checksum),
            ));
        }
        let path = self.resolve(uri)?;
        tokio::task::block_in_place(|| {
            disk::flush_file(&path).and_then(|()| disk::flush_name(&self.root, &path))
        })
        .map_err(|e| format!("cannot flush {uri}: {e}"))?;
        self.staging.stage(self.place(uri)?.path());
        Ok(checksum)
    }

    pub async fn exists(&self, uri: &str) -> Result<bool, String> {
        Ok(tokio::fs::try_exists(self.resolve(uri)?)
            .await
            .unwrap_or(false))
    }
}

#[cfg(test)]
pub mod tests;
