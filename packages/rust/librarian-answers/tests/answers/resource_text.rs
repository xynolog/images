//! A resource's text, read where its media type says the text is.

use serde_json::json;
use xynolog::types::ResourceDescriptor;
use xynolog::types::SmeltSettledOutcome::{Indexed, Skipped};
use xynolog_librarian_answers::progress::SmeltProgress;
use xynolog_librarian_answers::reads::Unsignalled;
use xynolog_librarian_answers::resource_text::{TextUnread, preview_of, text_of};
use xynolog_librarian_answers::settling::Settling;
use xynolog_service::content::Content;

use crate::doubles::{Served, Smelt, Text, Texts, declined, described, extracted, id};
use crate::gathering::{SETTLE, checksum, stored_pdf};

const R1: &str = "res-1";

/// A resource with stored bytes of one media type.
fn stored_as(media_type: &str) -> ResourceDescriptor {
    let stored = json!({
        "rel": "display", "mediaType": media_type, "storageUri": "file://the-bytes",
        "checksum": checksum(R1),
    });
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

/// A knowledge base that says this of the resource's text, in turn.
fn saying(texts: &[Text]) -> Texts {
    let mut saying = Texts::none();
    saying.says(R1, texts);
    saying
}

/// The text of a resource, where a request waits for the Smelter as `smelt`
/// says.
async fn read_waiting(
    resource: &ResourceDescriptor,
    content: &Served,
    texts: &Texts,
    smelt: &Smelt,
) -> Result<Option<String>, TextUnread> {
    text_of(
        resource,
        content,
        &texts.client,
        &mut Settling::within(smelt, SETTLE),
    )
    .await
}

/// The same, where nothing is waited for.
async fn read_at_once(
    resource: &ResourceDescriptor,
    content: &Served,
    texts: &Texts,
) -> Result<Option<String>, TextUnread> {
    let smelt = Smelt::default();
    let read = read_waiting(resource, content, texts, &smelt).await;
    assert!(smelt.asked.all().is_empty(), "{:?}", smelt.asked.all());
    read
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
        let (content, texts) = (served(text.as_bytes(), "text/plain"), Texts::none());
        let read = read_at_once(&stored_as(media_type), &content, &texts).await;
        assert_eq!(read, Ok(Some(text.to_owned())), "{media_type}");
        assert_eq!(content.asked.all(), [id(R1)]);
        assert!(texts.asked().is_empty());
    }
}

#[tokio::test]
async fn bytes_are_decoded_as_the_content_type_they_were_served_with_says() {
    let content = served(b"caf\xe9", "text/plain; charset=iso-8859-1");
    let read = read_at_once(&stored_as("text/plain"), &content, &Texts::none()).await;
    assert_eq!(read, Ok(Some("café".to_owned())));
}

#[tokio::test]
async fn a_text_with_nothing_in_it_is_the_empty_text_and_not_no_text() {
    let content = served(b"", "text/plain");
    let read = read_at_once(&stored_as("text/plain"), &content, &Texts::none()).await;
    assert_eq!(read, Ok(Some(String::new())));

    let pdf = stored_as("application/pdf");
    let read = read_at_once(&pdf, &Served::default(), &saying(&[extracted("")])).await;
    assert_eq!(read, Ok(Some(String::new())));
}

#[tokio::test]
async fn a_text_that_is_derived_is_the_anchored_text_and_no_bytes_are_read() {
    let content = served(b"%PDF-1.7", "application/pdf");
    let texts = saying(&[extracted("The Treaty of 1804")]);
    let read = read_at_once(&stored_as("application/pdf"), &content, &texts).await;
    assert_eq!(read, Ok(Some("The Treaty of 1804".to_owned())));
    assert_eq!(texts.asked(), [id(R1)]);
    assert!(content.asked.all().is_empty());
}

#[tokio::test]
async fn a_resource_that_can_have_no_text_or_whose_text_says_why_there_is_none_has_none_at_once() {
    for answer in [Text::NoMap, declined("no-text-layer")] {
        let (content, texts) = (Served::default(), saying(std::slice::from_ref(&answer)));
        let read = read_at_once(&stored_pdf(R1, "A treaty"), &content, &texts).await;
        assert_eq!(read, Ok(None));
        assert_eq!(texts.asked(), [id(R1)]);
        assert!(content.asked.all().is_empty());
    }
}

#[tokio::test]
async fn a_media_type_with_no_text_and_a_resource_with_no_stored_bytes_have_none_and_nothing_is_asked()
 {
    let nowhere = json!({"rel": "display", "mediaType": "text/plain", "checksum": checksum(R1)});
    let mut empty = nowhere.clone();
    empty["storageUri"] = json!("");
    for resource in [
        stored_as("image/png"),
        stored_as("application/x-unlisted"),
        described(R1, json!({"representations": []})),
        described(R1, json!({"representations": [nowhere]})),
        described(R1, json!({"representations": [empty]})),
    ] {
        let (content, texts) = (served(b"bytes", "text/plain"), Texts::none());
        let read = read_at_once(&resource, &content, &texts).await;
        assert_eq!(read, Ok(None), "{resource:?}");
        assert!(content.asked.all().is_empty());
        assert!(texts.asked().is_empty());
    }
}

