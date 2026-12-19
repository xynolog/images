//! The knowledge graph around one resource, built from the graph database
//! and the record.
//!
//! The first node is the resource. Then each of its connections is a node
//! and an edge to it; then each annotation elsewhere that refers to it, with
//! the resource that annotation is on; then each annotation on it. That is a
//! depth of 1. A greater depth reaches further, a link at a time and nearest
//! first: each resource the last step added is asked for what it links to
//! and for what cites it. Only the resource the graph is built around has
//! its annotations as nodes.
//!
//! The graph database is written after the record, by the Weaver. A resource
//! the record holds and the graph database does not is waited for, and one
//! the graph database never comes to hold is the graph behind the views, and
//! not a missing resource.

use std::collections::HashSet;
use std::fmt;
use std::time::Duration;

use serde_json::json;
use xynolog::annotations::{entity_types, target_source};
use xynolog::resources::resource_entity_types;
use xynolog::types::{
    Annotation, GraphAnnotationNode, GraphResourceNode, KnowledgeGraph, KnowledgeGraphEdgesItem,
    KnowledgeGraphNodesItem, ResourceDescriptor, ResourceId,
};
use xynolog_graph::store::{GraphError, GraphReader};
use xynolog_service::follower::RecordUnread;

use crate::grace::described_if_readable;
use crate::reads::{Degraded, Projection, Record, WeaveUnsignalled, WeaveWaits};

/// The least depth a graph is built to: one link out from its resource.
pub const LEAST_DEPTH: u64 = 1;

/// The greatest depth a graph is built to.
pub const LARGEST_DEPTH: u64 = 3;

/// How many resource nodes a graph holds before a further link out adds no
/// more.
pub const RESOURCE_CEILING: usize = 200;

/// How long a build waits for `weave:applied` to reach the sequence number
/// of a resource's last event.
pub(crate) const SIGNAL_WITHIN: Duration = Duration::from_millis(500);

/// The pause before each time the graph database is asked again, once the
/// signal has come or its wait has run out.
pub(crate) const PAUSES: [Duration; 4] = [
    Duration::from_millis(25),
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
];

/// The type of an edge between two resources. A connection names no
/// relationship type of its own.
const LINK: &str = "link";

/// The type of the edge from an annotation to the resource it is on.
const ANNOTATION_OF: &str = "annotation-of";

/// The type of the edge from a linking annotation to what it links to.
const CITES: &str = "cites";

/// A graph's depth is less than `LEAST_DEPTH` or more than `LARGEST_DEPTH`:
/// nothing is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthRefused;

impl fmt::Display for DepthRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "depth must be between {LEAST_DEPTH} and {LARGEST_DEPTH}")
    }
}

impl std::error::Error for DepthRefused {}

/// Why no graph was built.
#[derive(Debug)]
pub enum Unbuilt {
    Depth(DepthRefused),
    /// Neither the graph database nor the record holds the resource.
    Unknown,
    /// The record holds the resource, and the graph database did not come to
    /// hold it within the wait.
    Behind(ResourceId),
    Graph(GraphError),
    Record(RecordUnread),
    /// The wait for the signal failed, and did not run out.
    Wait(String),
}

impl fmt::Display for Unbuilt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unbuilt::Depth(refused) => refused.fmt(f),
            Unbuilt::Unknown => f.write_str("Resource not found"),
            Unbuilt::Behind(resource_id) => write!(
                f,
                "The graph is behind the views for {resource_id}: the views hold it and the graph does not \
                 (the Weaver has not applied it yet; the resource is not missing)"
            ),
            Unbuilt::Graph(failed) => failed.fmt(f),
            Unbuilt::Record(unread) => unread.fmt(f),
            Unbuilt::Wait(said) => f.write_str(said),
        }
    }
}

impl std::error::Error for Unbuilt {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Unbuilt::Graph(failed) => failed.source(),
            _ => None,
        }
    }
}

impl From<DepthRefused> for Unbuilt {
    fn from(refused: DepthRefused) -> Self {
        Unbuilt::Depth(refused)
    }
}

impl From<GraphError> for Unbuilt {
    fn from(failed: GraphError) -> Self {
        Unbuilt::Graph(failed)
    }
}

impl From<RecordUnread> for Unbuilt {
    fn from(unread: RecordUnread) -> Self {
        Unbuilt::Record(unread)
    }
}

/// Refuse a graph's depth that is out of bounds. A gather around a resource
/// asks this before it reads anything, and it is the one place that says
/// what the bounds are.
pub fn refuse_depth_out_of_bounds(depth: u64) -> Result<(), DepthRefused> {
    if (LEAST_DEPTH..=LARGEST_DEPTH).contains(&depth) {
        Ok(())
    } else {
        Err(DepthRefused)
    }
}

