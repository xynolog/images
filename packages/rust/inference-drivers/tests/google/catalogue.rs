//! Each of Google's models in the catalogue an image carries, asked as the
//! catalogue says of it.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Map, Value, json};
use xynolog::service_texts::worker_messages_factory_effort_unsendable;
use xynolog::types::{Engine, InferenceProvider};
use xynolog_inference::client::InferenceClient;
use xynolog_inference_drivers::factory::{FactoryError, create_inference_client};

use crate::PLAYED_KEY;
use crate::api::{Google, reply};

/// The efforts a catalogue names, from the least (WORKER-SERVICE.md D26).
const LEAST_FIRST: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The catalogue, which `make` puts in each image that asks a model.
fn carried() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../inference/catalogue/model-catalogue.json")
}

/// The thinking a request asks of the model `entry` states, by this test's
/// own reading of the rule (D23), or the effort that cannot be sent.
fn thinking(entry: &Value) -> Result<Option<Value>, &str> {
    let options = entry["reasoning_options"].as_array();
    let of_type = |named: &'static str| {
        let options = options.into_iter().flatten();
        options.filter(move |option| option["type"] == named)
    };
    let leasts: Vec<u64> = of_type("budget_tokens")
        .filter_map(|option| option["min"].as_u64())
        .collect();
    if of_type("toggle").next().is_some() || leasts.contains(&0) {
        return Ok(Some(json!({"thinkingBudget": 0})));
    }
    let efforts = of_type("effort")
        .flat_map(|option| option["values"].as_array().expect("its efforts"))
        .map(|effort| effort.as_str().expect("an effort"));
    let least = efforts.min_by_key(|effort| LEAST_FIRST.iter().position(|each| each == effort));
    match least {
        Some(unsendable @ ("none" | "max")) => Err(unsendable),
        Some(level) => Ok(Some(json!({"thinkingLevel": level.to_uppercase()}))),
        None => Ok(leasts
            .iter()
            .min()
            .map(|least| json!({"thinkingBudget": least}))),
    }
}

#[tokio::test]
async fn each_of_googles_models_in_the_catalogue_an_image_carries_is_asked_as_it_says() {
    let read = std::fs::read(carried()).expect("the catalogue");
    let read: Value = serde_json::from_slice(&read).expect("the catalogue is JSON");
    let models: &Map<String, Value> = read["providers"]["google"]["models"]
        .as_object()
        .expect("Google's models");
    let played = Google::stood_in().await;
    let mut asked_for = BTreeSet::new();
    for (model, entry) in models {
        let engine = Engine {
            provider: InferenceProvider::Google,
            model: model.clone(),
        };
        let made = create_inference_client(&engine, &played.origin, Some(PLAYED_KEY), &carried());
        let thinking = match thinking(entry) {
            Ok(thinking) => thinking,
            Err(effort) => {
                let refusal = made.err().expect("no client");
                assert!(
                    matches!(refusal, FactoryError::CatalogueRequired { .. }),
                    "{model}: {refusal:?}"
                );
                assert_eq!(
                    refusal.to_string(),
                    worker_messages_factory_effort_unsendable(effort, model, "Google")
                );
                asked_for.insert(effort.to_owned());
                continue;
            }
        };
        let client = made.unwrap_or_else(|refusal| panic!("{model}: {refusal}"));

        let limits = client.limits().await.expect("its limits").wire;
        let said = (limits.context_tokens, limits.max_output_tokens);
        // The provider's, which the stand-in states the same of every model, and not the catalogue's.
        assert_eq!(said, (1_048_576, 65_536), "{model}");
        assert_eq!(
            limits.accepts_temperature,
            entry["temperature"].as_bool(),
            "{model}"
        );

        played.script([reply("ok")]);
        let text = client.generate_text("p", 100, 0.5).await;
        text.unwrap_or_else(|failure| panic!("{model}: {failure}"));
        let mut config = json!({"maxOutputTokens": 100});
        if entry["temperature"] == true {
            config["temperature"] = json!(0.5);
        }
        asked_for.insert(thinking.as_ref().map_or_else(String::new, Value::to_string));
        if let Some(thinking) = thinking {
            config["thinkingConfig"] = thinking;
        }
        let posted = played.generations().pop().expect("a generation");
        assert_eq!(posted["generationConfig"], config, "{model}");
    }
    // Not all asked alike: the catalogue says more than one thing of Google's models.
    assert!(asked_for.len() > 2, "{asked_for:?}");
}
