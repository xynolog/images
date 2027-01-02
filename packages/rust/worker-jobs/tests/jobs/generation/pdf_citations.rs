//! The citations of a PDF a `yield` job made: each claim found again in the
//! PDF's own text, which the job gives it, where the compiler says the claim
//! ended. A citation is never made in the wrong place, and no citation that
//! cannot be made fails the job: by then its resource exists.

use std::time::Duration;

use serde_json::{Value, json};
use tokio::time::sleep;
use xynolog::errors::TransportError;
use xynolog::testing::as_id;
use xynolog::timing::INFERENCE_HEARTBEAT;
use xynolog::types::ExtractionOutcome;
use xynolog_logging::testing::{logged_by, logging};
use xynolog_pdf_text::extraction::ExtractionFailed;
use xynolog_pdf_text::scripted::{READER, ScriptedTexts};
use xynolog_typst::Landed;

use super::compiler::{Compiler, landing_of};
use super::made::{
    DoesYieldJobs, NEW, cited, citing as citing_body, complete, context, context_showing, creating,
    generating, pdf_job,
};
use super::writer::Writer;
use xynolog_worker_jobs::testing::{
    JOB, Rig, SOURCE, given_by_another, instrument, quoted, says_nothing_of_its_making, selector,
};

/// What a model writes, what is compiled of it, and its claims.
struct Written {
    marked: String,
    source: String,
    claims: Vec<String>,
}

/// One that cites `ctx-9` for `claim`, and `res-source` after it.
fn citing_twice(claim: &str) -> Written {
    let last = "Nothing else is said.";
    Written {
        marked: format!("It is [[ctx-9: {claim}]] today. [[{SOURCE}: {last}]]"),
        source: format!("It is {claim} today. {last}"),
        claims: vec![claim.to_owned(), last.to_owned()],
    }
}

/// One that cites `ctx-9` for a claim the PDF breaks.
fn citing() -> Written {
    let claim = "extraordinarily complicated";
    Written {
        marked: format!("It is [[ctx-9: {claim}]] today."),
        source: format!("It is {claim} today."),
        claims: vec![claim.to_owned()],
    }
}

/// The text of the PDF as it is read back: a line is broken inside
/// a word, which has lost its hyphen. The claim is its characters 6 to 35.
const RENDERED: &str = "It is extraor \ndinarily complicated today. Nothing else is said.";
const BROKEN_CLAIM: &str = "extraor \ndinarily complicated";

/// Where the compiler says each claim of `written` ended.
async fn landings(written: &Written) -> Vec<Landed> {
    let claims: Vec<&str> = written.claims.iter().map(String::as_str).collect();
    let landing = landing_of(&written.source, &claims)
        .await
        .expect("it compiles");
    landing
        .landed
        .into_iter()
        .map(|landed| landed.expect("a claim on a page with a height lands"))
        .collect()
}

/// An item of the characters `start` to `end` on `landed`'s page and line,
/// `size` points to each, placed so that the claim that ended at `landed` is `through` of them.
fn item(landed: &Landed, (start, end): (u64, u64), through: u64, size: f64) -> Value {
    json!({
        "start": start, "end": end, "page": landed.page,
        "x": landed.x - size * through as f64, "y": landed.y,
        "width": size * (end - start) as f64, "height": 12,
    })
}

fn extracted(text: &str, items: &[Value]) -> ExtractionOutcome {
    outcome(
        json!({ "kind": "extracted", "method": "pdf-text-layer", "text": text, "items": items }),
    )
}

fn outcome(stated: Value) -> ExtractionOutcome {
    serde_json::from_value(stated).expect("an outcome")
}

fn declined(reason: &str) -> ExtractionOutcome {
    outcome(json!({ "kind": "declined", "declined": reason }))
}

/// `RENDERED`, its second line where the compiler says the claim of `citing`
/// ended.
async fn rendered() -> ExtractionOutcome {
    let landed = landings(&citing()).await[0];
    let above = Landed {
        y: landed.y + 20.0,
        ..landed
    };
    extracted(
        RENDERED,
        &[
            item(&above, (0, 15), 15, 10.0),
            item(&landed, (15, 64), 20, 10.0),
        ],
    )
}

