//! The citations of a PDF a `yield` job made: each claim found again in the
//! PDF's own text, which is the Smelter's, where the compiler says the claim
//! ended. A citation is never made in the wrong place, and no citation that
//! cannot be made fails the job: by then its resource exists.

use serde_json::{Value, json};
use xynolog::errors::TransportError;
use xynolog::timing::GENERATED_TEXT_ASKS_COUNT;
use xynolog::types::AnchoredTextAnswer;
use xynolog_logging::testing::{logged_by, logging};
use xynolog_worker_typst::Landed;

use super::compiler::{Compiler, landing_of};
use super::made::{
    DoesYieldJobs, NEW, cited, citing as citing_body, complete, context, context_showing, creating,
    generating, pdf_job,
};
use super::writer::Writer;
use xynolog_worker_jobs::testing::{
    JOB, Rig, SOURCE, instrument, quoted, says_nothing_of_its_making, selector,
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

/// The text of the PDF as the Smelter reads it back: a line is broken inside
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

fn extracted(text: &str, items: &[Value]) -> AnchoredTextAnswer {
    answer(json!({ "kind": "extracted", "method": "pdf-text-layer", "text": text, "items": items }))
}

fn answer(stated: Value) -> AnchoredTextAnswer {
    serde_json::from_value(stated).expect("an answer")
}

fn not_yet() -> AnchoredTextAnswer {
    answer(json!({ "kind": "not-yet" }))
}

/// `RENDERED`, its second line where the compiler says the claim of `citing`
/// ended.
async fn rendered() -> AnchoredTextAnswer {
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

/// Does the job whose model writes `written`, whose PDF's text is answered so.
async fn cited_pdf(
    rig: &Rig,
    written: &str,
    answers: Vec<Result<AnchoredTextAnswer, TransportError>>,
) -> Value {
    rig.answer_texts(answers);
    rig.compiled(
        pdf_job(json!({ "cite": true })),
        &Writer::writing(&[written]),
        &Compiler::recording(),
    )
    .await
    .result()
}

/// What completes a job whose resource was made, of whose citations so many
/// were made and so many were not.
fn made_whole(citations: u64, dropped: u64) -> Value {
    json!({
        "resourceId": NEW, "resourceName": "Generated", "truncated": false,
        "citations": citations, "citationsDropped": dropped,
    })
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

    let result = cited_pdf(&rig, &citing().marked, vec![Ok(text)]).await;

    assert_eq!(result, made_whole(1, 0));
    assert_eq!(rig.text_asks(), 1);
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
    // The source's link, and then the citations as one batch.
    let commits = rig.commits();
    let resources: Vec<&str> = commits.iter().map(|(on, _)| on.as_str()).collect();
    assert_eq!(resources, [SOURCE, NEW]);
    assert_eq!(
        rig.instruments("mark:commit"),
        [json!(instrument()), json!(instrument())]
    );
    // The text is asked for once the job has said it is complete, and that is said once.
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

    cited_pdf(&rig, &written.marked, vec![Ok(twice)]).await;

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
    rig.answer_texts(vec![Ok(text)]);

    let made = rig
        .compiled(
            pdf_job(json!({ "cite": true, "context": context_showing(&["ann-1", "ann-2"]) })),
            &Writer::writing(&[&written.marked]),
            &Compiler::recording(),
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
    rig.answer_texts(vec![Ok(text)]);
    rig.compiled(
        pdf_job(json!({ "cite": true, "context": named })),
        &Writer::writing(&["See [[ctx-9]]."]),
        &Compiler::recording(),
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
    let result = cited_pdf(&rig, &written.marked, vec![Ok(text)]).await;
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
    let result = cited_pdf(&rig, &citing().marked, vec![Ok(text)]).await;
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

// ── a text that is not to be had ────────────────────────────────────────

const NO_TEXT: &str = "PDF citations dropped — the generated artifact's text is not to be had";

#[tokio::test]
async fn a_text_that_is_not_there_yet_is_asked_for_again_and_each_further_ask_is_reported() {
    let rig = Rig::for_a_job();
    let text = rendered().await;

    cited_pdf(
        &rig,
        &citing().marked,
        vec![Ok(not_yet()), Ok(not_yet()), Ok(text)],
    )
    .await;

    assert_eq!(rig.text_asks(), 3);
    assert_eq!(rig.citations().len(), 1);
    // What the job last said is said again before each further ask: a long silence reads as a stall.
    assert_eq!(
        rig.reports(),
        [
            generating(),
            creating(),
            complete(false),
            complete(false),
            complete(false)
        ]
    );
}

#[tokio::test]
async fn what_is_said_again_is_whether_the_document_is_whole() {
    let rig = Rig::for_a_job();
    let text = rendered().await;
    rig.answer_texts(vec![Ok(not_yet()), Ok(text)]);
    rig.compiled(
        pdf_job(json!({ "cite": true })),
        &Writer::cut_off(&citing().marked),
        &Compiler::recording(),
    )
    .await
    .result();
    assert_eq!(
        rig.reports(),
        [generating(), creating(), complete(true), complete(true)]
    );
}

#[tokio::test]
async fn logging_a_text_that_never_arrives() {
    logging();
    let rig = Rig::for_a_job();
    rig.content
        .seed_anchored_text(&xynolog::testing::as_id(NEW), not_yet());
    let result = cited_pdf(&rig, &citing_twice("old").marked, vec![]).await;
    assert_eq!(result, made_whole(0, 2));
    // Asked for as many times as the timing table states, and no more.
    assert_eq!(rig.text_asks(), GENERATED_TEXT_ASKS_COUNT);
    assert!(rig.citations().is_empty());
}

#[tokio::test]
async fn logging_a_text_the_smelter_declined() {
    logging();
    let rig = Rig::for_a_job();
    let declined = answer(json!({ "kind": "declined", "declined": "too-large" }));
    let result = cited_pdf(&rig, &citing().marked, vec![Ok(declined)]).await;
    assert_eq!((result, rig.text_asks()), (made_whole(0, 1), 1));
    assert!(rig.citations().is_empty());
}

#[tokio::test]
async fn logging_a_text_with_no_map() {
    logging();
    let rig = Rig::for_a_job();
    let absent = answer(json!({ "kind": "no-map" }));
    let result = cited_pdf(&rig, &citing().marked, vec![Ok(absent)]).await;
    assert_eq!((result, rig.text_asks()), (made_whole(0, 1), 1));
}

#[tokio::test]
async fn logging_a_text_of_a_resource_unknown() {
    logging();
    let rig = Rig::for_a_job();
    let absent = answer(json!({ "kind": "unknown" }));
    let result = cited_pdf(&rig, &citing().marked, vec![Ok(absent)]).await;
    assert_eq!((result, rig.text_asks()), (made_whole(0, 1), 1));
}

#[tokio::test]
async fn logging_a_text_that_could_not_be_asked_for() {
    logging();
    let rig = Rig::for_a_job();
    let refused = TransportError::of_status("The Archivist cannot be reached", 503, None);
    // Failing the job would lose its resource to whoever asked for it. The refusal is not asked past.
    let result = cited_pdf(&rig, &citing().marked, vec![Ok(not_yet()), Err(refused)]).await;
    assert_eq!((result, rig.text_asks()), (made_whole(0, 1), 2));
    assert!(rig.citations().is_empty());
}

#[test]
fn a_pdf_whose_text_is_not_to_be_had_has_its_citations_dropped_saying_why() {
    for (test, citations, reason) in [
        ("logging_a_text_that_never_arrives", 2, "not-yet"),
        ("logging_a_text_the_smelter_declined", 1, "too-large"),
        ("logging_a_text_with_no_map", 1, "no-map"),
        ("logging_a_text_of_a_resource_unknown", 1, "unknown"),
        (
            "logging_a_text_that_could_not_be_asked_for",
            1,
            "The Archivist cannot be reached",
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
