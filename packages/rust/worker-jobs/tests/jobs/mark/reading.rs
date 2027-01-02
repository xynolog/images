//! What a job reads its resource as, and what it makes of one with nothing to
//! read.

use opentelemetry::trace::SpanKind;
use serde_json::{Value, json};
use xynolog::errors::TransportError;
use xynolog::service_texts::{
    worker_messages_errors_display_changed, worker_messages_errors_text_not_made,
    worker_messages_errors_text_not_yet, worker_messages_errors_unextractable,
    worker_messages_job_mark,
};
use xynolog::testing::ContentCall;
use xynolog::types::FailureClass;

use super::model::Model;
use super::ran::{DoesMarkJobs, Ran};
use xynolog_worker_jobs::testing::recorded::{recorded_kb, spans_of};
use xynolog_worker_jobs::testing::{Rig, SOURCE, position, selector, source};

fn highlighting() -> Value {
    json!({ "motivation": "highlighting" })
}

fn alpha() -> Model {
    Model::saying(vec![vec![json!({ "exact": "alpha" })]])
}

/// Do a highlighting job on `rig`'s resource, whose one proposal is `alpha`.
async fn read(rig: &Rig) -> (Ran, Model) {
    let model = alpha();
    let ran = rig.ran(highlighting(), &model).await;
    (ran, model)
}

/// What was asked of the gateway, in order. A text is added by the test.
fn reads(rig: &Rig) -> Vec<&'static str> {
    let calls = rig.content.calls();
    calls
        .iter()
        .filter(|call| !matches!(call, ContentCall::PutAnchoredText { .. }))
        .map(|call| match call {
            ContentCall::GetAnchoredText(_) => "text",
            ContentCall::GetBinary { checksum: None, .. } => "bytes",
            other => panic!("a mark job does not ask for {other:?}"),
        })
        .collect()
}

// ── J2: `decode`, the text is the resource's bytes, read and decoded ────

#[tokio::test(start_paused = true)]
async fn a_text_is_read_from_the_display_s_bytes_and_a_span_of_it_is_anchored_by_its_offsets() {
    // Listed before the display. Taken for the resource's content, it would have a PDF's text asked for, or the bytes of
    // its checksum.
    let source =
        json!({ "rel": "source", "mediaType": "application/pdf", "checksum": "0".repeat(64) });
    for media_type in [
        "text/markdown",
        "text/plain; charset=utf-8",
        "application/json",
        "text/x-obscure-notation",
    ] {
        let rig = Rig::for_a_job();
        rig.text(media_type, "alpha beta gamma");
        let display = json!({ "rel": "display", "mediaType": media_type, "checksum": "ab12" });
        rig.describe(&[source.clone(), display]);
        let (ran, _) = read(&rig).await;
        ran.result();
        // Such a type is its own text: no other file is looked for.
        assert_eq!(reads(&rig), ["bytes"], "{media_type}");
        let [annotation] = &rig.committed()[..] else {
            panic!("{media_type}: one annotation")
        };
        assert_eq!(position(annotation), (0, 5));
        assert!(selector(annotation, "FragmentSelector").is_none());
    }
}

/// How the job on `rig` was declined, with nothing asked of the model and
/// nothing said of the work (N1, N2).
async fn declined(rig: &Rig) -> Value {
    let (ran, model) = read(rig).await;
    assert_eq!(model.asked(), []);
    assert_eq!((rig.reports(), rig.checkpoints()), (vec![], vec![]));
    ran.result()
}

