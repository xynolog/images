//! The text around a selection, held to Protocol's
//! `specs/src/librarian/window-cases.json`.

use serde_json::{Value, json};
use xynolog::protocol_data::{
    LibrarianWindowCasesAroundAround as Around, LibrarianWindowCasesCasesItem as Case,
    LibrarianWindowCasesContextContext as Context,
    LibrarianWindowCasesGatheredGathered as Gathered, librarian_window_cases,
};
use xynolog::types::Annotation;
use xynolog_librarian_answers::window::{
    Unplaced, Window, WindowRefused, annotation_context, selection_of, text_around,
};

use crate::table::{Verdicts, differs, holds, protocol, read};

/// An annotation whose target states `target`.
fn annotation_on(target: Value) -> Annotation {
    read(&json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": "ann-1",
        "motivation": "highlighting",
        "target": target,
        "created": "2026-03-30T12:00:00.000Z",
    }))
}

fn selecting(selector: Option<&Value>) -> Annotation {
    annotation_on(match selector {
        Some(selector) => json!({"source": "res-1", "selector": selector}),
        None => json!({"source": "res-1"}),
    })
}

fn window(context: &Context) -> Window {
    Window {
        before: context.before.clone(),
        selected: context.selected.clone(),
        after: context.after.clone(),
    }
}

fn size(stated: i64) -> u64 {
    u64::try_from(stated).expect("a window counts from 0")
}

#[test]
fn the_text_cut_around_an_annotation_is_the_table_s() {
    let table = librarian_window_cases(&protocol()).expect("the table is read as its type");
    let whys: Vec<&str> = table
        .cases
        .iter()
        .map(|case| match case {
            Case::Around(case) => case.why.as_str(),
            Case::Gathered(case) => case.why.as_str(),
        })
        .collect();
    holds(40, &whys);

    let mut verdicts = Verdicts::default();
    for case in &table.cases {
        let mut wrong = Vec::new();
        let why = match case {
            Case::Around(case) => {
                let (text, selector, sides, stated) = match &case.around {
                    Around::Context(cut) => (
                        &cut.text,
                        &cut.selector,
                        &cut.window,
                        Ok(window(&cut.context)),
                    ),
                    Around::Refused(cut) => (&cut.text, &cut.selector, &cut.window, Err(Unplaced)),
                };
                let cut = annotation_context(
                    &selecting(selector.as_ref()),
                    text,
                    size(sides.before),
                    size(sides.after),
                );
                differs(&mut wrong, "around", &cut, &stated);
                &case.why
            }
            Case::Gathered(case) => {
                let (text, selector, around, stated) = match &case.gathered {
                    Gathered::Context(cut) => (
                        &cut.text,
                        &cut.selector,
                        cut.window,
                        Ok(cut.context.as_ref().map(window)),
                    ),
                    Gathered::Refused(cut) => {
                        (&cut.text, &cut.selector, cut.window, Err(WindowRefused))
                    }
                };
                let cut = selection_of(&selecting(selector.as_ref()), text, size(around));
                differs(&mut wrong, "gathered", &cut, &stated);
                &case.why
            }
        };
        verdicts.note(why, wrong);
    }
    verdicts.given();
}

#[test]
fn a_window_out_of_bounds_is_refused_though_nothing_places_the_annotation() {
    let refused = selection_of(&selecting(None), "a text", 99);
    assert_eq!(refused, Err(WindowRefused));
    assert_eq!(
        WindowRefused.to_string(),
        "contextWindow must be between 100 and 5000"
    );
}

#[test]
fn a_target_that_is_a_resource_s_id_places_nothing() {
    let whole = annotation_on(json!("res-1"));
    assert_eq!(selection_of(&whole, "a text", 100), Ok(None));
    assert_eq!(annotation_context(&whole, "a text", 5, 5), Err(Unplaced));
}

#[test]
fn an_offset_past_the_end_of_a_text_is_its_end() {
    let cut = |before: &str, selected: &str, after: &str| Window {
        before: before.to_owned(),
        selected: selected.to_owned(),
        after: after.to_owned(),
    };
    assert_eq!(text_around("abc", 1, 9, 5, 5), cut("a", "bc", ""));
    assert_eq!(text_around("abc", 9, u64::MAX, 2, 5), cut("bc", "", ""));
}

#[test]
fn a_window_counts_code_points_on_each_side_of_a_position() {
    let text = "😀".repeat(150) + "here" + &"é".repeat(150);
    let placed = selecting(Some(
        &json!({"type": "TextPositionSelector", "start": 150, "end": 154}),
    ));
    let stated = Window {
        before: "😀".repeat(100),
        selected: "here".to_owned(),
        after: "é".repeat(100),
    };
    assert_eq!(selection_of(&placed, &text, 100), Ok(Some(stated)));
}
