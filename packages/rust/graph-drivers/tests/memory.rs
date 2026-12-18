//! The in-memory store, held to the table every store of the graph is.
//!
//! It has no reader of the graph it writes: the factory's reader in memory
//! is a graph of its own (`tests/factory.rs`).

mod store_cases;

use xynolog_graph::store::GraphReader;
use xynolog_graph_drivers::memory::MemoryGraphDatabase;

#[tokio::test]
async fn the_memory_store_answers_every_case_of_the_store_table() {
    let store = MemoryGraphDatabase::new();
    store.connect().await.expect("connected");
    store_cases::hold_every_case::<_, MemoryGraphDatabase>(&store, &[]).await;
    store.disconnect().await.expect("let go");
}
