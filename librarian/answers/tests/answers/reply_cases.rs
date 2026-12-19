//! What is read of a model's structured reply, held to Protocol's
//! `specs/src/librarian/reply-cases.json`, and how one is asked for.

use std::collections::BTreeMap;

use serde_json::json;
use xynolog::protocol_data::{LibrarianReplyCasesCasesItem as Case, librarian_reply_cases};
use xynolog_librarian_answers::prompts::Prompt;
use xynolog_librarian_answers::replies::{
    SCORE_ELEMENT, Unanswered, ask_for_elements, read_scores, read_suggestions,
};

use crate::doubles::{Call, Model};
use crate::table::{Verdicts, count, differs, holds, protocol};

#[test]
fn what_is_read_from_a_reply_is_the_table_s() {
    let table = librarian_reply_cases(&protocol()).expect("the table is read as its type");
    let mut whys = Vec::new();
    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let mut wrong = Vec::new();
        let why = match case {
            Case::Scores(case) => {
                let stated: BTreeMap<usize, f64> = case
                    .scores
                    .iter()
                    .map(|scored| (count(scored.candidate), scored.score))
                    .collect();
                let scores = read_scores(&case.elements, count(case.candidates));
                differs(&mut wrong, "scores", &scores, &stated);
                &case.why
            }
            Case::Suggestions(case) => {
                let suggestions = read_suggestions(&case.elements);
                differs(&mut wrong, "suggestions", &suggestions, &case.suggestions);
                &case.why
            }
        };
        whys.push(why.as_str());
        verdicts.note(why, wrong);
    }
    holds(25, &whys);
    verdicts.given();
}

#[test]
fn white_space_is_what_unicode_calls_white_space_and_nothing_else() {
    // The next line and the ideographic space are white space. The byte order mark and the unit separator are not.
    let said = |text: &str| read_suggestions(&[json!({ "suggestion": text })]);
    assert_eq!(said("\u{85}\u{3000} \t"), None);
    assert_eq!(said("\u{85}read\u{3000}"), Some(vec!["read".to_owned()]));
    assert_eq!(said("\u{feff}"), Some(vec!["\u{feff}".to_owned()]));
    assert_eq!(said("\u{1f}"), Some(vec!["\u{1f}".to_owned()]));
}

fn prompt() -> Prompt {
    Prompt {
        text: "Which?".to_owned(),
        max_tokens: 40,
        temperature: 0.7,
    }
}

#[tokio::test]
async fn elements_are_asked_for_with_the_prompt_s_own_limit_and_temperature_and_the_schema_given() {
    let answered = vec![json!({"candidate": 1, "score": 0.5})];
    let model = Model::of(Some(answered.clone()));

    let elements = ask_for_elements(&model, &prompt(), &SCORE_ELEMENT).await;

    assert_eq!(elements.expect("the model answers"), answered);
    let asked = Call {
        prompt: "Which?".to_owned(),
        max_tokens: 40,
        temperature: 0.7,
        element: Some(SCORE_ELEMENT.clone()),
    };
    assert_eq!(model.asked.all(), [asked]);
}

#[tokio::test]
async fn a_reply_that_is_no_array_is_a_failure_and_is_not_read_as_no_elements() {
    let failed = ask_for_elements(&Model::of(None), &prompt(), &SCORE_ELEMENT).await;
    assert!(matches!(failed, Err(Unanswered::Inference(_))));
}

#[tokio::test]
async fn a_reply_cut_off_at_the_token_limit_is_a_failure_though_what_was_written_is_an_array() {
    let model = Model {
        stop_reason: "max_tokens",
        ..Model::of(Some(vec![json!({"candidate": 1, "score": 0.5})]))
    };

    let failed = ask_for_elements(&model, &prompt(), &SCORE_ELEMENT)
        .await
        .expect_err("the reply was cut off");

    assert_eq!(
        failed.to_string(),
        "the model stopped at its limit of 40 tokens before its reply was whole"
    );
}
