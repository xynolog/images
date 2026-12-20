//! What a model is told each language is called, held to the registry's own
//! file (Protocol's `specs/src/locales/registry.json`).

use std::path::Path;

use xynolog::protocol_data::locales_registry;
use xynolog_worker_jobs::languages::language_name;

#[test]
fn a_language_is_said_by_its_english_name_in_whatever_case_its_code_is_written() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let registry = locales_registry(&protocol).expect("the registry is read as its type");
    assert!(registry.locales.len() >= 29);
    for locale in &registry.locales {
        assert_eq!(language_name(&locale.code), locale.english_name);
        assert_eq!(
            language_name(&locale.code.to_uppercase()),
            locale.english_name
        );
    }
}

#[test]
fn a_tag_the_registry_lacks_is_said_as_it_is() {
    for tag in ["tlh", "pt-BR", "de-CH", "EN-us", ""] {
        assert_eq!(language_name(tag), tag);
    }
}
