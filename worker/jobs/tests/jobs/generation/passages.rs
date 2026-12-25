//! What becomes of each citation a model writes in a text: the passage it
//! names where its mark names an annotation, the one annotation that two of
//! one claim come to, and how the job's result counts them.

use serde_json::{Value, json};
use tokio::time::Instant;
use xynolog::client::ClientTiming;
use xynolog::service_texts::archivist_messages_refusals_annotation_not_found;
use xynolog_logging::testing::{logged_by, logging};

use super::made::{DoesYieldJobs, NEW, cited, citing, context_showing, counted, job};
use super::writer::Writer;
use xynolog_worker_jobs::testing::{Rig, SOURCE};

const READ: &str = "browse:annotation-requested";
const COMMIT: &str = "mark:commit";

const UNREAD: &str =
    "Citation names its resource and no passage — the annotation it cites was not to be read";
const REPEATED: &str = "Citation token repeats a citation its claim already makes — dropped";

/// Does a job whose model is shown a passage of each of `annotations`, and
/// writes `document`. Answers how many citations its result says were made,
/// and how many it says were not.
async fn written(rig: &Rig, annotations: &[&str], document: &str) -> (u64, u64) {
    let stated = json!({ "cite": true, "context": context_showing(annotations) });
    let made = rig
        .written(job(stated), &Writer::writing(&[document]))
        .await;
    counted(&made.result())
}

/// The body of each citation made, in the document's order.
fn bodies(rig: &Rig) -> Vec<Value> {
    rig.citations()
        .iter()
        .map(|citation| citation["body"].clone())
        .collect()
}

/// The annotation each read asked for, with the resource it was asked for on.
fn read(rig: &Rig) -> Vec<Value> {
    rig.sent(READ)
}

fn on(resource: &str, annotation: &str) -> Value {
    json!({ "resourceId": resource, "annotationId": annotation })
}

/// The lines of `test` that warn, in order, each without its level.
fn warned(test: &str) -> Vec<Value> {
    logged_by(&format!("generation::passages::{test}"))
        .into_iter()
        .filter(|line| line["level"] == "warn")
        .map(|mut line| {
            line.remove("level");
            Value::Object(line)
        })
        .collect()
}

/// What is said of a citation of `annotation`, which the record does not hold.
fn not_there(annotation: &str) -> Value {
    json!({
        "message": UNREAD, "resourceId": "ctx-9", "annotationId": annotation,
        "reason": archivist_messages_refusals_annotation_not_found(),
    })
}

fn repeated(resource: &str) -> Value {
    json!({ "message": REPEATED, "resourceId": resource })
}

// ── Y7: the passage a citation names ────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_citation_of_an_annotation_names_the_passage_the_annotation_is_of() {
    let rig = Rig::for_a_job();
    let one = json!({ "type": "TextQuoteSelector", "exact": "Water boils" });
    let several = json!([
        { "type": "TextPositionSelector", "start": 5, "end": 18 },
        { "type": "TextQuoteSelector", "exact": "water freezes", "prefix": "Cold ", "suffix": "." },
    ]);
    rig.annotate(
        "ctx-9",
        "ann-1",
        json!({ "source": "ctx-9", "selector": one }),
    );
    rig.annotate(
        "ctx-9",
        "ann-2",
        json!({ "source": "ctx-9", "selector": several }),
    );

    let counts = written(
        &rig,
        &["ann-1", "ann-2"],
        "[[ctx-9/ann-2: Ice is cold]], [[ctx-9/ann-1, res-source: tea is hot]] and [[ctx-9/ann-1: so is soup]], says [[ctx-9]].",
    )
    .await;

    assert_eq!(counts, (5, 0));
    // The selector is the annotation's own, one or a list. A citation that names no annotation names no passage.
    assert_eq!(
        bodies(&rig),
        [
            citing("ctx-9", Some(&several)),
            citing("ctx-9", Some(&one)),
            citing(SOURCE, None),
            citing("ctx-9", Some(&one)),
            citing("ctx-9", None),
        ]
    );
    // Each is read once, however many claims cite it: after the source's link, and before the citations.
    assert_eq!(read(&rig), [on("ctx-9", "ann-1"), on("ctx-9", "ann-2")]);
    let sent: Vec<String> = rig
        .transport
        .emitted()
        .into_iter()
        .map(|frame| frame.bus_frame.channel)
        .filter(|channel| channel == READ || channel == COMMIT)
        .collect();
    assert_eq!(sent, [COMMIT, READ, READ, COMMIT]);
}

