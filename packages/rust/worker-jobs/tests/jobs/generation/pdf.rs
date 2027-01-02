//! A `yield` job for a PDF: the Typst the model writes, compiled by the
//! program itself, handed back where it does not compile, and marked where
//! it cites.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

use serde_json::{Value, json};
use tokio::time::{sleep, timeout};
use xynolog::testing::ContentCall;
use xynolog::timing::{INFERENCE_HEARTBEAT, MAX_GENERATED_BYTES_COUNT};
use xynolog::types::{JobId, SupportedMediaType};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_pdf_text::scripted::{READER, ScriptedTexts};
use xynolog_typst::TypstCompiler;
use xynolog_worker_jobs::failure::WorkError;
use xynolog_worker_jobs::generation::prompt::{Repair, generation_prompt};

use super::compiler::{Compiler, landing_of, pdf_of, refusal_of};
use super::made::{
    DoesYieldJobs, NEW, complete, counted, creating, generating, over_budget, params_of, pdf_job,
};
use super::writer::Writer;
use xynolog_worker_jobs::testing::{JOB, Rig, SOURCE};

/// A source that cites once, by a bare mark.
const CITING: &str = "= Answer\nParis is the capital of France, says [[ctx-9]].";
/// It, resolved: the mark is its source's name.
const CITED: &str = "= Answer\nParis is the capital of France, says Context Doc.";

/// The prompt of `job` for a PDF, which hands back the source that failed and
/// what the compiler said of it.
fn repairing(job: &Value, source: &str, error: &str) -> String {
    let repair = Repair {
        source: source.to_owned(),
        error: error.to_owned(),
    };
    generation_prompt(
        &params_of(job),
        SupportedMediaType::ApplicationPdf,
        Some(&repair),
    )
    .expect("the context names resources")
}

#[tokio::test]
async fn a_pdf_is_what_the_compiler_makes_of_the_typst_the_model_wrote() {
    let rig = Rig::for_a_job();
    let compiler = Compiler::recording();

    let made = rig
        .compiled(
            pdf_job(json!({})),
            &Writer::writing(&["= Title\nBody."]),
            &compiler,
        )
        .await;

    // One that cites nothing is compiled once: nothing in it is to be found again.
    assert_eq!(compiler.sources(), ["= Title\nBody."]);
    let (upload, bytes) = rig.uploaded();
    assert_eq!(upload.format, "application/pdf");
    assert!(bytes == pdf_of("= Title\nBody.").await);
    assert_eq!(made.result()["truncated"], false);
    assert_eq!(rig.reports(), [generating(), creating(), complete(false)]);
}

#[tokio::test]
async fn a_pdf_is_given_the_text_read_of_its_own_bytes_in_its_language_whether_or_not_it_cites() {
    // Y15, W4 and W8.
    for (cite, language) in [(false, None), (true, Some("de-CH"))] {
        let rig = Rig::for_a_job();
        let outcome = json!({
            "kind": "extracted", "method": "pdf-text-layer", "text": "Title",
            "items": [{
                "start": 0, "end": 5, "page": 1, "x": 72, "y": 720, "width": 40, "height": 12,
            }],
        });
        let readers = ScriptedTexts::of([serde_json::from_value(outcome).expect("an outcome")]);

        rig.read_back(
            pdf_job(match language {
                Some(tag) => json!({ "cite": cite, "language": tag }),
                None => json!({ "cite": cite }),
            }),
            &Writer::writing(&["= Title"]),
            &Compiler::recording(),
            &readers,
        )
        .await
        .result();

        let (_, bytes) = rig.uploaded();
        assert!(readers.handed() == [bytes]);
        assert_eq!(readers.languages(), [language.map(str::to_owned)]);
        let [text] = &rig.texts()[..] else {
            panic!("one text")
        };
        assert_eq!(text.resource_id.as_str(), NEW);
        assert_eq!(
            text.file,
            json!({
                "text": "Title", "method": "pdf-text-layer",
                "lines": [{ "p": 1, "y": 720, "h": 12, "words": [[72, 40, 0, 5]] }],
            })
        );
        // It is the PDF's, by the PDF's checksum, and in place of none.
        let [pdf, _] = &rig.content.representations(&text.resource_id)[..] else {
            panic!("a PDF and its text")
        };
        assert_eq!(text.request.content_checksum, pdf.checksum);
        assert_eq!(text.request.replaces, None);
        assert_eq!(
            json!(text.request.instrument),
            json!([{ "name": READER, "version": "1.0" }])
        );
        assert_eq!(text.request.job_id.as_ref().map(JobId::as_str), Some(JOB));
        // No byte of it is read of the gateway.
        let reads = rig.content.calls();
        let reads = reads.iter().filter(|call| {
            matches!(
                call,
                ContentCall::GetBinary { .. }
                    | ContentCall::GetBinaryStream { .. }
                    | ContentCall::GetAnchoredText(_)
            )
        });
        assert_eq!(reads.count(), 0);
    }
}

