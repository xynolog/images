//! The reader's stamp: which PDFium this process is linked against, and
//! which binding of it, read from what is installed when a reader is made.
//!
//! PDFium has no call that answers its version. The library is unpacked whole
//! from bblanchon/pdfium-binaries' archive, as smelter/pdfium/pdfium.json
//! pins it: `lib/libpdfium.so`, and a `VERSION` file in the directory above
//! `lib` that names the Chromium version the build is of, in one `KEY=number`
//! line each for MAJOR, MINOR, BUILD and PATCH. The library is found where
//! this process mapped it, in /proc/self/maps, by the path the kernel gives
//! the file, which is where the file is and not a link to it; and its
//! archive's `VERSION` is read beside it. So the stamp names the library that
//! is loaded, whatever else is installed.
//!
//! The binding is pdfium-render, at the version the workspace's Cargo.lock
//! locks, which tests/pin.rs holds `BINDING` to.

use crate::Unmade;
use std::path::{Path, PathBuf};

/// pdfium-render, at the version Cargo.lock locks.
const BINDING: &str = "pdfium-render-0.9.7";

/// The file name of the library, as the archive has it and as the binary is
/// linked against it.
const LIBRARY: &str = "libpdfium.so";

/// The keys of an archive's `VERSION`, in the order a version is written.
const VERSION_KEYS: [&str; 4] = ["MAJOR", "MINOR", "BUILD", "PATCH"];

/// `pdfium-<MAJOR.MINOR.BUILD.PATCH>+pdfium-render-<version>`.
pub(crate) fn installed() -> Result<String, Unmade> {
    let file = root()?.join("VERSION");
    let text = std::fs::read_to_string(&file)
        .map_err(|error| Unmade(format!("{} does not read: {error}", file.display())))?;
    let version = version(&text).map_err(|why| Unmade(format!("{} {why}", file.display())))?;
    Ok(format!("pdfium-{version}+{BINDING}"))
}

/// The directory the PDFium this process is linked against was unpacked into:
/// the one above the `lib` directory its library is in.
pub(crate) fn root() -> Result<PathBuf, Unmade> {
    let maps = std::fs::read_to_string("/proc/self/maps")
        .map_err(|error| Unmade(format!("/proc/self/maps does not read: {error}")))?;
    let library = maps
        .lines()
        .filter_map(|line| line.find('/').map(|at| Path::new(&line[at..])))
        .find(|path| path.file_name().is_some_and(|name| name == LIBRARY))
        .ok_or_else(|| Unmade(format!("this process has mapped no {LIBRARY}")))?;
    library
        .parent()
        .filter(|lib| lib.file_name().is_some_and(|name| name == "lib"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            Unmade(format!(
                "{} is in no lib directory of an archive unpacked whole",
                library.display()
            ))
        })
}

/// The version an archive's `VERSION` names, as `MAJOR.MINOR.BUILD.PATCH`.
/// Anything else in it fails, saying what.
fn version(text: &str) -> Result<String, String> {
    let mut stated: Vec<(&str, &str)> = Vec::new();
    for line in text.lines() {
        let (key, number) = line
            .split_once('=')
            .ok_or_else(|| format!("has the line {line:?}, which is no KEY=number"))?;
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(format!("gives {key} as {number:?}, which is no number"));
        }
        stated.push((key, number));
    }
    let keys: Vec<&str> = stated.iter().map(|(key, _)| *key).collect();
    if keys != VERSION_KEYS {
        return Err(format!(
            "names {keys:?}, and not {VERSION_KEYS:?}, each once and in that order"
        ));
    }
    Ok(stated
        .iter()
        .map(|(_, number)| *number)
        .collect::<Vec<_>>()
        .join("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_file_is_read_as_its_four_numbers_in_order() {
        assert_eq!(
            version("MAJOR=156\nMINOR=0\nBUILD=8076\nPATCH=0\n"),
            Ok("156.0.8076.0".to_owned())
        );
    }

    #[test]
    fn a_version_file_with_another_key_or_a_key_short_or_a_word_for_a_number_fails() {
        for text in [
            "MAJOR=156\nMINOR=0\nBUILD=8076\n",
            "MAJOR=156\nMINOR=0\nBUILD=8076\nPATCH=0\nCOMMIT=1\n",
            "MINOR=0\nMAJOR=156\nBUILD=8076\nPATCH=0\n",
            "MAJOR=156\nMINOR=0\nBUILD=eight\nPATCH=0\n",
            "MAJOR=156\nMINOR=0\nBUILD 8076\nPATCH=0\n",
            "",
        ] {
            assert!(version(text).is_err(), "{text:?} was read");
        }
    }

    #[test]
    fn the_root_is_where_the_linked_library_s_archive_was_unpacked_and_has_its_version() {
        crate::PdfiumReader::new().expect("the PDFium reader is made");
        let root = root().expect("the library's archive was unpacked whole");
        assert!(
            root.join("lib").join(LIBRARY).is_file(),
            "{}",
            root.display()
        );
        assert!(root.join("VERSION").is_file(), "{}", root.display());
    }
}