/// A knowledge graph as it is built: a thing is a node once, and keeps the
/// name it was first given. Every node and every edge is added here, and
/// what bounds them is decided here.
#[derive(Default)]
struct Built {
    nodes: Vec<KnowledgeGraphNodesItem>,
    edges: Vec<KnowledgeGraphEdgesItem>,
    /// Each resource that is a node, in the order it became one.
    resources: Vec<ResourceId>,
    /// Whether a bound kept anything out.
    truncated: bool,
    seen: HashSet<String>,
    /// The two ends of each link, and of each that goes both ways.
    linked: HashSet<(ResourceId, ResourceId)>,
    both_ways: HashSet<(ResourceId, ResourceId)>,
}

impl Built {
    fn holds(&self, node: &str) -> bool {
        self.seen.contains(node)
    }

    /// A resource's node, unless the graph has it already.
    fn resource(&mut self, resource_id: &ResourceId, label: &str, types: &[String]) {
        if !self.seen.insert(resource_id.to_string()) {
            return;
        }
        self.nodes.push(KnowledgeGraphNodesItem::GraphResourceNode(
            GraphResourceNode {
                entity_types: Some(types.to_vec()),
                ..GraphResourceNode::new(resource_id.clone(), label)
            },
        ));
        self.resources.push(resource_id.clone());
    }

    /// The node of a resource as its description names and types it.
    fn described(&mut self, resource: &ResourceDescriptor) {
        self.resource(
            &resource.id,
            &resource.name,
            resource_entity_types(resource),
        );
    }

    /// Whether a resource found further out is a node already, or may become
    /// one. One the ceiling keeps out is noted.
    fn has_room_for(&mut self, resource_id: &ResourceId) -> bool {
        if self.holds(resource_id.as_str()) || self.resources.len() < RESOURCE_CEILING {
            return true;
        }
        self.truncated = true;
        false
    }

    /// An annotation's node: the whole annotation, labelled by its
    /// motivation and typed by its tagging bodies.
    fn annotation(&mut self, annotation: Annotation) {
        self.seen.insert(annotation.id.to_string());
        let types = entity_types(&annotation)
            .into_iter()
            .map(str::to_owned)
            .collect();
        self.nodes
            .push(KnowledgeGraphNodesItem::GraphAnnotationNode(
                GraphAnnotationNode {
                    entity_types: Some(types),
                    ..GraphAnnotationNode::new(
                        annotation.id.clone(),
                        annotation.motivation.as_str(),
                        annotation,
                    )
                },
            ));
    }

    fn edge(&mut self, source: &str, target: &str, kind: &str, bidirectional: Option<bool>) {
        self.edges.push(KnowledgeGraphEdgesItem {
            bidirectional,
            ..KnowledgeGraphEdgesItem::new(source, target, kind)
        });
    }

    /// The edge of a connection of the resource the graph is built around:
    /// each connection has its own, whatever the graph has.
    fn connection(
        &mut self,
        source: &ResourceId,
        target: &ResourceId,
        bidirectional: Option<bool>,
    ) {
        self.edge(source.as_str(), target.as_str(), LINK, bidirectional);
        let ends = (source.clone(), target.clone());
        if bidirectional == Some(true) {
            self.both_ways.insert(ends.clone());
        }
        self.linked.insert(ends);
    }

    /// The edge of a link found further out, unless the graph has it: from
    /// the one resource to the other, or the other way where that edge says
    /// it goes both ways. `bidirectional` is `None` where nothing said.
    fn link(&mut self, source: &ResourceId, target: &ResourceId, bidirectional: Option<bool>) {
        let had = self.linked.contains(&(source.clone(), target.clone()))
            || self.both_ways.contains(&(target.clone(), source.clone()));
        if !had {
            self.connection(source, target, bidirectional);
        }
    }

    /// The graph. `truncated` is said only where it is true.
    fn finished(self) -> KnowledgeGraph {
        KnowledgeGraph {
            truncated: self.truncated.then_some(true),
            ..KnowledgeGraph::new(self.nodes, self.edges)
        }
    }
}