/// Does the job whose model writes `written`, and whose PDF `readers` read.
async fn cited_pdf(rig: &Rig, written: &str, readers: &ScriptedTexts) -> Value {
    rig.read_back(
        pdf_job(json!({ "cite": true })),
        &Writer::writing(&[written]),
        &Compiler::recording(),
        readers,
    )
    .await
    .result()
}

/// What completes a job whose resource was made, of whose citations so many
/// were made and so many were not.
fn made_whole(citations: u64, dropped: u64) -> Value {
    json!({ "truncated": false, "citations": citations, "citationsDropped": dropped })
}

/// The lines of `test` that say `message`.
fn saying(test: &str, message: &str) -> Vec<Value> {
    logged_by(&format!("generation::pdf_citations::{test}"))
        .into_iter()
        .filter(|line| line["message"] == message)
        .map(Value::Object)
        .collect()
}

// ── where a claim is ────────────────────────────────────────────────────

#[tokio::test]
async fn a_citation_is_anchored_where_the_claim_is_on_the_page_and_quotes_the_text_as_the_pdf_has_it()
 {
    let rig = Rig::for_a_job();
    let text = rendered().await;

    let result = cited_pdf(&rig, &citing().marked, &ScriptedTexts::of([text])).await;

    assert_eq!(result, made_whole(1, 0));
    let [citation] = &rig.citations()[..] else {
        panic!("one citation")
    };
    assert_eq!(citation["motivation"], "linking");
    assert_eq!(
        citation["body"],
        json!({ "type": "SpecificResource", "source": "ctx-9", "purpose": "linking" })
    );
    says_nothing_of_its_making(citation);
    // A rectangle for each of the two lines the claim is on, and then its quote: no offset into anything.
    let selectors = citation["target"]["selector"]
        .as_array()
        .expect("selectors");
    let kinds: Vec<&Value> = selectors.iter().map(|selector| &selector["type"]).collect();
    assert_eq!(
        kinds,
        ["FragmentSelector", "FragmentSelector", "TextQuoteSelector"]
    );
    // The words under the rectangles: the claim broken where its line is, and without its hyphen.
    assert_eq!(quoted(citation), BROKEN_CLAIM);
    // The citations are one batch.
    let commits = rig.commits();
    let resources: Vec<&str> = commits.iter().map(|(on, _)| on.as_str()).collect();
    assert_eq!(resources, [NEW]);
    assert_eq!(rig.instruments("mark:commit"), [json!(instrument())]);
    // The text is made once the job has said it is complete, and that is said once.
    assert_eq!(rig.reports(), [generating(), creating(), complete(false)]);
}

#[tokio::test]
async fn a_claim_the_pdf_has_twice_is_cited_at_the_place_the_compiler_says_it_ended() {
    // A search would take the first. Both are on the landed line's page, a line apart, and the second is where it ended.
    let written = Written {
        marked: "Radiant Matter was read.\\ [[ctx-9: Radiant Matter]] was cited.".to_owned(),
        source: "Radiant Matter was read.\\ Radiant Matter was cited.".to_owned(),
        // To the end of the second.
        claims: vec!["Radiant Matter was read.\\ Radiant Matter".to_owned()],
    };
    let landed = landings(&written).await[0];
    let above = Landed {
        y: landed.y + 20.0,
        ..landed
    };
    let twice = extracted(
        "Radiant Matter was read.\nRadiant Matter was cited.",
        &[
            item(&above, (0, 24), 14, 8.0),
            item(&landed, (25, 50), 14, 8.0),
        ],
    );
    let rig = Rig::for_a_job();

    cited_pdf(&rig, &written.marked, &ScriptedTexts::of([twice])).await;

    let [citation] = &rig.citations()[..] else {
        panic!("one citation")
    };
    assert_eq!(quoted(citation), "Radiant Matter");
    let fragment = selector(citation, "FragmentSelector").expect("a rectangle")["value"]
        .as_str()
        .expect("a fragment");
    let rectangle: Vec<f64> = fragment
        .split_once("viewrect=")
        .expect("a rectangle")
        .1
        .split(',')
        .map(|number| number.parse().expect("a number"))
        .collect();
    assert!((rectangle[1] - landed.y).abs() < 0.01, "{fragment}");
}

