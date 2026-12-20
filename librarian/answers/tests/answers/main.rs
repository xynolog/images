//! What this crate answers, held to Protocol's tables of the Librarian and,
//! where no row of one states it, to what the contract says.
//!
//! A table's runner reads it through the SDK. The stores in memory of the
//! drivers' crates stand in for the graph and the index where a test needs
//! stores that hold something. A table states more than a store can show,
//! that one fails, what it is asked and how often, so a table's runner reads
//! a double that answers what its case states and nothing else.

mod annotation_gather;
mod asked;
mod degraded;
mod derive_views_cases;
mod doubles;
mod gathering;
mod grace;
mod graph_bounds;
mod knowledge_graph_cases;
mod librarian;
mod messages;
mod naming;
mod places;
mod progress;
mod prompt_cases;
mod record;
mod reference_search;
mod referenced_by;
mod reply_cases;
mod resource_gather;
mod resource_text;
mod schemas;
mod score_cases;
mod search_cases;
mod summary;
mod table;
mod text_search;
mod window_cases;
