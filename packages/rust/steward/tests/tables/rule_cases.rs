//! What a record lacks by each rule, held to Protocol's
//! `specs/src/steward/rule-cases.json`: every case, by every rule at once.

use crate::support::{definitions, rule_cases, rules, stated, words};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use xynolog::media_types::MEDIA_TYPES;
use xynolog::media_types::TextSource;
use xynolog::service_tables::steward_words;
use xynolog::testing::as_id;
use xynolog::types::{
    ResourceId, StewardRulePart, StewardRulesDefinitionsItem, StewardRulesDefinitionsItemWaysItem,
    StewardRulesRulesItem,
};
use xynolog_protocol_data::StewardRuleCasesRecordItem;
use xynolog_steward::rules::{Content, Facts, Rule, Rules, Words, job_for};

fn facts(stated: &StewardRuleCasesRecordItem) -> Facts {
    Facts {
        resource_id: as_id(&stated.resource_id),
        archived: stated.archived,
        display: stated
            .display
            .as_ref()
            .map(|display| Content::new(&display.media_type, &display.checksum)),
        texts: stated.texts.iter().cloned().collect(),
    }
}

/// What `rules` lack in the record, each as the table states one.
fn lacking(rules: &[Rule], record: &[StewardRuleCasesRecordItem]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for rule in rules {
        for resource in record {
            let facts = facts(resource);
            let Some(content) = rule.lacks(&facts) else {
                continue;
            };
            let job = job_for(&facts.resource_id, content).expect("a job for what is lacking");
            found.insert(shown(
                &rule.name,
                &resource.creator,
                &content.checksum,
                &serde_json::to_value(job).expect("a job writes as JSON"),
            ));
        }
    }
    found
}

fn shown(rule: &str, requester: &str, checksum: &str, job: &Value) -> String {
    json!([rule, requester, checksum, job]).to_string()
}

#[test]
fn a_record_lacks_by_the_rules_the_jobs_the_table_says() {
    let table = rule_cases();
    assert!(!table.cases.is_empty(), "the table states no case");
    let rules = rules();
    for case in &table.cases {
        let expected: BTreeSet<String> = case
            .lacks
            .iter()
            .map(|lack| {
                shown(
                    &lack.rule,
                    &lack.requester,
                    &lack.content_checksum,
                    &lack.job,
                )
            })
            .collect();
        assert_eq!(lacking(&rules, &case.record), expected, "{}", case.why);
    }
}

/// The rule of the table, changed.
fn changed(change: impl FnOnce(&mut StewardRulesRulesItem)) -> Result<Rule, String> {
    let mut rule = stated().remove(0);
    change(&mut rule);
    Rule::read(&rule, &words()).map_err(|unread| unread.to_string())
}

#[test]
fn the_rules_protocol_states_are_read() {
    let read = Rules::stated().expect("each rule can be carried out");
    assert!(!read.rules.is_empty(), "the table states no rule");
    assert!(read.pause_after_count > 0);
}

#[test]
fn a_rule_about_two_resources_at_once_is_refused() {
    let refusal = changed(|rule| {
        let mut other = rule.r#where[0].clone();
        other.of = vec!["s".to_owned()];
        rule.r#where.push(other);
    })
    .expect_err("one look is at one resource");
    assert!(refusal.contains("resource-text"), "{refusal}");
}

#[test]
fn a_rule_whose_content_is_no_displays_is_refused() {
    changed(|rule| rule.r#where.retain(|part| part.of.len() == 1))
        .expect_err("nothing says whose the content is");
}

#[test]
fn a_rule_that_says_a_content_only_where_it_must_not_be_is_refused() {
    changed(|rule| {
        for part in &mut rule.r#where {
            if part.of.len() == 2 {
                part.not = Some(Default::default());
            }
        }
    })
    .expect_err("nothing says whose the content is");
}

fn part(word: &str, of: &[&str]) -> StewardRulePart {
    StewardRulePart::new(word, of.iter().map(|name| (*name).to_owned()).collect())
}

fn denied(word: &str, of: &[&str]) -> StewardRulePart {
    StewardRulePart {
        not: Some(Default::default()),
        ..part(word, of)
    }
}

/// `word`, which is so of `of` where each part of any one of `ways` is.
fn definition(word: &str, of: &[&str], ways: &[&[StewardRulePart]]) -> StewardRulesDefinitionsItem {
    StewardRulesDefinitionsItem {
        word: word.to_owned(),
        of: of.iter().map(|name| (*name).to_owned()).collect(),
        ways: (1..)
            .zip(ways)
            .map(|(number, parts)| StewardRulesDefinitionsItemWaysItem {
                name: format!("way-{number}"),
                r#where: parts.to_vec(),
            })
            .collect(),
    }
}

/// Protocol's words, and `added` after them.
fn words_with(added: StewardRulesDefinitionsItem) -> Result<Words, String> {
    let facts = steward_words().expect("the SDK holds the table of the words");
    let mut all = definitions();
    all.push(added);
    Words::read(&facts, &all).map_err(|unread| unread.to_string())
}

