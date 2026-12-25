//! What an upload's files were made with, as it says: read, recorded, answered,
//! and held to when the upload is sent again.

use super::{DRAWING, Kb, PERSON, PICTURE, PLACE, STROKES, by_hand, sent, upload};
use crate::archivist::representations;
use crate::surface::{added, keyed_id, recorded};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};

/// The JSON an answer holds.
async fn body_of(answer: Response) -> Value {
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
    serde_json::from_slice(&body.expect("the body is read")).expect("the body is JSON")
}

/// Two instruments are one whatever order their settings are in, and a number
/// is its value. The things used are in the order they are said in. A copy's is held to as a new resource's is.
#[test]
fn an_upload_sent_again_says_it_was_made_with_the_same() {
    let said = r#"[{"name":"A pencil","settings":{"hardness":2,"wear":0}}]"#;
    let otherwise = r#"[{"settings":{"wear":0.0,"hardness":2.0},"name":"A pencil"}]"#;
    let another = r#"[{"name":"A pencil","settings":{"hardness":2,"wear":1}}]"#;
    let two = r#"[{"name":"A pencil"},{"name":"A pen"}]"#;
    let swapped = r#"[{"name":"A pen"},{"name":"A pencil"}]"#;
    let reused = StatusCode::UNPROCESSABLE_ENTITY;
    for (first, again, status) in [
        (Some(said), Some(said), StatusCode::OK),
        (Some(said), Some(otherwise), StatusCode::OK),
        (Some(said), Some(another), reused),
        (Some(two), Some(swapped), reused),
        (Some(said), None, reused),
        (None, Some(said), reused),
    ] {
        for copies in [false, true] {
            by_hand(async {
                let kb = Kb::new();
                let source = kb.resource("file://a.png", PICTURE).await;
                let token = kb.token(&source).await;
                let made_with = |instrument: Option<&str>| {
                    let mut fields = vec![("storageUri", "file://b.png"), ("format", "image/png")];
                    if copies {
                        fields.push(("cloneToken", token.as_str()));
                    }
                    if let Some(instrument) = instrument {
                        fields.push(("instrument", instrument));
                    }
                    upload("b", &fields, PICTURE, &[])
                };
                let what = format!("a copy: {copies}, {first:?}, then {again:?}");
                let answer = recorded(&kb.archivist, made_with(first)).await;
                assert_eq!(answer.status(), StatusCode::OK, "{what}");
                let resource = keyed_id(PERSON, "b");
                let events = || kb.archivist.events(&resource).expect("its events are read");
                let before = events();
                let answer = recorded(&kb.archivist, made_with(again)).await;
                assert_eq!(answer.status(), status, "{what}");
                assert_eq!(events(), before, "{what}");
            });
        }
    }
}

/// The event that adds a file says it, and the file's representation in the
/// payload does not. The one who added it is answered as a reader is: with the
/// representation the view shows. A file whose bytes are held already keeps what
/// was first said of it.
#[test]
fn an_added_file_is_recorded_and_answered_with_what_it_was_made_with() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource("file://a.png", PICTURE).await;
        let first = json!([{ "name": "A pencil", "settings": { "hardness": 2 } }]);
        for said in [first.clone(), json!([{ "name": "A pen" }])] {
            let said = said.to_string();
            let fields = [
                ("storageUri", PLACE),
                ("format", DRAWING),
                ("rel", "source"),
                ("instrument", &said),
            ];
            let addition = sent("an addition", &fields, &[("file", STROKES)]);
            let answer = added(&kb.archivist, &resource, addition).await;
            assert_eq!(answer.status(), StatusCode::OK, "{said}");
            let body = body_of(answer).await;
            let answered = &body["representation"];
            assert_eq!(answered.get("instrument"), Some(&first), "{said}");

            let view = kb.archivist.held_view(&resource).expect("the view is read");
            let view = view.expect("the resource has a view");
            let shown = representations(&view).last().map(|shown| json!(shown));
            assert_eq!(shown.as_ref(), Some(answered), "{said}");

            let events = kb.archivist.events(&resource);
            let events = events.expect("its events are read");
            assert_eq!(events.len(), 2, "{said}");
            assert_eq!(events[1].get("instrument"), Some(&first), "{said}");
            let recorded = &events[1]["payload"]["representation"];
            assert_eq!(recorded.get("instrument"), None, "{said}");
        }
    });
}