#[tokio::test]
async fn a_source_cut_off_where_it_still_compiles_is_a_pdf_said_to_be_truncated() {
    let rig = Rig::for_a_job();
    let made = rig
        .compiled(
            pdf_job(json!({})),
            &Writer::cut_off("= Title\nCut off"),
            &Compiler::recording(),
        )
        .await;
    assert!(rig.uploaded().1 == pdf_of("= Title\nCut off").await);
    assert_eq!(made.result()["truncated"], true);
    assert_eq!(rig.reports(), [generating(), creating(), complete(true)]);
}

// ── a source that does not compile ──────────────────────────────────────

const BROKEN: &str = "#let broken = [unclosed";

#[tokio::test]
async fn a_source_cut_off_where_it_does_not_compile_fails_at_once_naming_the_length_asked_for() {
    // No repair restores what was never written: every repair is asked for at the same length.
    for (stated, ceiling) in [(json!({}), "500"), (json!({ "maxTokens": 1200 }), "1200")] {
        let rig = Rig::for_a_job();
        let (writer, compiler) = (Writer::cut_off(BROKEN), Compiler::recording());

        let made = rig.compiled(pdf_job(stated), &writer, &compiler).await;

        assert_eq!(
            made.failure().words(),
            format!(
                "Generation stopped at the maxTokens ceiling ({ceiling} tokens) and the cut-off Typst source does not \
                 compile — repair cannot help; raise maxTokens. Compile error: {}",
                refusal_of(BROKEN).await
            )
        );
        assert_eq!(made.failure().class(), None);
        assert_eq!((writer.asked().len(), compiler.sources().len()), (1, 1));
        assert_eq!(rig.reports(), [generating()]);
        assert!(rig.uploads().is_empty());
    }
}

#[tokio::test]
async fn a_source_that_does_not_compile_is_handed_back_to_the_model_with_what_the_compiler_said() {
    let rig = Rig::for_a_job();
    let writer = Writer::writing(&[BROKEN, "= Fixed\nBody."]);
    let compiler = Compiler::recording();
    let job = pdf_job(json!({}));

    rig.compiled(job.clone(), &writer, &compiler).await.result();

    assert_eq!(compiler.sources(), [BROKEN, "= Fixed\nBody."]);
    assert!(rig.uploaded().1 == pdf_of("= Fixed\nBody.").await);
    // What the compiler said names the source and no path of the Worker's.
    assert!(refusal_of(BROKEN).await.contains("─ doc.typ:1:14\n"));
    // The second asking is of the same job, at the same length and temperature.
    let asked = writer.asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(
        asked[1].prompt,
        repairing(&job, BROKEN, &refusal_of(BROKEN).await)
    );
    assert_eq!(
        (asked[0].max_tokens, asked[0].temperature),
        (asked[1].max_tokens, asked[1].temperature)
    );
    assert_eq!(rig.reports(), [generating(), creating(), complete(false)]);
}

#[tokio::test]
async fn while_a_source_is_repaired_the_job_says_again_that_it_is_generating() {
    // F9.
    let rig = Rig::for_a_job();
    let awaited = 2 * INFERENCE_HEARTBEAT + Duration::from_millis(500);
    let writer = Writer::writing(&[BROKEN, "= Fixed\nBody."])
        .with(|writer| writer.takes = awaited + Duration::from_millis(1));
    let compiler = Compiler::recording();
    let working = rig.compiled(pdf_job(json!({})), &writer, &compiler);
    // The compiler is a program, which the time of a test says nothing to: it is the model's answers that pass at once.
    let passing = async {
        for asked in 1..=2 {
            while writer.asked().len() < asked {
                sleep(Duration::from_millis(1)).await;
            }
            tokio::time::pause();
            sleep(awaited).await;
            tokio::time::resume();
        }
    };

    let (made, ()) = tokio::join!(working, passing);

    made.result();
    let mut said = vec![generating(); 5];
    said.extend([creating(), complete(false)]);
    assert_eq!(rig.reports(), said);
}

