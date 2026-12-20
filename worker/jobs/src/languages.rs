//! What a model is told a language is called. A job names a language by its
//! tag, and a prompt says it by its English name, which the SDK's
//! [`LOCALES`] states of each language Xynolog supports.

use xynolog::locales::LOCALES;

/// The language a model writes in where it is told nothing.
pub(crate) const ENGLISH: &str = "en";

/// What a prompt calls the language `tag` names: its English name, or the
/// tag itself where the registry has no such language.
///
/// A code is found in whatever case it is written. Only a code is looked
/// for: a tag that says more (`de-CH`) is no code of the registry, and is
/// said as it is.
pub fn language_name(tag: &str) -> &str {
    let code = tag.to_lowercase();
    LOCALES
        .iter()
        .find(|locale| locale.code == code)
        .map_or(tag, |locale| locale.english_name)
}