/// Each file of an upload has its own, and one of which nothing is said has
/// none: the upload's is its resource's and its display's.
#[test]
fn each_file_of_an_upload_was_made_with_its_own() {
    by_hand(async {
        let kb = Kb::new();
        let pencil = json!([{ "name": "A pencil" }]);
        let pen = json!([{ "name": "A pen" }]);
        let (drawn, inked) = (pencil.to_string(), pen.to_string());
        let further = json!([
            { "storageUri": PLACE, "format": DRAWING, "rel": "source", "instrument": inked },
            { "storageUri": "file://a.small.png", "format": "image/png", "rel": "thumbnail" },
        ]);
        let further = further.to_string();
        let fields = [
            ("name", "A sketch"),
            ("storageUri", "file://a.png"),
            ("format", "image/png"),
            ("instrument", &drawn),
            ("representationFields", &further),
        ];
        let small: &[u8] = b"a sketch, as a small picture";
        let files = [
            ("file", PICTURE),
            ("representation", STROKES),
            ("representation", small),
        ];
        let answer = recorded(&kb.archivist, sent("a", &fields, &files)).await;
        assert_eq!(answer.status(), StatusCode::OK);

        let resource = keyed_id(PERSON, "a");
        let each = [Some(&pencil), Some(&pen), None];
        let events = kb.archivist.events(&resource);
        let events = events.expect("its events are read");
        let recorded: Vec<Option<&Value>> =
            events.iter().map(|event| event.get("instrument")).collect();
        assert_eq!(recorded, each);
        let view = kb.archivist.held_view(&resource).expect("the view is read");
        let view = view.expect("the resource has a view");
        assert_eq!(view["resource"].get("instrument"), Some(&pencil));
        let shown: Vec<Option<&Value>> = representations(&view)
            .map(|shown| shown.get("instrument"))
            .collect();
        assert_eq!(shown, each);
    });
}

#[test]
fn a_file_made_with_what_is_no_instrument_is_refused_and_leaves_nothing() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource("file://a.png", PICTURE).await;
        let events = || kb.archivist.events(&resource).expect("its events are read");
        let before = events();
        for said in ["", "a pencil", "[]", r#"[{"provider":"a-shop"}]"#] {
            let drawing = [
                ("storageUri", PLACE),
                ("format", DRAWING),
                ("rel", "source"),
                ("instrument", said),
            ];
            let addition = sent("an addition", &drawing, &[("file", STROKES)]);
            let addition = added(&kb.archivist, &resource, addition).await;
            let further = json!([
                { "storageUri": PLACE, "format": DRAWING, "rel": "source", "instrument": said },
            ]);
            let further = further.to_string();
            let picture = [("storageUri", "file://b.png"), ("format", "image/png")];
            let beside = [
                &[("name", "B"), ("representationFields", further.as_str())],
                &picture[..],
            ]
            .concat();
            let files = [("file", PICTURE), ("representation", STROKES)];
            let beside = recorded(&kb.archivist, sent("b", &beside, &files)).await;
            let display = [&[("instrument", said)], &picture[..]].concat();
            let display = recorded(&kb.archivist, upload("b", &display, PICTURE, &[])).await;
            for (what, answer) in [
                ("a file added", addition),
                ("a further file", beside),
                ("a display", display),
            ] {
                assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{what}: {said}");
                let body = body_of(answer).await;
                let error = body["error"].as_str().expect("it says why");
                assert!(error.contains("instrument is not"), "{what}: {error}");
            }
        }
        assert_eq!(events(), before);
        let unmade = kb.archivist.events(&keyed_id(PERSON, "b"));
        assert!(unmade.expect("the log is read").is_empty());
        for uri in [PLACE, "file://b.png"] {
            assert!(!kb.path(uri).exists(), "{uri}");
        }
    });
}
