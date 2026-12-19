//! What the Smelter does as it follows the record (protocol/contract/SMELTER.md):
//! which events it applies, the plan a start makes, and the words of what it
//! logs.

#![forbid(unsafe_code)]

pub mod anchored;
pub mod applied;
pub mod failed;
pub mod index_stamp;
pub mod reconcile;
pub mod record;
pub mod said;
pub mod smelter;
