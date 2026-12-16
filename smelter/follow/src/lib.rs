//! What the Smelter does as it follows the record (protocol/contract/SMELTER.md):
//! which events it applies, the plan a start makes, how a text is cut into
//! the chunks it embeds, and the words of what it logs.

#![forbid(unsafe_code)]

pub mod anchored;
pub mod applied;
pub mod chunking;
pub mod failed;
pub mod index_stamp;
pub mod reconcile;
pub mod record;
pub mod said;
pub mod smelter;
