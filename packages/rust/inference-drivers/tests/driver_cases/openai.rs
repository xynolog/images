//! OpenAI's API, as the cases of every hosted provider are played on it, and
//! those of a provider a model catalogue tells of. It is asked nothing of a
//! model, so nothing of that is asked again.

#[path = "../openai/api.rs"]
mod api;

use serde_json::json;
use xynolog::types::InferenceProvider;

use crate::hosted::{Asking, Provider, each_asked_again};
use crate::stand_in::StandIn;
use api::{Reply, failed, message, output_text, refusal, replied, reply};

pub use api::OpenAiApi;

impl Provider for OpenAiApi {
    const PROVIDER: InferenceProvider = InferenceProvider::Openai;
    const MODEL: &'static str = "gpt-by-effort";
    const NO_ELEMENT: &'static str = r#"{"elements":[]}"#;

    fn reply(text: &str) -> Reply {
        reply(text)
    }

    fn ends(played: &StandIn<OpenAiApi>, fails: &str, detail: Option<&str>) -> bool {
        let ended = match (fails, detail) {
            ("withheld", None) => replied(vec![message(&[refusal("No.")])]),
            ("generation-failed", None) => failed(json!({"code": "server_error"})),
            ("unreadable", Some("several")) => {
                let text = output_text(OpenAiApi::NO_ELEMENT);
                replied(vec![message(&[text.clone(), text])])
            }
            ("unreadable", Some("no-elements")) => reply("[]"),
            // The catalogue does not say it of the model asked.
            ("catalogue-no-structured-outputs", None) => return true,
            _ => return false,
        };
        played.script([ended]);
        true
    }
}

#[tokio::test(start_paused = true)]
async fn a_generation_is_asked_again_as_each_case_states() {
    each_asked_again::<OpenAiApi>(&Asking::Generation(100)).await;
}
