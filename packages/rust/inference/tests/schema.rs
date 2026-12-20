//! An element schema rewritten for a provider, and the provider's answer read
//! back: every case of `schema-cases.json` (`test_schema.py`).
//!
//! The table is the statement of what the rewriting does. Each case is a
//! schema and a dialect, with either the schema a provider is then sent, an
//! answer and what is read of it, or the words the schema is refused in.
//!
//! What is sent is compared as it is written: the order of a schema's
//! properties is the order a provider held to it writes them in, and two
//! `Value`s in another order are equal.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use xynolog::protocol_data::worker_answer_formats;
use xynolog::service_texts::worker_messages_errors_unreadable;
use xynolog::types::Motivation;
use xynolog_inference::schema::{Dialect, WRAPPER, array_schema};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Table {
    #[serde(rename = "about")]
    _about: String,
    wrapper: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Case {
    name: String,
    dialect: Named,
    schema: Map<String, Value>,
    /// The detection whose element the schema is.
    format: Option<String>,
    refused: Option<String>,
    sent: Option<Value>,
    answer: Option<Value>,
    answer_text: Option<String>,
    stop_reason: Option<String>,
    items: Option<Vec<Value>>,
    failure: Option<String>,
}

/// A dialect by its name in the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Named {
    AsWritten,
    AsWrittenPlainEnums,
    ObjectRootAllRequired,
}

impl Named {
    const EACH: [Named; 3] = [
        Named::AsWritten,
        Named::AsWrittenPlainEnums,
        Named::ObjectRootAllRequired,
    ];

    fn dialect(self) -> Dialect {
        match self {
            Named::AsWritten => Dialect::AsWritten,
            Named::AsWrittenPlainEnums => Dialect::AsWrittenPlainEnums,
            Named::ObjectRootAllRequired => Dialect::ObjectRootAllRequired,
        }
    }
}

/// How a case ends.
enum Ends<'a> {
    /// Its schema is refused, in these words.
    Refused(&'a str),
    /// Its schema is sent as this, and an answer is read.
    Answered {
        sent: &'a Value,
        answer: String,
        stop_reason: &'a str,
        read: Result<&'a [Value], &'a str>,
    },
}

impl Case {
    /// How the case ends, where it states one end and all of it.
    fn ends(&self) -> Ends<'_> {
        let name = &self.name;
        if let Some(refused) = &self.refused {
            let beside = self.sent.is_some()
                || self.answer.is_some()
                || self.answer_text.is_some()
                || self.stop_reason.is_some()
                || self.items.is_some()
                || self.failure.is_some();
            assert!(!beside, "{name}: it is refused, and states more");
            return Ends::Refused(refused);
        }
        let answer = match (&self.answer, &self.answer_text) {
            (Some(json), None) => json.to_string(),
            (None, Some(text)) => text.clone(),
            _ => panic!("{name}: it has no one answer"),
        };
        let read = match (&self.items, &self.failure) {
            (Some(items), None) => Ok(items.as_slice()),
            (None, Some(failure)) => Err(failure.as_str()),
            _ => panic!("{name}: it does not say one thing of its answer"),
        };
        Ends::Answered {
            sent: self
                .sent
                .as_ref()
                .unwrap_or_else(|| panic!("{name}: it says nothing of what is sent")),
            answer,
            stop_reason: self
                .stop_reason
                .as_deref()
                .unwrap_or_else(|| panic!("{name}: it has no stop reason")),
            read,
        }
    }
}

fn table() -> Table {
    serde_json::from_str(include_str!("schema-cases.json")).expect("the table is read as its type")
}

#[test]
fn the_table_is_made_of_cases_this_file_runs() {
    let table = table();
    assert_eq!(table.wrapper, WRAPPER);
    let names: BTreeSet<&str> = table.cases.iter().map(|case| case.name.as_str()).collect();
    assert_eq!(names.len(), table.cases.len(), "two cases have one name");

    for named in Named::EACH {
        let mut kinds = BTreeSet::new();
        for case in table.cases.iter().filter(|case| case.dialect == named) {
            kinds.insert(match case.ends() {
                Ends::Refused(_) => "refused",
                Ends::Answered { read: Ok(_), .. } => "read",
                Ends::Answered { read: Err(_), .. } => "not read",
            });
        }
        assert_eq!(
            kinds,
            BTreeSet::from(["refused", "read", "not read"]),
            "{named:?} has a case of each kind"
        );
    }
}

