//! A model catalogue that lists one model of each provider's, by a name no
//! other provider's has, and knows only its limits.

use std::path::{Path, PathBuf};

use xynolog::types::InferenceProvider;

/// The path of its file.
pub fn catalogue() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/catalogue.json")
}

/// The model it lists of `provider`'s.
pub fn listed(provider: InferenceProvider) -> String {
    format!("m-of-{}", provider.as_str())
}