#[tokio::test(start_paused = true)]
async fn logging_annotations_of_a_resource_as_a_whole() {
    logging();
    let rig = Rig::for_a_job();
    rig.annotate("ctx-9", "ann-1", json!("ctx-9"));
    rig.annotate("ctx-9", "ann-2", json!({ "source": "ctx-9" }));
    let document = "[[ctx-9/ann-1: Tea is hot]], and [[ctx-9/ann-2: ice is cold]].";
    let counts = written(&rig, &["ann-1", "ann-2"], document).await;
    assert_eq!(counts, (2, 0));
    assert_eq!(bodies(&rig), [citing("ctx-9", None), citing("ctx-9", None)]);
}

#[test]
fn an_annotation_of_a_resource_as_a_whole_has_no_passage_to_name_and_is_not_warned_of() {
    let warned = warned("logging_annotations_of_a_resource_as_a_whole");
    assert_eq!(warned, Vec::<Value>::new());
}

#[tokio::test(start_paused = true)]
async fn logging_an_annotation_the_record_does_not_hold() {
    logging();
    let rig = Rig::for_a_job();
    let kept = json!({ "type": "TextQuoteSelector", "exact": "Water freezes" });
    rig.annotate(
        "ctx-9",
        "ann-kept",
        json!({ "source": "ctx-9", "selector": kept }),
    );
    let document = "[[ctx-9/ann-gone: Tea is hot]], [[ctx-9/ann-kept: ice is cold]] and [[ctx-9/ann-gone: so is snow]].";
    let counts = written(&rig, &["ann-gone", "ann-kept"], document).await;
    // The citation is made all the same, and names the resource alone.
    assert_eq!(counts, (3, 0));
    assert_eq!(
        bodies(&rig),
        [
            citing("ctx-9", None),
            citing("ctx-9", Some(&kept)),
            citing("ctx-9", None)
        ]
    );
    assert_eq!(read(&rig).len(), 2);
}

#[test]
fn each_citation_of_an_annotation_that_is_not_there_is_said_to_name_no_passage() {
    assert_eq!(
        warned("logging_an_annotation_the_record_does_not_hold"),
        [not_there("ann-gone"), not_there("ann-gone")]
    );
}

#[tokio::test(start_paused = true)]
async fn logging_annotations_that_are_not_answered_for() {
    logging();
    let rig = Rig::for_a_job();
    let _untaken = rig.hold(READ);
    let begun = Instant::now();
    let document =
        "[[ctx-9/ann-1: Tea is hot]], [[ctx-9/ann-2: ice is cold]], [[ctx-9/ann-3: snow falls]].";

    let counts = written(&rig, &["ann-1", "ann-2", "ann-3"], document).await;

    // They are asked for together, so the job waits as long for three as it would for one.
    let (waited, bound) = (begun.elapsed(), ClientTiming::default().bus_request_timeout);
    assert!((bound..bound * 2).contains(&waited), "{waited:?}");
    assert_eq!(counts, (3, 0));
    let whole = citing("ctx-9", None);
    assert_eq!(bodies(&rig), [whole.clone(), whole.clone(), whole]);
}

#[test]
fn a_citation_of_an_annotation_that_is_not_answered_for_in_time_is_said_to_name_no_passage() {
    let warned = warned("logging_annotations_that_are_not_answered_for");
    assert!(
        warned.iter().all(|line| line["message"] == UNREAD),
        "{warned:?}"
    );
    let of: Vec<&Value> = warned.iter().map(|line| &line["annotationId"]).collect();
    assert_eq!(of, ["ann-1", "ann-2", "ann-3"]);
}

// ── Y7: the citations of one claim that come to one ─────────────────────