/// The resource's description, from the graph database, waited for where the
/// record holds the resource and it does not yet.
async fn held(
    resource_id: &ResourceId,
    graph: &impl GraphReader,
    record: &impl Record,
    weave: &impl WeaveWaits,
    degraded: &impl Degraded,
) -> Result<ResourceDescriptor, Unbuilt> {
    if let Some(described) = graph.get_resource(resource_id).await? {
        return Ok(described);
    }
    let Some(recorded) = record.described(resource_id).await? else {
        return Err(Unbuilt::Unknown);
    };

    // The signal first: it comes at the moment the Weaver has applied the resource's last event.
    match weave
        .when_applied(resource_id, recorded.last_sequence, SIGNAL_WITHIN)
        .await
    {
        Ok(()) => {
            if let Some(described) = graph.get_resource(resource_id).await? {
                return Ok(described);
            }
        }
        Err(WeaveUnsignalled::TimedOut) => {}
        Err(WeaveUnsignalled::Failed(said)) => return Err(Unbuilt::Wait(said)),
    }
    for pause in PAUSES {
        tokio::time::sleep(pause).await;
        if let Some(described) = graph.get_resource(resource_id).await? {
            return Ok(described);
        }
    }

    degraded.note(Projection::Graph);
    let waited = SIGNAL_WITHIN + PAUSES.iter().sum::<Duration>();
    xynolog_logging::warn(
        "Gather degraded: the graph did not come to hold a resource its view holds",
        json!({
            "resourceId": resource_id,
            "lastSequence": recorded.last_sequence,
            "waitedSeconds": waited.as_secs_f64(),
        }),
    );
    Err(Unbuilt::Behind(resource_id.clone()))
}

/// The node of a resource that cites another: named and typed as the record
/// describes it, and by its id alone where it cannot be. One that is a node
/// already is not read again.
async fn cited_from(built: &mut Built, source: &ResourceId, record: &impl Record) {
    if built.holds(source.as_str()) {
        return;
    }
    match described_if_readable(record, source).await {
        Some(recorded) => built.resource(
            source,
            &recorded.resource.name,
            resource_entity_types(&recorded.resource),
        ),
        None => built.resource(source, source.as_str(), &[]),
    }
}

/// Take the graph one link further out from `frontier`, the resources its
/// last step added.
///
/// Each is asked, in order, for what it links to and then for what cites it.
/// Each answer is a resource node, unless the graph has no room for it, and
/// a `link` edge between the two. No annotation becomes a node.
async fn one_link_further(
    built: &mut Built,
    frontier: &[ResourceId],
    graph: &impl GraphReader,
    record: &impl Record,
) -> Result<(), GraphError> {
    for at in frontier {
        for connection in graph.get_resource_connections(at).await? {
            let peer = &connection.target_resource;
            if built.has_room_for(&peer.id) {
                built.described(peer);
                built.link(at, &peer.id, Some(connection.bidirectional));
            }
        }
        for annotation in graph.get_resource_referenced_by(at, None).await? {
            let source = target_source(&annotation.target);
            if source != at && built.has_room_for(source) {
                cited_from(built, source, record).await;
                built.link(source, at, None);
            }
        }
    }
    Ok(())
}

/// The knowledge graph around a resource, `depth` links out: its nodes and
/// its edges, in the order the Librarian's contract states.
pub async fn build_knowledge_graph(
    resource_id: &ResourceId,
    depth: u64,
    graph: &impl GraphReader,
    record: &impl Record,
    weave: &impl WeaveWaits,
    degraded: &impl Degraded,
) -> Result<KnowledgeGraph, Unbuilt> {
    refuse_depth_out_of_bounds(depth)?;
    let main = held(resource_id, graph, record, weave, degraded).await?;
    let connections = graph.get_resource_connections(resource_id).await?;
    let referring = graph.get_resource_referenced_by(resource_id, None).await?;
    let on_it = graph.get_resource_annotations(resource_id).await?;

    let mut built = Built::default();
    built.resource(resource_id, &main.name, resource_entity_types(&main));

    for connection in connections {
        let peer = &connection.target_resource;
        built.described(peer);
        built.connection(resource_id, &peer.id, Some(connection.bidirectional));
    }

    // A citation is its linking annotation: a node, placed on its citing resource by `annotation-of` and pointed at
    // this resource by `cites`. An annotation on this resource is no citation of it.
    for annotation in referring {
        let source = target_source(&annotation.target).clone();
        if source == *resource_id || built.holds(annotation.id.as_str()) {
            continue;
        }
        cited_from(&mut built, &source, record).await;
        let id = annotation.id.clone();
        built.annotation(annotation);
        built.edge(id.as_str(), source.as_str(), ANNOTATION_OF, None);
        built.edge(id.as_str(), resource_id.as_str(), CITES, None);
    }

    for annotation in on_it {
        if built.holds(annotation.id.as_str()) {
            continue;
        }
        let id = annotation.id.clone();
        built.annotation(annotation);
        built.edge(id.as_str(), resource_id.as_str(), ANNOTATION_OF, None);
    }

    let mut reached = 1;
    for _ in LEAST_DEPTH..depth {
        let frontier = built.resources[reached..].to_vec();
        reached = built.resources.len();
        one_link_further(&mut built, &frontier, graph, record).await?;
    }
    Ok(built.finished())
}
