//! What Protocol's table says of each model, as a model catalogue's file
//! says it: a driver is told it as a service's is, by the factory, which
//! reads the file.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use xynolog::protocol_data::{
    InferenceDriverCasesAnswersItem, InferenceDriverCasesInferenceProvider as Named,
    InferenceDriverCasesModelsValue,
};

use crate::{cases, counted_model};

/// What the model of `case` is called: one no other case asks, so that what
/// is counted and logged of it is the case's.
pub fn answered_model(case: &InferenceDriverCasesAnswersItem) -> String {
    format!("answered-{}", case.name)
}

/// What a catalogue says of a model it knows only the limits of.
fn silent() -> Value {
    json!({
        "limit": {"context": 1_000_000, "input": null, "output": 10_000},
        "reasoning": false,
        "reasoning_options": null,
        "status": null,
        "structured_output": null,
        "temperature": null,
    })
}

/// What the table says of a model, as the catalogue says it.
fn entry(stated: &InferenceDriverCasesModelsValue) -> Value {
    let mut options = Vec::new();
    if stated.thinking_off.is_some() {
        options.push(json!({"type": "toggle"}));
    }
    if let Some(efforts) = &stated.efforts {
        options.push(json!({"type": "effort", "values": efforts}));
    }
    if let Some(least) = stated.least_budget {
        options.push(json!({"type": "budget_tokens", "min": least, "max": null}));
    }
    let mut said = silent();
    said["limit"]["context"] = json!(stated.context_tokens);
    said["limit"]["input"] = json!(stated.max_input_tokens);
    said["limit"]["output"] = json!(stated.max_output_tokens);
    said["reasoning"] = json!(!options.is_empty());
    said["reasoning_options"] = json!(options);
    said["structured_output"] = json!(stated.holds_to_schema);
    said["temperature"] = json!(stated.accepts_temperature);
    said
}

/// The catalogue of every model the cases ask: the table's, and beside them
/// one for each case that is counted or logged, which no other case asks.
fn written() -> Value {
    let table = cases();
    let mut models = table.models.clone();
    for case in &table.answers {
        models.insert(answered_model(case), table.models[&case.model].clone());
    }
    let mut providers = [Named::Google, Named::Openai, Named::Together].map(|provider| {
        let of_it = models
            .iter()
            .filter(|(_, stated)| stated.provider == provider)
            .map(|(name, stated)| (name.clone(), entry(stated)));
        (provider, of_it.collect::<Map<String, Value>>())
    });
    for case in &table.counted {
        let mut stated = silent();
        if case.fails.as_deref() != Some("catalogue-no-structured-outputs") {
            stated["structured_output"] = json!(true);
        }
        for (provider, of_it) in &mut providers {
            if case.providers.contains(provider) {
                of_it.insert(counted_model(&case.name), stated.clone());
            }
        }
    }
    let [google, openai, together] = providers.map(|(_, of_it)| json!({"models": of_it}));
    json!({
        "package": "played",
        "version": "0.0.0",
        "generatedAt": "2026-01-01T00:00:00.000Z",
        "license": "MIT",
        "providers": {"google": google, "openai": openai, "togetherai": together},
    })
}

/// The path of the catalogue's file.
pub fn catalogue() -> &'static Path {
    static WRITTEN: OnceLock<PathBuf> = OnceLock::new();
    WRITTEN.get_or_init(|| {
        let kept = Path::new(env!("CARGO_TARGET_TMPDIR")).join("driver-cases-catalogue.json");
        let written = written().to_string();
        // This program also runs beside itself: one that is there is left to whoever reads it, and one that is not is
        // put there whole.
        if std::fs::read_to_string(&kept).is_ok_and(|held| held == written) {
            return kept;
        }
        let part = kept.with_extension(std::process::id().to_string());
        std::fs::write(&part, &written).expect("the catalogue is written");
        std::fs::rename(&part, &kept).expect("the catalogue is put in its place");
        kept
    })
}
