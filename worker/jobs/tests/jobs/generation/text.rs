//! A `yield` job for a text: what is uploaded of it, what links it to its
//! source, and the claims it cites.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::sleep;
use xynolog::service_texts::worker_messages_errors_unsupported_output;
use xynolog::timing::INFERENCE_HEARTBEAT;
use xynolog::types::FailureClass;
use xynolog_logging::testing::{logged_by, logging};

use super::made::{
    DoesYieldJobs, NEW, budget, cited, complete, context, creating, generating, job, over_budget,
};
use super::writer::Writer;
use xynolog_worker_jobs::testing::{
    JOB, Rig, SOURCE, instrument, position, says_nothing_of_its_making,
};

// ── what is uploaded, and what it answers ───────────────────────────────

#[tokio::test(start_paused = true)]
async fn the_document_is_uploaded_where_the_job_says_and_the_job_s_result_names_the_resource_it_became()
 {
    let rig = Rig::for_a_job();
    let stated = json!({
        "title": "Initial", "storageUri": "file://generated/initial.md", "prompt": "Be brief.",
        "entityTypes": ["Person"], "language": "de", "sourceLanguage": "fr",
    });

    let made = rig
        .written(job(stated), &Writer::writing(&["# Café\n\nBody."]))
        .await;

    // Y5. With no format stated, the job writes Markdown (Y1).
    let (upload, bytes) = rig.uploaded();
    assert_eq!(bytes, "# Café\n\nBody.".as_bytes());
    assert_eq!(
        (upload.name.as_str(), upload.format.as_str()),
        ("Initial", "text/markdown")
    );
    assert_eq!(upload.storage_uri, "file://generated/initial.md");
    assert_eq!(upload.job_id.expect("the job").as_str(), JOB);
    assert_eq!(
        upload.source_resource_id.expect("the source").as_str(),
        SOURCE
    );
    assert_eq!(upload.source_annotation_id, None);
    assert_eq!(upload.generation_prompt.as_deref(), Some("Be brief."));
    assert_eq!(upload.language.as_deref(), Some("de"));
    assert_eq!(upload.entity_types, Some(vec!["Person".to_owned()]));
    assert_eq!(upload.instrument, Some(instrument()));
    // Y8.
    assert_eq!(
        made.result(),
        json!({
            "resourceId": NEW, "resourceName": "Initial", "truncated": false,
            "citations": 0, "citationsDropped": 0,
        })
    );
    assert_eq!(rig.reports(), [generating(), creating(), complete(false)]);
}

#[tokio::test(start_paused = true)]
async fn what_a_job_does_not_state_its_upload_does_not_state() {
    let rig = Rig::for_a_job();
    rig.written(job(json!({})), &Writer::writing(&["Body."]))
        .await
        .result();
    let (upload, _) = rig.uploaded();
    assert_eq!(
        (
            upload.generation_prompt,
            upload.language,
            upload.entity_types
        ),
        (None, None, None)
    );
}

#[tokio::test(start_paused = true)]
async fn a_document_the_model_was_cut_off_in_is_kept_and_said_to_be_truncated_on_the_report_and_on_the_result()
 {
    // Y3 and Y8.
    let rig = Rig::for_a_job();
    let made = rig
        .written(job(json!({})), &Writer::cut_off("Cut off mid-sen"))
        .await;
    assert_eq!(rig.document(), "Cut off mid-sen");
    assert_eq!(made.result()["truncated"], true);
    assert_eq!(rig.reports(), [generating(), creating(), complete(true)]);
}

#[tokio::test(start_paused = true)]
async fn a_job_that_states_plain_text_writes_plain_text() {
    let rig = Rig::for_a_job();
    rig.written(
        job(json!({ "outputMediaType": "text/plain", "storageUri": "file://generated/out.txt" })),
        &Writer::writing(&["c"]),
    )
    .await
    .result();
    assert_eq!(rig.uploaded().0.format, "text/plain");
}

#[tokio::test(start_paused = true)]
async fn a_format_the_registry_does_not_mark_generatable_is_refused_as_deterministic_before_anything_is_asked()
 {
    // Y1.
    for media_type in ["image/png", "text/html"] {
        let rig = Rig::for_a_job();
        let writer = Writer::writing(&["c"]);

        let made = rig
            .written(job(json!({ "outputMediaType": media_type })), &writer)
            .await;

        assert_eq!(
            made.failure().words(),
            worker_messages_errors_unsupported_output(
                media_type,
                "text/markdown or text/plain or application/pdf"
            )
        );
        assert_eq!(made.failure().class(), Some(FailureClass::Deterministic));
        assert_eq!((writer.asked(), rig.reports()), (vec![], vec![]));
    }
}