#[tokio::test(start_paused = true)]
async fn a_text_that_is_empty_or_nothing_but_white_space_is_declined_as_empty() {
    // N1. The next line (U+0085) has the White_Space property, and JavaScript's own trim leaves it.
    for text in ["", "   \n  ", " \n\t\n   \n", "\u{85}\u{2003}\u{3000}"] {
        assert_eq!(
            declined(&Rig::of(text)).await,
            json!({ "declined": true, "reason": "empty" }),
            "{text:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn white_space_is_unicode_s_a_text_of_a_byte_order_mark_or_of_a_separator_is_a_text() {
    // The byte order mark (U+FEFF) does not have the property, and JavaScript's own trim takes it. Neither does a unit
    // separator (U+001F), which Python's own strip takes.
    for text in [" \u{feff} ", "\u{1f}"] {
        let (ran, model) = read(&Rig::of(text)).await;
        assert_eq!(ran.result(), json!({ "found": 1, "errors": 1 }));
        assert_eq!(model.asked().len(), 1);
    }
}

// ── J2: `derived`, the text is a file of the resource, and its own is not read ──

#[tokio::test(start_paused = true)]
async fn a_pdf_s_text_is_its_anchored_text_and_a_span_of_it_is_anchored_by_where_it_is_on_a_page() {
    // `alpha` is the run from 2 to 7: the emoji before it is one code point.
    let outcome = json!({
        "kind": "extracted", "method": "pdf-text-layer",
        "text": "\u{1f600} alpha beta",
        "items": [
            { "start": 0, "end": 1, "page": 1, "x": 60, "y": 720, "width": 10, "height": 12 },
            { "start": 2, "end": 7, "page": 1, "x": 72, "y": 720, "width": 40, "height": 12 },
            { "start": 8, "end": 12, "page": 1, "x": 118, "y": 720, "width": 34, "height": 12 },
        ],
    });
    let rig = Rig::of_pdf().with_text(outcome);

    let (ran, _) = read(&rig).await;

    ran.result();
    assert_eq!(reads(&rig), ["text"]);
    let [annotation] = &rig.committed()[..] else {
        panic!("one annotation")
    };
    // D10: a rectangle for the line it is on, and its quote. No offset.
    assert_eq!(
        annotation["target"]["selector"],
        json!([
            {
                "type": "FragmentSelector",
                "conformsTo": "http://tools.ietf.org/rfc/rfc3778",
                "value": "page=1&viewrect=72,720,40,12",
            },
            { "type": "TextQuoteSelector", "exact": "alpha", "prefix": "\u{1f600} ", "suffix": " beta" },
        ])
    );
}

#[tokio::test(start_paused = true)]
async fn a_pdf_that_was_declined_or_whose_text_is_blank_completes_the_job_with_the_reason() {
    // N1 and N2.
    let blank = json!({
        "kind": "extracted", "method": "pdf-text-layer", "text": "  \u{85} ", "items": [],
    });
    let rig = Rig::of_pdf().with_text(blank);
    assert_eq!(
        declined(&rig).await,
        json!({ "declined": true, "reason": "empty" })
    );
    for reason in [
        "encrypted",
        "corrupt",
        "no-text-layer",
        "too-large",
        "language-not-taken",
    ] {
        let outcome = json!({ "kind": "declined", "declined": reason });
        let rig = Rig::of_pdf().with_text(outcome);
        assert_eq!(
            declined(&rig).await,
            json!({ "declined": true, "reason": reason })
        );
        assert_eq!(reads(&rig), ["text"]);
    }
}

// ── N4: a PDF that has no text yet ──────────────────────────────────────

/// A job of the queue's for the text of `SOURCE`, as `status`, which began
/// `at` a second of its minute. `more` is what its status adds.
fn for_its_text(id: &str, status: &str, at: u64, more: Value) -> Value {
    let params = json!({
        "yields": "anchored-text", "mediaType": "application/pdf", "resourceId": SOURCE,
    });
    let mut job = json!({
        "status": status,
        "metadata": {
            "id": id, "type": "yield", "userId": "did:web:test.local:users:requester",
            "created": format!("2026-01-01T00:00:{at:02}.000Z"),
            "retryCount": 0, "revision": 1, "maxRetries": 1,
        },
        "params": params,
    });
    let stated = job.as_object_mut().expect("an object");
    stated.extend(more.as_object().expect("an object").clone());
    job
}

/// One that failed `at` a second, with `error`.
fn failed(id: &str, at: u64, error: &str) -> Value {
    let ended = json!({ "completedAt": format!("2026-01-01T00:01:{at:02}.000Z"), "error": error });
    for_its_text(id, "failed", at, ended)
}

/// One that is held. `more` is what the holding adds.
fn held(id: &str, more: Value) -> Value {
    let mut holding = json!({
        "attempt": 1, "holder": "did:web:test.local:agents:another", "progress": {},
        "startedAt": "2026-01-01T00:00:09.000Z", "heardAt": "2026-01-01T00:00:09.000Z",
    });
    let stated = holding.as_object_mut().expect("an object");
    stated.extend(more.as_object().expect("an object").clone());
    for_its_text(id, "running", 1, holding)
}

/// Holds that a job on `rig` is let go of, having said nothing.
async fn is_let_go_of(rig: &Rig) {
    let (ran, model) = read(rig).await;
    assert_eq!(ran.released(), Vec::<String>::new());
    assert_eq!((reads(rig), model.asked()), (vec!["text"], vec![]));
    assert_eq!((rig.reports(), rig.checkpoints()), (vec![], vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_pdf_a_worker_is_to_give_a_text_is_let_go_of_for_the_queue_to_give_out_again() {
    for open in [
        for_its_text("text-1", "pending", 1, json!({})),
        held("text-1", json!({ "worker": "another-s-reader" })),
    ] {
        let rig = Rig::of_pdf();
        // The queue says so on its second page.
        rig.queue_lists(vec![vec![failed("text-0", 0, "before")], vec![open]]);
        is_let_go_of(&rig).await;
        assert_eq!(rig.sent("job:list-requested").len(), 2);
        assert_eq!(rig.sent("job:list-requested")[0]["resourceId"], SOURCE);
    }
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_pdf_nobody_is_to_give_a_text_fails_by_what_became_of_the_job_for_it() {
    // It is asked for twice: the text may have been made while the queue was asked. Nothing is read in its place.
    let rig = Rig::of_pdf();
    fails_with_nothing_read(&rig, worker_messages_errors_text_not_yet).await;
    assert_eq!(reads(&rig), ["text", "text"]);
    // The last that ended says why, whatever the order they are listed in.
    let rig = Rig::of_pdf();
    let ended = [
        failed("text-2", 9, "the last why"),
        failed("text-1", 3, "the first why"),
    ];
    rig.queue_lists(vec![ended.to_vec()]);
    fails_with_nothing_read(&rig, |job, resource| {
        worker_messages_errors_text_not_made(job, resource, "the last why")
    })
    .await;
    // One that was done, and one for another file of it, say nothing of why.
    let rig = Rig::of_pdf();
    let done = json!({
        "attempt": 1, "holder": "did:web:test.local:agents:another", "progress": {},
        "startedAt": "2026-01-01T00:00:09.000Z", "completedAt": "2026-01-01T00:01:20.000Z",
        "result": { "anchoredText": "added", "contentChecksum": "0".repeat(64) },
    });
    rig.queue_lists(vec![vec![
        failed("text-1", 3, "the first why"),
        for_its_text("text-2", "complete", 9, done),
    ]]);
    fails_with_nothing_read(&rig, worker_messages_errors_text_not_yet).await;
    // One that somebody took by its id may be days in the making, and is not waited for.
    let rig = Rig::of_pdf();
    rig.queue_lists(vec![vec![held("text-1", json!({}))]]);
    fails_with_nothing_read(&rig, worker_messages_errors_text_not_yet).await;
}

#[tokio::test(start_paused = true)]
async fn a_text_made_of_other_bytes_than_the_pdf_has_now_is_none_of_it() {
    let rig = Rig::of_pdf().with_text(json!({ "kind": "declined", "declined": "corrupt" }));
    let [display, text] = &rig.content.representations(&source())[..] else {
        panic!("a PDF and its text")
    };
    let mut display = json!(display);
    display["checksum"] = json!("0".repeat(64));
    rig.describe(&[display, json!(text)]);
    fails_with_nothing_read(&rig, worker_messages_errors_text_not_yet).await;
}

#[tokio::test(start_paused = true)]
async fn a_text_that_is_made_while_the_queue_is_asked_is_read() {
    let rig = Rig::of_pdf();
    let checksum = rig.content.representations(&source())[0].checksum.clone();
    let there = rig.with_text(json!({
        "kind": "extracted", "method": "pdf-text-layer", "text": "alpha",
        "items": [
            { "start": 0, "end": 5, "page": 1, "x": 72, "y": 720, "width": 40, "height": 12 },
        ],
    }));
    let made = there.content.representations(&source());
    // Until then the record describes the PDF alone.
    let alone = json!({ "rel": "display", "mediaType": "application/pdf", "checksum": checksum });
    there.describe(&[alone]);
    let described: Vec<Value> = made
        .iter()
        .map(|representation| json!(representation))
        .collect();
    there.describe_after(2, &described);
    let (ran, _) = read(&there).await;
    assert_eq!(ran.result(), json!({ "found": 1 }));
    assert_eq!(reads(&there), ["text", "text"]);
}

#[tokio::test(start_paused = true)]
async fn a_resource_that_was_a_pdf_and_is_not_by_the_time_its_text_is_asked_for_fails_the_job_for_a_later_attempt()
 {
    // N5.
    let rig = Rig::of("alpha beta");
    rig.describe_after(
        0,
        &[json!({ "rel": "display", "mediaType": "application/pdf", "checksum": "ab12" })],
    );
    fails_with_nothing_read(&rig, worker_messages_errors_display_changed).await;
    // It is read as what it has become.
    read(&rig).await.0.result();
}

/// Holds that a job on `rig` fails in no class, by what `words` say of the job
/// and its resource, having read no bytes and asked nothing of a model.
async fn fails_with_nothing_read(rig: &Rig, words: fn(&str, &str) -> String) {
    let (ran, model) = read(rig).await;
    assert_eq!(
        (ran.failure().words(), ran.failure().class()),
        (
            words(&worker_messages_job_mark("highlighting"), SOURCE),
            None
        )
    );
    assert!(!reads(rig).contains(&"bytes"));
    assert_eq!(model.asked(), []);
}

#[tokio::test(start_paused = true)]
async fn a_pdf_whose_text_the_gateway_refuses_to_give_fails_the_job_by_the_refusal_s_status_and_words()
 {
    for (status, class) in [
        (503, FailureClass::Transient),
        (403, FailureClass::Deterministic),
    ] {
        let rig = Rig::of_pdf().with_text(json!({ "kind": "declined", "declined": "corrupt" }));
        rig.refuse_a_read(TransportError::of_status(
            "The Archivist cannot be reached",
            status,
            None,
        ));

        let (ran, model) = read(&rig).await;

        assert_eq!(
            (ran.failure().words(), ran.failure().class()),
            ("The Archivist cannot be reached".to_owned(), Some(class))
        );
        assert_eq!((reads(&rig), model.asked()), (vec!["text"], vec![]));
    }
}

// ── J2: `none`, the job is not done ─────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_type_with_no_text_fails_the_job_as_unextractable_and_nothing_is_read() {
    // N3: no bytes are read. A resource that states no media type is said to have an unknown one.
    let of_a_mark_job = worker_messages_job_mark("highlighting");
    for (representations, named) in [
        (
            json!([{ "rel": "display", "mediaType": "application/zip", "checksum": "ab12" }]),
            "application/zip",
        ),
        (
            json!([{ "rel": "display", "mediaType": "image/png", "checksum": "ab12" }]),
            "image/png",
        ),
        (
            json!([{ "rel": "display", "mediaType": "application/x-obscure", "checksum": "ab12" }]),
            "application/x-obscure",
        ),
        (json!([]), "unknown"),
    ] {
        let rig = Rig::for_a_job();
        rig.describe(representations.as_array().expect("representations"));
        let (ran, model) = read(&rig).await;
        assert_eq!(
            ran.failure().words(),
            worker_messages_errors_unextractable(&of_a_mark_job, SOURCE, named)
        );
        assert_eq!(ran.failure().class(), Some(FailureClass::Deterministic));
        assert_eq!((reads(&rig), model.asked()), (vec![], vec![]));
    }
}

#[tokio::test(start_paused = true)]
async fn a_resource_the_record_does_not_have_fails_the_job_in_the_record_s_words() {
    let rig = Rig::for_a_job();
    let (ran, model) = read(&rig).await;
    assert!(
        ran.failure()
            .words()
            .contains(&format!("Resource not found: {SOURCE}")),
        "{}",
        ran.failure().words()
    );
    assert_eq!(model.asked(), []);
}

// ── the reading's span ──────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn reading_a_resource_is_a_span_that_names_the_resource_and_its_media_type() {
    let mut rig = Rig::of("alpha beta");
    rig.kb = recorded_kb("read");
    read(&rig).await.0.result();
    let [(span, said)] = &spans_of(&rig.kb)
        .into_iter()
        .filter(|(span, _)| span.name == "detection:prepare")
        .collect::<Vec<_>>()[..]
    else {
        panic!("one reading")
    };
    assert_eq!(span.span_kind, SpanKind::Internal);
    assert_eq!(
        *said,
        [
            ("media.type", "text/markdown"),
            ("resource.id", SOURCE),
            ("xynolog.kb", rig.kb.as_str()),
        ]
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .into()
    );
}
