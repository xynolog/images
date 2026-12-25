//! What an upload says of its resource, as the command made of it says it.

use super::PERSON;
use crate::surface::{Form, recording};
use axum::body::Body;
use axum::extract::Request;
use serde_json::{Value, json};
use xynolog_archivist_record::Object;

/// The form of an upload that sends `sent`.
async fn read(sent: &[(&str, &str)]) -> Form {
    let parts: String = sent
        .iter()
        .map(|(name, value)| {
            format!("--part\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n")
        })
        .collect();
    let request = Request::builder()
        .header("content-type", "multipart/form-data; boundary=part")
        .body(Body::from(format!("{parts}--part--\r\n")))
        .expect("a request");
    Form::read(request).await.expect("a multipart form")
}

/// The command made of an upload that sends the text every upload does,
/// and `sent`.
async fn recorded(sent: &[(&str, &str)]) -> Result<(bool, Object), String> {
    let every = [
        ("name", "Kept"),
        ("storageUri", "file://docs/kept.md"),
        ("format", "text/markdown"),
    ];
    let form = read(&[&every, sent].concat()).await;
    recording(&form.fields, PERSON, Vec::new())
}

#[tokio::test]
async fn what_every_upload_sends_is_missing_when_it_is_left_out_or_blank() {
    let form = read(&[("name", "Kept"), ("format", "")]).await;
    let missing = form.held_to("ResourceUpload").expect_err("it is refused");
    for (field, is_missing) in [
        ("file", true),
        ("format", true),
        ("storageUri", true),
        ("name", false),
    ] {
        assert_eq!(
            missing.contains(&format!("\"{field}\"")),
            is_missing,
            "{field}"
        );
    }
}

#[tokio::test]
async fn an_upload_s_origin_is_recorded_as_it_is_given() {
    for origin in [
        json!({ "address": "https://example.org/article?id=7#second", "learned": "given" }),
        json!({ "address": "message:%3Ckept@example.org%3E", "learned": "read" }),
        json!({ "address": "HTTPS://Example.org:443/a/../b", "learned": "stated" }),
    ] {
        let (copies, command) = recorded(&[("originatedFrom", &origin.to_string())])
            .await
            .expect("an origin");
        assert!(!copies);
        assert_eq!(command.get("originatedFrom"), Some(&origin));
    }
    let (_, command) = recorded(&[]).await.expect("an upload");
    assert_eq!(command.get("originatedFrom"), None);
}

/// A bad value of a field sent as JSON refuses the upload, in words that
/// begin with the field's name.
#[tokio::test]
async fn a_field_that_is_not_what_it_should_be_is_refused_by_its_name() {
    let address = "https://example.org/article";
    let not_origins = [
        json!(address),
        json!({ "address": address }),
        json!({ "learned": "given" }),
        json!({ "address": address, "learned": "guessed" }),
        json!({ "address": "example.org/article", "learned": "given" }),
        json!({ "address": address, "learned": "given", "title": "An article" }),
    ]
    .map(|value| value.to_string());
    let refused = not_origins
        .iter()
        .map(|value| ("originatedFrom", value.as_str()))
        .chain([
            ("originatedFrom", address),
            ("originatedFrom", ""),
            ("instrument", "not json"),
            ("instrument", r#"{"name":"A pencil"}"#),
            ("instrument", "[]"),
            ("instrument", ""),
            ("entityTypes", "not json"),
            ("entityTypes", r#"[1]"#),
            ("entityTypes", ""),
        ]);
    for (field, value) in refused {
        let error = recorded(&[(field, value)]).await.expect_err(value);
        assert!(error.starts_with(&format!("{field} is not")), "{error}");
    }
}

/// The refusal of a setting names it, and does not repeat what it is.
#[tokio::test]
async fn a_setting_that_is_refused_is_named_without_its_value() {
    for (setting, value) in [
        ("apiKey", json!("kept to oneself")),
        ("hardness", json!(["kept to oneself"])),
        ("hardness", json!("kept to oneself ".repeat(20))),
    ] {
        let instrument = json!([{ "name": "A pencil", "settings": { setting: value } }]);
        let error = recorded(&[("instrument", &instrument.to_string())])
            .await
            .expect_err("it is refused");
        assert!(error.starts_with("instrument is not"), "{error}");
        assert!(error.contains(setting), "{setting}: {error}");
        assert!(!error.contains("kept to oneself"), "{error}");
    }
}

/// The whole command of an upload that sends every field, and of one that
/// sends a clone token with them: what a copy's command does not hold of
/// those is not read.
#[tokio::test]
async fn each_field_of_an_upload_is_where_its_command_holds_it() {
    let origin = json!({ "address": "https://example.org/article", "learned": "stated" });
    let instrument = json!([{ "name": "A pencil", "settings": { "hardness": 2 } }]);
    let (origin_sent, instrument_sent) = (origin.to_string(), instrument.to_string());
    let mut sent = vec![
        ("language", "en"),
        ("entityTypes", r#"["Person","Place"]"#),
        ("sourceAnnotationId", "ann-1"),
        ("sourceResourceId", "res-1"),
        ("generationPrompt", "Write it"),
        ("originatedFrom", &origin_sent),
        ("instrument", &instrument_sent),
        ("jobId", "job-1"),
        ("isDraft", "true"),
        ("archiveOriginal", "true"),
    ];
    let (copies, command) = recorded(&sent).await.expect("an upload");
    assert!(!copies);
    let new = json!({
        "_userId": PERSON,
        "name": "Kept",
        "storageUri": "file://docs/kept.md",
        "format": "text/markdown",
        "language": "en",
        "entityTypes": ["Person", "Place"],
        "generatedFrom": { "resourceId": "res-1", "annotationId": "ann-1" },
        "generationPrompt": "Write it",
        "originatedFrom": origin,
        "instrument": instrument,
        "jobId": "job-1",
        "isDraft": true,
    });
    assert_eq!(Value::Object(command), new);

    sent.push(("cloneToken", "a-token"));
    let (copies, command) = recorded(&sent).await.expect("a copy");
    assert!(copies);
    let copy = json!({
        "_userId": PERSON,
        "name": "Kept",
        "storageUri": "file://docs/kept.md",
        "format": "text/markdown",
        "instrument": instrument,
        "token": "a-token",
        "archiveOriginal": true,
    });
    assert_eq!(Value::Object(command), copy);
}

#[tokio::test]
async fn a_text_left_blank_is_as_one_not_sent() {
    let blank = [
        "language",
        "sourceAnnotationId",
        "sourceResourceId",
        "generationPrompt",
        "jobId",
        "isDraft",
        "cloneToken",
        "archiveOriginal",
    ]
    .map(|field| (field, ""));
    assert_eq!(recorded(&blank).await, recorded(&[]).await);
}

/// A clone has no origin, so what an upload that makes one says of it is
/// not read, whatever it is.
#[tokio::test]
async fn an_origin_sent_with_a_clone_token_is_not_read() {
    let origin = json!({ "address": "https://example.org/article", "learned": "given" });
    for sent in [origin.to_string(), "not json".to_owned()] {
        let (copies, command) = recorded(&[("cloneToken", "a-token"), ("originatedFrom", &sent)])
            .await
            .expect("a clone");
        assert!(copies);
        assert_eq!(command.get("token"), Some(&Value::from("a-token")));
        assert_eq!(command.get("originatedFrom"), None);
    }
}