#[tokio::test]
async fn a_source_that_never_compiles_fails_the_job_after_two_repairs_with_what_the_compiler_said()
{
    let rig = Rig::for_a_job();
    let (writer, compiler) = (Writer::writing(&[BROKEN]), Compiler::recording());
    let job = pdf_job(json!({}));

    let made = rig.compiled(job.clone(), &writer, &compiler).await;

    let said = refusal_of(BROKEN).await;
    assert_eq!(
        made.failure().words(),
        format!("Typst compilation failed after 2 repair attempts: {said}")
    );
    assert_eq!(made.failure().class(), None);
    // The first asking, and one for each repair: a bounded number, and no more.
    assert_eq!(compiler.sources(), [BROKEN; 3]);
    let repair = repairing(&job, BROKEN, &said);
    assert_eq!(writer.prompts()[1..], [repair.clone(), repair]);
    assert_eq!(rig.reports(), [generating()]);
    assert!(rig.uploads().is_empty());
}

/// A source the compiler refuses in more than five hundred characters, one
/// of which is outside the Basic Multilingual Plane.
fn refused_at_length() -> String {
    format!("#panic(\"\u{1f600}{}\")", "e".repeat(600))
}

#[tokio::test]
async fn logging_a_repair() {
    logging();
    let rig = Rig::for_a_job();
    let writer = Writer::writing(&[&refused_at_length(), "= Fixed"]);
    let job = pdf_job(json!({}));
    rig.compiled(job.clone(), &writer, &Compiler::recording())
        .await
        .result();
    // The model is handed all the compiler said.
    let said = refusal_of(&refused_at_length()).await;
    assert_eq!(
        writer.prompts()[1],
        repairing(&job, &refused_at_length(), &said)
    );
}

#[tokio::test]
async fn a_repair_is_said_with_the_first_five_hundred_characters_of_what_the_compiler_said() {
    const REPAIRING: &str = "Typst compile failed — feeding the error back for repair";
    let said = refusal_of(&refused_at_length()).await;
    assert!(said.contains('\u{1f600}') && said.chars().count() > 500);
    let lines: Vec<Value> = logged_by("generation::pdf::logging_a_repair")
        .into_iter()
        .filter(|line| line["message"] == REPAIRING)
        .map(Value::Object)
        .collect();
    assert_eq!(
        lines,
        [json!({
            "level": "warn", "message": REPAIRING, "attempt": "1",
            "error": said.chars().take(500).collect::<String>(),
        })]
    );
}

// ── a PDF that cites ────────────────────────────────────────────────────

#[tokio::test]
async fn a_pdf_that_cites_is_compiled_again_with_the_end_of_each_claim_marked_and_that_pdf_is_uploaded()
 {
    // Where each claim is in the PDF is the compiler's to say, and what it says of its pages is that compile's own.
    let rig = Rig::for_a_job();
    let compiler = Compiler::recording();

    rig.compiled(
        pdf_job(json!({ "cite": true })),
        &Writer::writing(&[CITING]),
        &compiler,
    )
    .await
    .result();

    let sources = compiler.sources();
    assert_eq!(sources.len(), 2);
    assert_eq!(sources[0], CITED);
    let marked = landing_of(CITED, &["Context Doc"])
        .await
        .expect("it compiles");
    assert!(rig.uploaded().1 == marked.pdf);
    assert!(marked.pdf != pdf_of(CITED).await);
}

#[tokio::test]
async fn a_claim_the_model_wrapped_has_its_own_end_marked() {
    let rig = Rig::for_a_job();
    let written = "= Answer\nThe theory was [[ctx-9: proposed by Smith]].";
    rig.compiled(
        pdf_job(json!({ "cite": true })),
        &Writer::writing(&[written]),
        &Compiler::recording(),
    )
    .await
    .result();
    let marked = landing_of(
        "= Answer\nThe theory was proposed by Smith.",
        &["proposed by Smith"],
    )
    .await;
    assert!(rig.uploaded().1 == marked.expect("it compiles").pdf);
}

#[tokio::test]
async fn the_marks_are_taken_out_of_a_source_before_every_compile_and_a_repair_is_handed_it_without_them()
 {
    // Y4: a mark never reaches what is rendered.
    let rig = Rig::for_a_job();
    let writer = Writer::writing(&[
        "= Answer\n#let x = [ As [[ctx-9]] says, Paris is the capital.",
        "= Answer\nAs [[ctx-9]] says, [[ctx-9: Paris is the capital of France]].",
    ]);
    let compiler = Compiler::recording();
    let job = pdf_job(json!({ "cite": true }));

    let result = rig.compiled(job.clone(), &writer, &compiler).await.result();

    // Y12: the citations are the repaired source's alone, and the one of the source refused is not counted.
    assert_eq!(counted(&result), (0, 2));
    let broken = "= Answer\n#let x = [ As Context Doc says, Paris is the capital.";
    let fixed = "= Answer\nAs Context Doc says, Paris is the capital of France.";
    assert_eq!(compiler.sources()[..2], [broken, fixed]);
    assert_eq!(
        writer.prompts()[1],
        repairing(&job, broken, &refusal_of(broken).await)
    );
    // The ends marked are the repaired document's.
    let marked = landing_of(fixed, &["Context Doc", "Paris is the capital of France"])
        .await
        .expect("it compiles");
    assert!(rig.uploaded().1 == marked.pdf);
}