#[tokio::test(start_paused = true)]
async fn logging_a_claim_that_names_one_source_twice() {
    logging();
    let rig = Rig::for_a_job();
    let one = json!({ "type": "TextQuoteSelector", "exact": "Water boils" });
    let other = json!({ "type": "TextQuoteSelector", "exact": "Water freezes" });
    rig.annotate(
        "ctx-9",
        "ann-1",
        json!({ "source": "ctx-9", "selector": one }),
    );
    rig.annotate(
        "ctx-9",
        "ann-2",
        json!({ "source": "ctx-9", "selector": other }),
    );
    // Another annotation of the first one's passage, and one that is not there.
    rig.annotate(
        "ctx-9",
        "ann-3",
        json!({ "source": "ctx-9", "selector": one }),
    );
    let document = "[[res-source, res-source: Tea is hot]]. [[ctx-9, ctx-9/ann-gone: Ice is cold]]. [[ctx-9/ann-1, ctx-9/ann-2, ctx-9/ann-3: Snow falls]].";

    let counts = written(&rig, &["ann-1", "ann-2", "ann-3", "ann-gone"], document).await;

    // What it comes to is what decides: two passages of one source are two citations of it, and an annotation that was
    // not to be read is its resource over again.
    let citations = rig.citations();
    assert_eq!(
        cited(&citations),
        [
            (SOURCE, "Tea is hot"),
            ("ctx-9", "Ice is cold"),
            ("ctx-9", "Snow falls"),
            ("ctx-9", "Snow falls"),
        ]
    );
    assert_eq!(
        bodies(&rig),
        [
            citing(SOURCE, None),
            citing("ctx-9", None),
            citing("ctx-9", Some(&one)),
            citing("ctx-9", Some(&other)),
        ]
    );
    assert_eq!(counts, (4, 3));
}

#[test]
fn a_citation_its_claim_already_makes_is_dropped_saying_so() {
    assert_eq!(
        warned("logging_a_claim_that_names_one_source_twice"),
        [
            repeated(SOURCE),
            not_there("ann-gone"),
            repeated("ctx-9"),
            repeated("ctx-9")
        ]
    );
}

// ── Y8: how the result counts them ──────────────────────────────────────

/// Each id of each mark the document has is one citation, made or dropped.
#[tokio::test(start_paused = true)]
async fn a_job_s_result_counts_the_citations_made_and_those_that_were_not() {
    for (document, counts) in [
        ("Nothing is cited.", (0, 0)),
        ("[[ctx-9, res-source: Tea is hot]].", (2, 0)),
        ("[[ctx-9: Tea]] is [[ctx-9: Tea]].", (2, 0)),
        ("As [[ctx-9]] says, [[nowhere]].", (1, 1)),
        ("[[ctx-9, nowhere, ctx-9/ann-unshown: Tea is hot]].", (1, 2)),
        // A mark whose claim is empty is as many without a claim as it names sources.
        ("Tea. [[nowhere, ctx-9, nowhere-else: ]]", (1, 2)),
        // What is no mark stays in the document, and is no citation.
        ("[[ctx-9 tea]], [[ctx-9/: tea]] and [[ctx-9: tea", (0, 0)),
        // A mark outside the fence around a document is not in what is uploaded.
        ("```markdown\n[[ctx-9: Tea]].\n```\n[[ctx-9: Ice]].", (1, 0)),
    ] {
        let rig = Rig::for_a_job();
        assert_eq!(written(&rig, &[], document).await, counts, "{document}");
        assert_eq!(rig.citations().len() as u64, counts.0, "{document}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_document_the_model_was_cut_off_in_counts_the_marks_it_finished() {
    let rig = Rig::for_a_job();
    let made = rig
        .written(
            job(json!({ "cite": true })),
            &Writer::cut_off("[[ctx-9: Tea is hot]], and [[ctx-9: ice"),
        )
        .await;
    assert_eq!(
        made.result(),
        json!({
            "resourceId": NEW, "resourceName": "Generated", "truncated": true,
            "citations": 1, "citationsDropped": 0,
        })
    );
}

#[tokio::test(start_paused = true)]
async fn without_cite_no_citation_is_counted() {
    let rig = Rig::for_a_job();
    let made = rig
        .written(job(json!({})), &Writer::writing(&["As [[ctx-9]] says."]))
        .await;
    assert_eq!(counted(&made.result()), (0, 0));
}
