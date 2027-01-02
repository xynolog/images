//! A `yield` job that gives a resource its text (WORKER-SERVICE.md § Giving a
//! resource its text): what it finds to do, what it adds, what it says as it
//! goes, and how it ends.

use std::time::Duration;

use bytes::Bytes;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::time::sleep;
use xynolog::claims::{Claims, HeldJob, HeldYieldJob};
use xynolog::errors::TransportError;
use xynolog::service_texts::{
    worker_messages_errors_document_overdue, worker_messages_errors_reader_ended_again,
    worker_messages_errors_reader_unstarted, worker_messages_job_yield,
};
use xynolog::testing::ContentCall;
use xynolog::timing::INFERENCE_HEARTBEAT;
use xynolog::types::{ExtractionOutcome, FailureClass, JobAttempt, JobId, YieldJobParams};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_pdf_text::extraction::{
    Extraction, ExtractionFailed, LARGEST_PDF_BYTES, PdfExtractor, ReadsPdfs,
};
use xynolog_pdf_text::ocr_engine::OcrRead;
use xynolog_pdf_text::pdf_reader::{Matrix, Pixels};
use xynolog_pdf_text::program::ProgramFailed;
use xynolog_pdf_text::scripted::{
    ENGINE, READER, ScriptedDocument, ScriptedImage, ScriptedOcrEngine, ScriptedPage,
    ScriptedPdfReader, ScriptedTexts, installed,
};
use xynolog_worker_jobs::text::give_text;
use xynolog_worker_jobs::work::Stood;

use crate::generation::made::Made;
use xynolog_worker_jobs::testing::{
    JOB, PDF, Rig, SOURCE, given_by_another, hold_file, report, sent_between_threads, source,
};

const PDF_TYPE: &str = "application/pdf";

/// A checksum of no bytes here.
fn of_other_bytes() -> String {
    "0".repeat(64)
}

/// A text of one word.
fn a_text() -> ExtractionOutcome {
    outcome(json!({
        "kind": "extracted", "method": "pdf-text-layer", "text": "alpha",
        "items": [{
            "start": 0, "end": 5, "page": 1, "x": 72, "y": 720, "width": 40, "height": 12,
        }],
    }))
}

fn declined(reason: &str) -> ExtractionOutcome {
    outcome(json!({ "kind": "declined", "declined": reason }))
}

fn outcome(stated: Value) -> ExtractionOutcome {
    serde_json::from_value(stated).expect("an outcome")
}

/// The display's checksum, as the gateway holds it.
fn display_s(rig: &Rig) -> String {
    let [display, ..] = &rig.content.representations(&source())[..] else {
        panic!("the resource is held")
    };
    display.checksum.clone()
}

/// What a job says that added a text, or found that it had nothing to add.
fn done(became: &str, checksum: &str) -> Value {
    json!({ "anchoredText": became, "contentChecksum": checksum })
}

/// A job for the text of a PDF, in place of the one `replaces` names; and the
/// claiming it is held by.
async fn wanted(rig: &Rig, replaces: Option<&str>) -> (Claims, HeldYieldJob) {
    let mut params = json!({ "yields": "anchored-text", "mediaType": PDF_TYPE });
    if let Some(replaces) = replaces {
        params["replaces"] = json!(replaces);
    }
    match rig.handed_over("yield", params, json!({})).await {
        (claims, HeldJob::Yield(job)) => (claims, job),
        (_, HeldJob::Mark(_)) => panic!("a mark job was handed over"),
    }
}

/// Do the job `held` is, with what `readers` read.
async fn given(rig: &Rig, held: &HeldYieldJob, readers: &dyn ReadsPdfs) -> Made {
    let YieldJobParams::AnchoredTextJobParams(params) = held.description() else {
        panic!("the job is for a text")
    };
    let stood = Stood::of(held.record());
    let giving = give_text(&rig.client, held, params, &stood, readers);
    let made = Made(sent_between_threads(giving).await);
    // One the gateway refuses was sent, and is no text it holds.
    let refused = made.0.is_err();
    assert!(stood.has_sent() || rig.texts().is_empty());
    assert!(refused || stood.has_sent() == !rig.texts().is_empty());
    made
}

