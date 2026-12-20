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
    json!({
        "limit": {
            "context": stated.context_tokens,
            "input": null,
            "output": stated.max_output_tokens,
        },
        "reasoning": !options.is_empty(),
        "reasoning_options": options,
        "status": null,
        "structured_output": stated.holds_to_schema,
        "temperature": stated.accepts_temperature,
    })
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
        let stated = InferenceDriverCasesModelsValue {
            provider: Named::Google,
            context_tokens: 1_000_000,
            max_output_tokens: 10_000,
            accepts_temperature: None,
            holds_to_schema: (case.fails.as_deref() != Some("catalogue-no-structured-outputs"))
                .then_some(true),
            thinking_off: None,
            efforts: None,
            least_budget: None,
        };
        for (provider, of_it) in &mut providers {
            if case.providers.contains(provider) {
                of_it.insert(counted_model(&case.name), entry(&stated));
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
        // This program also runs beside itself: what either reads is written whole.
        let part = kept.with_extension(std::process::id().to_string());
        std::fs::write(&part, written().to_string()).expect("the catalogue is written");
        std::fs::rename(&part, &kept).expect("the catalogue is put in its place");
        kept
    })
}