#[tokio::test]
async fn without_cite_a_pdf_s_source_is_compiled_as_the_model_wrote_it() {
    let rig = Rig::for_a_job();
    let compiler = Compiler::recording();
    let written = "= Answer\nSee [[ctx-9]].";
    rig.compiled(pdf_job(json!({})), &Writer::writing(&[written]), &compiler)
        .await
        .result();
    assert_eq!(compiler.sources(), [written]);
}

#[tokio::test]
async fn a_name_is_written_as_the_job_s_format_writes_it() {
    // In Markdown, and in the Typst a PDF is compiled from, a name's punctuation is put after a backslash.
    let mut context = super::made::context();
    context["graph"]["nodes"][1]["label"] = json!("Notes (1879)");
    for (media_type, written) in [
        ("text/markdown", "See Notes \\(1879\\)."),
        ("text/plain", "See Notes (1879)."),
        ("application/pdf", "See Notes \\(1879\\)."),
    ] {
        let rig = Rig::for_a_job();
        let compiler = Compiler::recording();
        let job =
            pdf_job(json!({ "cite": true, "context": context, "outputMediaType": media_type }));
        rig.compiled(job, &Writer::writing(&["See [[ctx-9]]."]), &compiler)
            .await
            .result();
        let source = match compiler.sources().first() {
            Some(source) => source.clone(),
            None => rig.document(),
        };
        assert_eq!(source, written, "{media_type}");
    }
}

// ── a claim the compiler places nowhere ─────────────────────────────────

/// It compiles, and with the end of its claim marked it does not: a mark is
/// no arithmetic.
const UNMARKABLE: &str = "#let n = 1 + [[ctx-9: 1]]\nThere are #n.";

#[tokio::test]
async fn logging_a_marked_source_the_compiler_refuses() {
    logging();
    let rig = Rig::for_a_job();
    let made = rig
        .compiled(
            pdf_job(json!({ "cite": true })),
            &Writer::writing(&[UNMARKABLE]),
            &Compiler::recording(),
        )
        .await;
    assert_eq!(counted(&made.result()), (0, 1));
    // The PDF is the one that compiled without the marks, and cites nothing.
    assert!(rig.uploaded().1 == pdf_of("#let n = 1 + 1\nThere are #n.").await);
    assert!(rig.citations().is_empty());
}

#[tokio::test]
async fn a_marked_source_the_compiler_refuses_keeps_the_pdf_and_drops_its_citations_saying_so() {
    const DROPPED: &str =
        "PDF citations dropped — the source does not compile with each claim's end marked";
    let refused = landing_of("#let n = 1 + 1\nThere are #n.", &["1 + 1"])
        .await
        .expect_err("a mark is no arithmetic");
    let lines: Vec<Value> =
        logged_by("generation::pdf::logging_a_marked_source_the_compiler_refuses")
            .into_iter()
            .filter(|line| line["message"] == DROPPED)
            .map(Value::Object)
            .collect();
    assert_eq!(
        lines,
        [json!({
            "level": "warn", "message": DROPPED, "citations": "1",
            "error": refused.chars().take(500).collect::<String>(),
        })]
    );
}

#[tokio::test]
async fn logging_a_claim_with_no_landing() {
    logging();
    let rig = Rig::for_a_job();
    // A page as high as what is on it has no height the compiler's point could be measured up from.
    let claim = "é".repeat(81);
    let written =
        format!("#page(height: auto)[Say [[ctx-9: {claim}]].]\nThen [[{SOURCE}: Ice is cold]].");
    let source = format!("#page(height: auto)[Say {claim}.]\nThen Ice is cold.");
    let landing = landing_of(&source, &[&claim, "Ice is cold"])
        .await
        .expect("it compiles");
    assert!(landing.landed[0].is_none());
    let landed = landing.landed[1].expect("the second claim lands");
    let text = serde_json::from_value(json!({
        "kind": "extracted", "method": "pdf-text-layer", "text": "Then Ice is cold.",
        "items": [{
            "start": 0, "end": 16, "page": landed.page, "x": landed.x - 80.0, "y": landed.y,
            "width": 80, "height": 12,
        }],
    }))
    .expect("an outcome");

    let made = rig
        .read_back(
            pdf_job(json!({ "cite": true })),
            &Writer::writing(&[&written]),
            &Compiler::recording(),
            &ScriptedTexts::of([text]),
        )
        .await;

    assert_eq!(counted(&made.result()), (1, 1));
    assert_eq!(
        super::made::cited(&rig.citations()),
        [(SOURCE, "Ice is cold")]
    );
}

