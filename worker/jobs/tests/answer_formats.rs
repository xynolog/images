//! What a detection asks to be answered in: an element Protocol's
//! `specs/src/worker/answer-formats.json` states, and every one it states is
//! asked for.

use std::collections::BTreeMap;
use std::path::Path;

use xynolog::protocol_data::worker_answer_formats;
use xynolog_worker_jobs::answer_formats::AnswerFormat;

#[test]
fn each_call_asks_for_the_element_the_table_states_for_it_and_the_table_states_no_other() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let table = worker_answer_formats(&protocol).expect("the table is read as its type");
    // As text: two objects are equal whatever order their members are in, and a provider has its model write an
    // element's members in the schema's.
    let stated: BTreeMap<String, String> = table
        .formats
        .into_iter()
        .map(|row| (row.name, row.element.to_string()))
        .collect();
    assert!(
        stated.len() >= 6,
        "the table states fewer elements than it did"
    );

    let asked: BTreeMap<String, String> = [
        ("highlighting", AnswerFormat::Highlighting),
        ("commenting", AnswerFormat::Commenting),
        ("assessing", AnswerFormat::Assessing),
        ("linking", AnswerFormat::Linking),
        ("tagging", AnswerFormat::Tagging),
        ("count", AnswerFormat::Count),
    ]
    .into_iter()
    .map(|(name, format)| {
        let element = serde_json::to_string(format.element()).expect("a schema is written as JSON");
        (name.to_owned(), element)
    })
    .collect();
    assert_eq!(asked, stated);
}

#[test]
fn an_object_s_members_are_kept_in_the_order_they_were_written() {
    // Without it every schema's members would be in the alphabet's order, the table's and the crate's alike.
    let written = r#"{"b":0,"a":0}"#;
    let read: serde_json::Value = serde_json::from_str(written).expect("it is JSON");
    assert_eq!(read.to_string(), written);
}