#[tokio::test]
async fn a_pdf_s_citation_names_the_passage_of_its_annotation_which_is_read_once_its_claim_is_found()
 {
    // Y7 and Y16. The text has the second claim alone, so the annotation of the first is not asked for.
    let last = "Nothing else is said.";
    let written = Written {
        marked: format!("It is [[ctx-9/ann-1: old]] today. [[ctx-9/ann-2: {last}]]"),
        source: format!("It is old today. {last}"),
        claims: vec!["old".to_owned(), last.to_owned()],
    };
    let landed = landings(&written).await[1];
    let text = extracted(last, &[item(&landed, (0, 21), 21, 10.0)]);
    let rig = Rig::for_a_job();
    let passage = json!({ "type": "TextQuoteSelector", "exact": "Water freezes" });
    for annotation in ["ann-1", "ann-2"] {
        let target = json!({ "source": "ctx-9", "selector": passage });
        rig.annotate("ctx-9", annotation, target);
    }

    let made = rig
        .read_back(
            pdf_job(json!({ "cite": true, "context": context_showing(&["ann-1", "ann-2"]) })),
            &Writer::writing(&[&written.marked]),
            &Compiler::recording(),
            &ScriptedTexts::of([text]),
        )
        .await;

    assert_eq!(made.result(), made_whole(1, 1));
    let citations = rig.citations();
    assert_eq!(cited(&citations), [("ctx-9", last)]);
    assert_eq!(citations[0]["body"], citing_body("ctx-9", Some(&passage)));
    assert_eq!(
        rig.sent("browse:annotation-requested"),
        [json!({ "resourceId": "ctx-9", "annotationId": "ann-2" })]
    );
}

#[tokio::test]
async fn a_name_the_worker_wrote_after_backslashes_is_found_as_the_pdf_has_it() {
    let mut named = context();
    named["graph"]["nodes"][1]["label"] = json!("Notes (1879)");
    let landing = landing_of("See Notes \\(1879\\).", &["Notes \\(1879\\)"]).await;
    let landed = landing.expect("it compiles").landed[0].expect("the name lands");
    let text = extracted("See Notes (1879).", &[item(&landed, (0, 17), 16, 6.0)]);
    let rig = Rig::for_a_job();
    rig.read_back(
        pdf_job(json!({ "cite": true, "context": named })),
        &Writer::writing(&["See [[ctx-9]]."]),
        &Compiler::recording(),
        &ScriptedTexts::of([text]),
    )
    .await
    .result();
    assert_eq!(cited(&rig.citations()), [("ctx-9", "Notes (1879)")]);
}

// ── a claim at no place ─────────────────────────────────────────────────

const NOT_THERE: &str =
    "PDF citation dropped — the claim is not in the rendered text where the compiler says it ended";

#[tokio::test]
async fn logging_a_claim_the_text_does_not_have() {
    logging();
    let rig = Rig::for_a_job();
    let written = citing_twice(&"é".repeat(81));
    let last = landings(&written).await[1];
    let text = extracted("Nothing else is said.", &[item(&last, (0, 21), 21, 10.0)]);
    let result = cited_pdf(&rig, &written.marked, &ScriptedTexts::of([text])).await;
    assert_eq!(result, made_whole(1, 1));
    // The other claim's is made all the same.
    assert_eq!(cited(&rig.citations()), [(SOURCE, "Nothing else is said.")]);
}

#[test]
fn a_claim_the_text_does_not_have_is_dropped_saying_so() {
    assert_eq!(
        saying("logging_a_claim_the_text_does_not_have", NOT_THERE),
        [json!({
            "level": "warn", "message": NOT_THERE, "jobId": JOB, "resourceId": NEW,
            "citedResourceId": "ctx-9", "exactPreview": "é".repeat(80), "landedPage": "1",
        })]
    );
}

