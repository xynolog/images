//! Each of OpenAI's models in the catalogue an image carries, asked as the
//! catalogue says of it.

use std::collections::BTreeSet;
use std::path::Path;

use serde_json::{Map, Value, json};
use xynolog::types::{Engine, InferenceLimits, InferenceProvider};
use xynolog_inference::client::{InferenceClient, Limits};
use xynolog_inference_drivers::factory::create_inference_client;

use crate::PLAYED_KEY;
use crate::api::{OpenAi, reply};

/// The efforts a catalogue names, from the least (WORKER-SERVICE.md D26).
const LEAST_FIRST: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The least effort `entry` names, by this test's own reading of the rule
/// (D24).
fn least_effort(entry: &Value) -> Option<&str> {
    let options = entry["reasoning_options"].as_array().into_iter().flatten();
    options
        .filter(|option| option["type"] == "effort")
        .flat_map(|option| option["values"].as_array().expect("its efforts"))
        .map(|effort| effort.as_str().expect("an effort"))
        .min_by_key(|effort| LEAST_FIRST.iter().position(|each| each == effort))
}

#[tokio::test]
async fn each_of_openais_models_in_the_catalogue_an_image_carries_is_asked_as_it_says() {
    // The one `make` puts in each image that asks a model.
    let carried =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../inference/catalogue/model-catalogue.json");
    let read = std::fs::read(&carried).expect("the catalogue");
    let read: Value = serde_json::from_slice(&read).expect("the catalogue is JSON");
    let models: &Map<String, Value> = read["providers"]["openai"]["models"]
        .as_object()
        .expect("OpenAI's models");
    let played = OpenAi::stood_in().await;
    let mut asked_for = BTreeSet::new();
    for (model, entry) in models {
        let engine = Engine {
            provider: InferenceProvider::Openai,
            model: model.clone(),
        };
        let client = create_inference_client(&engine, &played.origin, Some(PLAYED_KEY), &carried)
            .unwrap_or_else(|refusal| panic!("{model}: {refusal}"));

        let least = least_effort(entry);
        let takes_temperature = match entry["temperature"].as_bool() {
            // Refused by the API beside any effort but none.
            Some(true) => Some(matches!(least, None | Some("none"))),
            said => said,
        };
        let limit = &entry["limit"];
        let ceiling = |named: &str| limit[named].as_u64().expect("a ceiling");
        // The most it reads, which is its window where the catalogue states no less (M7).
        let reads = limit["input"]
            .as_u64()
            .unwrap_or_else(|| ceiling("context"));
        let stated = Limits {
            wire: InferenceLimits {
                accepts_temperature: takes_temperature,
                ..InferenceLimits::new(reads, ceiling("output"))
            },
            output_tokens_per_hour: None,
        };
        assert_eq!(
            client.limits().await.expect("its limits"),
            stated,
            "{model}"
        );

        played.script([reply("ok")]);
        let text = client.generate_text("p", 100, 0.5).await;
        text.unwrap_or_else(|failure| panic!("{model}: {failure}"));
        let mut request =
            json!({"model": model, "input": "p", "max_output_tokens": 100, "store": false});
        if let Some(effort) = least {
            request["reasoning"] = json!({"effort": effort});
        }
        if takes_temperature == Some(true) {
            request["temperature"] = json!(0.5);
        }
        let posted = played.generations().pop().expect("a generation");
        assert_eq!(posted, request, "{model}");
        asked_for.insert(least);
    }
    // Not all asked alike: of some models nothing is set, of some it is none, and of some the least is more.
    assert!(asked_for.len() > 2, "{asked_for:?}");
    // A model's limits are learned of no one.
    assert_eq!(played.asked().len(), models.len());
}
