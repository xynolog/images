//! What the Worker does of a job that Protocol's tables state: the element
//! each detection asks a model for, the pieces a text is asked about in,
//! what a reply is read as, the citations of a generated text, where a claim
//! is in a made PDF's text, and the class a failure is reported in. A model is
//! asked through `xynolog-inference`'s client, and what answers is not known
//! here.
//!
//! Every position and every length here counts Unicode code points, as a
//! text offset does. A string's own index is met only through the SDK's
//! `Offsets`. White space is what Unicode gives the White_Space property,
//! which is `char::is_whitespace`: `tests/white_space.rs` holds the two to
//! be one set.

#![forbid(unsafe_code)]

pub mod anchor_audit;
pub mod answer_formats;
pub mod chunk_plan;
pub mod chunk_size;
pub mod citations;
pub mod claim_search;
pub mod failure;
pub mod generation;
pub mod inference_call;
pub mod languages;
pub mod mark;
pub mod mentions;
mod numbers;
pub mod parsers;
pub mod prompts;
mod reports;
mod said;
mod source;
pub mod telemetry;
#[cfg(feature = "testing")]
pub mod testing;
pub mod work;

#[cfg(test)]
mod python_census;
