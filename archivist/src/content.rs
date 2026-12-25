//! The working tree: a resource's content is a file in it, named by a
//! storage URI, `file://` and the file's path from the root.

use icu_properties::CodePointSetData;
use icu_properties::props::DefaultIgnorableCodePoint;
use ring::digest::{Context, SHA256};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use xynolog::service_texts::{
    archivist_messages_refusals_checksum_mismatch, archivist_messages_refusals_storage_uri_outside,
    archivist_messages_refusals_storage_uri_scheme,
};
use xynolog_archivist_record::names::Place;
use xynolog_archivist_staging::Staging;

/// Where a storage URI would have a file added.
pub enum Goes {
    To(Place),
    /// To a place with a hidden part, where the event log, the project file and
    /// git's own files are.
    Hidden,
    /// To no place in the working tree: the refusal of the URI.
    Nowhere(String),
}

/// What came of storing a file where nothing was to be.
#[derive(Debug, PartialEq)]
pub enum Stored {
    New,
    /// A file of the same bytes was there, and is left there.
    There,
    /// Something else was, and is left there.
    Barred,
}

pub struct Content {
    root: PathBuf,
    staging: Arc<dyn Staging>,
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
/// another name in its directory, which is made when it is not there. The
/// name is hidden, and no longer than any other's, however long the target's
/// is.
async fn written_beside(uri: &str, target: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let directory = target
        .parent()
        .ok_or_else(|| archivist_messages_refusals_storage_uri_outside(uri))?;
    tokio::fs::create_dir_all(directory)
        .await
        .map_err(|e| format!("cannot make the directory of {uri}: {e}"))?;
    let beside = directory.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
    if let Err(error) = tokio::fs::write(&beside, bytes).await {
        let _ = tokio::fs::remove_file(&beside).await;
        return Err(format!("cannot write {uri}: {error}"));
    }
    Ok(beside)
}

impl Content {
    pub fn new(root: &Path, staging: Arc<dyn Staging>) -> Content {
        Content {
            root: root.to_owned(),
            staging,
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
            // The SDK's words for a hidden place are for an added file alone,
            // until it carries Protocol's `storage-uri-hidden`.
            return Err(archivist_messages_refusals_storage_uri_outside(uri));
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

    /// Where a file added to a resource goes, by the URI it is sent with.
    pub fn place_for_an_addition(&self, uri: &str) -> Goes {
        match below_the_root(uri) {
            Err(refusal) => Goes::Nowhere(refusal),
            Ok(below) if below.iter().any(is_hidden) => Goes::Hidden,
            Ok(below) => {
                let path = self.root.join(below);
                Goes::To(tokio::task::block_in_place(|| Place::of(&path)))
            }
        }
    }

    /// Whether something is at `uri`, or in the way of it, that is not a file
    /// of the bytes whose checksum is `checksum`.
    pub async fn holds_other_than(&self, uri: &str, checksum: &str) -> Result<bool, String> {
        let place = self.resolve(uri)?;
        match tokio::fs::metadata(&place).await {
            Ok(there) if there.is_file() => Ok(self.checksum_at(uri).await? != checksum),
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Ok(self.has_a_link_to_nothing(&place).await)
            }
            // A file is where a directory would be, or a link leads to itself.
            Err(error)
                if error.kind() == ErrorKind::NotADirectory
                    || error.raw_os_error() == Some(libc::ELOOP) =>
            {
                Ok(true)
            }
            Err(error) => Err(format!("cannot read {uri}: {error}")),
        }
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

    /// Put `bytes` at `uri`: to a file beside the target, renamed onto it.
    pub async fn store(&self, uri: &str, bytes: &[u8]) -> Result<(), String> {
        let target = self.resolve(uri)?;
        let beside = written_beside(uri, &target, bytes).await?;
        if let Err(error) = tokio::fs::rename(&beside, &target).await {
            let _ = tokio::fs::remove_file(&beside).await;
            return Err(format!("cannot write {uri}: {error}"));
        }
        Ok(())
    }

    /// Put `bytes`, whose checksum is `checksum`, at `uri` where nothing is.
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
                return match self.holds_other_than(uri, checksum).await {
                    Ok(true) => Ok(Stored::Barred),
                    _ => Err(why),
                };
            }
        };
        // A link takes a name only where nothing has it. A rename would replace.
        let named = tokio::fs::hard_link(&beside, &target).await;
        let _ = tokio::fs::remove_file(&beside).await;
        match named {
            Ok(()) => Ok(Stored::New),
            // Something has it, whatever a look says: only its bytes tell what.
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                match self.checksum_at(uri).await {
                    Ok(there) if there == checksum => Ok(Stored::There),
                    _ => Ok(Stored::Barred),
                }
            }
            Err(error) => Err(format!("cannot write {uri}: {error}")),
        }
    }

    /// Take out the file [`Content::store_new`] put at `uri`. The caller has
    /// had the working tree's files alone since before it was put there, and
    /// has recorded nothing, so no resource holds it.
    pub async fn take_back(&self, uri: &str) -> Result<(), String> {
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
    /// checksum expected, and is then staged. Answers its checksum.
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
        self.staging.stage(self.place(uri)?.path());
        Ok(checksum)
    }

    pub async fn exists(&self, uri: &str) -> Result<bool, String> {
        Ok(tokio::fs::try_exists(self.resolve(uri)?)
            .await
            .unwrap_or(false))
    }

    /// Unstage the file at `uri`, and delete it unless told to keep it.
    pub async fn remove(&self, uri: &str, keep_file: bool) -> Result<(), String> {
        self.staging
            .remove(self.place(uri)?.path(), keep_file)
            .await
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
pub mod tests;
