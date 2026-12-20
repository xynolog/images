//! The Ollama driver, held against a real Ollama: to what only a real one
//! shows, on the wire and in the shape of what it answers, and never to what
//! its model says.
//!
//! `make test-ollama-live` (scripts/test-ollama-live.sh) runs it against an
//! Ollama of the run's own, the image and the model the launcher runs, and
//! CI's `ollama-live` job runs that target. The example takes the Ollama's
//! address and a model it holds as arguments:
//!
//! ```text
//! cargo run --example ollama_live -- http://127.0.0.1:11434 gemma3:270m
//! ```
//!
//! It pulls no model and changes none: it may be pointed at any Ollama that
//! holds the one it names.
//!
//! What is held: that the limits are the window `/api/show` states of the
//! model's own architecture, read beside the driver by a request of this
//! file's own; that the Ollama takes the schema of each element Protocol's
//! answer formats state, and finishes an array, not an empty one, whose
//! every element meets it; that a text is answered with its tokens counted
//! and the model's own stop; that a text and an array cut off at their token
//! limit each say so; and that a model the Ollama does not hold is refused,
//! with the status and in the words the Ollama answers.
//!
//! How long each check took is printed beside it. An Ollama loads a model
//! again for each window it is asked for, so that is in these times.

#[cfg(feature = "ollama")]
mod live {
    use std::collections::BTreeSet;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::time::Instant;

    use serde_json::{Map, Value, json};
    use xynolog::service_tables::{librarian_answer_formats, worker_answer_formats};
    use xynolog::service_texts::{
        worker_messages_errors_limits_refused, worker_messages_said_limits_from_ollama,
    };
    use xynolog::types::InferenceLimits;
    use xynolog_inference::client::{InferenceClient, Limits};
    use xynolog_inference::error::InferenceError;
    use xynolog_inference_drivers::ollama::OllamaInferenceClient;

    /// An array the prompt for one shows. None of its elements meets a schema
    /// Protocol states, so an answer whose elements do was held to it by the
    /// Ollama, and not led to it by the prompt. One is shown because a model
    /// as small as the launcher's answers most prompts that show none with an
    /// empty array.
    const SHOWN: &str = r#"[{"color": "green"}, {"color": "pink"}]"#;

    /// More tokens than the answer to each prompt here takes.
    const ENOUGH: u64 = 128;
    /// Fewer than any takes.
    const TOO_FEW: u64 = 4;

    /// A model no Ollama holds.
    const NOT_HELD: &str = "xynolog-no-such-model";

    /// The Ollama, as this file asks it.
    struct Live {
        origin: String,
        model: String,
        http: reqwest::Client,
    }

    impl Live {
        fn driver(&self, model: &str) -> OllamaInferenceClient {
            OllamaInferenceClient::new(model, &self.origin).expect("a client")
        }

        /// What `/api/show` answers of `model`, asked by this file: the
        /// status and the text.
        async fn shown(&self, model: &str) -> (u16, String) {
            let answer = self
                .http
                .post(format!("{}/api/show", self.origin))
                .json(&json!({"model": model}))
                .send()
                .await
                .expect("the Ollama is reached");
            let status = answer.status().as_u16();
            (status, answer.text().await.expect("the Ollama answers"))
        }
    }

    /// What an array is asked for with.
    fn listed() -> String {
        format!(
            "The red fox met the blue bird.\nList the colors in this text as JSON, like {SHOWN}."
        )
    }

    /// The schema of each element Protocol has a model asked for, by the name
    /// of its format.
    fn elements() -> Vec<(String, Map<String, Value>)> {
        let worker = worker_answer_formats().expect("the Worker's answer formats");
        let librarian = librarian_answer_formats().expect("the Librarian's answer formats");
        let worker = worker
            .formats
            .into_iter()
            .map(|row| (row.name, row.element));
        let librarian = librarian
            .formats
            .into_iter()
            .map(|row| (row.name, row.element));
        worker
            .chain(librarian)
            .map(|(name, element)| match element {
                Value::Object(element) => (name, element),
                other => panic!("the element of {name} is no schema of an object: {other}"),
            })
            .collect()
    }

    async fn the_limits_are_the_window_api_show_states(live: Arc<Live>) {
        let (status, shown) = live.shown(&live.model).await;
        assert_eq!(status, 200, "{shown}");
        let shown: Value = serde_json::from_str(&shown).expect("/api/show answers JSON");
        let model_info = &shown["model_info"];
        let architecture = model_info["general.architecture"]
            .as_str()
            .unwrap_or_else(|| panic!("no architecture in {model_info}"));
        let window = model_info[format!("{architecture}.context_length")]
            .as_u64()
            .unwrap_or_else(|| panic!("no context length of {architecture} in {model_info}"));
        let limits = live.driver(&live.model).limits().await.expect("the limits");
        let stated = Limits {
            wire: InferenceLimits {
                context_tokens: window,
                max_output_tokens: window,
                accepts_temperature: Some(true),
            },
            output_tokens_per_hour: None,
        };
        assert_eq!(limits, stated);
    }

