//! What a file is said to be is what a read of it answers as its `Content-Type`.

use super::{DRAWING, Kb, PERSON, PICTURE, PLACE, STROKES, by_hand, object, sent, upload};
use crate::archivist::locked;
use crate::bus;
use crate::surface::{added, content_of, keyed_id, recorded};
use axum::http::{HeaderMap, StatusCode, header};
use serde_json::json;
use xynolog::bus::operation;
use xynolog::channels::{Channel, YieldCloneCreate, YieldClonePersist, YieldCreate};

/// Of a media type that Xynolog knows, with what no header carries after it.
const UNSENDABLE: [&str; 3] = [
    "image/png\n",
    "image/png; title=\"a\rb\"",
    "image/png; title=\u{7f}",
];

/// What each names is refused before anything is stored or recorded for it.
#[test]
fn a_file_said_to_be_what_no_header_carries_is_not_taken() {
    for format in UNSENDABLE {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource("file://a.png", PICTURE).await;
            let before = kb.archivist.streams().expect("the streams are listed");
            let events = || kb.archivist.events(&resource).expect("its events are read");

            let shown = [("storageUri", "file://b.png"), ("format", format)];
            let further =
                json!([{ "format": format, "rel": "source", "storageUri": PLACE }]).to_string();
            let brings = [
                ("name", "b"),
                ("storageUri", "file://b.png"),
                ("format", "image/png"),
                ("representationFields", &further),
            ];
            for upload in [
                upload("b", &shown, PICTURE, &[]),
                sent(
                    "b",
                    &brings,
                    &[("file", PICTURE), ("representation", STROKES)],
                ),
            ] {
                let answer = recorded(&kb.archivist, upload).await;
                assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{format:?}");
            }
            let fields = [("storageUri", PLACE), ("format", format), ("rel", "source")];
            let addition = sent("an addition", &fields, &[("file", STROKES)]);
            let answer = added(&kb.archivist, &resource, addition).await;
            assert_eq!(answer.status(), StatusCode::BAD_REQUEST, "{format:?}");

            for uri in ["file://b.png", PLACE] {
                assert!(!kb.path(uri).exists(), "{format:?}: {uri}");
            }
            assert_eq!(events().len(), 1, "{format:?}");
            let after = kb.archivist.streams().expect("the streams are listed");
            assert_eq!(after, before, "{format:?}");
        });
    }
}

/// A command names a file that is in the working tree already.
#[test]
fn a_command_that_says_a_file_is_what_no_header_carries_records_nothing() {
    for format in UNSENDABLE {
        by_hand(async {
            let kb = Kb::new();
            let resource = kb.resource("file://a.png", PICTURE).await;
            let token = kb.token(&resource).await;
            std::fs::write(kb.path("file://b.png"), PICTURE).expect("the file is written");
            let before = kb.archivist.streams().expect("the streams are listed");
            let command = object(json!({
                "_userId": PERSON,
                "name": "b",
                "storageUri": "file://b.png",
                "format": format,
                "parentResourceId": resource,
                "entityTypes": [],
                "token": token,
            }));
            for channel in [
                YieldCreate::NAME,
                YieldClonePersist::NAME,
                YieldCloneCreate::NAME,
            ] {
                let reply = bus::handle(&kb.archivist, channel, &command).await;
                let reply = reply.expect("the command is answered");
                let failure = operation(channel).expect("it is an operation").failure;
                assert_eq!(reply.channel, failure, "{channel}, {format:?}");
            }
            let after = kb.archivist.streams().expect("the streams are listed");
            assert_eq!(after, before, "{format:?}");
            let tokens = locked(&kb.archivist.tokens);
            assert!(
                tokens.contains_key(&token),
                "{format:?}: its token is spent"
            );
        });
    }
}

/// A tab is as good as a space in a header, and a parameter stays as it was said.
#[test]
fn a_file_is_answered_as_what_it_was_said_to_be() {
    by_hand(async {
        let kb = Kb::new();
        for (name, format) in [
            ("a", "image/png"),
            ("b", "image/png;\ttitle=\"A sketch, in pencil ~\""),
            ("c", DRAWING),
        ] {
            let uri = format!("file://{name}");
            let fields = [("storageUri", uri.as_str()), ("format", format)];
            let answer = recorded(&kb.archivist, upload(name, &fields, PICTURE, &[])).await;
            assert_eq!(answer.status(), StatusCode::OK, "{format:?}");
            let resource = keyed_id(PERSON, name);
            let read = content_of(&kb.archivist, &resource, None, &HeaderMap::new()).await;
            assert_eq!(read.status(), StatusCode::OK, "{format:?}");
            let said = read.headers().get(header::CONTENT_TYPE);
            let said = said.map(|said| said.to_str().expect("it is text"));
            assert_eq!(said, Some(format));
        }
    });
}