/// Do a job for the text of `rig`'s PDF.
async fn doing(rig: &Rig, readers: &dyn ReadsPdfs) -> Made {
    let (_claims, held) = wanted(rig, None).await;
    given(rig, &held, readers).await
}

/// How often the display's bytes were read.
fn reads(rig: &Rig) -> usize {
    let calls = rig.content.calls();
    let read = |call: &&ContentCall| matches!(call, ContentCall::GetBinaryStream { .. });
    calls.iter().filter(read).count()
}

fn loading() -> Value {
    report(10, json!({ "code": "loading" }), json!({}))
}

fn analyzing(percentage: u64) -> Value {
    report(percentage, json!({ "code": "analyzing" }), json!({}))
}

// ── with nothing to do ──────────────────────────────────────────────────

/// Holds that the job completed with `result` and nothing was read, said or
/// added.
async fn does_nothing(rig: &Rig, replaces: Option<&str>, result: Value) {
    let readers = ScriptedTexts::default();
    let (_claims, held) = wanted(rig, replaces).await;
    assert_eq!(given(rig, &held, &readers).await.result(), result);
    assert_eq!((reads(rig), rig.reports()), (0, vec![]));
    assert!(rig.texts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_resource_that_is_not_what_its_job_was_asked_for_is_given_nothing() {
    // W2 and W10: the content is named where the record names it.
    let rig = Rig::of("alpha beta");
    let checksum = display_s(&rig);
    does_nothing(&rig, None, done("other-media-type", &checksum)).await;
    let rig = Rig::for_a_job();
    rig.describe(&[
        json!({ "rel": "source", "mediaType": PDF_TYPE, "checksum": of_other_bytes() }),
    ]);
    does_nothing(&rig, None, json!({ "anchoredText": "other-media-type" })).await;
}

#[tokio::test(start_paused = true)]
async fn a_pdf_that_has_a_text_other_than_the_one_to_replace_is_given_none() {
    // W2, whatever that text says.
    for text in [a_text(), declined("corrupt")] {
        let rig = Rig::of_pdf();
        rig.give_text(&source(), &text, None);
        let there = done("already-there", &display_s(&rig));
        does_nothing(&rig, None, there.clone()).await;
        does_nothing(&rig, Some(&of_other_bytes()), there).await;
    }
}

// ── a text, added ───────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_pdf_is_given_the_text_read_of_its_bytes_by_what_read_them_for_the_job() {
    // W8. The media type is the job's, whatever parameters it states.
    let rig = Rig::for_a_job();
    rig.hold_file(&source(), "application/pdf; version=1.7", PDF);
    let readers = ScriptedTexts::new([Ok(Extraction::Read {
        outcome: a_text(),
        read_with: vec![installed(READER), installed(ENGINE)],
    })]);

    let made = doing(&rig, &readers).await;

    assert_eq!(made.result(), done("added", &display_s(&rig)));
    assert_eq!((readers.handed(), reads(&rig)), (vec![PDF.to_vec()], 1));
    let [text] = &rig.texts()[..] else {
        panic!("one text")
    };
    assert_eq!(text.resource_id.as_str(), SOURCE);
    assert_eq!(text.request.content_checksum, display_s(&rig));
    assert_eq!(text.request.replaces, None);
    assert_eq!(text.request.job_id.as_ref().map(JobId::as_str), Some(JOB));
    assert_eq!(text.request.attempt, Some(JobAttempt(1)));
    assert_eq!(
        json!(text.request.instrument),
        json!([{ "name": READER, "version": "1.0" }, { "name": ENGINE, "version": "1.0" }])
    );
    assert_eq!(text.file["text"], "alpha");
    // Nothing is said of its being done but by its end (W11), and nowhere to go on from (W12).
    assert_eq!(rig.reports(), [loading()]);
    assert!(rig.sent("job:checkpoint").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_decline_is_added_as_a_text_is_and_is_the_job_s_result() {
    // W10.
    for reason in [
        "encrypted",
        "corrupt",
        "no-text-layer",
        "too-large",
        "language-not-taken",
    ] {
        let rig = Rig::of_pdf();
        let made = doing(&rig, &ScriptedTexts::of([declined(reason)])).await;
        assert_eq!(
            made.result(),
            json!({ "declined": true, "reason": reason, "contentChecksum": display_s(&rig) })
        );
        assert_eq!(rig.texts()[0].file, json!({ "declined": reason }));
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_is_in_place_of_the_one_its_pdf_has_whatever_the_job_named() {
    // W8.
    let rig = Rig::of_pdf();
    let had = rig.give_text(&source(), &declined("corrupt"), None);
    let (_claims, held) = wanted(&rig, Some(&had)).await;
    let made = given(&rig, &held, &ScriptedTexts::of([a_text()])).await;
    assert_eq!(made.result()["anchoredText"], "added");
    assert_eq!(rig.texts()[0].request.replaces, Some(had));

    let rig = Rig::of_pdf();
    let (_claims, held) = wanted(&rig, Some(&of_other_bytes())).await;
    let made = given(&rig, &held, &ScriptedTexts::of([a_text()])).await;
    assert_eq!(made.result()["anchoredText"], "added");
    assert_eq!(rig.texts()[0].request.replaces, None);
}

// ── the language its images are read in ─────────────────────────

/// A PDF as the record describes it, in the language `tag` names.
fn described_in(tag: &str, checksum: &str) -> Value {
    let mut display = described(PDF_TYPE, checksum);
    display["language"] = json!(tag);
    display
}

#[tokio::test(start_paused = true)]
async fn a_pdf_is_read_in_the_language_the_record_states_of_its_display() {
    // W4. The tag is handed on as it was stated.
    for (stated, language) in [(None, None), (Some("de-CH"), Some("de-CH"))] {
        let rig = Rig::of_pdf();
        if let Some(tag) = stated {
            rig.describe(&[
                described_in(tag, &display_s(&rig)),
                json!({ "rel": "source", "mediaType": "text/plain", "checksum": of_other_bytes(), "language": "fr" }),
            ]);
        }
        let readers = ScriptedTexts::of([a_text()]);
        let made = doing(&rig, &readers).await;
        assert_eq!(made.result(), done("added", &display_s(&rig)));
        assert_eq!(readers.languages(), [language.map(str::to_owned)]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_pdf_given_other_content_is_read_in_the_language_of_the_content_that_is_read() {
    // W3 and W4.
    let rig = Rig::of_pdf();
    rig.describe(&[described_in("de", &display_s(&rig))]);
    rig.describe_after(0, &[described_in("fr", &of_other_bytes())]);
    let readers = ScriptedTexts::of([a_text()]);
    let made = doing(&rig, &readers).await;
    assert_eq!(made.result(), done("added", &display_s(&rig)));
    assert_eq!(readers.languages(), [Some("de".to_owned())]);
}

// ── bytes that are not those the record described ───────────────────────

fn described(media_type: &str, checksum: &str) -> Value {
    json!({ "rel": "display", "mediaType": media_type, "checksum": checksum })
}

#[tokio::test(start_paused = true)]
async fn bytes_that_are_not_the_ones_described_are_gone_by_as_the_record_describes_them_then() {
    // W3. The PDF was given other content between its description and its bytes: it goes by the text that has.
    let changed = [described(PDF_TYPE, &of_other_bytes())];
    let rig = Rig::of_pdf();
    let had = rig.give_text(&source(), &declined("corrupt"), None);
    rig.describe_after(0, &changed);
    let (_claims, held) = wanted(&rig, Some(&had)).await;
    let made = given(&rig, &held, &ScriptedTexts::of([a_text()])).await;
    assert_eq!(made.result(), done("added", &display_s(&rig)));
    assert_eq!(rig.texts()[0].request.replaces, Some(had));
    assert_eq!(rig.sent("browse:resource-requested").len(), 2);

    // Where that leaves nothing to do, the content named is the one that was read.
    let rig = Rig::of_pdf();
    rig.give_text(&source(), &a_text(), None);
    rig.describe_after(0, &changed);
    ends_unread(&rig, done("already-there", &display_s(&rig))).await;
    let rig = Rig::of("alpha beta");
    rig.describe_after(0, &changed);
    ends_unread(&rig, done("other-media-type", &display_s(&rig))).await;
}

#[tokio::test(start_paused = true)]
async fn bytes_the_record_does_not_have_are_given_no_text() {
    // W3: a file saved in place, and not yet recorded.
    let rig = Rig::of_pdf();
    rig.describe(&[described(PDF_TYPE, &of_other_bytes())]);
    ends_unread(&rig, json!({ "anchoredText": "content-unrecorded" })).await;
    assert_eq!(rig.sent("browse:resource-requested").len(), 2);
}

/// Holds that the job read the display's bytes, had them read for no text, and
/// completed with `result`.
async fn ends_unread(rig: &Rig, result: Value) {
    let made = doing(rig, &ScriptedTexts::default()).await;
    assert_eq!((made.result(), reads(rig)), (result, 1));
    assert!(rig.texts().is_empty());
    assert_eq!(rig.reports(), [loading()]);
}

#[tokio::test(start_paused = true)]
async fn a_pdf_of_the_most_that_is_read_is_read_and_one_a_byte_over_is_declined_by_its_checksum() {
    // W3.
    const PIECE: usize = 4 * 1024 * 1024;
    let zeros = Bytes::from(vec![0; PIECE]);
    let pieces: Vec<Bytes> = vec![zeros; LARGEST_PDF_BYTES / PIECE];
    assert_eq!(pieces.len() * PIECE, LARGEST_PDF_BYTES);
    let mut digest = Sha256::new();
    for piece in &pieces {
        digest.update(piece);
    }
    let over = [pieces.clone(), vec![Bytes::from_static(b"\0")]].concat();
    let over_s = digest.clone().chain_update(b"\0").finalize();
    for (pieces, checksum, handed) in [
        (pieces, digest.finalize(), vec![LARGEST_PDF_BYTES]),
        (over, over_s, vec![]),
    ] {
        let checksum: String = checksum.iter().map(|byte| format!("{byte:02x}")).collect();
        let rig = Rig::of_pdf();
        rig.describe(&[described(PDF_TYPE, &checksum)]);
        rig.stream(pieces);
        // The gateway here has other bytes, and would refuse a text of these.
        rig.as_a_text_is_sent(|held| hold_file(held, &source(), PDF_TYPE, b"%PDF other"));
        rig.refuse_a_text(TransportError::of_status("not kept", 503, None));
        let readers = ScriptedTexts::of([declined("too-large")]);

        let made = doing(&rig, &readers).await;

        assert_eq!(made.failure().words(), "not kept");
        assert_eq!(readers.lengths(), handed);
    }
}

// ── what fails it ───────────────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_reader_that_fails_twice_or_does_not_start_or_takes_too_long_fails_the_job_in_no_class() {
    // W6. None of it says anything of the document, so nothing is added.
    let job = worker_messages_job_yield("anchored-text");
    let why = || "why it did".to_owned();
    let program = ENGINE;
    for (failed, words) in [
        (
            ExtractionFailed::Unstarted {
                program,
                why: why(),
            },
            worker_messages_errors_reader_unstarted(&job, SOURCE, program, &why()),
        ),
        (
            ExtractionFailed::EndedAgain {
                program,
                why: why(),
            },
            worker_messages_errors_reader_ended_again(&job, SOURCE, program, &why()),
        ),
        (
            ExtractionFailed::Overdue { pages: 12 },
            worker_messages_errors_document_overdue(&job, SOURCE, "12"),
        ),
    ] {
        let rig = Rig::of_pdf();
        let made = doing(&rig, &ScriptedTexts::new([Err(failed)])).await;
        assert_eq!(
            (made.failure().words(), made.failure().class()),
            (words, None)
        );
        assert!(rig.texts().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_addition_the_gateway_refuses_fails_the_job_in_its_words_and_in_no_class() {
    // W9.
    for status in [400, 403, 503] {
        let rig = Rig::of_pdf();
        let message = "The Archivist cannot be reached";
        rig.refuse_a_text(TransportError::of_status(message, status, None));
        let made = doing(&rig, &ScriptedTexts::of([a_text()])).await;
        assert_eq!(
            (made.failure().words().as_str(), made.failure().class()),
            (message, None)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_text_somebody_else_added_meanwhile_stands() {
    // W9.
    let rig = Rig::of_pdf();
    rig.as_a_text_is_sent(|held| {
        given_by_another(held, &source(), &declined("corrupt"), None);
    });
    let made = doing(&rig, &ScriptedTexts::of([a_text()])).await;
    assert_eq!(made.result(), done("already-there", &display_s(&rig)));
    assert_eq!(rig.texts().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_resource_the_record_does_not_have_or_whose_bytes_are_not_given_fails_the_job_as_any_job()
{
    // N8.
    let rig = Rig::for_a_job();
    let made = doing(&rig, &ScriptedTexts::default()).await;
    let words = made.failure().words();
    assert!(
        words.contains(&format!("Resource not found: {SOURCE}")),
        "{words}"
    );
    assert_eq!(made.failure().class(), None);
    assert_eq!(rig.reports(), Vec::<Value>::new());

    let rig = Rig::of_pdf();
    rig.refuse_a_read(TransportError::of_status("not now", 503, None));
    let made = doing(&rig, &ScriptedTexts::default()).await;
    assert_eq!(
        (made.failure().words().as_str(), made.failure().class()),
        ("not now", Some(FailureClass::Transient))
    );
}

// ── page by page ────────────────────────────────────────────────────────

/// The pixels of a page's scan, 10 by 10.
fn pixels() -> Pixels {
    Pixels::new(10, 10, vec![7; 300]).expect("three bytes for each pixel")
}

/// A PDF of three pages, each of them an image of nothing that is read, which
/// an engine that takes `takes` reads.
fn three_scans(takes: Duration) -> PdfExtractor<ScriptedPdfReader, ScriptedOcrEngine> {
    let scan = ScriptedImage {
        width: 10,
        height: 10,
        matrix: Matrix {
            a: 612.0,
            b: 0.0,
            c: 0.0,
            d: 792.0,
            e: 0.0,
            f: 0.0,
        },
        pixels: Some(pixels()),
    };
    let page = ScriptedPage {
        images: vec![scan],
        ..ScriptedPage::default()
    };
    let document = ScriptedDocument {
        pages: vec![page; 3],
        ..ScriptedDocument::default()
    };
    let reads = [(pixels().rgb().to_vec(), OcrRead::default())];
    PdfExtractor::new(
        ScriptedPdfReader::new([(PDF.to_vec(), Ok(document))]),
        ScriptedOcrEngine::new(reads).taking(takes),
    )
}

#[tokio::test(start_paused = true)]
async fn each_page_that_is_read_is_reported_and_said_again_while_the_next_is_slow() {
    // W11.
    let rig = Rig::of_pdf();
    let a_page = INFERENCE_HEARTBEAT + INFERENCE_HEARTBEAT / 2;
    let made = doing(&rig, &three_scans(a_page)).await;
    assert_eq!(made.result()["reason"], "no-text-layer");
    let mut said = rig.reports();
    said.dedup();
    assert_eq!(
        said,
        [loading(), analyzing(38), analyzing(66), analyzing(95)]
    );
    // Each once as it came to be so, and again while the page after it was read.
    assert!(rig.reports().len() >= 7, "{:?}", rig.codes());
}

/// Has the job `held` is asked to stop, after `within` of it.
async fn stopped_within(rig: &Rig, held: &HeldYieldJob, within: Duration) {
    sleep(within).await;
    rig.asked_to_stop(held.cancelled()).await;
}

#[tokio::test(start_paused = true)]
async fn a_job_asked_to_stop_before_its_bytes_are_read_reads_none() {
    // Q6.
    let rig = Rig::of_pdf();
    let (_claims, held) = wanted(&rig, None).await;
    rig.asked_to_stop(held.cancelled()).await;
    given(&rig, &held, &ScriptedTexts::default())
        .await
        .was_released();
    assert_eq!((reads(&rig), rig.reports()), (0, vec![]));
}

#[tokio::test(start_paused = true)]
async fn a_job_asked_to_stop_while_a_page_is_read_stops_after_it_and_adds_nothing() {
    // Q5 and Q6.
    let rig = Rig::of_pdf();
    let a_page = Duration::from_secs(1);
    let readers = three_scans(a_page);
    let (_claims, held) = wanted(&rig, None).await;
    let (made, ()) = tokio::join!(
        given(&rig, &held, &readers),
        stopped_within(&rig, &held, a_page + a_page / 2)
    );
    made.was_released();
    assert_eq!(readers.engine().asked().len(), 2);
    assert!(rig.texts().is_empty());
    assert!(!rig.reports().contains(&analyzing(95)));
}

#[tokio::test(start_paused = true)]
async fn a_job_asked_to_stop_by_the_time_its_text_is_read_adds_nothing_and_one_whose_text_is_sent_is_done()
 {
    // Q6.
    let rig = Rig::of_pdf();
    let takes = Duration::from_secs(1);
    let readers = ScriptedTexts::of([a_text()]).taking(takes);
    let (_claims, held) = wanted(&rig, None).await;
    let (made, ()) = tokio::join!(
        given(&rig, &held, &readers),
        stopped_within(&rig, &held, takes / 2)
    );
    made.was_released();
    assert!(rig.texts().is_empty());

    let rig = Rig::of_pdf();
    let stop = rig.stopper();
    rig.as_a_text_is_sent(move |_| stop());
    let made = doing(&rig, &ScriptedTexts::of([a_text()])).await;
    assert_eq!(made.result()["anchoredText"], "added");
}

#[tokio::test(start_paused = true)]
async fn logging_a_reader_that_ends_early() {
    logging();
    let rig = Rig::of_pdf();
    let readers = three_scans(Duration::ZERO);
    let failed = ProgramFailed::Ended("signal 9".to_owned());
    readers.engine().fails(failed);
    doing(&rig, &readers).await.result();
}

#[test]
fn a_program_that_ends_early_is_started_again_which_is_logged() {
    // W6.
    let said = "text::logging_a_reader_that_ends_early";
    let lines: Vec<Value> = logged_by(said)
        .into_iter()
        .filter(|line| line.contains_key("program"))
        .map(Value::Object)
        .collect();
    let [line] = &lines[..] else {
        panic!("one line: {lines:?}")
    };
    assert_eq!(line["level"], "warn");
    assert_eq!(
        [
            &line["program"],
            &line["jobId"],
            &line["resourceId"],
            &line["error"]
        ],
        [ENGINE, JOB, SOURCE, "signal 9"]
    );
}