#[tokio::test]
async fn the_text_is_that_of_the_display_wherever_it_is_among_the_representations() {
    let resource = described(
        R1,
        json!({"representations": [
            {"rel": "source", "mediaType": "application/pdf", "storageUri": "file://a-text.pdf", "checksum": "sum-of-a-source"},
            {"rel": "display", "mediaType": "text/plain", "storageUri": "file://a-text.txt", "checksum": checksum(R1)},
        ]}),
    );
    let content = served(b"the text", "text/plain");
    let read = read_at_once(&resource, &content, &Texts::none()).await;
    assert_eq!(read, Ok(Some("the text".to_owned())));
}

#[tokio::test]
async fn a_text_that_cannot_be_read_or_decoded_is_unread_and_there_is_no_preview_of_it() {
    let words = stored_as("text/plain");
    for content in [Served::default(), served(b"%PDF-1.7", "application/pdf")] {
        let read = read_at_once(&words, &content, &Texts::none()).await;
        assert!(read.is_err(), "{read:?}");
        assert_eq!(preview_of(&words, &content).await, None);
    }
}

#[tokio::test]
async fn an_anchored_text_the_gateway_does_not_answer_is_unread() {
    let pdf = stored_as("application/pdf");
    let read = read_at_once(&pdf, &Served::default(), &Texts::none()).await;
    assert!(read.is_err(), "{read:?}");
}

#[tokio::test]
async fn a_text_that_was_just_added_is_waited_for_and_asked_for_again_once_the_bytes_are_decided() {
    let pdf = stored_pdf(R1, "A treaty");
    for (decision, then, read) in [
        (
            Indexed,
            extracted("The Treaty of 1804"),
            Some("The Treaty of 1804"),
        ),
        (Skipped, extracted(""), Some("")),
        (Skipped, declined("no-text-layer"), None),
        // It is asked for once more and no oftener.
        (Indexed, Text::NotYet, None),
    ] {
        let texts = saying(&[Text::NotYet, then]);
        let smelt = Smelt {
            settled: Some(Ok(Some(decision))),
            ..Smelt::default()
        };
        let text = read_waiting(&pdf, &Served::default(), &texts, &smelt).await;
        assert_eq!(text, Ok(read.map(str::to_owned)));
        assert_eq!(texts.asked(), [id(R1), id(R1)]);
        assert_eq!(smelt.asked.all(), [(id(R1), checksum(R1), SETTLE)]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_that_does_not_come_in_time_is_not_there_and_is_not_asked_for_again() {
    let pdf = stored_pdf(R1, "A treaty");
    let late = Smelt {
        takes: SETTLE * 2,
        ..Smelt::default()
    };
    let let_go = Smelt {
        settled: Some(Ok(None)),
        ..Smelt::default()
    };
    for smelt in [late, let_go] {
        let texts = saying(&[Text::NotYet, extracted("Too late")]);
        let text = read_waiting(&pdf, &Served::default(), &texts, &smelt).await;
        assert_eq!(text, Ok(None));
        assert_eq!(texts.asked(), [id(R1)]);
        assert_eq!(smelt.asked.all().len(), 1);
    }
}

#[tokio::test]
async fn a_wait_for_a_text_that_fails_in_any_way_but_running_out_leaves_the_text_unread() {
    let smelt = Smelt {
        settled: Some(Err(Unsignalled::Failed("the fold is broken".into()))),
        ..Smelt::default()
    };
    let texts = saying(&[Text::NotYet]);
    let pdf = stored_pdf(R1, "A treaty");
    let text = read_waiting(&pdf, &Served::default(), &texts, &smelt).await;
    assert_eq!(text, Err(TextUnread("the fold is broken".to_owned())));
}

#[tokio::test]
async fn nothing_waits_for_the_text_of_an_archived_resource() {
    let archived = ResourceDescriptor {
        archived: Some(true),
        ..stored_pdf(R1, "A treaty")
    };
    let texts = saying(&[Text::NotYet, extracted("Never read")]);
    let read = read_at_once(&archived, &Served::default(), &texts).await;
    assert_eq!(read, Ok(None));
    assert_eq!(texts.asked(), [id(R1)]);
}

#[tokio::test(start_paused = true)]
async fn a_request_that_has_waited_its_bound_out_still_reads_a_text_whose_bytes_are_decided_already()
 {
    let smelt = SmeltProgress::new();
    smelt.noted(&id("res-2"), &checksum("res-2"), Indexed);
    let mut texts = Texts::none();
    texts.says(R1, &[Text::NotYet]);
    texts.says("res-2", &[Text::NotYet, extracted("Decided before")]);
    texts.says("res-3", &[Text::NotYet]);
    let content = Served::default();
    let settling = &mut Settling::within(&smelt, SETTLE);
    let began = tokio::time::Instant::now();

    let first = text_of(
        &stored_pdf(R1, "A treaty"),
        &content,
        &texts.client,
        settling,
    )
    .await;
    let waited = began.elapsed();
    let second = text_of(
        &stored_pdf("res-2", "A map"),
        &content,
        &texts.client,
        settling,
    )
    .await;
    let third = text_of(
        &stored_pdf("res-3", "A log"),
        &content,
        &texts.client,
        settling,
    )
    .await;

    assert_eq!(first, Ok(None));
    assert_eq!(waited.as_secs(), SETTLE.as_secs());
    assert_eq!(second, Ok(Some("Decided before".to_owned())));
    assert_eq!(third, Ok(None));
    assert_eq!(began.elapsed().as_secs(), SETTLE.as_secs());
}