/// Which of a picture, a page of text and a PDF nobody has read lacks its text
/// by the table's rule, where `said` has to be so of it too.
fn lacking_where(added: StewardRulesDefinitionsItem, said: StewardRulePart) -> Vec<&'static str> {
    let words = words_with(added).expect("it can be carried out");
    let mut rule = stated().remove(0);
    rule.r#where.push(said);
    let rule = Rule::read(&rule, &words).expect("it can be carried out");
    ["image/png", "text/plain", "application/pdf"]
        .into_iter()
        .filter(|media_type| {
            rule.lacks(&Facts {
                resource_id: as_id("res-1"),
                archived: false,
                display: Some(Content::new(media_type, "a checksum")),
                texts: BTreeSet::new(),
            })
            .is_some()
        })
        .collect()
}

#[test]
fn a_word_nobody_has_code_for_is_carried_out_by_its_definition() {
    let by = |ways: &[&[StewardRulePart]]| {
        lacking_where(definition("wanted", &["c"], ways), part("wanted", &["c"]))
    };
    let (own, read) = ([part("decoded", &["c"])], [part("derived", &["c"])]);
    assert_eq!(by(&[&own, &read]), ["application/pdf"], "either way");
    assert_eq!(by(&[&own]), [""; 0], "its one way is not so");
    assert_eq!(
        by(&[&[part("textual", &["c"]), denied("decoded", &["c"])]]),
        ["application/pdf"],
        "made of a word that is defined, and of one that is denied"
    );
}

#[test]
fn what_a_definition_calls_its_things_is_its_own() {
    let added = || {
        definition(
            "unread",
            &["b", "x"],
            &[&[
                part("content", &["x", "b"]),
                denied("anchored", &["x", "b"]),
            ]],
        )
    };
    assert_eq!(
        lacking_where(added(), part("unread", &["c", "r"])),
        ["application/pdf"]
    );
    let mut rule = stated().remove(0);
    rule.r#where.push(part("unread", &["r", "c"]));
    let words = words_with(added()).expect("it can be carried out");
    Rule::read(&rule, &words).expect_err("the word takes the content first");
}

#[test]
fn a_definition_that_cannot_be_carried_out_is_refused() {
    let content = || part("content", &["r", "c"]);
    let refused = [
        (
            "made of no word",
            definition("odd", &["c"], &[&[part("large", &["c"])]]),
        ),
        (
            "made of itself",
            definition("odd", &["c"], &[&[part("odd", &["c"])]]),
        ),
        ("with no way to be so", definition("odd", &["c"], &[])),
        (
            "a fact's name",
            definition("archived", &["r"], &[&[part("resource", &["r"])]]),
        ),
        (
            "defined already",
            definition("textual", &["c"], &[&[part("decoded", &["c"])]]),
        ),
        (
            "about two resources at once",
            definition(
                "odd",
                &["r", "s"],
                &[&[part("archived", &["r"]), part("archived", &["s"])]],
            ),
        ),
        (
            "of something it does not name",
            definition("odd", &["c"], &[&[content()]]),
        ),
        (
            "of something no way is of",
            definition("odd", &["r", "c"], &[&[part("decoded", &["c"])]]),
        ),
        (
            "of a resource in one way and a content in another",
            definition(
                "odd",
                &["a"],
                &[&[part("archived", &["a"])], &[part("decoded", &["a"])]],
            ),
        ),
        (
            "of one thing that is a resource and a content",
            definition(
                "odd",
                &["a"],
                &[&[part("archived", &["a"]), part("decoded", &["a"])]],
            ),
        ),
        (
            "a word given too much",
            definition(
                "odd",
                &["r", "c"],
                &[&[content(), part("decoded", &["c", "c"])]],
            ),
        ),
    ];
    for (why, added) in refused {
        let name = added.word.clone();
        let refusal = words_with(added).expect_err(why);
        assert!(refusal.contains(&name), "{why}: {refusal}");
    }
}

#[test]
fn a_rule_of_a_word_there_is_not_is_refused() {
    let refusal = changed(|rule| rule.holds.word = "summary".to_owned())
        .expect_err("nobody has said what it means");
    assert!(refusal.contains("summary"), "{refusal}");
}

#[test]
fn a_rule_that_could_want_the_text_of_what_has_none_is_refused() {
    changed(|rule| rule.r#where.retain(|part| part.word != "textual"))
        .expect_err("a picture would lack a text for good");
}

#[test]
fn a_job_can_be_asked_for_of_every_type_whose_text_is_derived_and_of_no_other() {
    let id: ResourceId = as_id("res-1");
    for row in MEDIA_TYPES {
        let job = job_for(&id, &Content::new(row.media_type, "a checksum"));
        assert_eq!(
            job.is_some(),
            row.text_source == TextSource::Derived,
            "{}",
            row.media_type
        );
    }
}