#[test]
fn a_schema_is_rewritten_as_the_table_says_and_its_answer_is_read_back() {
    for case in table().cases {
        let Ends::Answered {
            sent,
            answer,
            stop_reason,
            read,
        } = case.ends()
        else {
            continue;
        };
        let name = &case.name;
        let array = array_schema(&case.schema, case.dialect.dialect())
            .unwrap_or_else(|refused| panic!("{name}: {refused}"));
        assert_eq!(array.sent().to_string(), sent.to_string(), "{name}");

        match (array.read(&answer, stop_reason), read) {
            (Ok(items), Ok(expected)) => assert_eq!(
                json!(items).to_string(),
                json!(expected).to_string(),
                "{name}"
            ),
            (Err(unread), Err(detail)) => {
                assert_eq!(
                    unread.to_string(),
                    worker_messages_errors_unreadable(detail, stop_reason),
                    "{name}"
                );
                assert_eq!(unread.stop_reason, stop_reason, "{name}");
            }
            (got, expected) => panic!("{name}: {got:?}, and not {expected:?}"),
        }
    }
}

#[test]
fn a_schema_that_is_not_rewritten_is_refused_in_the_tables_words() {
    for case in table().cases {
        if let Ends::Refused(words) = case.ends() {
            let refused = array_schema(&case.schema, case.dialect.dialect()).expect_err(&case.name);
            assert_eq!(refused.to_string(), words, "{}", case.name);
        }
    }
}

#[test]
fn what_is_refused_as_written_is_refused_in_the_same_words_in_every_dialect() {
    // Which schemas are taken does not depend on the provider, but for two things one dialect refuses and another
    // takes: an optional property that takes null of its own, and a `const` or an `enum` of more than text and
    // numbers. The table says each in a case of its dialect.
    let mut held = 0;
    for case in table().cases {
        let (Named::AsWritten, Ends::Refused(words)) = (case.dialect, case.ends()) else {
            continue;
        };
        for named in Named::EACH {
            let refused = array_schema(&case.schema, named.dialect()).expect_err(&case.name);
            assert_eq!(refused.to_string(), words, "{}, {named:?}", case.name);
        }
        held += 1;
    }
    assert!(held > 20, "only {held} cases are refused as written");
}

#[test]
fn a_provider_of_plain_enums_is_sent_what_is_sent_as_written_or_nothing() {
    let mut refused = Vec::new();
    let mut held = 0;
    for case in table().cases {
        let (Named::AsWritten, Ends::Answered { sent, .. }) = (case.dialect, case.ends()) else {
            continue;
        };
        match array_schema(&case.schema, Dialect::AsWrittenPlainEnums) {
            Ok(array) => assert_eq!(array.sent().to_string(), sent.to_string(), "{}", case.name),
            Err(_) => refused.push(case.name),
        }
        held += 1;
    }
    assert!(held > 10, "only {held} cases are taken as written");
    assert_eq!(
        refused,
        ["as written, a `const` and an `enum` of any scalar are sent as they are"]
    );
}

#[test]
fn the_formats_of_the_table_are_the_ones_protocol_asks_a_detection_to_answer_in() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let formats: BTreeMap<String, Value> = worker_answer_formats(&protocol)
        .expect("the answer formats")
        .formats
        .into_iter()
        // The table also states what a count of mentions is answered in, which no motivation names.
        .filter(|format| serde_json::from_value::<Motivation>(json!(format.name)).is_ok())
        .map(|format| (format.name, format.element))
        .collect();
    assert!(!formats.is_empty(), "Protocol states no format");

    for named in Named::EACH {
        let of_it: BTreeMap<String, Case> = table()
            .cases
            .into_iter()
            .filter(|case| case.dialect == named)
            .filter_map(|case| Some((case.format.clone()?, case)))
            .collect();
        assert!(
            of_it.keys().eq(formats.keys()),
            "{named:?}: {:?}",
            of_it.keys()
        );
        for (format, case) in of_it {
            let element = &formats[&format];
            assert_eq!(
                json!(case.schema).to_string(),
                element.to_string(),
                "{}",
                case.name
            );
            if let (Named::AsWritten | Named::AsWrittenPlainEnums, Ends::Answered { sent, .. }) =
                (named, case.ends())
            {
                assert_eq!(
                    sent.to_string(),
                    json!({"type": "array", "items": element}).to_string(),
                    "{}",
                    case.name
                );
            }
        }
    }
}
