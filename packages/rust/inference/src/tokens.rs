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
    /// Each is `None` where the reply does not state it as a count, and both
    /// are where `stated` is not an object. Where in a reply the counts are,
    /// and what they are called, is each provider's, and is said by its
    /// driver.
    pub fn read(stated: Option<&Value>, input: &str, output: &str) -> Counts {
        let _ = (stated, input, output);
        todo!()
    }

    /// The counts as a usage, or `None` where the provider did not report
    /// both.
    ///
    /// Never a zero in a count's place: that would say the call cost
    /// nothing, which is another claim than not knowing.
    pub fn usage(self) -> Option<TokenUsage> {
        todo!()
    }
}