// ── Y6: the link from the source ────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_job_focused_on_a_resource_links_that_resource_as_a_whole_to_what_was_made() {
    let rig = Rig::for_a_job();
    rig.written(job(json!({})), &Writer::writing(&["Body."]))
        .await
        .result();

    // The one batch there is: the document cites nothing, and no batch of none is sent.
    let [(resource, batch)] = &rig.commits()[..] else {
        panic!("one batch")
    };
    assert_eq!(resource, SOURCE);
    let [link] = &batch[..] else {
        panic!("one annotation")
    };
    assert_eq!(link["motivation"], "linking");
    assert_eq!(link["target"], json!({ "source": SOURCE }));
    assert_eq!(
        link["body"],
        json!({ "type": "SpecificResource", "source": NEW, "purpose": "linking" })
    );
    says_nothing_of_its_making(link);
    assert_eq!(rig.instruments("mark:commit"), [json!(instrument())]);
    assert!(link["created"].is_string());
}

/// F16. A generation has said all it has to say before its first commit.
#[tokio::test(start_paused = true)]
async fn a_job_whose_link_waits_for_the_record_says_again_that_its_document_is_made() {
    let rig = Rig::for_a_job();
    let take = rig.hold("mark:commit");
    let (job, writer) = (job(json!({})), Writer::writing(&["Body."]));
    let running = rig.written(job, &writer);
    tokio::pin!(running);

    tokio::select! {
        _ = &mut running => panic!("the job ended with its link not recorded"),
        () = sleep(2 * INFERENCE_HEARTBEAT + Duration::from_secs(1)) => {}
    }
    take.send_replace(true);
    running.await.result();
    let made = complete(false);
    assert_eq!(
        rig.reports(),
        [generating(), creating(), made.clone(), made.clone(), made]
    );
}

#[tokio::test(start_paused = true)]
async fn a_job_focused_on_an_annotation_is_bound_to_it_by_its_upload_and_links_nothing() {
    let rig = Rig::for_a_job();
    let mut context = context();
    context["focus"] = json!({
        "kind": "annotation",
        "annotation": {
            "@context": "http://www.w3.org/ns/anno.jsonld", "type": "Annotation", "id": "ann-focus",
            "motivation": "linking", "target": { "source": SOURCE },
            "created": "2026-01-01T00:00:00.000Z",
        },
        "sourceResource": context["focus"]["resource"],
    });
    rig.written(
        job(json!({ "context": context })),
        &Writer::writing(&["Body."]),
    )
    .await
    .result();
    let (upload, _) = rig.uploaded();
    assert_eq!(
        upload
            .source_annotation_id
            .expect("the annotation")
            .as_str(),
        "ann-focus"
    );
    assert_eq!(
        upload.source_resource_id.expect("the source").as_str(),
        SOURCE
    );
    assert_eq!(rig.commits(), []);
}

// ── Y4 and Y7: citations ────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn each_claim_is_cited_on_the_new_resource_where_it_is_in_the_text_as_uploaded() {
    let rig = Rig::for_a_job();
    let written = "Café: [[ctx-9: tea is hot]], as [[res-source]] says.";

    rig.written(job(json!({ "cite": true })), &Writer::writing(&[written]))
        .await
        .result();

    // A mark leaves its claim, and one with none becomes the name the context gave its source.
    assert_eq!(rig.document(), "Café: tea is hot, as Source Doc says.");
    // The source's link, and then the citations as one batch.
    let commits = rig.commits();
    let resources: Vec<&str> = commits.iter().map(|(on, _)| on.as_str()).collect();
    assert_eq!(resources, [SOURCE, NEW]);
    let citations = rig.citations();
    assert_eq!(
        cited(&citations),
        [("ctx-9", "tea is hot"), (SOURCE, "Source Doc")]
    );
    // Offsets count code points: the `é` is one.
    let places: Vec<(u64, u64)> = citations.iter().map(position).collect();
    assert_eq!(places, [(6, 16), (21, 31)]);
    for citation in &citations {
        assert_eq!(citation["motivation"], "linking");
        assert_eq!(citation["target"]["source"], NEW);
        assert_eq!(citation["body"]["purpose"], "linking");
        says_nothing_of_its_making(citation);
    }
    assert_eq!(
        rig.instruments("mark:commit"),
        [json!(instrument()), json!(instrument())]
    );
}

