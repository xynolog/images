//! Anthropic's API, as the cases of every hosted provider are played on it:
//! a generation is answered whole, or, above so many tokens, as a stream.

#[path = "../anthropic/api.rs"]
mod api;

use serde_json::Value;
use xynolog::service_texts::worker_messages_said_limits_from_anthropic;
use xynolog::types::InferenceProvider;

use crate::hosted::{Asking, Provider, each_asked_again};
use crate::stand_in::{StandIn, saying};
use api::{Reply, model_info, reply};

pub use api::AnthropicApi;

impl Provider for AnthropicApi {
    const PROVIDER: InferenceProvider = InferenceProvider::Anthropic;
    const MODEL: &'static str = "claude-x";

    fn states_limits() -> String {
        worker_messages_said_limits_from_anthropic()
    }

    fn reply(text: &str) -> Reply {
        reply(text)
    }

    fn ends(played: &StandIn<AnthropicApi>, fails: &str, detail: Option<&str>) -> bool {
        match (fails, detail) {
            ("withheld", None) => played.script([reply("").stopped(Some("refusal"))]),
            ("no-structured-outputs", None) => {
                let mut info = model_info(200_000, 64_000);
                info["capabilities"] = Value::Null;
                played.set_model(saying(200, &info));
            }
            _ => return false,
        }
        true
    }
}

#[tokio::test(start_paused = true)]
async fn a_generation_answered_whole_is_asked_again_as_each_case_states() {
    each_asked_again::<AnthropicApi>(Asking::Generation(100)).await;
}

#[tokio::test(start_paused = true)]
async fn a_generation_answered_as_a_stream_is_asked_again_as_each_case_states() {
    each_asked_again::<AnthropicApi>(Asking::Generation(64_000)).await;
}

#[tokio::test(start_paused = true)]
async fn a_models_limits_are_asked_for_again_as_each_case_states() {
    each_asked_again::<AnthropicApi>(Asking::Limits).await;
}
