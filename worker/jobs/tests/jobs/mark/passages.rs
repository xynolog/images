//! Highlighting, commenting and assessing: a job of one unit, named by its
//! motivation.

use serde_json::{Value, json};
use xynolog::types::HighlightingJobParams;
use xynolog_worker_jobs::failure::WorkError;
use xynolog_worker_jobs::prompts::highlight_prompt;

use super::model::{Model, budget_of, cuts_of, room_beside};
use super::ran::{DoesMarkJobs, cursor, textual, words_of};
use xynolog_worker_jobs::testing::{Rig, SOURCE, generator, position, report, selector};

fn highlighting() -> Value {
    json!({ "motivation": "highlighting" })
}

#[tokio::test(start_paused = true)]
async fn a_highlighting_job_commits_a_highlight_of_each_passage_and_reports_as_d17_says() {
    let rig = Rig::of("important text and the critical part is here.");
    let model = Model::saying(vec![vec![
        json!({ "exact": "important" }),
        json!({ "exact": "critical" }),
    ]]);

    let ran = rig
        .ran(
            json!({ "motivation": "highlighting", "density": 5 }),
            &model,
        )
        .await;

    let committed = rig.committed();
    assert_eq!(words_of(&rig.batches()), [["important", "critical"]]);
    for annotation in &committed {
        assert_eq!(annotation["motivation"], "highlighting");
        assert_eq!(annotation["target"]["source"], SOURCE);
        // K1: a highlight has no body.
        assert!(annotation.get("body").is_none());
    }
    // D15: the job's result is its counts.
    assert_eq!(ran.result(), json!({ "found": 2, "persisted": 2 }));
    // D17: loading at 10, analyzing at 30, the count after the piece, and the end. Every report repeats what the job
    // was asked with.
    let echo = json!({ "requestParams": [{ "label": "density", "value": "5" }] });
    assert_eq!(
        rig.reports(),
        [
            report(10, json!({ "code": "loading" }), echo.clone()),
            report(30, json!({ "code": "analyzing" }), echo.clone()),
            report(
                60,
                json!({ "code": "creating-annotations", "count": 2 }),
                echo.clone()
            ),
            report(
                100,
                json!({ "code": "complete-created", "count": 2, "motivation": "highlighting" }),
                echo,
            ),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_comment_s_body_is_a_list_of_one_textual_body_in_the_job_s_language_or_english() {
    // K2.
    for (stated, language) in [(None, "en"), (Some("fr"), "fr")] {
        let rig = Rig::of("passage here");
        let model = Model::saying(vec![vec![
            json!({ "exact": "passage", "comment": "interesting point" }),
        ]]);
        let mut params = json!({ "motivation": "commenting", "density": 3 });
        if let Some(stated) = stated {
            params["language"] = json!(stated);
        }

        let ran = rig.ran(params, &model).await;

        let [annotation] = &rig.committed()[..] else {
            panic!("one annotation")
        };
        assert_eq!(annotation["motivation"], "commenting");
        assert_eq!(
            annotation["body"],
            json!([textual("interesting point", "commenting", Some(language))])
        );
        assert_eq!(ran.result(), json!({ "found": 1, "persisted": 1 }));
    }
}

#[tokio::test(start_paused = true)]
async fn an_assessment_s_body_is_one_textual_body_and_no_list() {
    // K3.
    for (stated, language) in [(None, "en"), (Some("fr"), "fr")] {
        let rig = Rig::of("claim made");
        let model = Model::saying(vec![vec![
            json!({ "exact": "claim", "assessment": "dubious" }),
        ]]);
        let mut params = json!({ "motivation": "assessing", "density": 3 });
        if let Some(stated) = stated {
            params["language"] = json!(stated);
        }

        let ran = rig.ran(params, &model).await;

        let [annotation] = &rig.committed()[..] else {
            panic!("one annotation")
        };
        assert_eq!(annotation["motivation"], "assessing");
        assert_eq!(
            annotation["body"],
            textual("dubious", "assessing", Some(language))
        );
        assert_eq!(ran.result(), json!({ "found": 1, "persisted": 1 }));
    }
}

#[tokio::test(start_paused = true)]
async fn an_annotation_says_what_made_it_and_nothing_of_who_asked() {
    // G4 and D11: the agent is the `generator`, and no `creator` is stated: who asked for the job is the record's to
    // say.
    let schema = json!({
        "id": "schema-1", "name": "S", "description": "S", "domain": "test",
        "tags": [{ "name": "catA", "description": "A", "examples": [] }],
    });
    let jobs = [
        (highlighting(), json!({ "exact": "x" })),
        (
            json!({ "motivation": "commenting" }),
            json!({ "exact": "x", "comment": "c" }),
        ),
        (
            json!({ "motivation": "assessing" }),
            json!({ "exact": "x", "assessment": "a" }),
        ),
        (
            json!({ "motivation": "linking", "entityTypes": ["Person"] }),
            json!({ "exact": "x", "entityType": "Person" }),
        ),
        (
            json!({
                "motivation": "tagging", "schemaId": "schema-1", "categories": ["catA"],
                "schema": schema,
            }),
            json!({ "exact": "x" }),
        ),
    ];
    for (params, proposed) in jobs {
        let motivation = params["motivation"].clone();
        let rig = Rig::of("x marks it");
        rig.ran(params, &Model::saying(vec![vec![proposed]]))
            .await
            .result();
        let [annotation] = &rig.committed()[..] else {
            panic!("one annotation")
        };
        assert_eq!(annotation["motivation"], motivation);
        assert_eq!(
            annotation["generator"],
            serde_json::to_value(generator()).expect("an agent")
        );
        for unsaid in ["creator", "wasAttributedTo", "modified"] {
            assert!(
                annotation.get(unsaid).is_none(),
                "{motivation} says `{unsaid}`"
            );
        }
    }
}

#[tokio::test(start_paused = true)]
async fn two_highlights_of_a_pdf_at_two_places_are_two_annotations() {
    // A span of a PDF has no position selector (D10). Two that differ only in where they are must not be taken for one.
    let run_at = |start: u64, end: u64, x: u64, y: u64, width: u64| json!({ "start": start, "end": end, "page": 1, "x": x, "y": y, "width": width, "height": 12 });
    let rig = Rig::of_pdf(json!({
        "kind": "extracted",
        "method": "pdf-text-layer",
        "text": "alpha beta\ngamma alpha",
        "items": [
            run_at(0, 5, 72, 720, 40), run_at(6, 10, 118, 720, 34),
            run_at(11, 16, 72, 700, 45), run_at(17, 22, 125, 700, 42),
        ],
    }));
    let model = Model::saying(vec![vec![
        json!({ "exact": "alpha", "suffix": " beta" }),
        json!({ "exact": "alpha", "prefix": "gamma " }),
    ]]);

    let ran = rig.ran(highlighting(), &model).await;

    let committed = rig.committed();
    let fragments: Vec<_> = committed
        .iter()
        .map(|annotation| {
            selector(annotation, "FragmentSelector").expect("a fragment")["value"].clone()
        })
        .collect();
    assert_eq!(
        fragments,
        [
            "page=1&viewrect=72,720,40,12",
            "page=1&viewrect=125,700,42,12"
        ]
    );
    assert!(
        committed
            .iter()
            .all(|annotation| selector(annotation, "TextPositionSelector").is_none())
    );
    assert_eq!(ran.result(), json!({ "found": 2, "persisted": 2 }));
}

// ── what is anchored, and where ─────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_comment_on_words_the_text_has_three_times_is_committed_where_the_model_s_context_says() {
    // D8.
    for (proposed, start) in [
        // Nothing the model said chooses among the three: the first.
        (
            json!({
                "exact": "foo", "prefix": "IRRELEVANT_PREFIX", "suffix": "IRRELEVANT_SUFFIX",
                "comment": "one of them",
            }),
            2,
        ),
        // What it said stands beside the middle one.
        (
            json!({ "exact": "foo", "prefix": "Y ", "suffix": " Z", "comment": "middle one" }),
            8,
        ),
    ] {
        let rig = Rig::of("X foo Y foo Z foo W");
        rig.ran(
            json!({ "motivation": "commenting" }),
            &Model::saying(vec![vec![proposed]]),
        )
        .await
        .result();
        assert_eq!(position(&rig.committed()[0]), (start, start + 3));
    }
}

#[tokio::test(start_paused = true)]
async fn a_span_after_a_character_outside_the_basic_multilingual_plane_is_anchored_at_a_count_of_code_points()
 {
    let rig = Rig::of("\u{1f600} Ada Lovelace wrote the first algorithm.");
    let model = Model::saying(vec![vec![json!({ "exact": "Ada Lovelace" })]]);
    rig.ran(highlighting(), &model).await.result();
    // The emoji is one code point, where a count of UTF-16 code units would say 3 to 15.
    assert_eq!(position(&rig.committed()[0]), (2, 14));
}

// ── D5: a span two pieces both see is one annotation ────────────────────

#[tokio::test(start_paused = true)]
async fn each_piece_is_committed_as_it_lands_and_a_span_two_pieces_both_see_is_committed_once() {
    // D13 and D5.
    let text: String = (1..=40)
        .map(|n| format!("Sentence {n} of the survey names marker {n:03} beside the river. "))
        .collect();
    let scaffold = highlight_prompt("", &HighlightingJobParams::new());
    let mut model = Model::saying(vec![
        vec![json!({ "exact": "marker 001" })],
        vec![
            json!({ "exact": "marker 001" }),
            json!({ "exact": "marker 002" }),
        ],
        vec![],
    ]);
    model.window = room_beside(&scaffold, 900);
    let budget = budget_of(&model.window, &scaffold);
    let cuts = cuts_of(&text, &budget, 0, budget.size);
    assert!(cuts.len() >= 3);
    let rig = Rig::of(&text);

    let ran = rig.ran(highlighting(), &model).await;

    assert_eq!(words_of(&rig.batches()), [["marker 001"], ["marker 002"]]);
    // Counted twice as found, and committed once.
    assert_eq!(ran.result(), json!({ "found": 3, "persisted": 2 }));
    let stood: Vec<_> = cuts
        .iter()
        .zip([(1, 1), (3, 2), (3, 2), (3, 2), (3, 2), (3, 2)])
        .map(|((_, cut), (found, emitted))| {
            let at = cursor(cut.next as u64, budget.size, found, emitted, 0);
            // D14: the unit of a job of any other motivation than linking is never named as finished.
            (json!([]), json!({ "highlighting": at }))
        })
        .collect();
    assert_eq!(rig.checkpoints(), stood);
    // What a failure would carry is what was last stated.
    assert_eq!(
        ran.stood,
        json!({ "unitCursors": stood[stood.len() - 1].1 })
    );
    // D17: the count after each piece is of the annotations made so far.
    let counts: Vec<_> = rig
        .reports()
        .iter()
        .filter(|said| said["message"]["code"] == "creating-annotations")
        .map(|said| said["message"]["count"].clone())
        .collect();
    assert_eq!(counts[..3], [json!(1), json!(2), json!(2)]);
}

#[tokio::test(start_paused = true)]
async fn two_proposals_alike_in_one_piece_are_one_annotation_and_two_comments_on_one_passage_are_two()
 {
    let rig = Rig::of("Only one phrase here to highlight.");
    let twice = vec![
        json!({ "exact": "one phrase" }),
        json!({ "exact": "one phrase" }),
    ];
    let ran = rig.ran(highlighting(), &Model::saying(vec![twice])).await;
    assert_eq!(words_of(&rig.batches()), [["one phrase"]]);
    assert_eq!(ran.result(), json!({ "found": 2, "persisted": 1 }));

    // D5: alike in motivation, place and body. These differ in body.
    let rig = Rig::of("A critical finding.");
    let differing = vec![
        json!({ "exact": "critical", "comment": "first" }),
        json!({ "exact": "critical", "comment": "second" }),
    ];
    let ran = rig
        .ran(
            json!({ "motivation": "commenting" }),
            &Model::saying(vec![differing]),
        )
        .await;
    let bodies: Vec<_> = rig
        .committed()
        .iter()
        .map(|made| made["body"].clone())
        .collect();
    assert_eq!(
        bodies,
        ["first", "second"].map(|said| json!([textual(said, "commenting", Some("en"))]))
    );
    assert_eq!(ran.result(), json!({ "found": 2, "persisted": 2 }));
}

// ── D17: what a job of one unit reports ─────────────────────────────────

#[tokio::test(start_paused = true)]
async fn every_report_repeats_the_job_s_instructions_tone_and_density_in_that_order() {
    let rig = Rig::of("A critical finding.");
    let params = json!({
        "motivation": "commenting", "instructions": "Focus on methodology", "tone": "scholarly",
        "density": 5,
    });
    let model = Model::saying(vec![vec![
        json!({ "exact": "critical", "comment": "note" }),
    ]]);

    rig.ran(params, &model).await.result();

    let echo = json!([
        { "label": "instructions", "value": "Focus on methodology" },
        { "label": "tone", "value": "scholarly" },
        { "label": "density", "value": "5" },
    ]);
    let reports = rig.reports();
    assert_eq!(reports.len(), 4);
    assert!(
        reports.iter().all(|said| said["requestParams"] == echo),
        "{reports:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn what_is_repeated_is_the_job_s_own_words_less_the_white_space_at_their_ends_and_a_density_as_json_writes_it()
 {
    let rig = Rig::of("A critical finding.");
    // The next line (U+0085) is white space, and the byte order mark (U+FEFF) is not.
    let params = json!({
        "motivation": "highlighting", "density": 2.5,
        "instructions": "\u{85}  Mark the Führer-era citations \u{feff} \u{2003}",
    });

    rig.ran(params, &Model::finding_nothing()).await.result();

    assert_eq!(
        rig.reports()[0],
        report(
            10,
            json!({ "code": "loading" }),
            json!({ "requestParams": [
                { "label": "instructions", "value": "Mark the Führer-era citations \u{feff}" },
                { "label": "density", "value": "2.5" },
            ] }),
        )
    );
}

#[tokio::test(start_paused = true)]
async fn a_job_asked_with_nothing_to_repeat_states_no_request_params_and_blank_instructions_are_nothing()
 {
    let rig = Rig::of("A critical finding.");
    let params = json!({ "motivation": "assessing", "instructions": " \n\t" });
    let model = Model::saying(vec![vec![
        json!({ "exact": "critical", "assessment": "weak" }),
    ]]);

    rig.ran(params, &model).await.result();

    assert_eq!(
        rig.reports(),
        [
            report(10, json!({ "code": "loading" }), json!({})),
            report(30, json!({ "code": "analyzing" }), json!({})),
            report(
                60,
                json!({ "code": "creating-annotations", "count": 1 }),
                json!({})
            ),
            report(
                100,
                json!({ "code": "complete-created", "count": 1, "motivation": "assessing" }),
                json!({}),
            ),
        ]
    );
}

// ── D15: what a job counts, and U1: a unit taken up again ───────────────

const WORDS: &str = "alpha beta gamma delta";

/// The element that proposes some words.
type Proposing = fn(&str) -> Value;

/// The unit of each kind of job that has one, and how its model proposes
/// words.
fn of_one_motivation() -> [(&'static str, Proposing); 3] {
    [
        ("highlighting", |words| json!({ "exact": words })),
        (
            "commenting",
            |words| json!({ "exact": words, "comment": format!("on {words}") }),
        ),
        (
            "assessing",
            |words| json!({ "exact": words, "assessment": format!("of {words}") }),
        ),
    ]
}

#[tokio::test(start_paused = true)]
async fn what_was_proposed_is_found_and_what_made_no_annotation_is_an_error_on_the_result_and_on_the_cursor()
 {
    let end = WORDS.len() as u64;
    for (unit, proposing) in of_one_motivation() {
        let rig = Rig::of(WORDS);
        let proposed = ["alpha", "nowhere 1", "gamma", "nowhere 2", "nowhere 3"].map(proposing);
        let ran = rig
            .ran(
                json!({ "motivation": unit }),
                &Model::saying(vec![proposed.to_vec()]),
            )
            .await;
        // Five proposed, two recorded, three that made nothing. A job of one motivation says nothing of categories or of
        // pieces kept under-reported.
        assert_eq!(
            ran.result(),
            json!({ "found": 5, "persisted": 2, "errors": 3 }),
            "{unit}"
        );
        // The cursor carries the same three: one observation of one piece.
        let [(_, cursors)] = &rig.checkpoints()[..] else {
            panic!("{unit}: one checkpoint")
        };
        let size = cursors[unit]["size"].as_u64().expect("a size");
        assert_eq!(cursors, &json!({ unit: cursor(end, size, 5, 2, 3) }));
    }
}

#[tokio::test(start_paused = true)]
async fn a_resumed_job_s_counts_begin_at_its_unit_s_cursor_and_nothing_before_it_is_asked_about() {
    // U1: the job's result is the whole text's, and so is the cursor it writes, which a third attempt would begin at.
    for (unit, proposing) in of_one_motivation() {
        let rig = Rig::of(WORDS);
        let model = Model::saying(vec![["delta", "nowhere"].map(proposing).to_vec()]);
        let left = json!({ "unitCursors": {
            unit: cursor(11, 500, 4, 2, 2),
            "another": cursor(3, 400, 1, 1, 0),
        } });

        let ran = rig
            .resumed(json!({ "motivation": unit }), left, &model)
            .await;

        assert_eq!(
            ran.result(),
            json!({ "found": 6, "persisted": 3, "errors": 3 }),
            "{unit}"
        );
        assert!(model.prompts()[0].contains("gamma delta"));
        assert!(!model.prompts()[0].contains("alpha"));
        // Its first piece is cut at seven tenths of the cursor's size. The cursor of every unit the record names is
        // stated again.
        let stated = json!({
            unit: cursor(WORDS.len() as u64, 350, 6, 3, 3),
            "another": cursor(3, 400, 1, 1, 0),
        });
        assert_eq!(rig.checkpoints(), [(json!([]), stated)]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_unit_whose_cursor_stands_at_the_end_asks_nothing_and_is_counted_by_its_cursor() {
    // U1.
    let rig = Rig::of(WORDS);
    let model = Model::finding_nothing();
    let ended = json!({ "unitCursors": { "highlighting": cursor(22, 500, 4, 2, 2) } });

    let ran = rig.resumed(highlighting(), ended, &model).await;

    assert_eq!(model.asked(), []);
    assert_eq!(
        ran.result(),
        json!({ "found": 4, "persisted": 2, "errors": 2 })
    );
    // Nothing was stated by this attempt, so a failure would have carried nothing.
    assert_eq!((rig.checkpoints(), &ran.stood), (vec![], &json!({})));
}

// ── a commit that is refused ────────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_batch_the_record_refuses_fails_the_job_with_its_piece_uncounted_and_no_other_asked_about()
 {
    // F8 and F2.
    let text = "one two three. ".repeat(200);
    let mut model = Model::saying(vec![
        vec![json!({ "exact": "one two" })],
        vec![json!({ "exact": "two three" })],
    ]);
    let scaffold = highlight_prompt("", &HighlightingJobParams::new());
    model.window = room_beside(&scaffold, 900);
    let rig = Rig::of(&text);
    rig.refuse_a_commit("the sink is down");

    let ran = rig.ran(highlighting(), &model).await;

    assert!(
        matches!(ran.failure(), WorkError::Gateway(_)),
        "{:?}",
        ran.failure()
    );
    assert!(ran.failure().words().contains("the sink is down"));
    assert_eq!(model.asked().len(), 1);
    assert_eq!((rig.checkpoints(), &ran.stood), (vec![], &json!({})));
    // Every report made before the failure was taken: none is lost with it.
    assert_eq!(
        rig.codes(),
        ["loading", "analyzing", "creating-annotations"]
    );
}

#[tokio::test(start_paused = true)]
async fn the_same_passages_found_again_are_the_same_annotations_under_the_same_ids() {
    // WORKER-CONTRACT A2: a job that is retried commits the same annotations under the same ids. A job that states English
    // and one that states no language write the same body, and so the same id.
    let mut ids = Vec::new();
    for language in [None, None, Some("en")] {
        let rig = Rig::of("Ada Lovelace met Charles Babbage in London.");
        let mut params = json!({ "motivation": "commenting" });
        if let Some(language) = language {
            params["language"] = json!(language);
        }
        let proposed = vec![
            json!({ "exact": "Ada Lovelace", "comment": "who" }),
            json!({ "exact": "Charles Babbage", "comment": "whom" }),
        ];
        rig.ran(params, &Model::saying(vec![proposed]))
            .await
            .result();
        ids.push(
            rig.committed()
                .iter()
                .map(|annotation| annotation["id"].as_str().expect("an id").to_owned())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(ids[0].len(), 2);
    assert_ne!(ids[0][0], ids[0][1]);
    assert_eq!((&ids[0], &ids[0]), (&ids[1], &ids[2]));
}
