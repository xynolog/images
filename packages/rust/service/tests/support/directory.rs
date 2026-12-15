//! A directory of a test's own, for its cursors.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A directory of the test's own.
pub fn directory() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "xynolog-service-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).expect("a temporary directory");
    directory
}
