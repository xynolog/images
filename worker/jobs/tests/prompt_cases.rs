//! What a job says to its model, held to the prompts the worker service's
//! suite holds a worker to.
//!
//! Each case of Protocol's `specs/src/worker/prompt-cases.json` states a job,
//! the piece of text one call carries, and the exact text of that call's
//! prompt. The prompt built here from the case's own job and piece is that
//! text. What no case states is held to a case's prompt with the one thing
//! changed that the job changes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use xynolog::protocol_data::{
    WorkerPromptCasesCasesItem as Case, WorkerPromptCasesMark as MarkCase, worker_prompt_cases,
};
use xynolog::types::{
    GenerationJobParams, MarkJobParams, SupportedMediaType, TagCategory, TagSchema,
};
use xynolog_worker_jobs::generation::prompt::{Repair, generation_prompt};
use xynolog_worker_jobs::prompts::{
    assessment_prompt, comment_prompt, count_prompt, highlight_prompt, mention_prompt, tag_prompt,
};

fn cases() -> Vec<Case> {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    worker_prompt_cases(&protocol)
        .expect("the table is read as its type")
        .cases
}

fn mark_cases() -> Vec<MarkCase> {
    cases()
        .into_iter()
        .filter_map(|case| match case {
            Case::Mark(case) => Some(case),
            Case::Yield(_) => None,
        })
        .collect()
}

fn case(name: &str) -> MarkCase {
    mark_cases()
        .into_iter()
        .find(|case| case.name == name)
        .unwrap_or_else(|| panic!("no case of a mark job is named {name}"))
}

/// A `mark` job's params, as its claim reads them.
fn job(stated: &Value) -> MarkJobParams {
    serde_json::from_value(stated.clone()).expect("a mark job's params")
}

/// The schema a tagging case is handed with, and the category it asks about.
fn tagging(case: &MarkCase) -> (TagSchema, TagCategory) {
    let schema = case.schema.clone().expect("a tagging case has a schema");
    let schema: TagSchema = serde_json::from_value(schema).expect("a tag schema");
    let about = case
        .about
        .as_deref()
        .expect("a tagging case is about a category");
    let category = schema
        .tags
        .iter()
        .find(|category| category.name == about)
        .expect("the category is the schema's")
        .clone();
    (schema, category)
}

/// The prompt of a passage's job, whose params are `stated`, around `piece`.
fn asked(piece: &str, stated: &Value) -> String {
    match job(stated) {
        MarkJobParams::HighlightingJobParams(params) => highlight_prompt(piece, &params),
        MarkJobParams::CommentingJobParams(params) => comment_prompt(piece, &params),
        MarkJobParams::AssessingJobParams(params) => assessment_prompt(piece, &params),
        MarkJobParams::LinkingJobParams(_) | MarkJobParams::TaggingJobParams(_) => {
            panic!("a job of one prompt for each unit: {stated}")
        }
    }
}

/// The prompt this crate builds of what `case` asks with, around its piece.
fn built(case: &MarkCase) -> String {
    let piece = case.piece.as_str();
    let about = || {
        case.about
            .as_deref()
            .expect("a linking case is about an entity type")
    };
    match job(&case.params) {
        MarkJobParams::HighlightingJobParams(_)
        | MarkJobParams::CommentingJobParams(_)
        | MarkJobParams::AssessingJobParams(_) => asked(piece, &case.params),
        MarkJobParams::LinkingJobParams(_) if case.asks == "count" => {
            count_prompt(piece, &[about()])
        }
        MarkJobParams::LinkingJobParams(params) => mention_prompt(
            piece,
            &[about()],
            params.include_descriptive_references == Some(true),
            params.source_language.as_deref(),
        ),
        MarkJobParams::TaggingJobParams(params) => {
            let (schema, category) = tagging(case);
            tag_prompt(piece, &schema, &category, params.source_language.as_deref())
        }
    }
}

