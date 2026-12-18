//! The tokens a provider says a generation cost: read from its reply, and
//! answered as a usage. Every driver counts them this way.

use serde_json::Value;

use crate::client::TokenUsage;

/// The tokens a provider says it read and wrote, each where it said so.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub input: Option<u64>,
    pub output: Option<u64>,
}

impl Counts {
    /// The two counts a provider's reply states in `stated`, under the
    /// provider's own names for what it read (`input`) and what it wrote
    /// (`output`).
    ///
    /// Each is `None` where the reply does not state it as a count (a whole
    /// number of no less than none), and both are where `stated` is not an
    /// object. Where in a reply the counts are,
    /// and what they are called, is each provider's, and is said by its
    /// driver.
    pub fn read(stated: Option<&Value>, input: &str, output: &str) -> Counts {
        let Some(Value::Object(stated)) = stated else {
            return Counts::default();
        };
        Counts {
            input: stated.get(input).and_then(Value::as_u64),
            output: stated.get(output).and_then(Value::as_u64),
        }
    }

    /// The counts as a usage, or `None` where the provider did not report
    /// both.
    ///
    /// Never a zero in a count's place: that would say the call cost
    /// nothing, which is another claim than not knowing.
    pub fn usage(self) -> Option<TokenUsage> {
        Some(TokenUsage {
            input_tokens: self.input?,
            output_tokens: self.output?,
        })
    }
}