    /// Why the answer to `listed`, asked for as an array of `element`, is not
    /// a finished array of at least one that meets it.
    async fn not_held_to(live: &Live, element: &Map<String, Value>) -> Result<(), String> {
        let schema = jsonschema::options()
            .with_draft(jsonschema::Draft::Draft202012)
            .build(&Value::Object(element.clone()))
            .map_err(|unbuilt| format!("the schema does not compile: {unbuilt}"))?;
        let shown: Vec<Value> = serde_json::from_str(SHOWN).expect("an array");
        if shown.iter().any(|element| schema.is_valid(element)) {
            return Err("the prompt itself shows an element that meets it".to_owned());
        }
        let answer = live
            .driver(&live.model)
            .generate_structured(&listed(), ENOUGH, 0.0, element)
            .await
            .map_err(|failure| failure.to_string())?;
        if answer.stop_reason != "end_turn" || answer.items.is_empty() {
            return Err(format!("no finished array of any element: {answer:?}"));
        }
        for item in &answer.items {
            if let Err(unmet) = schema.validate(item) {
                return Err(format!("{item} does not meet it: {unmet}"));
            }
        }
        Ok(())
    }

    async fn an_array_of_each_element_protocol_states_is_finished_and_held_to_it(live: Arc<Live>) {
        let mut failures = Vec::new();
        for (name, element) in elements() {
            if let Err(why) = not_held_to(&live, &element).await {
                failures.push(format!("{name}: {why}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    async fn a_text_is_answered_with_its_tokens_and_the_models_own_stop(live: Arc<Live>) {
        let answer = live
            .driver(&live.model)
            .generate_text("Say hello.", ENOUGH, 0.0)
            .await
            .expect("a text");
        assert_eq!(answer.stop_reason, "end_turn", "{answer:?}");
        let usage = answer
            .usage
            .expect("the Ollama counts a generation's tokens");
        assert!(usage.input_tokens > 0, "{answer:?}");
        assert!((1..ENOUGH).contains(&usage.output_tokens), "{answer:?}");
    }

    async fn an_answer_cut_off_at_its_token_limit_says_so(live: Arc<Live>) {
        let driver = live.driver(&live.model);
        let text = driver
            .generate_text("Count from one to one hundred.", TOO_FEW, 0.0)
            .await
            .expect("a text, cut off");
        assert_eq!(text.stop_reason, "max_tokens", "{text:?}");
        let output_tokens = text.usage.map(|usage| usage.output_tokens);
        assert_eq!(output_tokens, Some(TOO_FEW), "{text:?}");

        let (name, element) = elements().swap_remove(0);
        let array = driver
            .generate_structured(&listed(), TOO_FEW, 0.0, &element)
            .await;
        match array {
            Err(InferenceError::StructuredRead(unread)) => {
                assert_eq!(unread.stop_reason, "max_tokens", "{name}: {unread}");
            }
            other => panic!("{name}: an array cut off reads as no array, not {other:?}"),
        }
    }

    async fn a_model_the_ollama_does_not_hold_is_refused_with_its_status(live: Arc<Live>) {
        let (status, body) = live.shown(NOT_HELD).await;
        assert_eq!(status, 404, "{body}");
        let words = worker_messages_errors_limits_refused(
            NOT_HELD,
            &worker_messages_said_limits_from_ollama(),
            "404",
            &body,
        );
        let driver = live.driver(NOT_HELD);
        let limits = driver.limits().await.expect_err("no limits");
        let text = driver.generate_text("p", TOO_FEW, 0.0).await;
        for failure in [limits, text.expect_err("no text")] {
            match failure {
                InferenceError::ProviderStatus(refused) => {
                    assert_eq!((refused.status, refused.to_string()), (404, words.clone()));
                }
                other => panic!("refused with no status: {other:?}"),
            }
        }
    }

    type Check = fn(Arc<Live>) -> Pin<Box<dyn Future<Output = ()> + Send>>;

    pub(super) async fn run() -> bool {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let [origin, model] = arguments.as_slice() else {
            eprintln!("usage: ollama_live <the Ollama's address> <a model it holds>");
            return false;
        };
        let live = Arc::new(Live {
            origin: origin.trim_end_matches('/').to_owned(),
            model: model.clone(),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("a client"),
        });
        let checks: [(&str, Check); 5] = [
            ("the limits are the window /api/show states", |live| {
                Box::pin(the_limits_are_the_window_api_show_states(live))
            }),
            (
                "an array of each element Protocol states is finished, and held to it",
                |live| {
                    Box::pin(
                        an_array_of_each_element_protocol_states_is_finished_and_held_to_it(live),
                    )
                },
            ),
            (
                "a text is answered with its tokens and the model's own stop",
                |live| {
                    Box::pin(a_text_is_answered_with_its_tokens_and_the_models_own_stop(
                        live,
                    ))
                },
            ),
            ("an answer cut off at its token limit says so", |live| {
                Box::pin(an_answer_cut_off_at_its_token_limit_says_so(live))
            }),
            (
                "a model the Ollama does not hold is refused, with its status",
                |live| {
                    Box::pin(a_model_the_ollama_does_not_hold_is_refused_with_its_status(
                        live,
                    ))
                },
            ),
        ];
        let mut failed = BTreeSet::new();
        for (name, check) in checks {
            let began = Instant::now();
            // Each in a task of its own, so that one that fails is reported and the others still run.
            let held = tokio::spawn(check(Arc::clone(&live))).await.is_ok();
            let took = began.elapsed().as_secs_f64();
            if held {
                println!("ok      {name} ({took:.1} s)");
            } else {
                println!("FAILED  {name} ({took:.1} s)");
                failed.insert(name);
            }
        }
        failed.is_empty()
    }
}

#[cfg(feature = "ollama")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    if live::run().await {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(not(feature = "ollama"))]
fn main() -> std::process::ExitCode {
    eprintln!("the live leg asks an Ollama: build it with the `ollama` feature");
    std::process::ExitCode::FAILURE
}
