//! Google's API, as the cases of every hosted provider are played on it, and
//! those of a provider a model catalogue tells of.

#[path = "../google/api.rs"]
mod api;

use xynolog::service_texts::worker_messages_said_limits_from_google;
use xynolog::types::InferenceProvider;

use crate::hosted::{Asking, Provider, each_asked_again};
use crate::stand_in::StandIn;
use api::{Reply, candidate, reply};

pub use api::GoogleApi;

impl Provider for GoogleApi {
    const PROVIDER: InferenceProvider = InferenceProvider::Google;
    const MODEL: &'static str = "gemini-by-level";

    fn states_limits() -> String {
        worker_messages_said_limits_from_google()
    }

    fn reply(text: &str) -> Reply {
        reply(text)
    }

    fn ends(played: &StandIn<GoogleApi>, fails: &str, detail: Option<&str>) -> bool {
        match (fails, detail) {
            ("withheld", None) => played.script([reply("").stopped("SAFETY")]),
            ("unreadable", Some("several")) => played.script([Reply {
                candidates: Some(vec![candidate("[]"), candidate("[]")]),
                ..reply("")
            }]),
            // The catalogue does not say it of the model asked.
            ("catalogue-no-structured-outputs", None) => {}
            _ => return false,
        }
        true
    }
}

#[tokio::test(start_paused = true)]
async fn a_generation_is_asked_again_as_each_case_states() {
    each_asked_again::<GoogleApi>(Asking::Generation(100)).await;
}

#[tokio::test(start_paused = true)]
async fn a_models_limits_are_asked_for_again_as_each_case_states() {
    each_asked_again::<GoogleApi>(Asking::Limits).await;
}
