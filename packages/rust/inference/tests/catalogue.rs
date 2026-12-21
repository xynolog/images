//! Reading the model catalogue: the one file the repository keeps, entry by
//! entry against its own JSON, and what no catalogue is.
//!
//! A file that is refused here is the repository's own with one thing wrong
//! in it, so each refusal is one a bad bump of the pin would meet.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xynolog_inference::catalogue::{
    Catalogue, CatalogueError, Effort, ModelFacts, Models, read_catalogue,
};

const KEPT: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/catalogue/model-catalogue.json"
);

/// The file the repository keeps, as its JSON.
fn written() -> Value {
    serde_json::from_str(&fs::read_to_string(KEPT).expect("the catalogue is there"))
        .expect("the catalogue is JSON")
}

/// A directory of this test's own, gone when it ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Scratch {
        let directory =
            std::env::temp_dir().join(format!("xynolog-inference-{}-{test}", std::process::id()));
        fs::create_dir_all(&directory).expect("a scratch directory is made");
        Scratch(directory)
    }

    /// The path of a file here that holds `text`.
    fn holding(&self, text: &str) -> PathBuf {
        let path = self.0.join("model-catalogue.json");
        fs::write(&path, text).expect("a scratch file is written");
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // The directory is this test's own, and one left behind fails nothing.
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An entry as the generator writes one, with every fact stated.
fn stated() -> Value {
    json!({
        "limit": {"context": 400_000, "input": 272_000, "output": 128_000},
        "reasoning": true,
        "reasoning_options": [
            {"type": "effort", "values": ["medium", "minimal", "high", "low"]},
            {"type": "toggle"},
            {"type": "budget_tokens", "min": 0, "max": 24_576},
        ],
        "status": "deprecated",
        "structured_output": true,
        "temperature": false,
    })
}

/// `entry` with its `member` as `value`.
fn with(mut entry: Value, member: &str, value: Value) -> Value {
    *entry
        .pointer_mut(member)
        .unwrap_or_else(|| panic!("an entry has {member}")) = value;
    entry
}

/// `entry` with one more member.
fn and(mut entry: Value, within: &str, member: &str, value: Value) -> Value {
    entry
        .pointer_mut(within)
        .and_then(Value::as_object_mut)
        .unwrap_or_else(|| panic!("an entry has the object {within}"))
        .insert(member.to_owned(), value);
    entry
}

/// `entry` with no `member`.
fn without(mut entry: Value, within: &str, member: &str) -> Value {
    entry
        .pointer_mut(within)
        .and_then(Value::as_object_mut)
        .and_then(|object| object.remove(member))
        .unwrap_or_else(|| panic!("an entry has {within}/{member}"));
    entry
}

/// The repository's catalogue with `entry` in place of what it says of one of
/// OpenAI's models: the file, that model, and the line it is on.
struct Saying {
    text: String,
    model: String,
    line: usize,
}

fn saying(entry: &Value) -> Saying {
    let kept = fs::read_to_string(KEPT).expect("the catalogue is there");
    let model = written()["providers"]["openai"]["models"]
        .as_object()
        .and_then(|models| models.keys().next().cloned())
        .expect("the catalogue has a model of OpenAI's");
    let opening = format!("        \"{model}\": ");
    // Another provider may serve a model of the same name, on a line of its own.
    let section = kept
        .lines()
        .position(|line| line == "    \"openai\": {")
        .expect("OpenAI's models begin on a line of their own");
    let mut lines: Vec<String> = kept.lines().map(str::to_owned).collect();
    let at = (section..lines.len())
        .find(|at| lines[*at].starts_with(&opening))
        .expect("the model is on a line of its own");
    let comma = if lines[at].ends_with(',') { "," } else { "" };
    lines[at] = format!("{opening}{entry}{comma}");
    Saying {
        text: lines.join("\n"),
        model,
        line: at + 1,
    }
}

/// What is read of `entry`, as one model of a catalogue.
fn facts_of(scratch: &Scratch, entry: &Value) -> ModelFacts {
    let Saying { text, model, .. } = saying(entry);
    let catalogue =
        read_catalogue(&scratch.holding(&text)).expect("the entry is one of a catalogue");
    catalogue.openai[&model].clone()
}

/// What an entry's JSON states, in the reader's own words for it.
fn facts_in(entry: &Value) -> ModelFacts {
    let options: Vec<&Value> = entry["reasoning_options"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let of = |kind: &'static str| options.iter().filter(move |option| option["type"] == kind);
    ModelFacts {
        context_tokens: entry["limit"]["context"].as_u64().expect("a window"),
        max_input_tokens: entry["limit"]["input"].as_u64(),
        max_output_tokens: entry["limit"]["output"].as_u64().expect("a ceiling"),
        accepts_temperature: entry["temperature"].as_bool(),
        structured_output: entry["structured_output"].as_bool(),
        thinking_off: of("toggle").next().is_some(),
        efforts: of("effort")
            .flat_map(|option| option["values"].as_array().expect("the efforts"))
            .map(|effort| match effort.as_str().expect("an effort") {
                "none" => Effort::None,
                "minimal" => Effort::Minimal,
                "low" => Effort::Low,
                "medium" => Effort::Medium,
                "high" => Effort::High,
                "xhigh" => Effort::Xhigh,
                "max" => Effort::Max,
                other => panic!("the catalogue names the effort {other}"),
            })
            .collect(),
        least_budget: of("budget_tokens")
            .filter_map(|option| option["min"].as_u64())
            .min(),
    }
}

#[test]
fn each_entry_is_read_as_the_file_has_it_under_its_own_provider() {
    let catalogue = read_catalogue(Path::new(KEPT)).expect("the repository's catalogue is one");
    let written = written();
    assert_eq!(catalogue.generated_at, written["generatedAt"]);

    let Catalogue {
        generated_at: _,
        google,
        openai,
        together,
    } = catalogue;
    let mut read = BTreeMap::from([
        ("google", google),
        ("openai", openai),
        ("togetherai", together),
    ]);
    for (provider, held) in written["providers"].as_object().expect("the providers") {
        let expected: Models = held["models"]
            .as_object()
            .expect("the models")
            .iter()
            .map(|(model, entry)| (model.clone(), facts_in(entry)))
            .collect();
        assert!(!expected.is_empty(), "the file has no model of {provider}");
        assert_eq!(read.remove(provider.as_str()), Some(expected), "{provider}");
    }
    assert!(read.is_empty(), "read, and not in the file: {read:?}");
}

#[test]
fn what_an_entry_states_is_read_as_it_is_and_what_it_does_not_is_none() {
    let scratch = Scratch::new("stated");
    assert_eq!(
        facts_of(&scratch, &stated()),
        ModelFacts {
            context_tokens: 400_000,
            max_input_tokens: Some(272_000),
            max_output_tokens: 128_000,
            accepts_temperature: Some(false),
            structured_output: Some(true),
            thinking_off: true,
            // As the catalogue lists them, which is not from least to most for every model.
            efforts: vec![Effort::Medium, Effort::Minimal, Effort::High, Effort::Low],
            least_budget: Some(0),
        }
    );
    assert_eq!(
        facts_of(
            &scratch,
            &json!({
                "limit": {"context": 128_000, "input": null, "output": 16_384},
                "reasoning": false,
                "reasoning_options": null,
                "status": null,
                "structured_output": null,
                "temperature": null,
            })
        ),
        ModelFacts {
            context_tokens: 128_000,
            max_input_tokens: None,
            max_output_tokens: 16_384,
            accepts_temperature: None,
            structured_output: None,
            thinking_off: false,
            efforts: vec![],
            least_budget: None,
        }
    );
}

#[test]
fn the_least_budget_is_the_least_number_of_tokens_stated() {
    let scratch = Scratch::new("budgets");
    for (options, least) in [
        (
            json!([{"type": "budget_tokens", "min": 512, "max": 24_576}]),
            Some(512),
        ),
        (
            json!([{"type": "budget_tokens", "min": null, "max": 24_576}]),
            None,
        ),
        // The catalogue writes -1 for a budget the model sets itself, which is no number of tokens.
        (
            json!([{"type": "budget_tokens", "min": -1, "max": 24_576}]),
            None,
        ),
        (
            json!([
                {"type": "budget_tokens", "min": 1024, "max": null},
                {"type": "budget_tokens", "min": 128, "max": null},
                {"type": "budget_tokens", "min": 512, "max": null},
                {"type": "budget_tokens", "min": -1, "max": null},
            ]),
            Some(128),
        ),
    ] {
        let entry = with(stated(), "/reasoning_options", options);
        assert_eq!(facts_of(&scratch, &entry).least_budget, least, "{entry}");
    }
}

#[test]
fn the_efforts_are_ordered_from_least_to_most() {
    // The order of the providers' own words for them, which is how a driver finds the least a model takes.
    assert!(
        [
            Effort::None,
            Effort::Minimal,
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::Xhigh,
            Effort::Max,
        ]
        .is_sorted_by(|less, more| less < more)
    );
}

#[test]
fn a_member_no_caller_reads_is_held_to_be_there_and_to_nothing_more() {
    let scratch = Scratch::new("unread");
    for (member, value) in [
        ("/status", json!("retired")),
        ("/reasoning", json!(null)),
        ("/reasoning_options/2/max", json!("no end")),
    ] {
        assert_eq!(
            facts_of(&scratch, &with(stated(), member, value)),
            facts_in(&stated()),
            "{member}"
        );
    }
}

/// What `read_catalogue` says of `text`, which is no catalogue: the failure,
/// and the words of what is wrong in it.
fn refusal(scratch: &Scratch, text: &str, what: &str) -> String {
    let path = scratch.holding(text);
    let refused = read_catalogue(&path).expect_err(what);
    assert!(
        matches!(refused, CatalogueError::NotOne { .. }),
        "{what}: {refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!("{} is not a model catalogue", path.display()),
        "{what}"
    );
    refused
        .source()
        .unwrap_or_else(|| panic!("{what}: what is wrong in it is its source"))
        .to_string()
}

#[test]
fn an_entry_that_is_not_one_is_refused_by_the_line_its_model_is_on() {
    let scratch = Scratch::new("entries");
    let options = |options: Value| with(stated(), "/reasoning_options", options);
    for (what, entry, said) in [
        (
            "a window of nothing",
            with(stated(), "/limit/context", json!(0)),
            "expected a nonzero u64",
        ),
        (
            "an output ceiling of nothing",
            with(stated(), "/limit/output", json!(0)),
            "expected a nonzero u64",
        ),
        (
            "a window that is not a whole number",
            with(stated(), "/limit/context", json!(400_000.5)),
            "expected a nonzero u64",
        ),
        (
            "an input ceiling of nothing, where null says none is stated",
            with(stated(), "/limit/input", json!(0)),
            "expected a nonzero u64",
        ),
        (
            "no input ceiling at all, where null says none is stated",
            without(stated(), "/limit", "input"),
            "missing field `input`",
        ),
        (
            "no `reasoning` at all",
            without(stated(), "", "reasoning"),
            "missing field `reasoning`",
        ),
        (
            "no `structured_output` at all",
            without(stated(), "", "structured_output"),
            "missing field `structured_output`",
        ),
        (
            "no `temperature` at all",
            without(stated(), "", "temperature"),
            "missing field `temperature`",
        ),
        (
            "no `status` at all",
            without(stated(), "", "status"),
            "missing field `status`",
        ),
        (
            "no `reasoning_options` at all",
            without(stated(), "", "reasoning_options"),
            "missing field `reasoning_options`",
        ),
        (
            "a `structured_output` that is a number",
            with(stated(), "/structured_output", json!(1)),
            "expected a boolean",
        ),
        (
            "a fact the reader does not know",
            and(stated(), "", "tool_call", json!(true)),
            "unknown field `tool_call`",
        ),
        (
            "a limit the reader does not know",
            and(stated(), "/limit", "reasoning", json!(1)),
            "unknown field `reasoning`",
        ),
        (
            "a reasoning effort the reader does not know",
            options(json!([{"type": "effort", "values": ["low", "ultra"]}])),
            "unknown variant `ultra`",
        ),
        (
            "a reasoning effort that is null",
            options(json!([{"type": "effort", "values": [null, "low"]}])),
            "invalid type",
        ),
        (
            "a kind of reasoning option the reader does not know",
            options(json!([{"type": "schedule"}])),
            "unknown variant `schedule`",
        ),
        (
            "a budget with no `min` member",
            options(json!([{"type": "budget_tokens", "max": 0}])),
            "missing field `min`",
        ),
        (
            "a budget with no `max` member",
            options(json!([{"type": "budget_tokens", "min": 0}])),
            "missing field `max`",
        ),
        (
            "a toggle with a member of its own",
            options(json!([{"type": "toggle", "values": ["on"]}])),
            "unknown field `values`",
        ),
    ] {
        let Saying { text, line, .. } = saying(&entry);
        let refused = refusal(&scratch, &text, what);
        assert!(refused.contains(said), "{what}: {refused}");
        assert!(
            refused.contains(&format!(" at line {line} column ")),
            "{what}: {refused}"
        );
    }
}

#[test]
fn a_file_that_is_not_a_catalogue_is_refused_and_no_value_is_put_in_its_place() {
    let scratch = Scratch::new("files");
    let mut fourth = written();
    fourth["providers"]["mistral"] = json!({"models": {}});
    let whole = |written: Value| written.to_string();
    for (what, text, said) in [
        (
            "a provider the reader does not know",
            whole(fourth),
            "unknown field `mistral`",
        ),
        (
            "a provider missing",
            whole(without(written(), "/providers", "togetherai")),
            "missing field `togetherai`",
        ),
        (
            "no word of when it was made",
            whole(without(written(), "", "generatedAt")),
            "missing field `generatedAt`",
        ),
        (
            "no word of the version it was made from",
            whole(without(written(), "", "version")),
            "missing field `version`",
        ),
        (
            "the catalogue's own file, which is not this one",
            json!({"openai": {"id": "openai", "models": {}}}).to_string(),
            "unknown field `openai`",
        ),
        (
            "text that is not JSON",
            r#"{"package": "@opencode-ai/models", "vers"#.to_owned(),
            "EOF while parsing",
        ),
        ("nothing", String::new(), "EOF while parsing"),
    ] {
        let refused = refusal(&scratch, &text, what);
        assert!(refused.contains(said), "{what}: {refused}");
    }
}

#[test]
fn a_file_that_is_not_there_fails_naming_the_path() {
    // There is no other place a catalogue is looked for, and none is made up.
    let scratch = Scratch::new("absent");
    let absent = scratch.0.join("no-such-catalogue.json");
    let unread = read_catalogue(&absent).expect_err("there is no such file");
    assert!(
        matches!(unread, CatalogueError::Unread { .. }),
        "{unread:?}"
    );
    assert_eq!(
        unread.to_string(),
        format!("{} cannot be read", absent.display())
    );
    let cause = unread
        .source()
        .and_then(|cause| cause.downcast_ref::<std::io::Error>())
        .expect("the system's failure is its source");
    assert_eq!(cause.kind(), std::io::ErrorKind::NotFound);
}