#[test]
fn a_prompt_is_word_for_word_the_one_the_suite_holds_a_worker_to() {
    let mut wrong = Vec::new();
    let mut asked = BTreeMap::<String, usize>::new();
    for case in mark_cases() {
        *asked.entry(case.asks.clone()).or_default() += 1;
        let prompt = built(&case);
        if prompt != case.prompt {
            wrong.push(format!(
                "{} ({}):\n--- built\n{prompt}\n--- stated\n{}",
                case.name, case.why, case.prompt
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    let kinds: BTreeSet<&str> = asked.keys().map(String::as_str).collect();
    assert_eq!(
        kinds,
        BTreeSet::from([
            "assessing",
            "commenting",
            "count",
            "highlighting",
            "linking",
            "tagging"
        ]),
        "the cases are of every kind of call a mark job makes"
    );
    assert!(asked.values().sum::<usize>() >= 39, "{asked:?}");
}

#[test]
fn a_generation_s_prompt_is_word_for_word_the_one_the_suite_holds_a_worker_to() {
    let mut read = 0;
    let mut repaired = 0;
    for case in cases() {
        let Case::Yield(case) = case else { continue };
        let params: GenerationJobParams =
            serde_json::from_value(case.params).expect("a yield job's params");
        // A job that states no format writes Markdown.
        let written_as = params
            .output_media_type
            .unwrap_or(SupportedMediaType::TextMarkdown);
        let repair = case.repair.map(|refused| Repair {
            source: refused.source,
            error: refused.error,
        });
        repaired += usize::from(repair.is_some());
        let prompt = generation_prompt(&params, written_as, repair.as_ref())
            .expect("the context names resources");
        assert_eq!(prompt, case.prompt, "{} ({})", case.name, case.why);
        read += 1;
    }
    assert!(read >= 5, "{read}");
    assert!(repaired >= 1, "{repaired}");
}

// ── what no case states of a mark job's ─────────────────────────────────

/// `case`'s prompt with the one `from` it has made `to`.
fn with(case: &MarkCase, from: &str, to: &str) -> String {
    assert_eq!(case.prompt.matches(from).count(), 1, "{from:?}");
    case.prompt.replace(from, to)
}

#[test]
fn a_prompt_carries_its_piece_as_it_was_given() {
    // Whoever cuts the piece sizes it and takes the white space off its ends. A prompt that cut or trimmed it again would
    // lose text unseen.
    let short = "  Ada wrote the first program.\n\nBabbage built nothing.  \n".to_owned();
    let long = short.clone() + &"x".repeat(100_000);
    let (schema, claim) = tagging(&case("tagging-claim"));
    let of_passages = [
        json!({"motivation": "highlighting"}),
        json!({"motivation": "highlighting", "instructions": "Highlight every date."}),
        json!({"motivation": "commenting"}),
        json!({"motivation": "commenting", "instructions": "Explain."}),
        json!({"motivation": "assessing"}),
        json!({"motivation": "assessing", "instructions": "Judge."}),
    ];
    for piece in [&short, &long] {
        let mut carried: Vec<String> = of_passages
            .iter()
            .map(|params| asked(piece, params))
            .collect();
        carried.push(tag_prompt(piece, &schema, &claim, None));
        for prompt in &carried {
            let around =
                format!("\n\nText to analyze:\n---\n{piece}\n---\n\nReturn a JSON array of ");
            assert_eq!(prompt.matches(&around).count(), 1, "{prompt}");
        }
        let mentions = mention_prompt(piece, &["Person"], false, None);
        assert!(mentions.contains(&format!(
            "\n\nText to analyze:\n\"\"\"\n{piece}\n\"\"\"\n\nRespond with a JSON array of entities found."
        )));
        let count = count_prompt(piece, &["Person"]);
        assert!(count.ends_with(&format!("\n\nText:\n\"\"\"\n{piece}\n\"\"\"")));
    }
}

#[test]
fn an_assessment_with_no_instructions_states_a_density_and_the_languages_where_the_job_has_them() {
    // No case states these three of an assessing job that has no instructions. They stand where a commenting job's do.
    let plain = case("assessing-plain");
    let stated =
        json!({"motivation": "assessing", "density": 3, "language": "de", "sourceLanguage": "fr"});
    assert_eq!(
        asked(&plain.piece, &stated),
        with(
            &plain,
            "\n- Aim for 2-6 assessments per 2000 words (focus on key passages)\n",
            "\n- Aim for approximately 3 assessments per 2000 words\n\
             \nSource text language: French.\n\
             \nIMPORTANT: Write your assessments in German.\n",
        )
    );
}

#[test]
fn a_density_that_is_no_whole_number_is_said_with_its_fraction() {
    let dense = case("highlighting-dense");
    let stated = json!({"motivation": "highlighting", "density": 2.5, "sourceLanguage": "de"});
    assert_eq!(
        asked(&dense.piece, &stated),
        with(
            &dense,
            "approximately 5 highlights",
            "approximately 2.5 highlights"
        )
    );
}

#[test]
fn a_density_of_none_is_no_density() {
    for kind in ["highlighting", "commenting-plain", "assessing-plain"] {
        let plain = case(kind);
        let mut stated = plain.params.clone();
        stated["density"] = json!(0);
        assert_eq!(asked(&plain.piece, &stated), plain.prompt, "{kind}");
    }
}

#[test]
fn text_to_be_written_in_english_is_asked_for_in_no_words() {
    // English is what a model writes when it is told nothing.
    for kind in ["commenting-plain", "assessing-plain"] {
        let plain = case(kind);
        let mut stated = plain.params.clone();
        stated["language"] = json!("en");
        assert_eq!(asked(&plain.piece, &stated), plain.prompt, "{kind}");
    }
}

#[test]
fn a_language_is_found_by_its_tag_in_whatever_case_and_one_the_registry_lacks_is_said_as_its_tag() {
    let dense = case("highlighting-dense");
    let in_language = |tag: &str| {
        let stated = json!({"motivation": "highlighting", "density": 5, "sourceLanguage": tag});
        asked(&dense.piece, &stated)
    };
    assert_eq!(in_language("DE"), dense.prompt);
    for tag in ["tlh", "de-CH"] {
        assert_eq!(
            in_language(tag),
            with(
                &dense,
                "Source text language: German.",
                &format!("Source text language: {tag}.")
            )
        );
    }
}

#[test]
fn instructions_and_a_language_of_no_characters_are_none() {
    for kind in ["highlighting", "commenting-plain", "assessing-plain"] {
        let plain = case(kind);
        let mut stated = plain.params.clone();
        stated["instructions"] = json!("");
        stated["sourceLanguage"] = json!("");
        if kind != "highlighting" {
            stated["language"] = json!("");
        }
        assert_eq!(asked(&plain.piece, &stated), plain.prompt, "{kind}");
    }
}

#[test]
fn several_entity_types_are_asked_for_and_counted_together() {
    let person = case("linking-person");
    assert_eq!(
        mention_prompt(&person.piece, &["Person", "Place"], false, None),
        with(
            &person,
            "mentions of: Person.",
            "mentions of: Person, Place."
        )
    );
    let count = case("linking-person-count");
    assert_eq!(
        count_prompt(&count.piece, &["Person", "Place"]),
        with(
            &count,
            "mention of: Person in",
            "mention of: Person, Place in"
        )
    );
}

#[test]
fn a_category_with_no_examples_has_no_key_questions() {
    let claim = case("tagging-claim");
    let (schema, category) = tagging(&claim);
    let bare = TagCategory {
        examples: Vec::new(),
        ..category
    };
    assert_eq!(
        tag_prompt(&claim.piece, &schema, &bare, None),
        with(
            &claim,
            "Key questions:\n- What is being asserted?\n",
            "Key questions:\n\n"
        )
    );
}
