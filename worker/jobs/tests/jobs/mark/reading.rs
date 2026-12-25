//! What a job reads its resource as, and what it makes of one with nothing to
//! read.

use opentelemetry::trace::SpanKind;
use serde_json::{Value, json};
use xynolog::errors::TransportError;
use xynolog::service_texts::{
    worker_messages_errors_anchored_declined, worker_messages_errors_not_settled,
    worker_messages_errors_unextractable, worker_messages_job_mark,
};
use xynolog::testing::ContentCall;
use xynolog::types::FailureClass;

use super::model::Model;
use super::ran::{DoesMarkJobs, Ran};
use xynolog_worker_jobs::testing::recorded::{recorded_kb, spans_of};
use xynolog_worker_jobs::testing::{Rig, SOURCE, position, selector};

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

/// What was read of the gateway, in order.
fn reads(rig: &Rig) -> Vec<&'static str> {
    rig.content
        .calls()
        .iter()
        .map(|call| match call {
            ContentCall::GetAnchoredText(_) => "anchored text",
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
        let display = json!({ "rel": "display", "mediaType": media_type });
        rig.describe(&[source.clone(), display]);
        let (ran, _) = read(&rig).await;
        ran.result();
        // The Smelter publishes no text of such a type: it is not asked.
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
        assert_eq!(
            ran.result(),
            json!({ "found": 1, "persisted": 0, "errors": 1 })
        );
        assert_eq!(model.asked().len(), 1);
    }
}

// ── J2: `pdf-text-layer`, the text is the Smelter's, and no bytes are read ──

#[tokio::test(start_paused = true)]
async fn a_pdf_s_text_is_the_smelter_s_no_bytes_are_read_and_a_span_of_it_is_anchored_by_where_it_is_on_a_page()
 {
    // `alpha` is the run from 2 to 7: the emoji before it is one code point.
    let rig = Rig::of_pdf(json!({
        "kind": "extracted", "method": "pdf-text-layer",
        "text": "\u{1f600} alpha beta",
        "items": [
            { "start": 0, "end": 1, "page": 1, "x": 60, "y": 720, "width": 10, "height": 12 },
            { "start": 2, "end": 7, "page": 1, "x": 72, "y": 720, "width": 40, "height": 12 },
            { "start": 8, "end": 12, "page": 1, "x": 118, "y": 720, "width": 34, "height": 12 },
        ],
    }));

    let (ran, _) = read(&rig).await;

    ran.result();
    assert_eq!(reads(&rig), ["anchored text"]);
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
async fn a_pdf_the_smelter_declined_or_whose_text_is_blank_completes_the_job_with_the_reason() {
    // N1 and N2.
    let blank = json!({
        "kind": "extracted", "method": "pdf-text-layer", "text": "  \u{85} ", "items": [],
    });
    let rig = Rig::of_pdf(blank);
    assert_eq!(
        declined(&rig).await,
        json!({ "declined": true, "reason": "empty" })
    );
    for reason in ["encrypted", "corrupt", "no-text-layer", "too-large"] {
        let rig = Rig::of_pdf(json!({ "kind": "declined", "declined": reason }));
        assert_eq!(
            declined(&rig).await,
            json!({ "declined": true, "reason": reason })
        );
        assert_eq!(reads(&rig), ["anchored text"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_pdf_the_smelter_has_no_text_of_fails_the_job_asked_about_once() {
    // N4 and N5: `not-yet` is for a later attempt to find, and the other two will not change. Nothing is read in its
    // place.
    let of_a_mark_job = worker_messages_job_mark("highlighting");
    for (kind, words, class) in [
        ("not-yet", worker_messages_errors_not_settled(SOURCE), None),
        (
            "no-map",
            worker_messages_errors_anchored_declined(&of_a_mark_job, SOURCE, "no-map"),
            Some(FailureClass::Deterministic),
        ),
        (
            "unknown",
            worker_messages_errors_anchored_declined(&of_a_mark_job, SOURCE, "unknown"),
            Some(FailureClass::Deterministic),
        ),
    ] {
        let rig = Rig::of_pdf(json!({ "kind": kind }));
        let (ran, model) = read(&rig).await;
        assert_eq!(
            (ran.failure().words(), ran.failure().class()),
            (words, class)
        );
        assert_eq!(
            (reads(&rig), model.asked()),
            (vec!["anchored text"], vec![])
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_pdf_whose_text_the_gateway_refuses_to_give_fails_the_job_by_the_refusal_s_status_and_words()
 {
    for (status, class) in [
        (503, FailureClass::Transient),
        (403, FailureClass::Deterministic),
    ] {
        let rig = Rig::of_pdf(json!({ "kind": "not-yet" }));
        rig.answer_texts(vec![Err(TransportError::of_status(
            "The Archivist cannot be reached",
            status,
            None,
        ))]);

        let (ran, model) = read(&rig).await;

        assert_eq!(
            (ran.failure().words(), ran.failure().class()),
            ("The Archivist cannot be reached".to_owned(), Some(class))
        );
        assert_eq!(
            (reads(&rig), model.asked()),
            (vec!["anchored text"], vec![])
        );
    }
}

// ── J2: `none`, the job is not done ─────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_type_with_no_text_fails_the_job_as_unextractable_and_nothing_is_read() {
    // N3: no bytes are read. A resource that states no media type is said to have an unknown one.
    let of_a_mark_job = worker_messages_job_mark("highlighting");
    for (representations, named) in [
        (
            json!([{ "rel": "display", "mediaType": "application/zip" }]),
            "application/zip",
        ),
        (
            json!([{ "rel": "display", "mediaType": "image/png" }]),
            "image/png",
        ),
        (
            json!([{ "rel": "display", "mediaType": "application/x-obscure" }]),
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