#[tokio::test]
async fn logging_a_claim_that_is_elsewhere() {
    logging();
    let rig = Rig::for_a_job();
    let landed = landings(&citing()).await[0];
    let elsewhere = Landed {
        page: landed.page + 1,
        ..landed
    };
    let text = extracted(RENDERED, &[item(&elsewhere, (0, 64), 35, 5.0)]);
    let result = cited_pdf(&rig, &citing().marked, &ScriptedTexts::of([text])).await;
    assert_eq!(result, made_whole(0, 1));
    assert!(rig.citations().is_empty());
}

#[test]
fn a_claim_the_text_has_where_the_compiler_does_not_say_it_ended_is_dropped_saying_where_that_is() {
    let [dropped] = &saying("logging_a_claim_that_is_elsewhere", NOT_THERE)[..] else {
        panic!("one line")
    };
    assert_eq!(
        (&dropped["citedResourceId"], &dropped["landedPage"]),
        (&json!("ctx-9"), &json!("1"))
    );
}

// ── a text somebody else gave it ────────────────────────────────────────

/// As the job sends the text it made, somebody else has given its PDF
/// `theirs`.
fn beaten_to_it(rig: &Rig, theirs: ExtractionOutcome) {
    rig.as_a_text_is_sent(move |held| {
        given_by_another(held, &as_id(NEW), &theirs, None);
    });
}

#[tokio::test]
async fn a_claim_is_found_in_the_text_somebody_else_gave_the_pdf_first_which_stands() {
    // W9. The job's own has the claim nowhere.
    let rig = Rig::for_a_job();
    beaten_to_it(&rig, rendered().await);
    let ours = ScriptedTexts::of([declined("no-text-layer")]);

    let result = cited_pdf(&rig, &citing().marked, &ours).await;

    assert_eq!(result, made_whole(1, 0));
    assert_eq!(quoted(&rig.citations()[0]), BROKEN_CLAIM);
    let [_, text] = &rig.content.representations(&as_id(NEW))[..] else {
        panic!("a PDF and its text")
    };
    assert_eq!(text.instrument, None);
    assert_eq!(rig.texts().len(), 1);
}

// ── while the text is made ──────────────────────────────────────────────

#[tokio::test]
async fn what_the_job_last_said_is_said_again_while_the_text_is_made() {
    // Y15: a long silence reads as a stall. What is said is whether the document is whole.
    for truncated in [false, true] {
        let rig = Rig::for_a_job();
        let marked = citing().marked;
        let writer = if truncated {
            Writer::cut_off(&marked)
        } else {
            Writer::writing(&[&marked])
        };
        let compiler = Compiler::recording();
        let takes = 2 * INFERENCE_HEARTBEAT + Duration::from_secs(1);
        let readers = ScriptedTexts::of([rendered().await]).taking(takes);
        let working = rig.read_back(
            pdf_job(json!({ "cite": true })),
            &writer,
            &compiler,
            &readers,
        );
        // The compiler is a program, which the time of a test says nothing to. It has ended by then.
        let pausing = async {
            while rig.uploads().is_empty() {
                sleep(Duration::from_millis(1)).await;
            }
            tokio::time::pause();
        };

        let (made, ()) = tokio::join!(working, pausing);
        tokio::time::resume();

        made.result();
        let complete = complete(truncated);
        assert_eq!(
            rig.reports(),
            [
                generating(),
                creating(),
                complete.clone(),
                complete.clone(),
                complete
            ]
        );
    }
}

// ── a text that is not to be had ────────────────────────────────────────

const NO_TEXT: &str = "PDF citations dropped — the generated artifact's text is not to be had";

/// The job whose PDF `readers` read made its resource, and nothing in it
/// cites.
async fn drops_what_it_cites(rig: &Rig, written: &Written, readers: &ScriptedTexts) {
    let result = cited_pdf(rig, &written.marked, readers).await;
    assert_eq!(result, made_whole(0, written.claims.len() as u64));
    assert!(rig.citations().is_empty());
}

#[tokio::test]
async fn logging_a_text_that_is_declined() {
    logging();
    let rig = Rig::for_a_job();
    let readers = ScriptedTexts::of([declined("too-large")]);
    drops_what_it_cites(&rig, &citing_twice("old"), &readers).await;
    // That there is none is what the resource says.
    assert_eq!(rig.texts()[0].file, json!({ "declined": "too-large" }));
}