#[tokio::test(start_paused = true)]
async fn without_cite_what_is_in_double_brackets_is_the_document_s_own() {
    for stated in [json!({}), json!({ "cite": false })] {
        let rig = Rig::for_a_job();
        let written = "Wiki-style [[ctx-9]] links are legitimate content.";
        rig.written(job(stated), &Writer::writing(&[written]))
            .await
            .result();
        assert_eq!(rig.document(), written);
        assert!(rig.citations().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn logging_a_mark_the_context_did_not_show() {
    logging();
    let rig = Rig::for_a_job();
    let written = "A bold claim. [[not-in-context]]";
    rig.written(job(json!({ "cite": true })), &Writer::writing(&[written]))
        .await
        .result();
    assert_eq!(rig.document(), "A bold claim.");
    assert!(rig.citations().is_empty());
}

#[test]
fn a_mark_whose_id_the_context_did_not_show_is_warned_of_once() {
    let lines = logged_by("generation::text::logging_a_mark_the_context_did_not_show");
    let warned: Vec<&Value> = lines
        .iter()
        .filter(|line| line["level"] == "warn")
        .map(|line| &line["resourceId"])
        .collect();
    assert_eq!(warned, [&json!("not-in-context")]);
}

// ── the location the job gives ──────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn logging_a_location_of_another_format() {
    logging();
    let rig = Rig::for_a_job();
    rig.written(
        job(json!({ "storageUri": "file://generated/out.txt" })),
        &Writer::writing(&["Body."]),
    )
    .await
    .result();
    // Written where it was asked for, all the same.
    let (upload, _) = rig.uploaded();
    assert_eq!(
        (upload.storage_uri.as_str(), upload.format.as_str()),
        ("file://generated/out.txt", "text/markdown")
    );
}

#[tokio::test(start_paused = true)]
async fn logging_a_location_of_the_format_in_capitals() {
    logging();
    Rig::for_a_job()
        .written(
            job(json!({ "storageUri": "file://generated/OUT.MD" })),
            &Writer::writing(&["Body."]),
        )
        .await
        .result();
}

#[test]
fn a_location_whose_extension_is_not_the_format_s_is_said_and_one_that_is_in_any_case_is_not() {
    const MISMATCH: &str =
        "Storage URI extension does not match the generated format — writing it as requested";
    let saying = |test: &str| -> Vec<Value> {
        logged_by(test)
            .into_iter()
            .filter(|line| line["message"] == MISMATCH)
            .map(Value::Object)
            .collect()
    };
    assert_eq!(
        saying("generation::text::logging_a_location_of_another_format"),
        [json!({
            "level": "warn", "message": MISMATCH, "jobId": JOB,
            "storageUri": "file://generated/out.txt", "format": "text/markdown",
            "expectedExtension": ".md",
        })]
    );
    assert_eq!(
        saying("generation::text::logging_a_location_of_the_format_in_capitals"),
        Vec::<Value>::new()
    );
}

// ── what a generation may weigh ─────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_text_over_the_budget_is_refused_by_its_weight_in_bytes_once_it_is_made() {
    let rig = Rig::for_a_job();
    // One byte of UTF-8 over the budget, in half as many characters.
    let heavy = "é".repeat(budget() / 2) + "e";

    let made = rig
        .written(job(json!({})), &Writer::writing(&[&heavy]))
        .await;

    assert_eq!(made.failure().words(), over_budget());
    assert_eq!(made.failure().class(), None);
    // A text is weighed as it is made into bytes, which is after the job says it is making the resource.
    assert_eq!(rig.reports(), [generating(), creating()]);
    assert!(rig.uploads().is_empty());
}

// ── the log of a generation ─────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn logging_a_generation() {
    logging();
    let title = "\u{1f600}".repeat(101);
    let stated = json!({ "title": title, "maxTokens": 300, "entityTypes": ["Person"], "prompt": "Be brief." });
    Rig::for_a_job()
        .written(job(stated), &Writer::writing(&[" Café. "]))
        .await
        .result();
}

#[test]
fn a_generation_says_what_it_is_asked_for_and_what_came_back() {
    let lines = logged_by("generation::text::logging_a_generation");
    let said = |message: &str| -> &serde_json::Map<String, Value> {
        lines
            .iter()
            .find(|line| line["message"] == message)
            .unwrap_or_else(|| panic!("{message} is not said: {lines:?}"))
    };
    let begun = said("Generating resource from topic");
    // A character outside the Basic Multilingual Plane is one code point of the hundred.
    assert_eq!(begun["topicPreview"], "\u{1f600}".repeat(100));
    assert_eq!(
        (
            &begun["entityTypes"],
            &begun["hasUserPrompt"],
            &begun["maxTokens"]
        ),
        (&json!(["Person"]), &json!(true), &json!(300))
    );
    assert_eq!(begun["outputMediaType"], "text/markdown");
    let sent = said("Sending prompt to inference");
    assert_eq!(
        (&sent["maxTokens"], &sent["temperature"]),
        (&json!(300), &json!(0.7))
    );
    let got = said("Got response from inference");
    assert_eq!(
        (&got["responseLength"], &got["stopReason"]),
        (&json!(7), &json!("end_turn"))
    );
    let parsed = said("Parsed response");
    assert_eq!(
        (&parsed["hasContent"], &parsed["contentLength"]),
        (&json!(true), &json!(5))
    );
}
