//! The ceiling on a graph's resources, over the graph in memory: 200
//! resources written out are more than a table's reader can check.

use serde_json::json;
use xynolog::types::{Annotation, KnowledgeGraph, KnowledgeGraphNodesItem};
use xynolog_graph::store::GraphDatabase;
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_librarian_answers::knowledge_graph::{RESOURCE_CEILING, build_knowledge_graph};

use crate::doubles::{Counted, HeldRecord, Signal, Weave, described, id};
use crate::table::read;

const MAIN: &str = "res-main";

/// As many resources of one kind, in order.
fn numbered(kind: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|number| format!("res-{kind}-{number:03}"))
        .collect()
}

/// A graph that holds each resource `links` names, and a link for each.
async fn linked(links: &[(&str, &[String])]) -> MemoryGraphDatabase {
    let graph = MemoryGraphDatabase::new();
    let named = links.iter().flat_map(|(source, targets)| {
        std::iter::once(*source).chain(targets.iter().map(String::as_str))
    });
    for resource in named {
        graph
            .create_resource(&described(resource, json!({})))
            .await
            .expect("the store takes a resource");
    }
    for (source, targets) in links {
        for target in *targets {
            let reference: Annotation = read(&json!({
                "@context": "http://www.w3.org/ns/anno.jsonld",
                "type": "Annotation",
                "id": format!("ann-{source}-{target}"),
                "motivation": "linking",
                "target": {"source": source},
                "body": {"type": "SpecificResource", "source": target, "purpose": "linking"},
                "creator": {"@type": "Person", "@id": "did:web:kb.example:users:ada", "name": "Ada"},
                "created": "2026-03-30T12:00:00.000Z",
            }));
            graph
                .create_annotation(&reference)
                .await
                .expect("the store takes a reference");
        }
    }
    graph
}

async fn built(graph: &MemoryGraphDatabase, depth: u64) -> KnowledgeGraph {
    build_knowledge_graph(
        &id(MAIN),
        depth,
        graph,
        &HeldRecord::default(),
        &Weave::of(Signal::Applied),
        &Counted::default(),
    )
    .await
    .expect("the graph holds the resource")
}

/// The ids of a graph's resource nodes, in order.
fn resources(built: &KnowledgeGraph) -> Vec<&str> {
    built
        .nodes
        .iter()
        .filter_map(|node| match node {
            KnowledgeGraphNodesItem::GraphResourceNode(resource) => Some(resource.id.as_str()),
            KnowledgeGraphNodesItem::GraphAnnotationNode(_) => None,
        })
        .collect()
}

/// Whether each `link` edge is between two resources the graph has.
fn every_link_is_held(built: &KnowledgeGraph) -> bool {
    let held = resources(built);
    built
        .edges
        .iter()
        .filter(|edge| edge.r#type == "link")
        .all(|edge| held.contains(&edge.source.as_str()) && held.contains(&edge.target.as_str()))
}

#[tokio::test]
async fn a_graph_stops_taking_resources_at_its_ceiling_nearest_first_and_says_that_it_stopped() {
    // Two resources one link out, the first of which links to 150 more and the second to 150 others: 303 in all.
    let near = numbered("near", 2);
    let (of_first, of_second) = (numbered("far-a", 150), numbered("far-b", 150));
    let graph = linked(&[(MAIN, &near), (&near[0], &of_first), (&near[1], &of_second)]).await;

    let built = built(&graph, 2).await;

    let kept = resources(&built);
    assert_eq!(kept.len(), RESOURCE_CEILING);
    assert_eq!(kept[..3], [MAIN, &near[0], &near[1]]);
    let of = |kind: &str| kept.iter().filter(|id| id.contains(kind)).count();
    assert_eq!((of("far-a"), of("far-b")), (150, 47));
    assert_eq!(built.truncated, Some(true));
    assert!(every_link_is_held(&built));
}

#[tokio::test]
async fn a_graph_of_exactly_as_many_resources_as_its_ceiling_is_whole_and_does_not_say_that_it_stopped()
 {
    let near = numbered("near", 1);
    let far = numbered("far", RESOURCE_CEILING - 2);
    let graph = linked(&[(MAIN, &near), (&near[0], &far)]).await;

    let built = built(&graph, 2).await;

    assert_eq!(resources(&built).len(), RESOURCE_CEILING);
    assert_eq!(built.truncated, None);
}

#[tokio::test]
async fn a_link_among_the_resources_kept_is_still_an_edge_once_the_graph_is_full() {
    let near = numbered("near", 1);
    let far = numbered("far", RESOURCE_CEILING - 2);
    // Each of two resources two links out links back to the main one, and one of them to a resource there is no room for.
    let back = [MAIN.to_owned()];
    let on = [MAIN.to_owned(), "res-beyond".to_owned()];
    let graph = linked(&[
        (MAIN, &near),
        (&near[0], &far),
        (&far[0], &on),
        (&far[1], &back),
    ])
    .await;

    let built = built(&graph, 3).await;

    let kept = resources(&built);
    assert_eq!(kept.len(), RESOURCE_CEILING);
    assert!(!kept.contains(&"res-beyond"));
    assert_eq!(built.truncated, Some(true));
    assert!(every_link_is_held(&built));
    for source in &far[..2] {
        let back = built
            .edges
            .iter()
            .filter(|edge| edge.source == *source && edge.target == MAIN);
        assert_eq!(back.count(), 1, "{source} links back");
    }
}

#[tokio::test]
async fn one_link_out_is_not_cut_at_the_ceiling() {
    let near = numbered("near", RESOURCE_CEILING + 5);
    let graph = linked(&[(MAIN, &near)]).await;

    let built = built(&graph, 1).await;

    assert_eq!(resources(&built).len(), RESOURCE_CEILING + 6);
    assert_eq!(built.truncated, None);
}
