//! Each of Together's models in the catalogue an image carries, asked as the
//! catalogue says of it.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Map, Value, json};
use xynolog::types::{Engine, InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, Limits};
use xynolog_inference_drivers::factory::create_inference_client;

use crate::PLAYED_KEY;
use crate::api::{Together, listed, reply};
use crate::stand_in::saying;

/// The efforts a catalogue names, from the least (WORKER-SERVICE.md D26).
const LEAST_FIRST: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// What a request says of the thinking of the model `entry` states, by this
/// test's own reading of the rule (D25).
fn thinking(entry: &Value) -> Option<(&'static str, Value)> {
    let of_type = |named: &'static str| {
        let options = entry["reasoning_options"].as_array().into_iter().flatten();
        options.filter(move |option| option["type"] == named)
    };
    if of_type("toggle").next().is_some() {
        return Some(("reasoning", json!({"enabled": false})));
    }
    let least = of_type("effort")
        .flat_map(|option| option["values"].as_array().expect("its efforts"))
        .min_by_key(|effort| LEAST_FIRST.iter().position(|each| *effort == each))?;
    Some(("reasoning_effort", least.clone()))
}

#[tokio::test]
async fn each_of_togethers_models_in_the_catalogue_an_image_carries_is_asked_as_it_says() {
    // The one `make` puts in each image that asks a model.
    let carried =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../inference/catalogue/model-catalogue.json");
    let read = std::fs::read(&carried).expect("the catalogue");
    let read: Value = serde_json::from_slice(&read).expect("the catalogue is JSON");
    let models: &Map<String, Value> = read["providers"]["togetherai"]["models"]
        .as_object()
        .expect("Together's models");
    let limit = |entry: &Value, named: &str| entry["limit"][named].as_u64();
    // A window over the one the catalogue states, so that whose word it is can be told.
    let window = |entry: &Value| limit(entry, "context").expect("a window") + 1;
    let played = Together::stood_in().await;
    let each = models
        .iter()
        .map(|(model, entry)| listed(model, json!(window(entry))));
    played.set_model(saying(200, &each.collect()));
    let mut asked_for = BTreeSet::new();
    for (model, entry) in models {
        let engine = Engine {
            provider: InferenceProvider::Together,
            model: model.clone(),
        };
        let client = create_inference_client(&engine, &played.origin, Some(PLAYED_KEY), &carried)
            .unwrap_or_else(|refusal| panic!("{model}: {refusal}"));

        let writes = limit(entry, "output").expect("a ceiling");
        // The most it reads, where the catalogue states less than the window (M8).
        let reads = limit(entry, "input").map_or(window(entry), |input| input.min(window(entry)));
        let stated = Limits {
            wire: InferenceLimits {
                accepts_temperature: entry["temperature"].as_bool(),
                ..InferenceLimits::new(reads, writes.min(reads))
            },
            output_tokens_per_hour: None,
        };
        let learned = client.limits().await.expect("its limits");
        assert_eq!(learned, stated, "{model}");

        played.script([reply("ok")]);
        let text = client.generate_text("p", 100, 0.5).await;
        text.unwrap_or_else(|failure| panic!("{model}: {failure}"));
        let mut request = json!({
            "model": model,
            "messages": [{"role": "user", "content": "p"}],
            "max_tokens": 100,
        });
        if entry["temperature"] == true {
            request["temperature"] = json!(0.5);
        }
        let thinking = thinking(entry);
        asked_for.insert(format!("{thinking:?}"));
        if let Some((member, stated)) = thinking {
            request[member] = stated;
        }
        let posted = played.generations().pop().expect("a generation");
        assert_eq!(posted, request, "{model}");
    }
    // Not all asked alike: the catalogue says more than one thing of Together's models.
    assert!(asked_for.len() > 2, "{asked_for:?}");
}
