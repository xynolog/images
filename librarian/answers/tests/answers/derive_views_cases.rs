//! The lists read off a knowledge graph, held to Protocol's
//! `specs/src/librarian/derive-views-cases.json`.
//!
//! The reading is the SDK's, which a reference search asks and a gather
//! will: there is no second one here. The SDK's own tests run the table, and
//! it is run here on the SDK this workspace pins.

use xynolog::knowledge_graph_views::derive_views;
use xynolog::protocol_data::librarian_derive_views_cases;
use xynolog::types::AnnotationId;

use crate::doubles::id;
use crate::table::{Verdicts, differs, holds, protocol, read, wire};

#[test]
fn a_graph_is_read_into_the_lists_the_table_states() {
    let table = librarian_derive_views_cases(&protocol()).expect("the table is read as its type");
    let whys: Vec<&str> = table.cases.iter().map(|case| case.why.as_str()).collect();
    holds(24, &whys);

    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let focal = case.annotation.as_ref().map(|annotation| {
            AnnotationId::new(annotation.as_str()).expect("a case names an annotation")
        });
        let mut wrong = Vec::new();
        match derive_views(&read(&case.graph), &id(&case.resource), focal.as_ref()) {
            Ok(views) => differs(&mut wrong, "views", &wire(&views), &wire(&case.views)),
            Err(invalid) => wrong.push(invalid.to_string()),
        }
        verdicts.note(&case.why, wrong);
    }
    verdicts.given();
}
