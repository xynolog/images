//! Putting on the disk what has been written, by the system's own flush call
//! and nothing else.

use serde_json::json;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::Once;
use xynolog::service_tables::archivist_messages;
use xynolog::service_texts::archivist_messages_logged_directory_not_flushed_fields_directory;

/// Flush the bytes of the file at `path`.
pub fn flush_file(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_data()
}

/// Flush the directory at `path`: the names in it. Storage that says it cannot
/// flush a directory refuses nothing, and the first such directory that the
/// process meets is logged.
pub fn flush_directory(path: &Path) -> io::Result<()> {
    match File::open(path)?.sync_all() {
        Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {
            static LOGGED: Once = Once::new();
            LOGGED.call_once(|| log_not_flushed(path));
            Ok(())
        }
        flushed => flushed,
    }
}

fn log_not_flushed(directory: &Path) {
    let row = archivist_messages()
        .expect("the SDK embeds the Archivist's messages, and they read as their type")
        .logged
        .into_iter()
        .find(|row| row.name == "directory-not-flushed")
        .expect("the Archivist's messages have this one");
    let directory = archivist_messages_logged_directory_not_flushed_fields_directory(
        &directory.display().to_string(),
    );
    xynolog_logging::log(
        row.level,
        &row.message,
        json!({ "component": "archivist", "directory": directory }),
    );
}

/// Flush the name of what is at `path`, and those of the directories on the
/// way to it from `root`.
pub fn flush_name(root: &Path, path: &Path) -> io::Result<()> {
    for directory in path.ancestors().skip(1) {
        flush_directory(directory)?;
        if directory == root {
            break;
        }
    }
    Ok(())
}