fn failed(failed: ExtractionFailed) -> ScriptedTexts {
    ScriptedTexts::new([Err(failed)])
}

fn unstarted() -> ExtractionFailed {
    ExtractionFailed::Unstarted {
        program: READER,
        why: "no such file".to_owned(),
    }
}

#[tokio::test]
async fn logging_a_text_that_could_not_be_made() {
    logging();
    let rig = Rig::for_a_job();
    drops_what_it_cites(&rig, &citing(), &failed(unstarted())).await;
    assert!(rig.texts().is_empty());
}

#[tokio::test]
async fn logging_a_text_that_could_not_be_added() {
    logging();
    let rig = Rig::for_a_job();
    let message = "The Archivist cannot be reached";
    rig.refuse_a_text(TransportError::of_status(message, 503, None));
    let readers = ScriptedTexts::of([rendered().await]);
    drops_what_it_cites(&rig, &citing(), &readers).await;
}

#[tokio::test]
async fn logging_a_text_somebody_else_declined() {
    logging();
    let rig = Rig::for_a_job();
    beaten_to_it(&rig, declined("corrupt"));
    let readers = ScriptedTexts::of([rendered().await]);
    drops_what_it_cites(&rig, &citing(), &readers).await;
}

#[tokio::test]
async fn logging_a_text_of_what_the_pdf_was_before() {
    logging();
    let rig = Rig::for_a_job();
    beaten_to_it(&rig, rendered().await);
    // It is given other content once the text that is there was asked for.
    let other = json!({
        "rel": "display", "mediaType": "application/pdf", "checksum": "0".repeat(64),
    });
    rig.describe_after(1, &[other]);
    let readers = ScriptedTexts::of([declined("no-text-layer")]);
    drops_what_it_cites(&rig, &citing(), &readers).await;
}

#[tokio::test]
async fn logging_a_text_somebody_else_took_away_with_its_pdf() {
    logging();
    let rig = Rig::for_a_job();
    beaten_to_it(&rig, rendered().await);
    rig.describe_after(
        0,
        &[json!({ "rel": "display", "mediaType": "text/plain", "checksum": "ab12" })],
    );
    let readers = ScriptedTexts::of([declined("no-text-layer")]);
    drops_what_it_cites(&rig, &citing(), &readers).await;
}

#[test]
fn a_pdf_whose_text_is_not_to_be_had_has_its_citations_dropped_saying_why() {
    let unstarted = unstarted().to_string();
    for (test, citations, reason) in [
        ("logging_a_text_that_is_declined", 2, "too-large"),
        ("logging_a_text_that_could_not_be_made", 1, &unstarted),
        (
            "logging_a_text_that_could_not_be_added",
            1,
            "The Archivist cannot be reached",
        ),
        ("logging_a_text_somebody_else_declined", 1, "corrupt"),
        (
            "logging_a_text_of_what_the_pdf_was_before",
            1,
            "other-content",
        ),
        (
            "logging_a_text_somebody_else_took_away_with_its_pdf",
            1,
            "no-map",
        ),
    ] {
        assert_eq!(
            saying(test, NO_TEXT),
            [json!({
                "level": "warn", "message": NO_TEXT, "jobId": JOB, "resourceId": NEW,
                "citations": citations.to_string(), "reason": reason,
            })],
            "{test}"
        );
    }
}

#[tokio::test]
async fn logging_no_text_where_nothing_cites() {
    logging();
    let rig = Rig::for_a_job();
    let readers = failed(unstarted());
    rig.read_back(
        pdf_job(json!({})),
        &Writer::writing(&["= Title"]),
        &Compiler::recording(),
        &readers,
    )
    .await
    .result();
}

#[test]
fn a_pdf_that_is_given_no_text_and_cites_nothing_is_said_to_have_none() {
    let test = "logging_no_text_where_nothing_cites";
    let said = "The generated PDF was given no text";
    assert_eq!(
        saying(test, said),
        [json!({
            "level": "warn", "message": said, "jobId": JOB, "resourceId": NEW,
            "reason": unstarted().to_string(),
        })]
    );
    assert_eq!(saying(test, NO_TEXT), Vec::<Value>::new());
}
