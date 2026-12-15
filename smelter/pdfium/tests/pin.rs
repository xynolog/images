//! The PDFium this process is linked against is the build
//! smelter/pdfium/pdfium.json pins, and the reader's stamp names it, and the
//! pdfium-render the workspace's Cargo.lock locks.

use std::path::Path;
use xynolog_smelter_extraction::pdf_reader::PdfReader;
use xynolog_smelter_pdfium::PdfiumReader;

/// The build smelter/pdfium/pdfium.json pins.
fn pinned_build() -> u64 {
    let pin: serde_json::Value =
        serde_json::from_str(include_str!("../pdfium.json")).expect("pdfium.json is JSON");
    pin["build"].as_u64().expect("pdfium.json pins a build")
}

/// The version of a package the workspace's Cargo.lock locks: the one, or
/// failing.
fn locked(package: &str) -> String {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/rust/Cargo.lock");
    let text = std::fs::read_to_string(&lock)
        .unwrap_or_else(|error| panic!("{} reads: {error}", lock.display()));
    let named = format!("name = \"{package}\"\n");
    let versions: Vec<&str> = text
        .split("[[package]]\n")
        .filter_map(|entry| entry.strip_prefix(&named))
        .filter_map(|rest| rest.lines().next())
        .filter_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .collect();
    let [version] = versions.as_slice() else {
        panic!("Cargo.lock locks {package} at {versions:?}, and not at one version");
    };
    (*version).to_owned()
}

#[test]
fn the_stamp_is_the_pinned_pdfium_s_version_and_the_locked_pdfium_render_s() {
    let reader = PdfiumReader::new().expect("the PDFium reader is made");
    let stamp = reader.stamp();
    let (pdfium, binding) = stamp
        .split_once('+')
        .unwrap_or_else(|| panic!("the stamp {stamp:?} names no binding"));
    let version: Vec<&str> = pdfium
        .strip_prefix("pdfium-")
        .unwrap_or_else(|| panic!("the stamp {stamp:?} does not begin with pdfium-"))
        .split('.')
        .collect();
    let [_, _, build, _] = version.as_slice() else {
        panic!("the stamp {stamp:?} names no MAJOR.MINOR.BUILD.PATCH");
    };
    assert_eq!(*build, pinned_build().to_string(), "the stamp {stamp:?}");
    assert_eq!(
        binding,
        format!("pdfium-render-{}", locked("pdfium-render")),
        "the stamp {stamp:?}"
    );
}
