//! The working tree: a resource's content is a file in it, named by a
//! storage URI, `file://` and the file's path from the root.

use icu_properties::CodePointSetData;
use icu_properties::props::DefaultIgnorableCodePoint;
use ring::digest::{Context, SHA256};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use xynolog::service_texts::{
    archivist_messages_refusals_checksum_mismatch, archivist_messages_refusals_storage_uri_hidden,
    archivist_messages_refusals_storage_uri_outside,
    archivist_messages_refusals_storage_uri_scheme,
};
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
    /// An empty file, which an Archivist that ended as it stored one there may
    /// have left.
    Empty,
    Another,
}

pub struct Content {
    root: PathBuf,
    staging: Arc<dyn Staging>,
    /// Held while a file is given its name, so that the empty file that is there
    /// for that moment is not taken for one that stays.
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

    /// Do what must not meet a file that is just being given its name.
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
    /// file whose name cannot be flushed is taken back, so that the next one is
    /// given it anew.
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
        let place = target.clone();
        let named = self
            .while_none_is_named(move || give_name(&beside, &place))
            .await
            .map_err(|e| format!("cannot write {uri}: {e}"))?;
        match named {
            Ok(()) => {
                let root = self.root.clone();
                let flushed = tokio::task::spawn_blocking(move || disk::flush_name(&root, &target))
                    .await
                    .unwrap_or_else(|error| Err(error.into()));
                if let Err(error) = flushed {
                    let _ = self.take_back(uri, checksum).await;
                    return Err(format!("cannot flush the name of {uri}: {error}"));
                }
                Ok(Stored::New)
            }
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

    /// Take out the file of this checksum that [`Content::store_new`] put at
    /// `uri`, unless somebody has saved another there since. The caller has had
    /// the working tree's files alone since before it was put there, and has
    /// recorded nothing, so no resource holds it.
    pub async fn take_back(&self, uri: &str, checksum: &str) -> Result<(), String> {
        if self.checksum_at(uri).await? != checksum {
            return Err(format!("another file is at {uri} by now"));
        }
        tokio::fs::remove_file(self.resolve(uri)?)
            .await
            .map_err(|e| format!("cannot take back {uri}: {e}"))
    }

    /// The checksum of what is at `uri`, read through.
    async fn checksum_at(&self, uri: &str) -> Result<String, String> {
        let path = self.resolve(uri)?;
        let mut file = tokio::fs::File::open(&path)
            .await
            .map_err(|e| format!("cannot read {uri}: {e}"))?;
        let mut context = Context::new(&SHA256);
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buffer)
                .await
                .map_err(|e| format!("cannot read {uri}: {e}"))?;
            if read == 0 {
                break;
            }
            context.update(&buffer[..read]);
        }
        Ok(hex(context.finish().as_ref()))
    }

    /// Take the file already at `uri` into the record: it must be the
    /// checksum expected, and is then flushed, with its name, and staged.
    /// Answers its checksum.
    pub async fn register(&self, uri: &str, expected: Option<&str>) -> Result<String, String> {
        let checksum = self.checksum_at(uri).await?;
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
