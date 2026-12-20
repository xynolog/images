//! The implementations of `xynolog-inference`'s `InferenceClient`, and the
//! factory that makes the client of the provider an engine names.
//!
//! | Module | Feature | What it is |
//! |---|---|---|
//! | `mock` | none | A client that asks no provider: for tests |
//! | `requests` | any provider's | The client a driver sends its requests with, and asking again for one its provider refused or left unanswered |
//! | `hosted` | `anthropic`, `google`, `openai` or `together` | What the driver of a hosted provider does as every other's does |
//! | `anthropic` | `anthropic` | The client of a Claude model, asked over Anthropic's HTTP API |
//! | `google` | `google` | The client of a Gemini model, asked over Google's Gemini Developer API |
//! | `ollama` | `ollama` | The client of a model served by an Ollama, asked over its HTTP API |
//! | `openai` | `openai` | The client of a model of OpenAI's, asked over its Responses API |
//! | `together` | `together` | The client of a model Together serves, asked over its Chat Completions API |
//! | `factory` | none | The client of the provider an engine names, or why none is made |
//!
//! A service's binary is its only crate that depends on this one: its logic
//! names `xynolog-inference`'s trait alone, and its tests reach the mock as a
//! dev-dependency. `packages/rust/scripts/check-dependency-boundaries.sh`
//! holds it.

#![forbid(unsafe_code)]

#[cfg(feature = "anthropic")]
pub mod anthropic;
pub mod factory;
#[cfg(feature = "google")]
pub mod google;
#[cfg(feature = "hosted")]
// A build without one of these drivers may leave unused what only the others use.
#[cfg_attr(
    not(all(
        feature = "anthropic",
        feature = "google",
        feature = "openai",
        feature = "together"
    )),
    allow(dead_code)
)]
mod hosted;
mod keys;
pub mod mock;
#[cfg(feature = "ollama")]
pub mod ollama;
#[cfg(feature = "openai")]
pub mod openai;
#[cfg(feature = "requests")]
pub mod requests;
#[cfg(feature = "together")]
pub mod together;

#[cfg(all(test, feature = "ollama"))]
mod python_census;
