//! The ceiling on a graph's resources where the links further out reach it,
//! over the graph in memory, and that the view of a resource left out is not
//! read. Protocol's table states the rest of what bounds a graph.

use serde_json::json;
use xynolog::types::{Annotation, KnowledgeGraph, KnowledgeGraphNodesItem};
use xynolog_graph::store::{GraphConnection, GraphDatabase, Reference};
use xynolog_graph_drivers::memory::MemoryGraphDatabase;
use xynolog_librarian_answers::knowledge_graph::{RESOURCE_CEILING, build_knowledge_graph};

use crate::doubles::{
    Around, ById, Counted, Graph, HeldRecord, Signal, Weave, described, id, reference,
};
use crate::gathering::link;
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

/// A graph that holds the main resource, and answers what is around each
/// resource named.
fn around<'a>(stated: impl IntoIterator<Item = (&'a str, Around)>) -> Graph {
    let main = ById::Holds(Box::new(described(MAIN, json!({}))));
    Graph {
        by_id: [(id(MAIN), main)].into(),
        around: stated
            .into_iter()
            .map(|(resource, around)| (id(resource), around))
            .collect(),
        ..Graph::default()
    }
}

fn connected(to: &[String]) -> Vec<GraphConnection> {
    to.iter()
        .map(|resource| GraphConnection {
            target_resource: described(resource, json!({})),
            annotations: Vec::new(),
            bidirectional: false,
        })
        .collect()
}

/// The graph around the main resource, with what the record was asked for it.
async fn built_reading(graph: &Graph, depth: u64) -> (KnowledgeGraph, Vec<String>) {
    let record = HeldRecord::default();
    let built = build_knowledge_graph(
        &id(MAIN),
        depth,
        graph,
        &record,
        &Weave::of(Signal::Applied),
        &Counted::default(),
    )
    .await
    .expect("the graph holds the resource");
    let asked = record.asked.all().iter().map(ToString::to_string).collect();
    (built, asked)
}

#[tokio::test]
async fn the_view_of_a_citing_resource_there_is_no_room_for_is_not_read() {
    // The connections leave room for one node of the 500. A citation from a resource the graph has not is two.
    let near = numbered("near", 498);
    let cites = |annotation: &str, on: &str| {
        Reference::Annotation(Box::new(reference(
            annotation,
            on,
            json!({"body": [link(MAIN)]}),
        )))
    };
    let graph = around([(
        MAIN,
        Around {
            connections: connected(&near),
            referenced_by: vec![cites("ann-apart", "res-apart"), cites("ann-near", &near[0])],
            ..Around::default()
        },
    )]);

    let (built, asked) = built_reading(&graph, 1).await;

    assert_eq!(resources(&built).len(), 499);
    let Some(KnowledgeGraphNodesItem::GraphAnnotationNode(last)) = built.nodes.last() else {
        panic!("the citation there is room for is the last node");
    };
    assert_eq!((last.id.as_str(), built.nodes.len()), ("ann-near", 500));
    assert_eq!(built.truncated, Some(true));
    assert_eq!(asked, Vec::<String>::new());
}

#[tokio::test]
async fn the_view_of_a_resource_the_ceiling_kept_out_is_not_read() {
    // One resource one link out is cited from 198 others, which fills the graph, and then from one too many.
    let near = numbered("near", 1);
    let far = numbered("far", RESOURCE_CEILING - 2);
    let beyond = "res-beyond".to_owned();
    let referenced_by = far.iter().chain([&beyond]).map(|source| {
        let body = json!({"body": [link(&near[0])]});
        Reference::Annotation(Box::new(reference(&format!("ann-{source}"), source, body)))
    });
    let of_main = Around {
        connections: connected(&near),
        ..Around::default()
    };
    let of_near = Around {
        referenced_by: referenced_by.collect(),
        ..Around::default()
    };
    let graph = around([(MAIN, of_main), (near[0].as_str(), of_near)]);

    let (built, asked) = built_reading(&graph, 2).await;

    assert_eq!(resources(&built).len(), RESOURCE_CEILING);
    assert_eq!(built.truncated, Some(true));
    assert_eq!(asked, far);
}
