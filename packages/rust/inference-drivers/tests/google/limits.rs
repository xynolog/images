//! The limits Google states of a model, and what it does not.

use xynolog::types::InferenceLimits;
use xynolog_inference::catalogue::ModelFacts;
use xynolog_inference::client::{InferenceClient, Limits};

use crate::api::Google;
use crate::{facts, told_of};

/// Limits of `context` tokens read and `output` written, of a model that
/// takes a temperature where `accepts_temperature` says.
fn limits(context: u64, output: u64, accepts_temperature: Option<bool>) -> Limits {
    Limits {
        wire: InferenceLimits {
            accepts_temperature,
            ..InferenceLimits::new(context, output)
        },
        output_tokens_per_hour: None,
    }
}

#[tokio::test]
async fn whether_the_model_takes_a_temperature_is_the_catalogues_word_whatever_the_api_says_of_one()
{
    // What the stand-in states of every model has a temperature in it.
    for accepts_temperature in [Some(true), Some(false), None] {
        let played = Google::stood_in().await;
        let facts = ModelFacts {
            accepts_temperature,
            ..facts()
        };
        let learned = told_of(&played, &facts).limits().await.expect("limits");
        assert_eq!(learned, limits(1_048_576, 65_536, accepts_temperature));
    }
}
