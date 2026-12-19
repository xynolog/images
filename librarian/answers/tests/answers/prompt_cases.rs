//! The five prompts, held to Protocol's
//! `specs/src/librarian/prompt-cases.json` to the last character.

use std::collections::BTreeSet;

use serde_json::json;
use xynolog::protocol_data::{
    LibrarianPromptCasesCasesItem as Case, LibrarianPromptCasesText as Text,
    LibrarianPromptCasesTextItem as Piece, librarian_prompt_cases,
};
use xynolog::types::Motivation;
use xynolog_librarian_answers::prompts::{
    AnnotationSummary, Candidate, Prompt, ReferenceSuggestions, Relationship, ResourceSummary,
    Score,
};
use xynolog_librarian_answers::replies::{SCORE_ELEMENT, SUGGESTION_ELEMENT};

use crate::table::{Verdicts, count, differs, holds, protocol, wire};

/// A text of the table, its pieces written out.
fn text(stated: &Text) -> String {
    match stated {
        Text::String(whole) => whole.clone(),
        Text::Array(pieces) => pieces
            .iter()
            .map(|piece| match piece {
                Piece::String(piece) => piece.clone(),
                Piece::Object(piece) => piece.repeat.repeat(count(piece.times)),
            })
            .collect(),
    }
}

fn names(stated: &[String]) -> Vec<&str> {
    stated.iter().map(String::as_str).collect()
}

/// What a case is called, its prompt and why it is a case; the prompt made
/// of what it states; and the prompt it states.
fn ran(case: &Case) -> (String, Prompt, Prompt) {
    let stated = |shown: &Text, max_tokens: i64, temperature: f64| Prompt {
        text: text(shown),
        max_tokens: u64::try_from(max_tokens).expect("a limit counts from 0"),
        temperature,
    };
    match case {
        Case::Score(case) => {
            let from = &case.from;
            let candidates: Vec<Candidate<'_>> = from
                .candidates
                .iter()
                .map(|candidate| Candidate {
                    id: &candidate.id,
                    name: &candidate.name,
                    entity_types: &candidate.entity_types,
                })
                .collect();
            let motivation: Motivation = serde_json::from_value(wire(&from.motivation))
                .expect("a case's motivation is one of the wire's");
            let made = Score {
                selected: from.selected.as_deref(),
                hint: from.hint.as_deref(),
                motivation,
                source: &from.source,
                body: from.body.as_deref(),
                entity_types: &from.entity_types,
                connected: &names(&from.connected),
                relationship: from.relationship.as_deref(),
                candidates: &candidates,
            }
            .prompt();
            (
                format!("score: {}", case.why),
                made,
                stated(&case.text, case.max_tokens, case.temperature),
            )
        }
        Case::Relationship(case) => {
            let from = &case.from;
            let made = Relationship {
                passage: &from.passage,
                connected: &names(&from.connected),
                cited_by: &names(&from.cited_by),
                sibling_entity_types: &from.sibling_entity_types,
                entity_types: &from.entity_types,
            }
            .prompt();
            (
                format!("relationship: {}", case.why),
                made,
                stated(&case.text, case.max_tokens, case.temperature),
            )
        }
        Case::ResourceSummary(case) => {
            let made = ResourceSummary {
                name: &case.from.name,
                content: &text(&case.from.content),
                entity_types: &case.from.entity_types,
            }
            .prompt();
            (
                format!("resource-summary: {}", case.why),
                made,
                stated(&case.text, case.max_tokens, case.temperature),
            )
        }
        Case::ReferenceSuggestions(case) => {
            let made = ReferenceSuggestions {
                title: &case.from.title,
                entity_type: case.from.entity_type.as_deref(),
                stub: case.from.stub.as_ref().map(text).as_deref(),
            }
            .prompt();
            (
                format!("reference-suggestions: {}", case.why),
                made,
                stated(&case.text, case.max_tokens, case.temperature),
            )
        }
        Case::AnnotationSummary(case) => {
            let made = AnnotationSummary {
                resource: &case.from.resource,
                before: &text(&case.from.before),
                selected: &case.from.selected,
                after: &text(&case.from.after),
                entity_types: &case.from.entity_types,
            }
            .prompt();
            (
                format!("annotation-summary: {}", case.why),
                made,
                stated(&case.text, case.max_tokens, case.temperature),
            )
        }
    }
}

#[test]
fn a_prompt_is_the_text_the_table_gives_with_its_token_limit_and_its_temperature() {
    let table = librarian_prompt_cases(&protocol()).expect("the table is read as its type");
    let mut called = Vec::new();
    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let (name, made, stated) = ran(case);
        let mut wrong = Vec::new();
        differs(&mut wrong, "prompt", &made, &stated);
        verdicts.note(&name, wrong);
        called.push(name);
    }
    holds(42, &names(&called));
    let prompts: BTreeSet<&str> = called
        .iter()
        .filter_map(|name| Some(name.split_once(": ")?.0))
        .collect();
    assert_eq!(prompts.len(), 5, "a prompt of the five has no case");
    verdicts.given();
}

#[test]
fn an_element_is_asked_for_with_the_members_that_are_read_of_it() {
    assert_eq!(SCORE_ELEMENT["required"], json!(["candidate", "score"]));
    assert_eq!(SUGGESTION_ELEMENT["required"], json!(["suggestion"]));
}

#[test]
fn a_cut_counts_code_points_and_splits_no_character() {
    let face = "😀";
    let summary = ResourceSummary {
        name: "Faces",
        content: &face.repeat(2001),
        entity_types: &[],
    };
    assert!(
        summary
            .prompt()
            .text
            .contains(&format!("\n{}...\n", face.repeat(2000)))
    );

    let suggestions = ReferenceSuggestions {
        title: "Faces",
        entity_type: None,
        stub: Some(&face.repeat(501)),
    };
    let stub = format!("\"{}\"", face.repeat(500));
    assert!(suggestions.prompt().text.contains(&stub));

    let near = AnnotationSummary {
        resource: "Faces",
        before: &format!("a{}", face.repeat(200)),
        selected: "here",
        after: &format!("{}a", face.repeat(200)),
        entity_types: &[],
    };
    let text = near.prompt().text;
    assert!(text.contains(&format!("Context before: \"{}\"", face.repeat(200))));
    assert!(text.contains(&format!("Context after: \"{}\"", face.repeat(200))));
}