#[test]
fn a_claim_the_compiler_gives_no_point_for_is_dropped_saying_so_and_the_others_are_kept() {
    const DROPPED: &str =
        "PDF citation dropped — the compiler gave no point on its page for where the claim ended";
    let lines: Vec<Value> = logged_by("generation::pdf::logging_a_claim_with_no_landing")
        .into_iter()
        .filter(|line| line["message"] == DROPPED)
        .map(Value::Object)
        .collect();
    assert_eq!(
        lines,
        [json!({
            "level": "warn", "message": DROPPED,
            "citedResourceId": "ctx-9", "exactPreview": "é".repeat(80),
        })]
    );
}

// ── what a PDF may weigh ────────────────────────────────────────────────

#[tokio::test]
async fn a_pdf_over_the_budget_is_refused_before_anything_says_it_is_being_created() {
    let rig = Rig::for_a_job();
    let compiler = Compiler::recording();
    compiler.weighs(0, MAX_GENERATED_BYTES_COUNT + 1);
    let made = rig
        .compiled(
            pdf_job(json!({})),
            &Writer::writing(&["= Title"]),
            &compiler,
        )
        .await;
    assert_eq!(made.failure().words(), over_budget());
    assert_eq!(made.failure().class(), None);
    assert_eq!(rig.reports(), [generating()]);
    assert!(rig.uploads().is_empty());
}

#[tokio::test]
async fn a_pdf_that_weighs_the_whole_budget_is_uploaded() {
    let rig = Rig::for_a_job();
    let compiler = Compiler::recording();
    compiler.weighs(0, MAX_GENERATED_BYTES_COUNT);
    rig.compiled(
        pdf_job(json!({})),
        &Writer::writing(&["= Title"]),
        &compiler,
    )
    .await
    .result();
    assert_eq!(rig.uploaded().1.len(), MAX_GENERATED_BYTES_COUNT);
}

#[tokio::test]
async fn the_budget_is_held_to_the_pdf_that_is_made_which_is_the_marked_one() {
    for (heavy, refused) in [(0, false), (1, true)] {
        let rig = Rig::for_a_job();
        let compiler = Compiler::recording();
        compiler.weighs(heavy, MAX_GENERATED_BYTES_COUNT + 1);
        let made = rig
            .compiled(
                pdf_job(json!({ "cite": true })),
                &Writer::writing(&[CITING]),
                &compiler,
            )
            .await;
        if refused {
            assert_eq!(made.failure().words(), over_budget());
        } else {
            made.result();
        }
    }
}

// ── the program itself ──────────────────────────────────────────────────

#[tokio::test]
async fn a_compiler_that_cannot_be_run_fails_the_job_and_asks_the_model_for_no_repair() {
    let rig = Rig::for_a_job();
    let mut compiler = Compiler::recording();
    compiler.program =
        TypstCompiler::running(PathBuf::from("/nowhere/typst"), Arc::new(Semaphore::new(1)));
    let writer = Writer::writing(&["= Title"]);

    let made = rig.compiled(pdf_job(json!({})), &writer, &compiler).await;

    assert!(matches!(made.failure(), WorkError::Compiler(_)));
    assert_eq!(
        made.failure().words(),
        "the `typst` program is not installed: /nowhere/typst was not found"
    );
    assert_eq!(made.failure().class(), None);
    assert_eq!(writer.asked().len(), 1);
}

#[tokio::test]
async fn the_worker_goes_on_with_everything_else_while_the_compiler_runs() {
    let rig = Rig::for_a_job();
    let compiler = Compiler::recording();
    compiler.hold(0);
    let goes_on = async {
        // This test has one thread. Were the job to hold it while it compiles, nothing would let the compile go.
        while compiler.sources().is_empty() {
            sleep(Duration::from_millis(5)).await;
        }
        compiler.let_go(0);
    };
    let writer = Writer::writing(&["= Title"]);
    let compiling = rig.compiled(pdf_job(json!({})), &writer, &compiler);
    let (made, ()) = timeout(Duration::from_secs(20), async {
        tokio::join!(compiling, goes_on)
    })
    .await
    .expect("the compile is let go");
    made.result();
}
