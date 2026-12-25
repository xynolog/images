//! A resource's text, read where its media type says the text is.

use serde_json::{Value, json};
use xynolog::types::ResourceDescriptor;
use xynolog_librarian_answers::resource_text::{preview_of, text_of};
use xynolog_service::content::Content;

use crate::doubles::{Anchored, Served, described, id};
use crate::table::read;

const R1: &str = "res-1";

/// A resource with stored bytes of one media type.
fn stored_as(media_type: &str) -> ResourceDescriptor {
    let stored =
        json!({"rel": "display", "mediaType": media_type, "storageUri": "file://the-bytes"});
    described(R1, json!({"representations": [stored]}))
}

fn served(data: &[u8], content_type: &str) -> Served {
    let content = Content {
        data: data.to_vec(),
        content_type: content_type.to_owned(),
    };
    Served {
        held: [(id(R1), content)].into(),
        ..Served::default()
    }
}

fn anchored(answer: Value) -> Anchored {
    Anchored {
        held: [(id(R1), read(&answer))].into(),
        ..Anchored::default()
    }
}

fn extracted(text: &str) -> Value {
    json!({"kind": "extracted", "method": "pdf-text-layer", "text": text, "items": []})
}

#[tokio::test]
async fn a_text_that_is_its_bytes_is_the_bytes_decoded_and_the_gateway_is_not_asked() {
    for media_type in [
        "text/plain",
        "text/markdown",
        "text/troff",
        "TEXT/Plain; charset=utf-8",
    ] {
        let text = "Black Hawk était un chef. 📚";
        let (content, gateway) = (served(text.as_bytes(), "text/plain"), Anchored::default());
        let read = text_of(&stored_as(media_type), &content, &gateway).await;
        assert_eq!(read, Ok(Some(text.to_owned())), "{media_type}");
        assert_eq!(content.asked.all(), [id(R1)]);
        assert!(gateway.asked.all().is_empty());
    }
}

#[tokio::test]
async fn bytes_are_decoded_as_the_content_type_they_were_served_with_says() {
    let content = served(b"caf\xe9", "text/plain; charset=iso-8859-1");
    let read = text_of(&stored_as("text/plain"), &content, &Anchored::default()).await;
    assert_eq!(read, Ok(Some("café".to_owned())));
}

#[tokio::test]
async fn a_text_with_nothing_in_it_is_the_empty_text_and_not_no_text() {
    let content = served(b"", "text/plain");
    let read = text_of(&stored_as("text/plain"), &content, &Anchored::default()).await;
    assert_eq!(read, Ok(Some(String::new())));

    let pdf = stored_as("application/pdf");
    let read = text_of(&pdf, &Served::default(), &anchored(extracted(""))).await;
    assert_eq!(read, Ok(Some(String::new())));
}

#[tokio::test]
async fn a_text_that_is_derived_is_the_anchored_text_and_no_bytes_are_read() {
    let content = served(b"%PDF-1.7", "application/pdf");
    let gateway = anchored(extracted("The Treaty of 1804"));
    let read = text_of(&stored_as("application/pdf"), &content, &gateway).await;
    assert_eq!(read, Ok(Some("The Treaty of 1804".to_owned())));
    assert_eq!(gateway.asked.all(), [id(R1)]);
    assert!(content.asked.all().is_empty());
}

#[tokio::test]
async fn a_derived_text_that_is_not_there_is_no_text_and_never_the_empty_text() {
    for answer in [
        json!({"kind": "not-yet"}),
        json!({"kind": "no-map"}),
        json!({"kind": "unknown"}),
        json!({"kind": "declined", "declined": "no-text-layer"}),
    ] {
        let (content, gateway) = (Served::default(), anchored(answer.clone()));
        let read = text_of(&stored_as("application/pdf"), &content, &gateway).await;
        assert_eq!(read, Ok(None), "{answer}");
        assert_eq!(gateway.asked.all(), [id(R1)]);
        assert!(content.asked.all().is_empty());
    }
}

#[tokio::test]
async fn a_media_type_with_no_text_and_a_resource_with_no_stored_bytes_have_none_and_nothing_is_asked()
 {
    let nowhere = json!({"representations": [{"rel": "display", "mediaType": "text/plain"}]});
    let empty = json!({"representations": [{"rel": "display", "mediaType": "text/plain", "storageUri": ""}]});
    for resource in [
        stored_as("image/png"),
        stored_as("application/x-unlisted"),
        described(R1, json!({"representations": []})),
        described(R1, nowhere),
        described(R1, empty),
    ] {
        let (content, gateway) = (served(b"bytes", "text/plain"), Anchored::default());
        let read = text_of(&resource, &content, &gateway).await;
        assert_eq!(read, Ok(None), "{resource:?}");
        assert!(content.asked.all().is_empty());
        assert!(gateway.asked.all().is_empty());
    }
}

#[tokio::test]
async fn the_text_is_that_of_the_display_wherever_it_is_among_the_representations() {
    let resource = described(
        R1,
        json!({"representations": [
            {"rel": "source", "mediaType": "application/pdf", "storageUri": "file://a-text.pdf"},
            {"rel": "display", "mediaType": "text/plain", "storageUri": "file://a-text.txt"},
        ]}),
    );
    let content = served(b"the text", "text/plain");
    let read = text_of(&resource, &content, &Anchored::default()).await;
    assert_eq!(read, Ok(Some("the text".to_owned())));
}

#[tokio::test]
async fn a_text_that_cannot_be_read_or_decoded_is_unread_and_there_is_no_preview_of_it() {
    let text = stored_as("text/plain");
    for content in [Served::default(), served(b"%PDF-1.7", "application/pdf")] {
        let read = text_of(&text, &content, &Anchored::default()).await;
        assert!(read.is_err(), "{read:?}");
        assert_eq!(preview_of(&text, &content).await, None);
    }
}

#[tokio::test]
async fn an_anchored_text_the_gateway_does_not_answer_is_unread() {
    let pdf = stored_as("application/pdf");
    let read = text_of(&pdf, &Served::default(), &Anchored::default()).await;
    assert!(read.is_err(), "{read:?}");
}
