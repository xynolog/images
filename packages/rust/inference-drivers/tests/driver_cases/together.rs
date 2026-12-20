//! Together's API, as the cases of every hosted provider are played on it,
//! and those of a provider a model catalogue tells of.

#[path = "../together/api.rs"]
mod api;

use serde_json::json;
use xynolog::service_texts::worker_messages_said_limits_from_together;
use xynolog::types::InferenceProvider;

use crate::hosted::{Asking, Provider, each_asked_again};
use crate::stand_in::StandIn;
use api::{LISTED, Reply, choice, replied, reply};

pub use api::TogetherApi;

impl Provider for TogetherApi {
    const PROVIDER: InferenceProvider = InferenceProvider::Together;
    const MODEL: &'static str = LISTED;

    fn reply(text: &str) -> Reply {
        reply(text)
    }

    fn ends(played: &StandIn<TogetherApi>, fails: &str, detail: Option<&str>) -> bool {
        match (fails, detail) {
            ("unreadable", Some("several")) => {
                played.script([replied(json!([choice("[]"), choice("[]")]))]);
            }
            // The catalogue does not say it of the model asked.
            ("catalogue-no-structured-outputs", None) => {}
            _ => return false,
        }
        true
    }
}

#[tokio::test(start_paused = true)]
async fn a_generation_is_asked_again_as_each_case_states() {
    each_asked_again::<TogetherApi>(&Asking::Generation(100)).await;
}

#[tokio::test(start_paused = true)]
async fn a_models_limits_are_asked_for_again_as_each_case_states() {
    let source = worker_messages_said_limits_from_together();
    each_asked_again::<TogetherApi>(&Asking::Limits(source)).await;
}
