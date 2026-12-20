//! The values this crate restates from Python's `typst.py`
//! (worker/src/xynolog_worker/generation), held equal to Python's while both
//! stand.
//!
//! No table of Protocol owns them, but for how long a compile may take and
//! what is said of one that took longer: this crate takes those from the SDK,
//! and Python's are held to them. Of the others the Python module that states
//! each is the source. Each is read there as text, and Python is never
//! imported. A value the source no longer states as it is read here fails, so
//! a name Python changes breaks this census and does not pass it.
//!
//! This census is deleted with the Python Worker: from then on the values
//! here are the only ones.

use super::{CLOSED_PROXY, LABEL, PINNED_CREATION_TIMESTAMP};
use std::path::Path;
use xynolog::service_texts::worker_messages_said_compile_timed_out;
use xynolog::timing::PDF_COMPILE_TIMEOUT;

/// What `typst.py` assigns to `name`, as it is written: the text after
/// `name: Final = `, on the one line that begins so.
fn stated(name: &str) -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../src/xynolog_worker/generation/typst.py");
    let source = std::fs::read_to_string(&path)
        .unwrap_or_else(|failure| panic!("{} is not read: {failure}", path.display()));
    let assigned = format!("{name}: Final = ");
    let lines: Vec<&str> = source
        .lines()
        .filter_map(|line| line.strip_prefix(&assigned))
        .collect();
    let [value] = lines[..] else {
        panic!(
            "typst.py assigns `{name}` {} times, where the census reads it once: has Python renamed it?",
            lines.len()
        );
    };
    value.to_owned()
}

#[test]
fn each_value_restated_from_python_is_the_value_python_states() {
    assert_eq!(
        stated("PINNED_CREATION_TIMESTAMP").replace('_', ""),
        PINNED_CREATION_TIMESTAMP.to_string()
    );
    assert_eq!(stated("_LABEL"), format!("\"{LABEL}\""));
    assert_eq!(
        stated("COMPILE_TIMEOUT_SECONDS"),
        PDF_COMPILE_TIMEOUT.as_secs().to_string()
    );
    assert_eq!(
        stated("_TIMED_OUT"),
        format!(
            "\"{}\"",
            worker_messages_said_compile_timed_out("{seconds}")
        )
    );
    assert_eq!(stated("_CLOSED_PROXY"), format!("\"{CLOSED_PROXY}\""));
}
