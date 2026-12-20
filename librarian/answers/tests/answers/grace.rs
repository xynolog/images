//! A resource read from the graph, and from the record where the graph has
//! none.

use serde_json::json;
use xynolog_librarian_answers::grace::{Graced, described_if_readable, resource_with_view_grace};
use xynolog_logging::testing::logging;

use crate::doubles::{ById, Graph, HeldRecord, described, id};

const ROCK: &str = "res-rock";

fn graph(by_id: ById) -> Graph {
    Graph {
        by_id: [(id(ROCK), by_id)].into(),
        ..Graph::default()
    }
}

#[tokio::test]
async fn a_resource_is_the_graph_s_where_it_holds_it_and_the_record_is_not_read() {
    let from_graph = described(ROCK, json!({"name": "from the graph"}));
    let record = HeldRecord::of([(described(ROCK, json!({})), 1)]);

    let graced = resource_with_view_grace(
        &graph(ById::Holds(Box::new(from_graph.clone()))),
        &record,
        &id(ROCK),
    )
    .await;

    assert_eq!(graced, Graced::Graph(from_graph));
    assert!(record.asked.all().is_empty());
}

#[tokio::test]
async fn a_resource_the_graph_does_not_hold_or_fails_to_read_is_the_record_s() {
    let from_record = described(ROCK, json!({"name": "from the record"}));
    for by_id in [ById::HoldsNone, ById::Fails] {
        let graph = graph(by_id);
        let record = HeldRecord::of([(from_record.clone(), 1)]);

        let graced = resource_with_view_grace(&graph, &record, &id(ROCK)).await;
        assert_eq!(graced, Graced::Record(from_record.clone()));

        let graced = resource_with_view_grace(&graph, &HeldRecord::default(), &id(ROCK)).await;
        assert_eq!(graced, Graced::Neither);
    }
}

#[tokio::test]
async fn a_record_that_cannot_be_read_is_a_resource_that_is_not_read() {
    logging();
    let record = HeldRecord {
        unread: vec![id(ROCK)],
        ..HeldRecord::of([(described(ROCK, json!({})), 1)])
    };

    assert_eq!(described_if_readable(&record, &id(ROCK)).await, None);
    let graced = resource_with_view_grace(&graph(ById::HoldsNone), &record, &id(ROCK)).await;
    assert_eq!(graced, Graced::Neither);
}
