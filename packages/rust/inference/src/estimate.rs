//! About how many tokens a prompt is, and whether it and its budget fit a
//! model's window, before a provider has counted anything.
//!
//! It is for a driver whose server does not refuse what does not fit: the
//! Ollama driver, which also sizes its request by the estimate. An estimate
//! is never answered as what a call cost: that is the provider's own count
//! (`crate::tokens`).

/// About four code points to a token, rounded up: the estimate Protocol's
/// `text/chunk-cases.json` states of every text it cuts.
const CODE_POINTS_PER_TOKEN: u64 = 4;

/// A prompt and a budget that are together over a model's window, in the
/// estimate's tokens.
///
/// It carries the numbers and no words: the driver that refuses it says so
/// in the words Protocol states for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverWindow {
    pub prompt_tokens: u64,
    pub max_tokens: u64,
    pub context_tokens: u64,
}

/// About how many tokens `prompt` is, where it and a budget of `max_tokens`
/// fit a window of `context_tokens`.
///
/// What does not fit is refused, before anything is sent: a server that is
/// sent more than its window holds clips the prompt or cuts the answer
/// short, and says neither.
///
/// The estimate is not the provider's count. It leaves out what a model's
/// chat template adds, and a prompt it lets through can still be over.
pub fn estimate_that_fits(
    prompt: &str,
    max_tokens: u64,
    context_tokens: u64,
) -> Result<u64, OverWindow> {
    let prompt_tokens = (prompt.chars().count() as u64).div_ceil(CODE_POINTS_PER_TOKEN);
    if prompt_tokens.saturating_add(max_tokens) > context_tokens {
        return Err(OverWindow {
            prompt_tokens,
            max_tokens,
            context_tokens,
        });
    }
    Ok(prompt_tokens)
}
